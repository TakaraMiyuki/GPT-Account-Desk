use super::protocol::SecretEnvelope;
use crate::model::{Account, AccountInput, Availability, Plan, Rebind, TwoFactor};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use data_encoding::{BASE64, HEXLOWER};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const SECRET_SCHEMA: u32 = 1;
const AAD_PREFIX: &str = "account-desk-secret-v1";

pub struct TeamKey {
    aead: Zeroizing<[u8; 32]>,
    alias: Zeroizing<[u8; 32]>,
    pub version: u32,
}

impl TeamKey {
    pub fn parse(encoded: &str, version: u32) -> Result<Self, String> {
        if version == 0 {
            return Err("团队密钥版本必须大于 0。".into());
        }
        let bytes = Zeroizing::new(
            BASE64
                .decode(encoded.trim().as_bytes())
                .map_err(|_| "团队密钥必须是 base64。".to_string())?,
        );
        if bytes.len() != 32 {
            return Err("团队密钥必须是 32 字节。".into());
        }
        Ok(Self {
            aead: derive(&bytes, b"account-desk-aead-v1")?,
            alias: derive(&bytes, b"account-desk-alias-v1")?,
            version,
        })
    }

    /// Canonical identity used when a local account is first shared. Email is
    /// present on every account, so every client can compute the same value
    /// even before Codex was ever connected.
    pub fn identity_key(&self, account: &Account) -> String {
        self.identity_key_for_email(&account.info.email)
    }

    pub fn identity_key_for_email(&self, email: &str) -> String {
        self.identity(b"email\0", email.trim().to_lowercase().as_bytes())
    }

    /// All identities a local account can be matched by. Besides the current
    /// email this accepts the previous email and the Codex user id so imports
    /// still find accounts whose shared identity was based on either.
    pub fn identity_candidates(&self, account: &Account) -> Vec<String> {
        let mut values = vec![self.identity_key(account)];
        let previous = account.info.previous_email.trim().to_lowercase();
        if !previous.is_empty() && previous != account.info.email.trim().to_lowercase() {
            values.push(self.identity(b"email\0", previous.as_bytes()));
        }
        if let Some(user_id) = account
            .link
            .as_ref()
            .filter(|link| {
                link.pending_disconnect.is_none()
                    && !matches!(
                        link.observation.state,
                        crate::model::ConnectionState::IdentityMismatch
                    )
            })
            .and_then(|link| link.observation.user_id.as_deref())
            .filter(|value| !value.is_empty())
        {
            values.push(self.identity(b"user\0", user_id.as_bytes()));
        }
        values
    }

    fn identity(&self, domain: &[u8], value: &[u8]) -> String {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.alias.as_ref())
            .expect("HMAC accepts any key");
        mac.update(domain);
        mac.update(value);
        HEXLOWER.encode(&mac.finalize().into_bytes())
    }

    pub fn encrypt(
        &self,
        team_id: &str,
        remote_id: &str,
        revision: u64,
        bundle: &SecretBundle,
    ) -> Result<SecretEnvelope, String> {
        let clear = Zeroizing::new(
            serde_json::to_vec(bundle).map_err(|_| "无法编码团队凭据。".to_string())?,
        );
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let aad = aad(team_id, remote_id, revision, self.version);
        let cipher =
            Aes256Gcm::new_from_slice(self.aead.as_ref()).map_err(|_| "无法初始化团队密钥。")?;
        let encrypted = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &clear,
                    aad: &aad,
                },
            )
            .map_err(|_| "无法加密团队凭据。".to_string())?;
        Ok(SecretEnvelope {
            nonce: BASE64.encode(&nonce),
            ciphertext: BASE64.encode(&encrypted),
        })
    }

    pub fn decrypt(
        &self,
        team_id: &str,
        remote_id: &str,
        revision: u64,
        key_version: u32,
        envelope: &SecretEnvelope,
    ) -> Result<SecretBundle, String> {
        // A version bump keeps the key bytes. Authenticate older data with
        // its original AAD before deciding whether it is safe to re-encrypt.
        if key_version == 0 || key_version > self.version {
            return Err(format!(
                "团队密钥版本不匹配：数据 v{key_version}，本地 v{}。",
                self.version
            ));
        }
        let nonce = Zeroizing::new(
            BASE64
                .decode(envelope.nonce.as_bytes())
                .map_err(|_| "团队凭据 nonce 无效。".to_string())?,
        );
        if nonce.len() != 12 {
            return Err("团队凭据 nonce 无效。".into());
        }
        let ciphertext = Zeroizing::new(
            BASE64
                .decode(envelope.ciphertext.as_bytes())
                .map_err(|_| "团队凭据密文无效。".to_string())?,
        );
        let aad = aad(team_id, remote_id, revision, key_version);
        let cipher =
            Aes256Gcm::new_from_slice(self.aead.as_ref()).map_err(|_| "无法初始化团队密钥。")?;
        let clear = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ciphertext,
                        aad: &aad,
                    },
                )
                .map_err(|_| "无法解密团队凭据；团队密钥或数据版本不匹配。".to_string())?,
        );
        let bundle: SecretBundle =
            serde_json::from_slice(&clear).map_err(|_| "团队凭据格式无法识别。".to_string())?;
        if bundle.schema != SECRET_SCHEMA {
            return Err("团队凭据版本不受支持，请升级客户端。".into());
        }
        Ok(bundle)
    }
}

fn derive(root: &[u8], info: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    let hkdf = Hkdf::<Sha256>::new(Some(&b"account-desk-team"[..]), root);
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf.expand(info, &mut key[..])
        .map_err(|_| "无法派生团队子密钥。".to_string())?;
    Ok(key)
}

fn aad(team_id: &str, remote_id: &str, revision: u64, key_version: u32) -> Vec<u8> {
    format!("{AAD_PREFIX}\0{team_id}\0{remote_id}\0{revision}\0{key_version}").into_bytes()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretBundle {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub number: String,
    pub email: String,
    pub previous_email: String,
    pub plan: Plan,
    pub availability: Availability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_confirmed: Option<bool>,
    pub rebind: Rebind,
    pub rebind_date: String,
    #[serde(default)]
    pub subscription_purchase_date: String,
    #[serde(default)]
    pub subscription_purchase_time: String,
    pub two_factor: TwoFactor,
    pub notes: String,
    pub tags: Vec<String>,
    pub verified_at: Option<u64>,
    pub updated_at: u64,
    pub password: Zeroizing<String>,
    pub totp: Zeroizing<String>,
}

fn default_schema() -> u32 {
    SECRET_SCHEMA
}

impl SecretBundle {
    pub fn from_account(account: &Account) -> Self {
        Self {
            schema: SECRET_SCHEMA,
            number: account.info.number.clone(),
            email: account.info.email.clone(),
            previous_email: account.info.previous_email.clone(),
            plan: account.info.plan,
            availability: account.info.availability,
            unavailable_since: account.info.unavailable_since,
            review_confirmed: Some(account.info.review_confirmed),
            rebind: account.info.rebind,
            rebind_date: account.info.rebind_date.clone(),
            subscription_purchase_date: account.info.subscription_purchase_date.clone(),
            subscription_purchase_time: account.info.subscription_purchase_time.clone(),
            two_factor: account.info.two_factor,
            notes: account.info.notes.clone(),
            tags: account.info.tags.clone(),
            verified_at: account.info.verified_at,
            updated_at: account.info.updated_at,
            password: account.password.clone(),
            totp: account.totp.clone(),
        }
    }

    pub fn fingerprint(&self) -> Result<String, String> {
        let bytes = Zeroizing::new(
            serde_json::to_vec(self).map_err(|_| "无法计算团队凭据指纹。".to_string())?,
        );
        Ok(HEXLOWER.encode(&Sha256::digest(bytes.as_slice())))
    }

    // Existing sealed baselines were computed before the manual status fields
    // were serialized. Do not publish every linked account on upgrade.
    pub fn matches_baseline(&self, fingerprint: &str, baseline: &str) -> bool {
        if fingerprint == baseline {
            return true;
        }
        let mut legacy = self.clone();
        legacy.unavailable_since = None;
        legacy.review_confirmed = None;
        legacy.fingerprint().is_ok_and(|old| old == baseline)
    }

    pub fn to_account(
        &self,
        number: String,
        previous: Option<&Account>,
    ) -> Result<Account, String> {
        let input = AccountInput {
            id: None,
            number,
            email: self.email.clone(),
            previous_email: self.previous_email.clone(),
            plan: self.plan,
            availability: self.availability,
            rebind: self.rebind,
            rebind_date: self.rebind_date.clone(),
            subscription_purchase_date: self.subscription_purchase_date.clone(),
            subscription_purchase_time: self.subscription_purchase_time.clone(),
            two_factor: self.two_factor,
            notes: self.notes.clone(),
            tags: self.tags.clone(),
            verified_at: self.verified_at,
            password: Some(self.password.clone()),
            totp: Some(self.totp.clone()),
        };
        let mut row = input.into_account(previous)?;
        match self.availability {
            Availability::Unavailable => {
                // For older bundles prefer the existing start of the same outage,
                // then the sender's verification/update time over the import time.
                let ongoing = previous.filter(|a| a.info.availability == Availability::Unavailable);
                let since = self
                    .unavailable_since
                    .or_else(|| ongoing.and_then(|a| a.info.unavailable_since))
                    .or(self.verified_at)
                    .unwrap_or(self.updated_at);
                row.info.unavailable_since = Some(since.min(row.info.updated_at));
            }
            Availability::Available => {
                if let Some(confirmed) = self.review_confirmed {
                    row.info.review_confirmed = confirmed;
                }
            }
            Availability::Unchecked => {}
        }
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> TeamKey {
        TeamKey::parse(&BASE64.encode(&[7u8; 32]), 1).unwrap()
    }

    fn bundle() -> SecretBundle {
        SecretBundle {
            schema: 1,
            number: "T-001".into(),
            email: "alice@example.com".into(),
            previous_email: String::new(),
            plan: Plan::Plus,
            availability: Availability::Available,
            unavailable_since: None,
            review_confirmed: Some(true),
            rebind: Rebind::Unchanged,
            rebind_date: String::new(),
            subscription_purchase_date: String::new(),
            subscription_purchase_time: String::new(),
            two_factor: TwoFactor::Authenticator,
            notes: "测试".into(),
            tags: vec!["team".into()],
            verified_at: Some(100),
            updated_at: 200,
            password: Zeroizing::new("secret-password".into()),
            totp: Zeroizing::new("GEZDGNBVGY3TQOJQ".into()),
        }
    }

    #[test]
    fn encrypts_and_decrypts_the_secret_bundle() {
        let key = key();
        let remote =
            super::super::secrets::remote_id_for_identity("team", "ab".repeat(32).as_str());
        let envelope = key.encrypt("team", &remote, 3, &bundle()).unwrap();
        let clear = key.decrypt("team", &remote, 3, 1, &envelope).unwrap();
        assert_eq!(clear.email, "alice@example.com");
        assert_eq!(clear.password.as_str(), "secret-password");
        assert!(key.decrypt("team", &remote, 4, 1, &envelope).is_err());
        assert!(key.decrypt("other", &remote, 3, 1, &envelope).is_err());
        assert!(key.decrypt("team", &remote, 3, 2, &envelope).is_err());
    }

    #[test]
    fn manual_status_survives_import_and_legacy_bundles_still_open() {
        let mut current = bundle();
        let confirmed = current.to_account("001".into(), None).unwrap();
        assert!(confirmed.info.review_confirmed);
        current.availability = Availability::Unavailable;
        current.unavailable_since = Some(86_400);
        current.verified_at = Some(172_800);
        current.updated_at = 259_200;
        current.review_confirmed = Some(false);
        let disabled = current.to_account("002".into(), None).unwrap();
        assert_eq!(disabled.info.unavailable_since, Some(86_400));
        assert!(!disabled.info.review_confirmed);
        let mut data = serde_json::to_value(&current).unwrap();
        let fields = data.as_object_mut().unwrap();
        fields.remove("unavailableSince");
        fields.remove("reviewConfirmed");
        let old: SecretBundle = serde_json::from_value(data).unwrap();
        let legacy = old.to_account("003".into(), None).unwrap();
        assert_eq!(legacy.info.unavailable_since, Some(172_800));
        assert_eq!(
            old.to_account("002".into(), Some(&disabled))
                .unwrap()
                .info
                .unavailable_since,
            Some(86_400)
        );
        assert!(
            current.matches_baseline(&current.fingerprint().unwrap(), &old.fingerprint().unwrap())
        );
        let mut updated = bundle();
        updated.review_confirmed = Some(false);
        assert!(
            !updated
                .to_account("001".into(), Some(&confirmed))
                .unwrap()
                .info
                .review_confirmed
        );
    }

    #[test]
    fn fingerprints_change_with_credentials() {
        let first = bundle();
        let mut second = bundle();
        second.password = Zeroizing::new("changed".into());
        assert_ne!(first.fingerprint().unwrap(), second.fingerprint().unwrap());
    }
}

//! A team desktop login has no personal account ID or persistent credential cache.
use super::{
    sync::Session,
    workspace::{authorized_bundle, post},
    TeamSync,
};
use crate::{
    desktop_switch::{self, LoginSource},
    model, AppState,
};
use serde_json::json;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) struct Login {
    session: Session,
    device: String,
    id: String,
    revision: u64,
}

// Memory only. Keep an opaque matching key, never the password or the seed.
pub(super) struct Binding {
    id: String,
    revision: u64,
    alias: String,
}

impl Login {
    pub(super) fn start(
        state: &AppState,
        device: String,
        id: String,
        revision: u64,
    ) -> Result<Self, String> {
        let login = Self {
            session: Session::start(state)?,
            device,
            id,
            revision,
        };
        login.check(state)?;
        Ok(login)
    }
    pub(crate) fn check(&self, state: &AppState) -> Result<(), String> {
        self.session.check(state)?;
        let current = state.team.status.lock().is_ok_and(|s| {
            s.workspace["device"].as_str() == Some(self.device.as_str())
                && s.workspace["directory"][&self.id]["level"]
                    .as_i64()
                    .unwrap_or_default()
                    >= 3
        });
        if !current
            || !state.team.accounts.lock().is_ok_and(|rows| {
                rows.iter().any(|row| {
                    row.remote_id == self.id
                        && row.has_secret
                        && row.revision == self.revision
                        && !row
                            .latest
                            .as_ref()
                            .is_some_and(|latest| latest.availability == "unavailable")
                })
            })
        {
            return Err("团队账号或权限已变化，请刷新后重新确认。".into());
        }
        Ok(())
    }

    async fn read(&self, state: &AppState) -> Result<super::SecretBundle, String> {
        self.check(state)?;
        let bundle = authorized_bundle(
            state,
            &self.session,
            &self.id,
            Some((&self.device, self.revision)),
        )
        .await?;
        self.check(state)?;
        if matches!(bundle.availability, model::Availability::Unavailable) {
            return Err("团队账号已停用，自动登录已停止。".into());
        }
        if !model::validate_email(&bundle.email) || bundle.password.is_empty() {
            return Err("团队账号缺少有效邮箱或密码，请联系提供者补全。".into());
        }
        Ok(bundle)
    }

    // Reauthorize immediately before each field, including after a long
    // browser challenge. Only the selected field goes to the existing helper.
    pub(crate) async fn field(
        &self,
        state: &AppState,
        email: &str,
        password: bool,
    ) -> Result<Zeroizing<String>, String> {
        let bundle = self.read(state).await?;
        if !bundle.email.eq_ignore_ascii_case(email) {
            return Err("团队账号身份已变化，自动登录已停止。".into());
        }
        if password {
            return Ok(bundle.password);
        }
        if bundle.totp.is_empty() {
            return Err("该账号没有验证器密钥，请在登录页完成二次验证。".into());
        }
        // Network revalidation may have taken us near the end of this code's window.
        let remaining = 30 - model::now() % 30;
        if remaining <= 5 {
            tokio::time::sleep(std::time::Duration::from_secs(remaining)).await;
            self.check(state)?;
        }
        Ok(Zeroizing::new(model::totp_code(
            &bundle.totp,
            model::now(),
        )?))
    }

    async fn mark(&self, state: &AppState) -> Result<(), String> {
        if !self.session.config.share_usage {
            return Ok(());
        }
        let _lock = state.team.usage_lock.lock().await;
        self.check(state)?;
        post(
            &self.session,
            &json!({"kind":"login","attempt":Uuid::new_v4(),"accountId":self.id}),
        )
        .await
    }

    pub(super) fn bind(&self, state: &AppState, email: &str) -> Result<(), String> {
        let _guard = self.session.guard(state)?;
        let key = state.team.team_key().ok_or("团队密钥已变化。")?;
        *state
            .team
            .remote_desktop
            .lock()
            .map_err(|_| "团队登录状态不可用。")? = Some(Binding {
            id: self.id.clone(),
            revision: self.revision,
            alias: key.identity_key_for_email(email),
        });
        *state
            .team
            .desktop_id
            .lock()
            .map_err(|_| "本机登录状态不可用。")? = None;
        Ok(())
    }
}

#[tauri::command]
pub async fn switch_team_desktop_account(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    revision: u64,
    device: String,
    tasks_confirmed: Option<bool>,
    vault_generation: Option<u64>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在账号簿主窗口确认切换。".into());
    }
    let _desktop = state.reserve_desktop()?;
    let login = Login::start(&state, device, id, revision)?;
    if tasks_confirmed != Some(true) {
        return Err("无法确认全部任务状态。请先检查 Codex 中的任务，再确认换号。".into());
    }
    if Some(login.session.guard(&state)?.generation) != vault_generation {
        return Err("账号库已变化，请重新确认目标账号。".into());
    }
    // Fail before running ANY desktop automation if access or data is invalid.
    let email = Zeroizing::new(login.read(&state).await?.email);
    let (browser, generation) = {
        let mut guard = login.session.guard(&state)?;
        let vault = guard.vault()?;
        vault.activity();
        (vault.book.settings.browser.clone(), guard.generation)
    };
    state
        .team
        .metrics
        .sequence
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let result = desktop_switch::fill_browser_login(
        &state,
        LoginSource::Team(&login),
        &email,
        generation,
        &browser,
        desktop_switch::LoginTarget::TeamDesktop,
    )
    .await
    .and_then(|_| login.check(&state))
    .and_then(|_| login.bind(&state, &email));
    // The helper reports success only after confirming the desktop identity.
    if result.is_ok() {
        let _ = login.mark(&state).await;
    }
    state.team.request_sync();
    result
}

// A remote-only profile contributes a verified observation without ever
// manufacturing a personal Account or saving an authentication profile.
pub(crate) fn report_desktop(
    app: &AppHandle,
    state: &AppState,
    id: String,
    v: &model::Observation,
) {
    if let Ok(mut local) = state.team.desktop_id.lock() {
        *local = None;
    }
    let stamp = state
        .team
        .metrics
        .sequence
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    let epoch = *state.team.epoch.borrow();
    let handle = app.clone();
    let observation = v.online_verified_at.and_then(|when| {
        Some(super::ObservationUpload {
            account_id: id.clone(),
            observed_at: v.checked_at as i64,
            online_verified_at: Some(when as i64),
            state: "connected".into(),
            plan: v
                .plan
                .clone()
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "unknown".into()),
            availability: "unchecked".into(),
            quota: Some(super::convert_quota(v.quota.as_ref()?)?),
        })
    });
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<AppState>();
        let _lock = state.team.usage_lock.lock().await;
        let Ok(session) = Session::start(&state) else {
            return;
        };
        let current = || {
            stamp
                == state
                    .team
                    .metrics
                    .sequence
                    .load(std::sync::atomic::Ordering::SeqCst)
                && epoch == *state.team.epoch.borrow()
                && session.check(&state).is_ok()
        };
        if !current() {
            return;
        }
        if session.config.share_usage {
            let _ = post(&session, &json!({"kind":"login","accountId":id})).await;
        }
        if let Some(report) = observation.filter(|_| session.config.share_all && current()) {
            if super::sync::send_observations(&state, &session, &[report])
                .await
                .is_err()
            {
                state.team.set_notice("本机已登录，团队额度上报未成功。");
            }
        }
        state.team.request_sync();
    });
}

impl TeamSync {
    // Never match a remote account by its display label or sequence number.
    pub(crate) fn desktop_remote(&self, email: &str) -> Option<String> {
        let config = self.config();
        if !config.enabled || !config.auto_import || (!config.share_usage && !config.share_all) {
            return None;
        }
        let alias = self.team_key()?.identity_key_for_email(email);
        let rows = self.accounts.lock().ok()?;
        let binding = self.remote_desktop.lock().ok()?;
        let status = self.status.lock().ok()?;
        let mut matches = rows.iter().filter(|row| {
            let level = status.workspace["directory"][&row.remote_id]["level"]
                .as_i64()
                .unwrap_or_default();
            row.has_secret
                && level >= 3
                && (binding.as_ref().is_some_and(|b| {
                    b.alias == alias && b.id == row.remote_id && b.revision == row.revision
                }) || (row.identity_key.as_ref() == Some(&alias)
                    && status.workspace["activity"]
                        .as_array()
                        .is_some_and(|activity| {
                            activity
                                .iter()
                                .any(|a| a["mine"] == true && a["accountId"] == row.remote_id)
                        })))
        });
        let row = matches.next()?;
        matches.next().is_none().then(|| row.remote_id.clone())
    }
}

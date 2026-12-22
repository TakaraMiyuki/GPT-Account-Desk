//! A team desktop login has no personal account ID or persistent credential cache.
use super::{
    sync::Session,
    workspace::{authorized_bundle, post},
};
use crate::{
    desktop_switch::{self, LoginSource},
    model, AppState,
};
use serde_json::json;
use tauri::{State, WebviewWindow};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) struct Login {
    session: Session,
    device: String,
    id: String,
    revision: u64,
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
    pub(crate) fn prefers_team(&self, state: &AppState) -> bool {
        state.team.accounts.lock().is_ok_and(|rows| {
            rows.iter().any(|row| {
                row.remote_id == self.id
                    && row.revision == self.revision
                    && (model::team_plan(Some(&row.plan))
                        || model::team_plan(row.latest.as_ref().map(|o| o.plan.as_str())))
            })
        })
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
        if bundle.availability.blocked() {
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
    let number = state.team.view().workspace["resources"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|r| r["id"].as_str() == Some(login.id.as_str()))
        })
        .and_then(|r| r["number"].as_u64());
    let record = crate::health::start_switch(&state, generation, None, number);
    let result = desktop_switch::fill_browser_login(
        &state,
        LoginSource::Team(&login),
        &email,
        generation,
        &browser,
        desktop_switch::LoginTarget::TeamDesktop,
    )
    .await
    .and_then(|_| login.check(&state));
    crate::health::finish_switch(&state, generation, record, result.is_ok());
    // The helper reports success only after confirming the desktop identity.
    if result.is_ok() {
        let _ = login.mark(&state).await;
    }
    state.team.request_sync();
    result
}

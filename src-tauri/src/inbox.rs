use crate::{browser, AppState, LOCKED};
use serde::Deserialize;
use tauri::{
    webview::NewWindowResponse, AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use url::Url;

pub fn local_only<R: tauri::Runtime>(
    handler: impl Fn(tauri::ipc::Invoke<R>) -> bool,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool {
    move |invoke| {
        if invoke.message.webview_ref().label().starts_with("inbox-") {
            invoke.resolver.reject("收件箱无法访问账号库。");
            return true;
        }
        handler(invoke)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Outlook,
    Icloud,
}

impl Provider {
    fn settings(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Outlook => (
                "inbox-outlook",
                "Hotmail / Outlook · 官方收件箱",
                "https://outlook.live.com/mail/",
            ),
            Self::Icloud => (
                "inbox-icloud",
                "iCloud · 官方收件箱",
                "https://www.icloud.com/mail/",
            ),
        }
    }

    fn allows(self, url: &Url) -> bool {
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return false;
        }
        let host = url.host_str().unwrap_or_default();
        match self {
            Self::Outlook => matches!(
                host,
                "outlook.live.com"
                    | "outlook.cloud.microsoft"
                    | "m365.cloud.microsoft"
                    | "login.live.com"
                    | "account.live.com"
                    | "proofs.live.com"
                    | "consent.live.com"
                    | "login.microsoftonline.com"
                    | "login.windows.net"
                    | "account.microsoft.com"
                    | "www.microsoft.com"
                    | "outlook.office.com"
                    | "outlook.office365.com"
                    | "login.microsoft.com"
                    | "login.microsoftonline-p.com"
            ),
            Self::Icloud => matches!(
                host,
                "www.icloud.com"
                    | "icloud.com"
                    | "www.icloud.com.cn"
                    | "icloud.com.cn"
                    | "idmsa.apple.com"
                    | "appleid.apple.com"
                    | "account.apple.com"
                    | "idmsa.apple.com.cn"
            ),
        }
    }
}

#[tauri::command]
pub async fn open_inbox(
    window: WebviewWindow,
    provider: Provider,
    external: bool,
) -> Result<(), String> {
    show_inbox(&window, provider, external)
}

fn show_inbox(window: &WebviewWindow, provider: Provider, external: bool) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请从账号簿主窗口打开收件箱。".into());
    }
    let app = window.app_handle();
    let state = app.state::<AppState>();
    let (generation, preference) = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        vault.activity();
        let preference = vault.book.settings.browser.clone();
        (inner.generation, preference)
    };
    let (label, title, link) = provider.settings();
    if external {
        return browser::open_authorization(&preference, link, false)
            .then_some(())
            .ok_or_else(|| "请检查设置中的浏览器。".into());
    }
    if let Some(existing) = app.get_webview_window(label) {
        let _ = existing.show();
        let _ = existing.unminimize();
        if existing.set_focus().is_ok() {
            return Ok(());
        }
        let _ = existing.destroy();
    }
    let builder =
        WebviewWindowBuilder::new(app, label, WebviewUrl::External(Url::parse(link).unwrap()))
            .title(title)
            .inner_size(1060., 760.)
            .min_inner_size(650., 480.)
            .incognito(true)
            .on_navigation(move |url| provider.allows(url))
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .visible(false);
    // WebView2 requires the same environment options for windows sharing a data directory.
    let builder = match app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .and_then(|w| w.additional_browser_args.as_deref())
    {
        Some(args) => builder.additional_browser_args(args),
        None => builder,
    };
    let inbox = builder
        .build()
        .map_err(|_| "无法打开内置收件箱，请选择「浏览器打开」。".to_string())?;
    if !state
        .guard()
        .is_ok_and(|mut inner| inner.generation == generation && inner.vault().is_ok())
        || app.get_webview_window("main").is_none()
    {
        let _ = inbox.destroy();
        return Err(LOCKED.into());
    }
    inbox
        .show()
        .and_then(|_| inbox.set_focus())
        .map_err(|_| "无法显示收件箱，请选择「浏览器打开」。".into())
}

pub fn close_all(app: &AppHandle) {
    for (label, mail) in app.webview_windows() {
        if label.starts_with("inbox-") {
            let _ = mail.destroy();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_inbox_navigation_to_provider() {
        for provider in [Provider::Outlook, Provider::Icloud] {
            assert!(provider.allows(&Url::parse(provider.settings().2).unwrap()));
            for url in [
                "http://login.live.com/",
                "https://outlook.live.com.example.org",
                "https://www.icloud.com:444/mail",
                "https://outlook.live.com@other.invalid",
                "https://tauri.localhost/",
                "file:///C:/",
            ] {
                assert!(!provider.allows(&Url::parse(url).unwrap()));
            }
        }
        assert!(!Provider::Outlook.allows(&Url::parse(Provider::Icloud.settings().2).unwrap()));
        assert!(
            Provider::Outlook.allows(&Url::parse("https://outlook.cloud.microsoft/mail/").unwrap())
        );
        assert!(Provider::Outlook.allows(&Url::parse("https://proofs.live.com/verify").unwrap()));
        assert!(!Provider::Outlook
            .allows(&Url::parse("https://evil.outlook.cloud.microsoft.example/").unwrap()));
    }
}

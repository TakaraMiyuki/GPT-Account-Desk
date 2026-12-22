//! Exercise the pinned Dubias package and installed native Codex with a synthetic
//! file-backed login. All Responses traffic must reach the loopback fixture.
use super::*;
use crate::{codex_proxy::Mode, quick_switch::FingerprintHome};
use serde_json::json;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::test]
#[ignore = "requires npm registry, Node.js and a native codex.exe on PATH"]
async fn desktop_only_exec() {
    let exe = crate::codex::executable_from_path().expect("native codex.exe");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.qa");
    let runtime = Runtime::install(Mode::Auto).await.unwrap();
    let jwt = |data: Value| {
        format!(
            "eyJhbGciOiJSUzI1NiJ9.{}.mock",
            data_encoding::BASE64URL_NOPAD.encode(data.to_string().as_bytes())
        )
    };
    let claims = json!({"email":"fixture@example.test","exp":crate::model::now()+3600,
        "https://api.openai.com/auth":{"chatgpt_account_id":"workspace","chatgpt_user_id":"user-mock","chatgpt_plan_type":"plus"}});
    let mut access = claims.clone();
    access["sub"] = json!("user-mock");
    let raw = json!({"auth_mode":"chatgpt","tokens":{"id_token":jwt(claims),"access_token":jwt(access),"account_id":"workspace","refresh_token":"fixture-never-export"}});
    let test = FingerprintHome::create(raw.to_string().as_bytes(), &base).unwrap();
    let dir = test.path().to_owned();
    let mut mock = tokio::process::Command::new("node.exe")
        .arg("-e")
        .arg(include_str!("../../tools/fingerprint-loopback.cjs"))
        .current_dir(&dir)
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .creation_flags(0x08000000)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(mock.stdout.take().unwrap()).lines();
    let port: u16 = tokio::time::timeout(Duration::from_secs(8), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .parse()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}");
    let config = dir.join("config.toml");
    let initial = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            r#"{initial}
chatgpt_base_url = "{url}/backend-api"
model_provider = "fixture"
[model_providers.fixture]
name = "QA"
wire_api = "responses"
base_url = "{url}/v1"
requires_openai_auth = true
[features]
apps = false
plugins = false
"#
        ),
    )
    .unwrap();
    let model = "gpt-6.2-sol";
    let effort = "low";
    let mut command = sample_command(&runtime, &exe, &dir, Mode::Off, model, effort).unwrap();
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        command.env(key, "http://127.0.0.1:1");
    }
    command
        .env("NO_PROXY", "localhost,127.0.0.1")
        .env("CODEX_REFRESH_TOKEN_URL_OVERRIDE", format!("{url}/refresh"));
    let output = tokio::time::timeout(Duration::from_secs(55), runtime::run(command))
        .await
        .unwrap()
        .unwrap();
    let record = evaluate_output(&output, model, effort);
    mock.kill().await.unwrap();
    assert_eq!(record.status, "ok", "{:?}", record.reason);
    assert_eq!(record.used_outputs, 3);
    assert_eq!(
        std::fs::read_to_string(dir.join("requests")).unwrap(),
        "xxx"
    );
    drop(test);
    assert!(!dir.join("auth.json").exists());
}

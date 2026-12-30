//! The scoring worker receives synthetic samples only. No local login or cloud service.
use super::*;
use crate::codex_proxy::{Mode, ProxyPlan};
use serde_json::json;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::test]
#[ignore = "requires npm registry and Node.js"]
async fn authorized_detector_loopback() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let install_proxy = ProxyPlan::from_mode(Mode::Auto).unwrap();
    let runtime = Runtime::install(&install_proxy).await.unwrap();
    let detect_proxy = ProxyPlan::from_mode(Mode::Off).unwrap();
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
    let model = "gpt-6.2-sol";
    let effort = "low";
    let limits = crate::upstream::Limits::default();
    let output = tokio::time::timeout(
        Duration::from_secs(55),
        detect(
            &runtime,
            limits.account(uuid::Uuid::new_v4(), &detect_proxy),
            raw.to_string().as_bytes(),
            model,
            effort,
            &format!("{url}/v1/responses"),
        ),
    )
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
    assert!(!dir.join("auth.json").exists());
}

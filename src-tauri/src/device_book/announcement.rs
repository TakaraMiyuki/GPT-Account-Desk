use super::{load, open, request, seal, Local, Result, Vault, BAD};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Envelope {
    id: Uuid,
    publisher: Uuid,
    at: u64,
    ciphertext: String,
}

fn context(book: Uuid, publisher: Uuid) -> String {
    format!("announcement/1/{book}/{publisher}")
}

fn body(text: &str) -> Result<&str> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty()
        || text.len() > 8192
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("请使用非空 UTF-8 纯文本公告，最多 8192 字节。".into());
    }
    Ok(text)
}

impl Envelope {
    // A damaged announcement should never block account sync.
    pub(super) fn view(&self, local: &Local) -> Option<Value> {
        let bytes = open(
            &local.key,
            &context(local.book, self.publisher),
            &self.ciphertext,
        )
        .ok()?;
        let text = body(std::str::from_utf8(&bytes).ok()?).ok()?;
        Some(json!({"id":self.id,"publisher":self.publisher,"at":self.at,"text":text}))
    }
}

// The CLI only reads a pairing snapshot. The running desktop remains the sole local writer.
pub(crate) async fn publish(vault: &Vault, path: &Path, text: &str, apply: bool) -> Result<()> {
    let text = body(text)?;
    let local = load(vault, path)?.ok_or("当前账号库尚未配对团队空间。")?;
    if !local.primary || local.parked.is_some() || local.leaving || local.leave_requested {
        return Err("仅已配对且可用的 K8 设备可发布公告。".into());
    }
    if !apply {
        println!(
            "公告预览（{} 字节）\n{text}\n加 --apply 发布给本团队所有设备，替换上一条公告。",
            text.len()
        );
        return Ok(());
    }
    let ciphertext = seal(
        &local.key,
        &context(local.book, local.device),
        text.as_bytes(),
    )?;
    let response = request(
        &local.server,
        &local.token,
        json!({
            "op":"publishAnnouncement","ciphertext":ciphertext
        }),
    )
    .await?;
    local.validate_identity(&response)?;
    let latest = response.announcement.ok_or(BAD)?;
    if !response.primary || latest.publisher != local.device || latest.ciphertext != ciphertext {
        return Err("未能核实发布结果，请同步后查看最新公告。".into());
    }
    println!("团队公告已发布，编号 {}。", latest.id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcement_body_is_bounded_and_preserves_lines() {
        assert_eq!(body("\u{feff} 第一行\n第二行\n").unwrap(), "第一行\n第二行");
        assert!(body(" \r\n").is_err());
        assert!(body("x\0y").is_err());
        assert!(body(&"中".repeat(3000)).is_err());
        assert!(body(&"a".repeat(8192)).is_ok());
    }
}

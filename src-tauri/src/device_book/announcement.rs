use super::{
    load, now, open, request, seal, store, unlocked, AppState, Local, RequestMode, Result, Vault,
    BAD,
};
mod media;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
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
pub(crate) async fn publish(
    vault: &Vault,
    path: &Path,
    text: &str,
    markdown: bool,
    pictures: &[PathBuf],
    apply: bool,
) -> Result<()> {
    let text = if markdown {
        markdown_body(text)?
    } else {
        body(text)?
    };
    let local = load(vault, path)?.ok_or("当前账号库尚未配对团队空间。")?;
    active(&local, local.device)?;
    if !local.primary || local.external() || local.end().is_some() {
        return Err("仅已配对且可用的 K8 设备可发布公告。".into());
    }
    if markdown {
        let mut doc = markdown_document(text);
        let image_ids = bind_images(&mut doc, pictures.len())?;
        let id = Uuid::new_v4();
        let action = prepare(&local, id, doc)?;
        // Validate the whole batch before the first upload, including during preview.
        let files = pictures
            .iter()
            .map(|path| media::read_picture(path))
            .collect::<Result<Vec<_>>>()?;
        if !apply {
            println!(
                "Markdown 公告预览（{} 字节，{} 张图片）\n{text}",
                text.len(),
                files.len()
            );
            for (index, file) in pictures.iter().enumerate() {
                println!("图片 {} · {}", index + 1, file.display());
            }
            println!("加 --apply 发布。服务端 dev.26 起仅 v2.5.0 及以上客户端可接收。");
            return Ok(());
        }
        for (image, data) in image_ids.into_iter().zip(files) {
            media::upload(&local, image, &data).await?;
        }
        let reply = send(&local, action).await?;
        verify_post(&reply, id, &local)?;
        println!("团队公告已发布，编号 {id}。");
        return Ok(());
    }
    if !apply {
        println!(
            "公告预览（{} 字节）\n{text}\n加 --apply 发布。服务端 dev.26 起仅 v2.5.0 及以上客户端可接收。",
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

const UPGRADE: &str = "图文公告需要团队服务端 0.3.0-dev.25 或更高版本，请升级后同步一次。";

#[derive(Serialize, Deserialize)]
struct Document {
    title: String,
    text: String,
    icon: String,
    images: Vec<Uuid>,
    author: Option<String>,
}

// Treat a separate first line as the title without rendering it twice.
// Keep the whole body if taking the title would drop or truncate content.
fn markdown_document(text: &str) -> Document {
    let (title, body) = text
        .split_once('\n')
        .map(|(line, rest)| {
            (
                line.trim_start_matches('#').trim(),
                rest.trim_start_matches(['\r', '\n']),
            )
        })
        .filter(|(title, rest)| {
            !title.is_empty()
                && !rest.trim().is_empty()
                && title.chars().count() <= 80
                && !title.chars().any(char::is_control)
        })
        .unwrap_or(("团队公告", text));
    Document {
        title: title.into(),
        icon: "megaphone".into(),
        text: body.into(),
        images: vec![],
        author: None,
    }
}

// image:1 refers to the first --image argument. Repeated references share
// one upload. A typo or an unused argument must never send an extra file.
fn bind_images(doc: &mut Document, count: usize) -> Result<Vec<Uuid>> {
    if count > 9 {
        return Err("每篇公告最多 9 张图片。".into());
    }
    let pattern = regex::Regex::new(r"!\[([^\]\r\n]*)\]\(image:([^\)\r\n]*)\)").map_err(|_| BAD)?;
    let ids = (0..count).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
    let mut used = vec![false; count];
    let mut body = String::new();
    let mut offset = 0;
    for capture in pattern.captures_iter(&doc.text) {
        let index = capture[2]
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&n| n < count)
            .ok_or("请用 image:1、image:2 等编号引用对应的 --image 文件。")?;
        let matched = capture.get(0).ok_or(BAD)?;
        body.push_str(&doc.text[offset..matched.start()]);
        body.push_str(&format!("![{}](attachment:{})", &capture[1], ids[index]));
        used[index] = true;
        offset = matched.end();
    }
    if used.contains(&false) {
        return Err("有 --image 图片未被公告正文引用。".into());
    }
    body.push_str(&doc.text[offset..]);
    doc.text = body;
    doc.images = ids.clone();
    Ok(ids)
}

fn markdown_body(text: &str) -> Result<&str> {
    let text = text.trim();
    if text.is_empty()
        || text.len() > 32768
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("请填写有效的公告正文，最多 32768 字节。".into());
    }
    Ok(text)
}

fn validate(doc: &Document) -> Result<()> {
    markdown_body(&doc.text)?;
    if doc.title.trim().is_empty()
        || doc.title.chars().count() > 80
        || doc.title.chars().any(char::is_control)
    {
        return Err("请填写 1 到 80 个字符的标题。".into());
    }
    if doc.icon.len() > 32
        || doc.author.as_ref().is_some_and(|s| s.len() > 64)
        || doc.images.len() > 9
        || doc
            .images
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != doc.images.len()
    {
        return Err("公告最多支持 9 张图片，请检查图标和图片。".into());
    }
    Ok(())
}

fn doc_context(book: Uuid, publisher: Uuid, id: Uuid) -> String {
    format!("announcement/2/{book}/{publisher}/{id}")
}

fn prepare(local: &Local, id: Uuid, mut doc: Document) -> Result<Value> {
    if local.announcement_epoch.is_none() {
        return Err(UPGRADE.into());
    }
    doc.author = local
        .devices
        .iter()
        .find(|m| m.id == local.device)
        .map(|m| m.name.clone());
    validate(&doc)?;
    let bytes = serde_json::to_vec(&doc).map_err(|_| BAD)?;
    let document = seal(
        &local.key,
        &doc_context(local.book, local.device, id),
        &bytes,
    )?;
    // The announcement center uses a compact notification while loading history.
    // The server withholds this envelope from desktops older than 2.5.0.
    let mut summary = doc.title.clone();
    let text = regex::Regex::new(r"!?\[([^\]\n]*)\]\([^\)\n]*\)")
        .map_err(|_| BAD)?
        .replace_all(&doc.text, "$1");
    for line in text.lines() {
        let line = line
            .trim_start_matches(['#', '>', ' '])
            .replace(['*', '`'], "");
        if line == doc.title && summary == doc.title {
            continue;
        }
        summary.push('\n');
        summary.push_str(&line);
        if summary.len() > 8000 {
            break;
        }
    }
    if summary.len() > 8000 {
        let mut end = 8000;
        while !summary.is_char_boundary(end) {
            end -= 1;
        }
        summary.truncate(end);
        summary.push('…');
    }
    if !doc.images.is_empty() {
        summary.push_str("\n（含图片，请在新版账号簿中查看）");
    }
    let ciphertext = seal(
        &local.key,
        &context(local.book, local.device),
        body(&summary)?.as_bytes(),
    )?;
    Ok(
        json!({"kind":"post","id":id,"document":document,"ciphertext":ciphertext,"images":doc.images}),
    )
}

#[derive(Deserialize)]
struct Entry {
    message: Envelope,
    root: Uuid,
    document: Option<String>,
    pinned: bool,
    current: bool,
}

impl Entry {
    fn view(self, local: &Local) -> Result<Value> {
        let mut item = self.message.view(local).ok_or(BAD)?;
        if let Some(cipher) = self.document {
            let plain = open(
                &local.key,
                &doc_context(local.book, self.message.publisher, self.message.id),
                &cipher,
            )?;
            let doc: Document = serde_json::from_slice(&plain).map_err(|_| BAD)?;
            validate(&doc)?;
            item["document"] = json!(doc);
        }
        item["root"] = json!(self.root);
        item["pinned"] = json!(self.pinned);
        item["current"] = json!(self.current);
        Ok(item)
    }
}

#[derive(Deserialize)]
struct Reply {
    book: Uuid,
    device: Uuid,
    epoch: Option<u64>,
    latest: Option<Envelope>,
    entries: Option<Vec<Entry>>,
    before: Option<i64>,
    uploaded: Option<bool>,
    parts: Option<u8>,
    ciphertext: Option<String>,
}

async fn send(local: &Local, action: Value) -> Result<Reply> {
    if local.announcement_epoch.is_none() {
        return Err(UPGRADE.into());
    }
    // Reuse the connection across list pages and image chunks. Device credentials
    // are attached to each request by exchange, never stored on the client.
    static CLIENT: tokio::sync::OnceCell<reqwest::Client> = tokio::sync::OnceCell::const_new();
    let client = CLIENT
        .get_or_try_init(|| async { crate::team::http_client() })
        .await?;
    let reply: Reply = super::exchange(
        client,
        &local.server,
        &local.token,
        json!({"op":"bulletin","action":action}),
        RequestMode::Normal,
    )
    .await?;
    if reply.book != local.book || reply.device != local.device {
        return Err(BAD.into());
    }
    Ok(reply)
}

fn verify_post(reply: &Reply, id: Uuid, local: &Local) -> Result<()> {
    if !reply
        .latest
        .as_ref()
        .is_some_and(|m| m.id == id && m.publisher == local.device && m.view(local).is_some())
    {
        return Err("未能确认发布结果，请刷新公告后核对。".into());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
// This is the complete WebView command surface, including on K8 devices.
// Publishing is reachable only through the separate CLI entry point.
pub(crate) enum Action {
    List { before: Option<i64> },
    Image { id: Uuid, root: Uuid },
    Link { url: String },
}

fn active(local: &Local, device: Uuid) -> Result<()> {
    if local.device != device
        || local.parked.is_some()
        || local.leave_requested
        || local.leaving
        || local.end().is_some_and(|e| e <= now())
    {
        return Err("团队访问状态已变化，请重新同步。".into());
    }
    Ok(())
}

fn https_link(raw: &str) -> Result<url::Url> {
    let u = url::Url::parse(raw).map_err(|_| BAD)?;
    if u.scheme() != "https"
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || raw.len() > 2048
        || raw.chars().any(char::is_control)
    {
        return Err("仅支持不含登录信息的 HTTPS 链接。".into());
    }
    Ok(u)
}

#[tauri::command]
pub(crate) async fn bulletin(
    state: tauri::State<'_, AppState>,
    generation: u64,
    device: Uuid,
    action: Action,
) -> Result<Value> {
    let read = || {
        unlocked(&state, generation, |v| {
            let local = load(v, &state.path)?.ok_or(BAD)?;
            active(&local, device)?;
            Ok(local)
        })
    };
    let local = read()?;
    let guard = || {
        let next = read()?;
        if next.book != local.book || next.server != local.server {
            return Err(BAD.into());
        }
        Ok(())
    };
    let result = async {
        let command = match action {
            Action::Link { url } => {
                let u = https_link(&url)?;
                open::that_detached(u.as_str()).map_err(|_| "无法打开链接。")?;
                return Ok(Value::Null);
            }
            Action::Image { id, root } => {
                return media::download(&local, &state.path, root, id, &guard).await
            }
            Action::List { before } => json!({"kind":"list","before":before}),
        };
        let reply = send(&local, command).await?;
        let epoch = reply.epoch.ok_or(BAD)?;
        let mut entries = Vec::new();
        let mut damaged = 0;
        for entry in reply.entries.unwrap_or_default() {
            match entry.view(&local) {
                Ok(item) => entries.push(item),
                Err(_) => damaged += 1,
            }
        }
        if local.announcement_epoch.is_none_or(|e| e < epoch) {
            let _lock = state.devices.lock().await;
            unlocked(&state, generation, |v| {
                let mut latest = load(v, &state.path)?.ok_or(BAD)?;
                active(&latest, device)?;
                if latest.book != local.book || latest.server != local.server {
                    return Err(BAD.into());
                }
                if latest.announcement_epoch.is_none_or(|e| e < epoch) {
                    latest.announcement_epoch = Some(epoch);
                    latest.announcement = reply.latest.clone();
                    store(v, &state.path, &latest)?;
                }
                Ok(())
            })?;
        }
        Ok(json!({
            "entries": entries, "damaged": damaged, "epoch": epoch,
            "before": reply.before, "latest": reply.latest.map(|m|m.id)
        }))
    }
    .await;
    if result.as_ref().is_err_and(|reason: &String| {
        matches!(
            reason.as_str(),
            super::REMOVED | super::EXPIRED | super::SUSPENDED | super::DISTRIBUTION_REQUIRED
        )
    }) {
        let _lock = state.devices.lock().await;
        guard()?;
        let mut current = read()?;
        return super::expire_on_error(&state, generation, &mut current, result);
    }
    guard()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview_accepts_only_reader_actions() {
        let id = Uuid::new_v4();
        for action in [
            json!({"kind":"upload","id":id,"data":"AA=="}),
            json!({"kind":"post","id":id,"document":{"title":"t","text":"x","icon":"tip","images":[]}}),
            json!({"kind":"withdraw","id":id}),
            json!({"kind":"pin","id":id,"pinned":true}),
            json!({"kind":"list","op":"publishAnnouncement","ciphertext":"AA=="}),
        ] {
            assert!(serde_json::from_value::<Action>(action).is_err());
        }
        for action in [
            json!({"kind":"list"}),
            json!({"kind":"image","id":id,"root":id}),
            json!({"kind":"link","url":"https://example.test/"}),
        ] {
            assert!(serde_json::from_value::<Action>(action).is_ok());
        }
    }

    #[test]
    fn cli_images_require_explicit_matching_arguments() {
        let mut doc = markdown_document("# 图文\n![一](image:1) ![二](image:1) ![图标](icon:tip)");
        assert!(bind_images(&mut doc, 0).is_err());
        assert!(bind_images(&mut doc, 2).is_err());
        let ids = bind_images(&mut doc, 1).unwrap();
        assert_eq!(doc.images, ids);
        assert_eq!(doc.text.matches(&ids[0].to_string()).count(), 2);
        assert!(doc.text.contains("![图标](icon:tip)"));
        assert!(bind_images(&mut markdown_document("![路径](image:0)"), 1).is_err());
        assert!(bind_images(&mut markdown_document("![文件](file:///test.png)"), 1).is_err());
    }

    #[test]
    fn markdown_title_is_not_repeated_or_truncated() {
        let doc = markdown_document("# 使用指南\r\n\r\n请先**同步**。");
        assert_eq!(doc.title, "使用指南");
        assert_eq!(doc.text, "请先**同步**。");
        assert_eq!(markdown_document("**单行**").text, "**单行**");
        let long = format!("{}\n第二段", "中".repeat(81));
        assert_eq!(markdown_document(&long).text, long);
    }

    #[test]
    fn rich_body_has_a_bounded_plain_fallback_and_authenticated_revision() {
        let mut s = super::super::tests::test_local();
        s.announcement_epoch = Some(1);
        let id = Uuid::new_v4();
        let doc = Document {
            title: "使用说明".into(),
            author: None,
            icon: "book".into(),
            images: vec![],
            text: format!(
                "**提示** [说明](https://example.test) {}",
                "中".repeat(8500)
            ),
        };
        let prepared = prepare(&s, id, doc).unwrap();
        let entry = |id| Entry {
            message: Envelope {
                id,
                publisher: s.device,
                at: 10,
                ciphertext: prepared["ciphertext"].as_str().unwrap().into(),
            },
            root: id,
            pinned: false,
            current: true,
            document: Some(prepared["document"].as_str().unwrap().into()),
        };
        let item = entry(id).view(&s).unwrap();
        let plain = item["text"].as_str().unwrap();
        assert!(plain.len() <= 8192 && plain.contains("提示 说明"));
        assert!(item["document"]["text"].as_str().unwrap().len() > 8192);
        assert!(entry(Uuid::new_v4()).view(&s).is_err());
        for link in [
            "file:///tmp/a",
            "javascript:alert(1)",
            "https://one:pw@example.test",
            "data:text/html,hello",
            "http://example.test",
        ] {
            assert!(https_link(link).is_err());
        }
        assert!(https_link("https://example.test/").is_ok());
    }

    #[test]
    fn announcement_body_is_bounded_and_preserves_lines() {
        assert_eq!(body("\u{feff} 第一行\n第二行\n").unwrap(), "第一行\n第二行");
        assert!(body(" \r\n").is_err());
        assert!(body("x\0y").is_err());
        assert!(body(&"中".repeat(3000)).is_err());
        assert!(body(&"a".repeat(8192)).is_ok());
    }
}

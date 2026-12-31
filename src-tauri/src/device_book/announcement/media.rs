use super::{open, seal, send, Local, Path, Result, Uuid, BAD};
use data_encoding::BASE64;
use serde_json::{json, Value};
use std::fs;
use zeroize::Zeroizing;

const PART: usize = 5 * 1024 * 1024 / 2;
const INVALID: &str = "请使用不超过 5 MB 的 PNG、JPEG、WebP 或 GIF 图片。";

fn format(bytes: &[u8]) -> Result<&'static str> {
    if bytes.len() > 2 * PART || bytes.len() < 12 {
        return Err(INVALID.into());
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Ok("jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Ok("gif")
    } else if bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Ok("webp")
    } else {
        Err(INVALID.into())
    }
}
fn context(book: Uuid, id: Uuid, part: u8, parts: u8) -> String {
    format!("announcement/image/1/{book}/{id}/{part}/{parts}")
}

pub(super) async fn upload(
    local: &Local,
    id: Uuid,
    data: String,
    guard: &impl Fn() -> Result<()>,
) -> Result<Value> {
    if data.len() > BASE64.encode_len(PART * 2) {
        return Err(INVALID.into());
    }
    let bytes = Zeroizing::new(BASE64.decode(data.as_bytes()).map_err(|_| INVALID)?);
    format(&bytes)?;
    let parts = bytes.len().div_ceil(PART) as u8;
    for (part, chunk) in bytes.chunks(PART).enumerate() {
        let ciphertext = seal(
            &local.key,
            &context(local.book, id, part as u8, parts),
            chunk,
        )?;
        guard()?;
        let reply = send(
            local,
            json!({"kind":"upload","id":id,"part":part,"parts":parts,"ciphertext":ciphertext}),
        )
        .await?;
        if reply.uploaded != Some(true) {
            return Err(BAD.into());
        }
    }
    Ok(json!(id))
}

// Cache only authenticated ciphertext. Reauthorize even a cache hit so that
// a withdrawal, device removal or suspension still takes effect.
pub(super) async fn download(
    local: &Local,
    path: &Path,
    root: Uuid,
    id: Uuid,
    guard: &impl Fn() -> Result<()>,
) -> Result<Value> {
    let dir = path
        .with_file_name("announcement-cache")
        .join(local.device.to_string());
    let mut bytes = Zeroizing::new(Vec::new());
    let mut parts = 1;
    for part in 0..2u8 {
        if part >= parts {
            break;
        }
        let file = dir.join(format!("{root}-{id}-{part}"));
        let cached = fs::metadata(&file)
            .ok()
            .filter(|m| m.len() <= 3_495_292)
            .and_then(|_| fs::read_to_string(&file).ok())
            .and_then(|raw| {
                let (n, cipher) = raw.split_at_checked(1)?;
                let n = n.parse::<u8>().ok().filter(|n| (1..=2).contains(n))?;
                open(&local.key, &context(local.book, id, part, n), cipher)
                    .ok()
                    .map(|b| (n, b))
            });
        guard()?;
        let reply = send(
            local,
            json!({"kind":"image","id":id,"root":root,"part":part,"cached":cached.is_some()}),
        )
        .await?;
        let n = reply.parts.filter(|n| (1..=2).contains(n)).ok_or(BAD)?;
        if part != 0 && n != parts {
            return Err(BAD.into());
        }
        parts = n;
        let chunk = if let Some((count, plain)) = cached {
            if count != n {
                return Err(BAD.into());
            }
            plain
        } else {
            let cipher = reply.ciphertext.ok_or(BAD)?;
            let plain = open(&local.key, &context(local.book, id, part, n), &cipher)?;
            if fs::create_dir_all(&dir).is_ok() {
                let _ = crate::vault::write_atomic(&file, format!("{n}{cipher}").as_bytes());
            }
            plain
        };
        if chunk.len() > PART || (part + 1 < parts && chunk.len() != PART) {
            return Err(BAD.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Value::String(format!(
        "data:image/{};base64,{}",
        format(&bytes)?,
        BASE64.encode(&bytes)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn attachments_reject_svg_oversize_and_reordered_chunks() {
        assert!(format(b"<svg onload='pwn()'/>").is_err());
        assert!(format(&vec![0; PART * 2 + 1]).is_err());
        let key = super::super::super::random();
        let book = Uuid::new_v4();
        let id = Uuid::new_v4();
        let cipher = seal(&key, &context(book, id, 0, 2), b"test").unwrap();
        for aad in [
            context(book, id, 1, 2),
            context(book, id, 0, 1),
            context(Uuid::new_v4(), id, 0, 2),
        ] {
            assert!(open(&key, &aad, &cipher).is_err());
        }
    }
}

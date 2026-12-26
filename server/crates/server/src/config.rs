use serde::Deserialize;
use std::{fs, path::Path};

#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub device_setup_hash: Option<String>,
    pub bind: String,
    pub database: std::path::PathBuf,
    pub token_pepper: String,
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
}

fn default_retention_days() -> u32 {
    7
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("无法读取配置文件 {}: {error}", path.display()))?;
        let mut config: Self =
            toml::from_str(&text).map_err(|error| format!("配置文件格式错误: {error}"))?;
        config.pepper_bytes()?;
        config.bind = config.bind.trim().to_owned();
        if config.bind.is_empty() {
            return Err("bind 不能为空".into());
        }
        if let Some(raw_hash) = config.device_setup_hash.take() {
            let normalized = raw_hash.trim().to_ascii_lowercase();
            if !normalized.is_empty() {
                if normalized.len() != 64 || !normalized.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("device_setup_hash 必须是 64 位十六进制 SHA-256 摘要".into());
                }
                config.device_setup_hash = Some(normalized);
            }
        }
        Ok(config)
    }

    pub fn pepper_bytes(&self) -> Result<Vec<u8>, String> {
        let bytes = hex::decode(self.token_pepper.trim())
            .map_err(|_| "token_pepper 必须是十六进制字符串".to_string())?;
        if bytes.len() < 16 {
            return Err("token_pepper 至少需要 16 字节".into());
        }
        Ok(bytes)
    }
}

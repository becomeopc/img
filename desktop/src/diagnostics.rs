use crate::model::Item;
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Failure {
    pub error_code: String,
    pub http_status: Option<u16>,
    pub retryable: Option<bool>,
}
impl Failure {
    pub fn new(code: &str) -> Self {
        Self {
            error_code: canonical(code).into(),
            http_status: None,
            retryable: None,
        }
    }
    pub fn from_json(value: &serde_json::Value) -> Self {
        Self {
            error_code: canonical(value["error_code"].as_str().unwrap_or("unknown")).into(),
            http_status: value["http_status"]
                .as_u64()
                .filter(|s| (100..600).contains(s))
                .map(|s| s as u16),
            retryable: value["retryable"].as_bool(),
        }
    }
    pub fn from_error(e: &anyhow::Error) -> Self {
        if let Some(f) = e.downcast_ref::<Self>() {
            return f.clone();
        }
        if let Some(e) = e.downcast_ref::<std::io::Error>() {
            return Self::new(match e.kind() {
                std::io::ErrorKind::NotFound => "file_not_found",
                std::io::ErrorKind::PermissionDenied => "permission",
                _ => "io",
            });
        }
        Self::new("unknown")
    }
    pub fn summary(&self) -> &'static str {
        match self.error_code.as_str() {
            "invalid_config" => "存储配置无效，请检查默认存储源与必填参数",
            "authentication" => "凭据无效或已过期，请更新存储凭据",
            "permission" => "没有访问权限，请检查存储与本地文件权限",
            "network" => "网络连接失败，请检查网络后重试",
            "timeout" => "请求超时，可以稍后重试",
            "rate_limited" => "服务请求过于频繁，请稍后重试",
            "conflict" => "远端已有同名文件，请调整命名或覆盖设置",
            "too_large" => "图片超过大小限制，请缩小图片或调整设置",
            "invalid_image" => "图片已损坏或格式不受支持，请重新选择文件",
            "file_not_found" => "原图副本不可用，请重新选择原文件",
            "io" => "文件读写失败，请检查磁盘空间和目录权限",
            "server" => "存储服务暂时不可用，可以稍后重试",
            "invalid_response" => "服务未返回有效图片链接，请检查公开地址配置",
            "cancelled" => "上传已取消",
            _ => "上传失败，请查看详情或检查存储配置",
        }
    }
    pub fn needs_file(&self) -> bool {
        matches!(self.error_code.as_str(), "file_not_found" | "invalid_image")
    }
    pub fn needs_settings(&self) -> bool {
        matches!(
            self.error_code.as_str(),
            "invalid_config"
                | "authentication"
                | "permission"
                | "conflict"
                | "too_large"
                | "invalid_response"
        )
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.summary())
    }
}
impl std::error::Error for Failure {}
fn canonical(value: &str) -> &str {
    match value {
        "invalid_config" | "authentication" | "permission" | "network" | "timeout"
        | "rate_limited" | "conflict" | "too_large" | "invalid_image" | "file_not_found" | "io"
        | "server" | "invalid_response" | "cancelled" => value,
        _ => "unknown",
    }
}
fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| {
            value
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(12)
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}
pub fn failures(items: &[Item]) -> serde_json::Value {
    serde_json::Value::Array(
        items
            .iter()
            .rev()
            .filter(|item| item.status == crate::model::Status::Failed)
            .take(100)
            .map(|item| {
                serde_json::json!({
                    "stage": "upload",
                    "provider": item.target,
                    "error_code": canonical(item.error_code.as_deref().unwrap_or("unknown")),
                    "http_status": item.http_status.filter(|status| (100..600).contains(status)),
                    "retryable": item.retryable,
                    "size_bytes": item.size,
                    "time": item.added_at,
                    "extension": extension(&item.name),
                })
            })
            .collect(),
    )
}

pub fn bundle(root: &Path, config: Option<&Path>, items: &[Item]) -> anyhow::Result<Vec<u8>> {
    img_records::diagnostic_log::bundle(root, config, env!("CARGO_PKG_VERSION"), failures(items))
}

pub fn write_bundle(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exports_only_allowlisted_fields_and_accepts_old_errors() {
        let mut item = Item::reference_items().remove(0);
        item.status = crate::model::Status::Failed;
        item.error = Some("token=secret https://private/?key=secret".into());
        item.error_code = Some("secret".into());
        item.name = "private-name".into();
        let text = serde_json::to_string(&failures(&[item])).unwrap();
        assert!(!text.contains("secret") && !text.contains("private-name"));
        assert!(text.contains("unknown"));
        assert_eq!(
            Failure::from_json(&serde_json::json!({"error":"secret"})).error_code,
            "unknown"
        );
    }
    #[test]
    fn bundle_includes_logs_and_redacted_config_without_item_paths() {
        let root = tempfile::tempdir().unwrap();
        img_records::diagnostic_log::append_at(
            root.path(),
            &img_records::diagnostic_log::Entry {
                schema: img_records::diagnostic_log::SCHEMA,
                event: "upload_attempt".into(),
                stage: "upload".into(),
                time: "2026-12-12T00:00:00.000Z".into(),
                version: "0.4.0".into(),
                surface: "desktop".into(),
                provider: "photos".into(),
                provider_type: "http".into(),
                endpoint: "example.test".into(),
                file: img_records::diagnostic_log::FileInfo {
                    size_bytes: 4096,
                    content_type: "image/png".into(),
                    extension: "png".into(),
                },
                attempt: 1,
                result: "failure".into(),
                http_status: Some(401),
                error_code: Some("authentication".into()),
                error_summary: Some("Authentication failed; check your credentials".into()),
                retryable: Some(false),
                duration_ms: 12,
            },
        )
        .unwrap();
        let config = root.path().join("config.toml");
        std::fs::write(
            &config,
            "version=1\nallow_plaintext_credentials=true\ndefault_provider='photos'\n[providers.photos]\ntype='http'\nurl='https://example.test/upload?token=query-secret'\ntoken='plain-secret'\nurl_json_path='data.url'\n",
        )
        .unwrap();
        let mut item = Item::reference_items().remove(0);
        item.status = crate::model::Status::Failed;
        item.error_code = Some("authentication".into());
        item.http_status = Some(401);
        let bytes = bundle(root.path(), Some(&config), &[item]).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("query-secret") && !text.contains("plain-secret"));
        assert!(!text.contains("banner_spring.webp"));
        let document: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            document["recent_upload_logs"]["entries"][0]["http_status"],
            401
        );
        assert_eq!(
            document["recent_upload_logs"]["entries"][0]["error_code"],
            "authentication"
        );
        assert_eq!(
            document["queue_failures"][0]["error_code"],
            "authentication"
        );
        assert_eq!(
            document["redacted_config"]["providers"][0]["endpoint"],
            "example.test"
        );
    }
    #[test]
    fn bundle_writes_new_private_files_and_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("bundle.json");
        write_bundle(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert!(write_bundle(&path, b"second").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}

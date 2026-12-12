//! Bounded structured upload diagnostics shared by the CLI, editor server and desktop.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::process::Command;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

pub const SCHEMA: u32 = 1;
pub const LOG_DIRECTORY: &str = "logs";
pub const LOG_FILENAME: &str = "upload.log";
pub const MAX_LOG_BYTES: u64 = 1 << 20;
pub const MAX_READ_BYTES: usize = 512 * 1024;
pub const MAX_ENTRY_BYTES: usize = 4096;
const ARCHIVE_FILENAME: &str = "upload.log.1";
const LOCK_FILENAME: &str = "upload.lock";

static WRITE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    pub size_bytes: u64,
    pub content_type: String,
    pub extension: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default = "schema_version")]
    pub schema: u32,
    pub event: String,
    #[serde(default = "default_stage")]
    pub stage: String,
    pub time: String,
    pub version: String,
    pub surface: String,
    pub provider: String,
    pub provider_type: String,
    pub endpoint: String,
    pub file: FileInfo,
    pub attempt: u32,
    pub result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    #[serde(default)]
    pub duration_ms: u64,
}

fn schema_version() -> u32 {
    SCHEMA
}

fn default_stage() -> String {
    "upload".into()
}

fn clip(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(limit)
        .collect()
}

fn safe_label(value: &str) -> String {
    let value = clip(value.trim(), 80);
    if value.is_empty() {
        return "unknown".into();
    }
    if value.contains(['/', '\\', '?', '#', '@', '=', '%']) || value.contains("://") {
        "redacted".into()
    } else {
        value
    }
}

fn safe_endpoint(value: &str) -> String {
    let value = clip(value.trim(), 160);
    if value.is_empty() || value.contains(['/', '\\', '?', '#', '@', '=']) {
        return String::new();
    }
    let (host, port) = if let Some(rest) = value.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return String::new();
        };
        let host = &rest[..end];
        if host.is_empty()
            || !host
                .chars()
                .all(|character| character.is_ascii_hexdigit() || character == ':')
        {
            return String::new();
        }
        let port = match &rest[end + 1..] {
            "" => None,
            suffix => match suffix.strip_prefix(':') {
                Some(port) => Some(port),
                None => return String::new(),
            },
        };
        (format!("[{host}]"), port)
    } else {
        match value.rsplit_once(':') {
            Some((host, port)) => {
                if host.contains(':') {
                    return String::new();
                }
                (host.to_owned(), Some(port))
            }
            None => (value.to_owned(), None),
        }
    };
    let bracketed = host.starts_with('[') && host.ends_with(']');
    if host.is_empty()
        || (!bracketed
            && !host
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || ".-".contains(character)))
    {
        return String::new();
    }
    if let Some(port) = port {
        if port.is_empty()
            || !port.chars().all(|character| character.is_ascii_digit())
            || port.parse::<u16>().map_or(true, |port| port == 0)
        {
            return String::new();
        }
        format!("{host}:{port}")
    } else {
        host
    }
}

fn safe_event(value: &str) -> String {
    match value {
        "upload_attempt" | "serve_error" | "serve_startup" => value.into(),
        _ => "upload_attempt".into(),
    }
}

fn safe_stage(value: &str) -> String {
    match value {
        "upload" | "prepare" | "serve" | "startup" => value.into(),
        _ => "upload".into(),
    }
}

fn safe_result(value: &str) -> String {
    match value {
        "started" | "success" | "failure" | "reused" => value.into(),
        _ => "failure".into(),
    }
}

fn safe_surface(value: &str) -> String {
    match value {
        "desktop" | "editor" | "cli" | "agent" | "rewrite" | "screenshot" | "migrate"
        | "publish" => value.into(),
        _ => "unknown".into(),
    }
}

fn safe_provider_type(value: &str) -> String {
    match value {
        "s3" | "github" | "http" | "webdav" => value.into(),
        _ => "unknown".into(),
    }
}

fn safe_time(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|_| clip(value, 40))
        .unwrap_or_default()
}

fn safe_version(value: &str) -> String {
    let value = clip(value, 32);
    if value.is_empty()
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || ".+-".contains(character))
    {
        "unknown".into()
    } else {
        value
    }
}

fn safe_content_type(value: &str) -> String {
    let value = clip(value, 64);
    match value.as_str() {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/avif"
        | "image/svg+xml" | "image/bmp" | "image/tiff" | "image/heic" | "image/heif" => value,
        _ => String::new(),
    }
}

fn safe_extension(value: &str) -> String {
    let value = clip(value, 12).to_ascii_lowercase();
    if [
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "avif", "svg", "heic", "heif",
    ]
    .contains(&value.as_str())
    {
        value
    } else {
        String::new()
    }
}

pub fn canonical_error_code(value: &str) -> &str {
    match value {
        "invalid_config" | "authentication" | "permission" | "network" | "timeout"
        | "rate_limited" | "conflict" | "too_large" | "invalid_image" | "file_not_found" | "io"
        | "server" | "invalid_response" | "cancelled" | "unknown" => value,
        _ => "unknown",
    }
}

fn canonical_error_summary(code: &str) -> &'static str {
    match code {
        "invalid_config" => "Invalid configuration; check the selected storage provider",
        "authentication" => "Authentication failed; check your credentials",
        "permission" => "Access denied; check storage and file permissions",
        "network" => "Network connection failed",
        "timeout" => "Request timed out",
        "rate_limited" => "Service rate limit reached; try again later",
        "conflict" => "Remote file already exists; choose another name or enable overwrite",
        "too_large" => "Image or response exceeds the size limit",
        "invalid_image" => "Image is empty, damaged or unsupported",
        "file_not_found" => "Source image was not found; select the original again",
        "io" => "Could not read or write a local file",
        "server" => "Storage service is temporarily unavailable",
        "invalid_response" => "Storage returned an invalid response or public URL",
        "cancelled" => "Upload cancelled",
        _ => "Upload failed; inspect the diagnostic details",
    }
}

impl Entry {
    fn normalize(&mut self) {
        self.schema = SCHEMA;
        self.event = safe_event(&self.event);
        self.stage = safe_stage(&self.stage);
        self.time = safe_time(&self.time);
        self.version = safe_version(&self.version);
        self.surface = safe_surface(&self.surface);
        self.provider = safe_label(&self.provider);
        self.provider_type = safe_provider_type(&self.provider_type);
        self.endpoint = safe_endpoint(&self.endpoint);
        self.file.content_type = safe_content_type(&self.file.content_type);
        self.file.extension = safe_extension(&self.file.extension);
        self.result = safe_result(&self.result);
        self.attempt = self.attempt.min(10_000);
        self.duration_ms = self.duration_ms.min(7 * 24 * 60 * 60 * 1000);
        self.http_status = self
            .http_status
            .filter(|status| (100..600).contains(status));
        self.error_code = self
            .error_code
            .as_deref()
            .map(canonical_error_code)
            .map(str::to_owned);
        self.error_summary = self
            .error_code
            .as_deref()
            .map(canonical_error_summary)
            .map(str::to_owned);
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RecentLogs {
    pub files: Vec<String>,
    pub truncated: bool,
    pub skipped_invalid: usize,
    pub entries: Vec<Entry>,
}

pub fn log_path(root: &Path) -> PathBuf {
    root.join(LOG_DIRECTORY).join(LOG_FILENAME)
}

fn archive_path(root: &Path) -> PathBuf {
    root.join(LOG_DIRECTORY).join(ARCHIVE_FILENAME)
}

fn create_private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    ensure!(
        !fs::symlink_metadata(path)?.file_type().is_symlink(),
        "diagnostic log directory is a symbolic link"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn rotate(root: &Path) -> Result<()> {
    let path = log_path(root);
    let archive = archive_path(root);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            anyhow::bail!("diagnostic log is a symbolic link")
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        _ => {}
    }
    if archive.exists() {
        fs::remove_file(&archive)?;
    }
    let result = match fs::rename(&path, &archive) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    };
    if result.is_ok() && archive.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&archive, fs::Permissions::from_mode(0o600))?;
        }
    }
    result
}

/// Append one entry. Logging is best effort at the upload call site; this function
/// still reports I/O errors to callers that explicitly want them.
pub fn append_at(root: &Path, entry: &Entry) -> Result<()> {
    append_with_limit(root, entry, MAX_LOG_BYTES)
}

fn append_with_limit(root: &Path, entry: &Entry, limit: u64) -> Result<()> {
    let mut entry = entry.clone();
    entry.normalize();
    let mut line = serde_json::to_vec(&entry).context("serialize diagnostic entry")?;
    ensure!(
        line.len() < MAX_ENTRY_BYTES,
        "diagnostic entry exceeds the size limit"
    );
    line.push(b'\n');
    let directory = root.join(LOG_DIRECTORY);
    create_private_dir(&directory)?;
    let path = directory.join(LOG_FILENAME);
    ensure!(
        !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()),
        "diagnostic log is a symbolic link"
    );
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let lock_path = directory.join(LOCK_FILENAME);
    ensure!(
        !fs::symlink_metadata(&lock_path).is_ok_and(|metadata| metadata.file_type().is_symlink()),
        "diagnostic lock is a symbolic link"
    );
    let mut lock_options = OpenOptions::new();
    lock_options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600);
        lock_options.custom_flags(libc::O_NOFOLLOW);
    }
    let lock_file = lock_options.open(&lock_path)?;
    lock_file.lock()?;
    let current = fs::symlink_metadata(&path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if current + line.len() as u64 > limit {
        rotate(root)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&line)?;
    Ok(())
}

pub fn append(entry: &Entry) -> Result<()> {
    append_at(&crate::data_dir()?, entry)
}

pub fn read_recent_at(root: &Path, max_bytes: usize) -> RecentLogs {
    let directory = root.join(LOG_DIRECTORY);
    if fs::symlink_metadata(&directory)
        .map(|metadata| metadata.file_type().is_symlink() || !metadata.is_dir())
        .unwrap_or(false)
    {
        return RecentLogs {
            files: vec![],
            truncated: false,
            skipped_invalid: 0,
            entries: vec![],
        };
    }
    let current = log_path(root);
    let archive = archive_path(root);
    let mut files = vec![];
    let mut lines = vec![];
    for (name, path) in [
        (format!("{LOG_DIRECTORY}/{ARCHIVE_FILENAME}"), archive),
        (format!("{LOG_DIRECTORY}/{LOG_FILENAME}"), current),
    ] {
        if fs::symlink_metadata(&path)
            .map(|metadata| metadata.file_type().is_symlink() || !metadata.is_file())
            .unwrap_or(true)
        {
            continue;
        }
        let Ok(file) = open_read(&path) else {
            continue;
        };
        files.push(name);
        let mut bytes = vec![];
        let _ = file.take(MAX_LOG_BYTES * 2 + 1).read_to_end(&mut bytes);
        lines.extend(
            String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        );
    }
    let mut entries = VecDeque::new();
    let mut truncated = false;
    let mut skipped_invalid = 0;
    let mut used = 0;
    for line in lines.iter().rev() {
        let size = line.len() + 1;
        if used + size > max_bytes {
            truncated = true;
            break;
        }
        used += size;
        match serde_json::from_str::<Entry>(line) {
            Ok(mut entry) => {
                entry.normalize();
                if entry.time.is_empty() {
                    skipped_invalid += 1;
                } else {
                    entries.push_front(entry);
                }
            }
            Err(_) => skipped_invalid += 1,
        }
    }
    RecentLogs {
        files,
        truncated,
        skipped_invalid,
        entries: entries.into(),
    }
}

fn open_read(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

pub fn read_recent(root: &Path) -> RecentLogs {
    read_recent_at(root, MAX_READ_BYTES)
}

fn endpoint_label(value: &str) -> String {
    let Ok(url) = url::Url::parse(value) else {
        return String::new();
    };
    let Some(host) = url.host_str() else {
        return String::new();
    };
    match url.port() {
        Some(port) => clip(&format!("{host}:{port}"), 160),
        None => clip(host, 160),
    }
}

fn credential_reference_count(value: &toml::Value) -> usize {
    match value {
        toml::Value::String(value) => value
            .split("${")
            .skip(1)
            .filter(|part| part.contains('}'))
            .count(),
        toml::Value::Table(table) => table.values().map(credential_reference_count).sum(),
        toml::Value::Array(values) => values.iter().map(credential_reference_count).sum(),
        _ => 0,
    }
}

fn upload_summary(table: &toml::Table) -> serde_json::Value {
    let upload = table.get("upload").and_then(toml::Value::as_table);
    let mut summary = serde_json::Map::new();
    if let Some(upload) = upload {
        for key in [
            "concurrency",
            "max_size",
            "retry_count",
            "strip_exif",
            "max_width",
            "overwrite",
            "conflict",
            "rename",
            "reuse",
        ] {
            match upload.get(key) {
                Some(toml::Value::String(value)) => {
                    let value = match key {
                        "conflict" if matches!(value.as_str(), "error" | "overwrite") => {
                            Some(value.clone())
                        }
                        "rename"
                            if matches!(
                                value.as_str(),
                                "original" | "timestamp" | "hash" | "uuid"
                            ) =>
                        {
                            Some(value.clone())
                        }
                        _ => None,
                    };
                    if let Some(value) = value {
                        summary.insert(key.into(), serde_json::Value::String(value));
                    }
                }
                Some(toml::Value::Integer(value)) => {
                    let valid = match key {
                        "concurrency" => (1..=32).contains(value),
                        "max_size" => (1..=128 << 20).contains(value),
                        "retry_count" => (0..=8).contains(value),
                        "max_width" => (0..=32768).contains(value),
                        _ => true,
                    };
                    if valid {
                        summary.insert(key.into(), serde_json::Value::from(*value));
                    }
                }
                Some(toml::Value::Boolean(value)) => {
                    summary.insert(key.into(), serde_json::Value::Bool(*value));
                }
                _ => {}
            }
        }
    }
    serde_json::Value::Object(summary)
}

fn config_summary(path: Option<&Path>) -> serde_json::Value {
    let Some(path) = path else {
        return serde_json::json!({"present": false});
    };
    if !path.is_file() {
        return serde_json::json!({"present": false});
    }
    let Ok(text) = fs::read_to_string(path) else {
        return serde_json::json!({"present": true, "readable": false});
    };
    let Ok(table) = toml::from_str::<toml::Table>(&text) else {
        return serde_json::json!({"present": true, "readable": false});
    };
    let mut providers = vec![];
    let mut provider_names = vec![];
    if let Some(entries) = table.get("providers").and_then(toml::Value::as_table) {
        for (name, provider) in entries {
            provider_names.push(name.clone());
            let Some(provider) = provider.as_table() else {
                continue;
            };
            let text = |key: &str| {
                provider
                    .get(key)
                    .and_then(toml::Value::as_str)
                    .unwrap_or("")
            };
            let endpoint = if text("endpoint").is_empty() {
                text("url")
            } else {
                text("endpoint")
            };
            let provider_type = match text("type") {
                "s3" | "github" | "http" | "webdav" => text("type").to_owned(),
                _ => "unknown".into(),
            };
            let preset = match text("desktop_preset") {
                "" | "s3" | "r2" | "oss" | "github" | "http" | "webdav" => {
                    text("desktop_preset").to_owned()
                }
                _ => "unknown".into(),
            };
            providers.push(serde_json::json!({
                "name": safe_label(name),
                "type": provider_type,
                "preset": preset,
                "endpoint": endpoint_label(endpoint),
                "public_url": endpoint_label(text("public_url")),
                "has_path_prefix": !text("path_prefix").is_empty(),
                "credential_refs": credential_reference_count(&toml::Value::Table(provider.clone())),
            }));
        }
    }
    providers.sort_by(|left, right| {
        left["name"]
            .as_str()
            .unwrap_or("")
            .cmp(right["name"].as_str().unwrap_or(""))
    });
    providers.truncate(100);
    let default_provider = table
        .get("default_provider")
        .and_then(toml::Value::as_str)
        .filter(|name| provider_names.iter().any(|candidate| candidate == name))
        .and_then(|name| {
            let name = safe_label(name);
            (name != "redacted").then_some(name)
        })
        .unwrap_or_default();
    serde_json::json!({
        "present": true,
        "readable": true,
        "default_provider": default_provider,
        "allow_plaintext_credentials": table
            .get("allow_plaintext_credentials")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false),
        "providers": providers,
        "upload": upload_summary(&table),
    })
}

fn os_version() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            && output.status.success()
        {
            return clip(String::from_utf8_lossy(&output.stdout).trim(), 64);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(value) = fs::read_to_string("/proc/sys/kernel/osrelease") {
            return clip(value.trim(), 64);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let command = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .map(|root| root.join("System32").join("cmd.exe"));
        if let Some(command) = command
            && let Ok(output) = Command::new(command).args(["/C", "ver"]).output()
            && output.status.success()
        {
            return clip(String::from_utf8_lossy(&output.stdout).trim(), 64);
        }
    }
    String::new()
}

fn sanitize_failures(value: &serde_json::Value) -> serde_json::Value {
    let mut output = vec![];
    if let Some(items) = value.as_array() {
        for item in items.iter().take(100) {
            let Some(item) = item.as_object() else {
                continue;
            };
            let Some(code) = item.get("error_code").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let code = canonical_error_code(code);
            let stage = match item.get("stage").and_then(serde_json::Value::as_str) {
                Some("prepare") => "prepare",
                Some("serve") => "serve",
                Some("startup") => "startup",
                _ => "upload",
            };
            let mut failure = serde_json::Map::new();
            failure.insert("stage".into(), stage.into());
            failure.insert(
                "provider".into(),
                item.get("provider")
                    .and_then(serde_json::Value::as_str)
                    .map(safe_label)
                    .unwrap_or_else(|| "unknown".into())
                    .into(),
            );
            failure.insert("error_code".into(), code.into());
            failure.insert("error_summary".into(), canonical_error_summary(code).into());
            failure.insert(
                "http_status".into(),
                item.get("http_status")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|status| (100..600).contains(status))
                    .map(serde_json::Value::from)
                    .unwrap_or(serde_json::Value::Null),
            );
            failure.insert(
                "retryable".into(),
                item.get("retryable")
                    .and_then(serde_json::Value::as_bool)
                    .map(serde_json::Value::Bool)
                    .unwrap_or(serde_json::Value::Null),
            );
            failure.insert(
                "size_bytes".into(),
                item.get("size_bytes")
                    .and_then(serde_json::Value::as_u64)
                    .map(serde_json::Value::from)
                    .unwrap_or(serde_json::Value::Null),
            );
            if let Some(time) = item.get("time").and_then(serde_json::Value::as_u64) {
                failure.insert("time".into(), time.into());
            }
            if let Some(extension) = item
                .get("extension")
                .and_then(serde_json::Value::as_str)
                .map(safe_extension)
                .filter(|extension| !extension.is_empty())
            {
                failure.insert("extension".into(), extension.into());
            }
            if let Some(content_type) = item
                .get("content_type")
                .and_then(serde_json::Value::as_str)
                .map(safe_content_type)
                .filter(|content_type| !content_type.is_empty())
            {
                failure.insert("content_type".into(), content_type.into());
            }
            output.push(serde_json::Value::Object(failure));
        }
    }
    serde_json::Value::Array(output)
}

pub fn bundle(
    root: &Path,
    config: Option<&Path>,
    app_version: &str,
    failures: serde_json::Value,
) -> Result<Vec<u8>> {
    let logs = read_recent(root);
    let document = serde_json::json!({
        "schema": SCHEMA,
        "kind": "img-diagnostics",
        "generated_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "app": {
            "name": "img",
            "version": safe_version(app_version),
        },
        "system": {
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "os_version": os_version(),
        },
        "redacted_config": config_summary(config),
        "recent_upload_logs": logs,
        "queue_failures": sanitize_failures(&failures),
        "privacy": {
            "includes": [
                "recent upload attempts with time, target, status, error code, file size and type",
                "app version, operating system and architecture",
                "redacted configuration summary"
            ],
            "excludes": [
                "image or file contents",
                "file names",
                "credentials, tokens or authorization headers",
                "request bodies",
                "URL paths and query parameters"
            ]
        }
    });
    serde_json::to_vec_pretty(&document).context("serialize diagnostic bundle")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(index: u32) -> Entry {
        Entry {
            schema: SCHEMA,
            event: "upload_attempt".into(),
            stage: "upload".into(),
            time: "2026-12-12T00:00:00.000Z".into(),
            version: "0.4.0".into(),
            surface: "editor".into(),
            provider: format!("provider-{index}"),
            provider_type: "http".into(),
            endpoint: "example.test:8443".into(),
            file: FileInfo {
                size_bytes: 2048,
                content_type: "image/png".into(),
                extension: "png".into(),
            },
            attempt: 1,
            result: "failure".into(),
            http_status: Some(401),
            error_code: Some("authentication".into()),
            error_summary: Some("Authentication failed; check your credentials".into()),
            retryable: Some(false),
            duration_ms: 17,
        }
    }

    #[test]
    fn appends_reads_and_restricts_permissions() {
        let root = tempfile::tempdir().unwrap();
        append_at(root.path(), &entry(1)).unwrap();
        append_at(root.path(), &entry(2)).unwrap();
        let recent = read_recent_at(root.path(), MAX_READ_BYTES);
        assert_eq!(recent.entries.len(), 2);
        assert_eq!(recent.entries[1].provider, "provider-2");
        assert!(!recent.truncated);
        assert_eq!(recent.files, vec!["logs/upload.log"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(log_path(root.path()))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(root.path().join(LOG_DIRECTORY))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
    }

    #[test]
    fn rotation_keeps_both_files_bounded() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..40 {
            append_with_limit(root.path(), &entry(index), 700).unwrap();
        }
        assert!(archive_path(root.path()).is_file());
        assert!(fs::metadata(log_path(root.path())).unwrap().len() <= 700);
        assert!(fs::metadata(archive_path(root.path())).unwrap().len() <= 700);
        let recent = read_recent_at(root.path(), MAX_READ_BYTES);
        assert_eq!(recent.entries.len(), 2);
        assert_eq!(recent.files.len(), 2);
        assert_eq!(recent.entries[0].provider, "provider-38");
        assert_eq!(recent.entries[1].provider, "provider-39");
    }

    #[test]
    fn concurrent_appends_remain_valid_json_lines() {
        let root = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let root = root.path();
                scope.spawn(move || {
                    for index in 0..20 {
                        append_at(root, &entry(worker * 20 + index)).unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(log_path(root.path())).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 160);
        for line in lines {
            serde_json::from_str::<Entry>(line).unwrap();
        }
    }

    #[test]
    fn invalid_and_truncated_tails_do_not_break_reads() {
        let root = tempfile::tempdir().unwrap();
        append_at(root.path(), &entry(1)).unwrap();
        let path = log_path(root.path());
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{truncated\n").unwrap();
        let recent = read_recent_at(root.path(), MAX_READ_BYTES);
        assert_eq!(recent.entries.len(), 1);
        assert_eq!(recent.skipped_invalid, 1);
        let limited = read_recent_at(root.path(), 10);
        assert!(limited.entries.is_empty());
        assert!(limited.truncated);
    }

    #[test]
    fn bundle_redacts_config_and_keeps_failure_fields() {
        let root = tempfile::tempdir().unwrap();
        append_at(root.path(), &entry(1)).unwrap();
        let config = root.path().join("config.toml");
        fs::write(
            &config,
            "version=1\nallow_plaintext_credentials=true\ndefault_provider='photos'\n[upload]\nconcurrency=3\npath_template='private/{filename}'\n[providers.photos]\ntype='http'\nurl='https://user:pass@example.test/private/upload?token=query-secret'\nurl_json_path='data.url'\nheaders={Authorization='Bearer header-secret'}\ntoken='plain-secret'\n",
        )
        .unwrap();
        let bytes = bundle(
            root.path(),
            Some(&config),
            "0.4.0",
            serde_json::json!([{"error_code":"authentication","http_status":401}]),
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        for secret in [
            "plain-secret",
            "header-secret",
            "query-secret",
            "user:pass",
            "private/upload",
            "private/{filename}",
        ] {
            assert!(!text.contains(secret), "bundle leaked {secret}");
        }
        let document: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            document["recent_upload_logs"]["entries"][0]["error_code"],
            "authentication"
        );
        assert_eq!(
            document["recent_upload_logs"]["entries"][0]["http_status"],
            401
        );
        assert_eq!(
            document["redacted_config"]["providers"][0]["endpoint"],
            "example.test"
        );
        assert_eq!(document["redacted_config"]["upload"]["concurrency"], 3);
        assert_eq!(document["system"]["os"], std::env::consts::OS);
    }

    #[test]
    fn tampered_logs_are_sanitized_before_entering_the_bundle() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(LOG_DIRECTORY)).unwrap();
        fs::write(
            log_path(root.path()),
            r#"{"schema":1,"event":"upload_attempt","stage":"upload","time":"2026-12-12T00:00:00.000Z","version":"0.4.0","surface":"https://leak.test/?token=leak","provider":"https://user:pass@example.test/?token=leak","provider_type":"https://leak.test","endpoint":"example.test/private?token=leak","file":{"size_bytes":1,"content_type":"image/png;token=leak","extension":"secret123"},"attempt":1,"result":"failure","http_status":401,"error_code":"authentication","error_summary":"token=leak","retryable":false,"duration_ms":1}
"#,
        )
        .unwrap();
        let bytes = bundle(root.path(), None, "0.4.0", serde_json::json!([])).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("token=leak") && !text.contains("/private"));
        let document: serde_json::Value = serde_json::from_str(&text).unwrap();
        let entry = &document["recent_upload_logs"]["entries"][0];
        assert_eq!(entry["surface"], "unknown");
        assert_eq!(entry["provider"], "redacted");
        assert_eq!(entry["provider_type"], "unknown");
        assert_eq!(entry["endpoint"], "");
        assert_eq!(entry["file"]["extension"], "");
        assert_eq!(entry["file"]["content_type"], "");
        assert_eq!(
            entry["error_summary"],
            "Authentication failed; check your credentials"
        );
    }

    #[test]
    fn malformed_config_and_caller_failures_cannot_inject_extra_fields() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config.toml");
        fs::write(
            &config,
            "version=1\nallow_plaintext_credentials=true\ndefault_provider='https://user:pass@example.test/?token=leak'\n[upload]\nrename='private/{filename}'\nconflict='https://leak.test'\nmax_size='Bearer leak'\n[providers.'https://user:pass@example.test/?token=leak']\ntype='https://leak.test'\ndesktop_preset='https://leak.test'\nurl='https://user:pass@example.test/private?token=leak'\n",
        )
        .unwrap();
        let bytes = bundle(
            root.path(),
            Some(&config),
            "0.4.0",
            serde_json::json!([{
                "error_code": "authentication",
                "http_status": 401,
                "error": "token=leak",
                "source": "/Users/private/photo.png"
            }]),
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        for secret in [
            "token=leak",
            "/Users/private",
            "private/{filename}",
            "Bearer leak",
        ] {
            assert!(!text.contains(secret), "bundle leaked {secret}");
        }
        let document: serde_json::Value = serde_json::from_str(&text).unwrap();
        let config = &document["redacted_config"];
        assert_eq!(config["default_provider"], "");
        assert_eq!(config["providers"][0]["type"], "unknown");
        assert_eq!(config["providers"][0]["preset"], "unknown");
        assert_eq!(config["providers"][0]["name"], "redacted");
        assert_eq!(config["upload"]["rename"], serde_json::Value::Null);
        assert_eq!(config["upload"]["conflict"], serde_json::Value::Null);
        assert_eq!(config["upload"]["max_size"], serde_json::Value::Null);
        let failure = &document["queue_failures"][0];
        assert_eq!(failure["provider"], "unknown");
        assert_eq!(failure["error_code"], "authentication");
        assert_eq!(failure["http_status"], 401);
        assert_eq!(
            failure["error_summary"],
            "Authentication failed; check your credentials"
        );
        assert!(failure.get("error").is_none() && failure.get("source").is_none());
    }

    #[test]
    fn unsafe_mime_types_endpoints_and_encoded_labels_are_rejected() {
        assert_eq!(safe_content_type("image/../../private/photo.png"), "");
        assert_eq!(safe_content_type("image/AKIAIOSFODNN7EXAMPLE"), "");
        assert_eq!(safe_content_type("image/png"), "image/png");
        assert_eq!(safe_endpoint("user:pass"), "");
        assert_eq!(safe_endpoint("host:99999"), "");
        assert_eq!(safe_endpoint("host:secret"), "");
        assert_eq!(safe_endpoint("[::1]:8080"), "[::1]:8080");
        assert_eq!(safe_endpoint("example.test"), "example.test");
        assert_eq!(
            safe_label("https%3A%2F%2Fuser%3Apass%40example.test%2Fprivate%3Ftoken%3Dleak"),
            "redacted"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_log_directory_is_rejected_without_chmodding_its_target() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        std::fs::set_permissions(target.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink(target.path(), root.path().join(LOG_DIRECTORY)).unwrap();
        assert!(append_at(root.path(), &entry(1)).is_err());
        assert_eq!(
            std::fs::metadata(target.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert!(!target.path().join(LOG_FILENAME).exists());
        assert!(
            read_recent_at(root.path(), MAX_READ_BYTES)
                .entries
                .is_empty()
        );
    }

    #[test]
    fn invalid_config_is_marked_unreadable_without_copying_its_contents() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config.toml");
        fs::write(&config, "broken = 'secret-not-to-export").unwrap();
        let bytes = bundle(root.path(), Some(&config), "0.4.0", serde_json::json!([])).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("secret-not-to-export"));
        let document: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(document["redacted_config"]["present"], true);
        assert_eq!(document["redacted_config"]["readable"], false);
    }
}

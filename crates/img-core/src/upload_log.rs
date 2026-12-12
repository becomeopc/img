use crate::{failure::Failure, provider::Provider, upload::Options};
use img_records::diagnostic_log::{Entry, FileInfo};
use std::{path::Path, time::Duration};

fn surface(options: &Options) -> String {
    if let Some(surface) = options
        .surface
        .as_deref()
        .filter(|surface| !surface.is_empty())
    {
        return surface.to_owned();
    }
    let desktop = std::env::var("IMG_DESKTOP_UPLOAD").as_deref() == Ok("1");
    match options.record_origin.as_deref() {
        Some(origin) if !origin.is_empty() && origin != "cli" => origin.to_owned(),
        _ if desktop => "desktop".into(),
        Some(origin) if !origin.is_empty() => origin.to_owned(),
        _ => "cli".into(),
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

pub struct Attempt<'a> {
    pub provider: &'a Provider,
    pub options: &'a Options,
    pub root: Option<&'a Path>,
    pub name: &'a str,
    pub size: u64,
    pub content_type: &'a str,
    pub attempt: u32,
    pub duration: Duration,
    pub failure: Option<&'a Failure>,
    pub reused: bool,
}

pub fn attempt(request: Attempt<'_>) {
    let Attempt {
        provider,
        options,
        root,
        name,
        size,
        content_type,
        attempt,
        duration,
        failure,
        reused,
    } = request;
    let entry = Entry {
        schema: img_records::diagnostic_log::SCHEMA,
        event: "upload_attempt".into(),
        stage: "upload".into(),
        time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        version: env!("CARGO_PKG_VERSION").into(),
        surface: surface(options),
        provider: provider.name.clone(),
        provider_type: provider.kind().into(),
        endpoint: provider.diagnostic_endpoint(),
        file: FileInfo {
            size_bytes: size,
            content_type: content_type.into(),
            extension: extension(name),
        },
        attempt,
        result: if failure.is_some() {
            "failure".into()
        } else if reused {
            "reused".into()
        } else {
            "success".into()
        },
        http_status: failure.and_then(|failure| failure.http_status),
        error_code: failure.map(|failure| failure.code.as_str().into()),
        error_summary: failure.map(|failure| failure.message().into()),
        retryable: failure.map(|failure| failure.retryable),
        duration_ms: duration.as_millis().min(u64::MAX as u128) as u64,
    };
    let _ = match root {
        Some(root) => img_records::diagnostic_log::append_at(root, &entry),
        None => img_records::diagnostic_log::append(&entry),
    };
}

pub fn begin(
    provider: &Provider,
    options: &Options,
    name: &str,
    size: u64,
    content_type: &str,
    attempt: u32,
) {
    let entry = Entry {
        schema: img_records::diagnostic_log::SCHEMA,
        event: "upload_attempt".into(),
        stage: "upload".into(),
        time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        version: env!("CARGO_PKG_VERSION").into(),
        surface: surface(options),
        provider: provider.name.clone(),
        provider_type: provider.kind().into(),
        endpoint: provider.diagnostic_endpoint(),
        file: FileInfo {
            size_bytes: size,
            content_type: content_type.into(),
            extension: extension(name),
        },
        attempt,
        result: "started".into(),
        http_status: None,
        error_code: None,
        error_summary: None,
        retryable: None,
        duration_ms: 0,
    };
    let _ = img_records::diagnostic_log::append(&entry);
}

fn source_size(source: &str) -> u64 {
    std::fs::metadata(source)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

pub fn prepare_failure(source: &str, provider: &Provider, options: &Options, failure: &Failure) {
    let name = Path::new(source)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(source);
    let entry = Entry {
        schema: img_records::diagnostic_log::SCHEMA,
        event: "upload_attempt".into(),
        stage: "prepare".into(),
        time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        version: env!("CARGO_PKG_VERSION").into(),
        surface: surface(options),
        provider: provider.name.clone(),
        provider_type: provider.kind().into(),
        endpoint: provider.diagnostic_endpoint(),
        file: FileInfo {
            size_bytes: source_size(source),
            content_type: String::new(),
            extension: extension(name),
        },
        attempt: 0,
        result: "failure".into(),
        http_status: failure.http_status,
        error_code: Some(failure.code.as_str().into()),
        error_summary: Some(failure.message().into()),
        retryable: Some(failure.retryable),
        duration_ms: 0,
    };
    let _ = img_records::diagnostic_log::append(&entry);
}

pub fn serve_error(provider: &Provider, options: &Options, failure: &Failure) {
    let entry = Entry {
        schema: img_records::diagnostic_log::SCHEMA,
        event: "serve_error".into(),
        stage: "serve".into(),
        time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        version: env!("CARGO_PKG_VERSION").into(),
        surface: surface(options),
        provider: provider.name.clone(),
        provider_type: provider.kind().into(),
        endpoint: provider.diagnostic_endpoint(),
        file: FileInfo {
            size_bytes: 0,
            content_type: String::new(),
            extension: String::new(),
        },
        attempt: 0,
        result: "failure".into(),
        http_status: failure.http_status,
        error_code: Some(failure.code.as_str().into()),
        error_summary: Some(failure.message().into()),
        retryable: Some(failure.retryable),
        duration_ms: 0,
    };
    let _ = img_records::diagnostic_log::append(&entry);
}

pub fn startup_failure(target: &str, failure: &Failure) {
    let entry = Entry {
        schema: img_records::diagnostic_log::SCHEMA,
        event: "serve_startup".into(),
        stage: "startup".into(),
        time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        version: env!("CARGO_PKG_VERSION").into(),
        surface: "cli".into(),
        provider: target.into(),
        provider_type: String::new(),
        endpoint: String::new(),
        file: FileInfo {
            size_bytes: 0,
            content_type: String::new(),
            extension: String::new(),
        },
        attempt: 0,
        result: "failure".into(),
        http_status: failure.http_status,
        error_code: Some(failure.code.as_str().into()),
        error_summary: Some(failure.message().into()),
        retryable: Some(failure.retryable),
        duration_ms: 0,
    };
    let _ = img_records::diagnostic_log::append(&entry);
}

pub fn setup_failure(target: &str, failure: &Failure) {
    let entry = Entry {
        schema: img_records::diagnostic_log::SCHEMA,
        event: "upload_attempt".into(),
        stage: "prepare".into(),
        time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        version: env!("CARGO_PKG_VERSION").into(),
        surface: if std::env::var("IMG_DESKTOP_UPLOAD").as_deref() == Ok("1") {
            "desktop".into()
        } else {
            "cli".into()
        },
        provider: target.into(),
        provider_type: String::new(),
        endpoint: String::new(),
        file: FileInfo {
            size_bytes: 0,
            content_type: String::new(),
            extension: String::new(),
        },
        attempt: 0,
        result: "failure".into(),
        http_status: failure.http_status,
        error_code: Some(failure.code.as_str().into()),
        error_summary: Some(failure.message().into()),
        retryable: Some(failure.retryable),
        duration_ms: 0,
    };
    let _ = img_records::diagnostic_log::append(&entry);
}

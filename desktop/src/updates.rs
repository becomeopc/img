use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_PAGE: &str = "https://becomeopc.com/img";
const RELEASE_API: &str = "https://becomeopc.com/api/v1/releases/public/products/img/latest";
const DOWNLOAD_PREFIX: &str = "https://becomeopc.com/dl/img/latest/";
const CDN_PREFIX: &str = "https://downloads.becomeopc.com/img/";
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

#[derive(Clone)]
pub struct Update {
    pub version: String,
    pub page: String,
    pub asset: String,
    pub size: u64,
    sha256: String,
    url: String,
}

#[derive(Deserialize)]
struct LatestRelease {
    release: Release,
    artifacts: Vec<Artifact>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
}

#[derive(Deserialize)]
struct Artifact {
    filename: String,
    role: String,
    size_bytes: u64,
    sha256: String,
    cdn_url: String,
    download_url: String,
}

fn architecture() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    }
}

fn asset_name(version: &str, os: &str, arch: &str) -> String {
    let extension = match os {
        "windows" => "exe",
        "linux" => "deb",
        _ => "dmg",
    };
    format!("img-desktop_{version}_{os}_{arch}.{extension}")
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_cdn_url(value: &str, asset: &str) -> bool {
    value.starts_with(CDN_PREFIX)
        && value.ends_with(&format!("/{asset}"))
        && !value.contains('?')
        && !value.contains('#')
}

fn select_release(bytes: &[u8], current: &str, os: &str, arch: &str) -> Result<Option<Update>> {
    let latest: LatestRelease =
        serde_json::from_slice(bytes).context("更新服务返回了无法读取的信息")?;
    let current = Version::parse(current)?;
    let version = Version::parse(&latest.release.version).context("更新服务返回了无效版本")?;
    if version <= current || !version.pre.is_empty() {
        return Ok(None);
    }
    let version_text = version.to_string();
    let asset = asset_name(&version_text, os, arch);
    let expected_download = format!("{DOWNLOAD_PREFIX}{asset}");
    let Some(artifact) = latest.artifacts.iter().find(|artifact| {
        artifact.filename == asset
            && artifact.role == "binary"
            && artifact.size_bytes > 0
            && artifact.size_bytes <= MAX_DOWNLOAD
            && valid_sha256(&artifact.sha256)
            && artifact.download_url == expected_download
            && valid_cdn_url(&artifact.cdn_url, &asset)
    }) else {
        return Ok(None);
    };
    Ok(Some(Update {
        version: version_text,
        page: RELEASES_PAGE.to_string(),
        asset,
        size: artifact.size_bytes,
        sha256: artifact.sha256.clone(),
        url: artifact.cdn_url.clone(),
    }))
}

fn curl(url: &str, timeout: &str) -> Command {
    let mut command = Command::new(if cfg!(windows) {
        "curl.exe"
    } else {
        "/usr/bin/curl"
    });
    command.args([
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "15",
        "--max-time",
        timeout,
        "--user-agent",
        concat!("img-desktop/", env!("CARGO_PKG_VERSION")),
        url,
    ]);
    command
}

pub fn check() -> Result<Option<Update>> {
    let mut command = curl(RELEASE_API, "30");
    command.args(["--max-filesize", "2097152"]);
    let result = crate::engine::run(command, &crate::engine::Control::default())?;
    ensure!(result.success, "暂时无法检查更新，请稍后重试或查看版本页面");
    select_release(
        &result.stdout,
        CURRENT_VERSION,
        crate::platform::os(),
        architecture(),
    )
}

fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    ensure!(valid_sha256(expected), "更新校验信息无效");
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    ensure!(
        format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected),
        "安装包校验失败，下载文件已丢弃"
    );
    Ok(())
}

pub fn download(update: &Update, root: &Path) -> Result<PathBuf> {
    ensure!(
        update.size > 0 && update.size <= MAX_DOWNLOAD && !update.asset.is_empty(),
        "请从版本页面下载安装包"
    );
    ensure!(
        valid_cdn_url(&update.url, &update.asset) && valid_sha256(&update.sha256),
        "更新信息无效"
    );
    let directory = root.join("updates");
    std::fs::create_dir_all(&directory)?;
    let file = tempfile::NamedTempFile::new_in(&directory)?;
    let mut command = curl(&update.url, "600");
    command
        .arg("--max-filesize")
        .arg(update.size.to_string())
        .arg("--output")
        .arg(file.path());
    let result = crate::engine::run(command, &crate::engine::Control::default())?;
    ensure!(
        result.success && file.as_file().metadata()?.len() == update.size,
        "安装包下载未完成，请重试"
    );
    verify_sha256(file.path(), &update.sha256)?;
    // Release builds pin the publishing team. A matching checksum alone is not
    // an authorization to replace or execute application code.
    if let Some(team) = option_env!("IMG_SIGNING_TEAM") {
        ensure!(
            team.len() == 10 && team.bytes().all(|b| b.is_ascii_alphanumeric()),
            "更新签名配置无效"
        );
        let requirement =
            format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\"");
        let status = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", "-R", &requirement])
            .arg(file.path())
            .output()?;
        ensure!(status.status.success(), "安装包签名不属于此应用的发布者");
    }
    let destination = directory.join(&update.asset);
    file.persist(&destination).map_err(|e| e.error)?;
    Ok(destination)
}

pub fn save_check_time(root: &Path) {
    if let Ok(mut file) = tempfile::NamedTempFile::new_in(root) {
        let _ = write!(file, "{}", crate::model::now());
        let _ = file.persist(root.join("last-update-check"));
    }
}
pub fn due(root: &Path) -> bool {
    let last = std::fs::read_to_string(root.join("last-update-check"))
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    crate::model::now().saturating_sub(last) >= 86400
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(version: &str, os: &str, arch: &str) -> serde_json::Value {
        let name = asset_name(version, os, arch);
        serde_json::json!({
            "filename": name,
            "role": "binary",
            "size_bytes": 100,
            "sha256": "a".repeat(64),
            "cdn_url": format!("https://downloads.becomeopc.com/img/v{version}/{name}"),
            "download_url": format!("https://becomeopc.com/dl/img/latest/{name}")
        })
    }

    fn release(version: &str, artifacts: Vec<serde_json::Value>) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "release": {"version": version},
            "artifacts": artifacts
        }))
        .unwrap()
    }

    #[test]
    fn selects_only_newer_stable_platform_assets_for_this_device() {
        for (os, arch) in [
            ("macos", "arm64"),
            ("macos", "x86_64"),
            ("windows", "x86_64"),
            ("linux", "x86_64"),
        ] {
            let bytes = release("0.5.0", vec![artifact("0.5.0", os, arch)]);
            let update = select_release(&bytes, "0.4.1", os, arch).unwrap().unwrap();
            assert_eq!(update.version, "0.5.0");
            assert_eq!(update.asset, asset_name("0.5.0", os, arch));
            assert_eq!(
                update.url,
                format!(
                    "https://downloads.becomeopc.com/img/v0.5.0/{}",
                    asset_name("0.5.0", os, arch)
                )
            );
        }
        let mut alternate_path = artifact("0.5.0", "macos", "arm64");
        alternate_path["cdn_url"] = format!(
            "https://downloads.becomeopc.com/img/0.5.0/{}",
            asset_name("0.5.0", "macos", "arm64")
        )
        .into();
        assert!(
            select_release(
                &release("0.5.0", vec![alternate_path]),
                "0.4.1",
                "macos",
                "arm64"
            )
            .unwrap()
            .is_some()
        );
        let bytes = release("0.5.0", vec![artifact("0.5.0", "macos", "arm64")]);
        assert!(
            select_release(&bytes, "0.5.0", "macos", "arm64")
                .unwrap()
                .is_none()
        );
        assert!(
            select_release(&bytes, "0.4.1", "macos", "x86_64")
                .unwrap()
                .is_none()
        );
        let prerelease = release(
            "0.6.0-beta.1",
            vec![artifact("0.6.0-beta.1", "macos", "arm64")],
        );
        assert!(
            select_release(&prerelease, "0.5.0", "macos", "arm64")
                .unwrap()
                .is_none()
        );
        let older = release("0.4.0", vec![artifact("0.4.0", "macos", "arm64")]);
        assert!(
            select_release(&older, "0.4.1", "macos", "arm64")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_assets_outside_the_platform_origins() {
        let cases = [
            (
                "download_url",
                "https://github.com/becomeopc/img/releases/download/desktop-v0.5.0/img-desktop_0.5.0_macos_arm64.dmg",
            ),
            (
                "download_url",
                "https://becomeopc.com.evil.test/dl/img/latest/img-desktop_0.5.0_macos_arm64.dmg",
            ),
            (
                "download_url",
                "https://becomeopc.com/dl/img/latest/other.dmg",
            ),
            (
                "download_url",
                "https://becomeopc.com/dl/img/latest/img-desktop_0.5.0_macos_arm64.dmg?download=1",
            ),
            (
                "cdn_url",
                "https://github.com/becomeopc/img/releases/download/desktop-v0.5.0/img-desktop_0.5.0_macos_arm64.dmg",
            ),
            (
                "cdn_url",
                "https://downloads.becomeopc.com.evil.test/img/v0.5.0/img-desktop_0.5.0_macos_arm64.dmg",
            ),
            (
                "cdn_url",
                "http://downloads.becomeopc.com/img/v0.5.0/img-desktop_0.5.0_macos_arm64.dmg",
            ),
            (
                "cdn_url",
                "https://user@downloads.becomeopc.com/img/v0.5.0/img-desktop_0.5.0_macos_arm64.dmg",
            ),
        ];
        for (field, value) in cases {
            let mut item = artifact("0.5.0", "macos", "arm64");
            item[field] = value.into();
            let bytes = release("0.5.0", vec![item]);
            assert!(
                select_release(&bytes, "0.4.1", "macos", "arm64")
                    .unwrap()
                    .is_none(),
                "{field}={value}"
            );
        }
    }

    #[test]
    fn rejects_incomplete_or_invalid_platform_metadata() {
        let mut pointer = artifact("0.5.0", "macos", "arm64");
        pointer["role"] = "pointer".into();
        assert!(
            select_release(&release("0.5.0", vec![pointer]), "0.4.1", "macos", "arm64")
                .unwrap()
                .is_none()
        );

        for digest in [String::new(), "a".repeat(63), "g".repeat(64)] {
            let mut item = artifact("0.5.0", "macos", "arm64");
            item["sha256"] = digest.into();
            assert!(
                select_release(&release("0.5.0", vec![item]), "0.4.1", "macos", "arm64")
                    .unwrap()
                    .is_none()
            );
        }
        for size in [0, MAX_DOWNLOAD + 1] {
            let mut item = artifact("0.5.0", "macos", "arm64");
            item["size_bytes"] = size.into();
            assert!(
                select_release(&release("0.5.0", vec![item]), "0.4.1", "macos", "arm64")
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            select_release(&release("0.5.0", vec![]), "0.4.1", "macos", "arm64")
                .unwrap()
                .is_none()
        );
        assert!(select_release(b"not json", "0.4.1", "macos", "arm64").is_err());
    }

    #[test]
    fn rejects_modified_downloads() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"installer").unwrap();
        let digest = format!("{:x}", Sha256::digest(b"installer"));
        assert!(verify_sha256(file.path(), &digest).is_ok());
        assert!(verify_sha256(file.path(), &format!("{:x}", Sha256::digest(b"other"))).is_err());
        file.write_all(b"modified").unwrap();
        assert!(verify_sha256(file.path(), &digest).is_err());
    }
}

/// Decode only the CLI's structured result; never display arbitrary subprocess output.
pub fn cli_install_notice(success: bool, bytes: &[u8]) -> (String, bool) {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return (
            "无法确认终端命令是否添加成功，请重新安装应用后重试。".into(),
            true,
        );
    };
    if success
        && value["success"] == true
        && let Some(path) = value["path"].as_str()
    {
        return (
            if value["on_path"] == true {
                crate::i18n::text(format!(
                    "终端命令已添加：{}。可在终端运行 img --help。",
                    path
                ))
                .to_string()
            } else {
                crate::i18n::text(format!("终端命令已添加：{}。若终端提示找不到 img，请将所在目录加入 PATH 后重新打开终端。", path)).to_string()
            },
            false,
        );
    }
    (match value["code"].as_str() {
        Some("already_exists") => "目标位置已有其他 img 命令，未覆盖。可继续使用已有版本，或运行内置 CLI 的 install-cli --dir 指定其他目录。",
        Some("io") => "无法写入终端命令目录，请检查目录权限和磁盘空间后重试。",
        _ => "无法确认终端命令是否添加成功，请重新安装应用后重试。",
    }.into(), true)
}

#[cfg(test)]
mod cli_notice_tests {
    use super::*;
    #[test]
    fn installation_feedback_distinguishes_path_conflict_and_invalid_output() {
        let (message, error) = cli_install_notice(
            true,
            br#"{"success":true,"path":"/tmp/bin/img","on_path":false}"#,
        );
        assert!(!error);
        assert!(message.contains("PATH"));
        let (message, error) =
            cli_install_notice(false, br#"{"success":false,"code":"already_exists"}"#);
        assert!(error);
        assert!(message.contains("未覆盖"));
        assert!(cli_install_notice(true, b"unstructured output").1);
        assert!(cli_install_notice(false, br#"{"success":true,"path":"/tmp/img"}"#).1);
    }
}

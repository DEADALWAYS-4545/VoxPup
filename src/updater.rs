use crate::config::UpdateChannel;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const REPO_OWNER: &str = "DEADALWAYS-4545";
pub const REPO_NAME: &str = "VoxPup";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub prerelease: bool,
    pub download_url: String,
    pub html_url: String,
    pub asset_name: String,
    pub release_notes: String,
    pub expected_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

fn parse_semver(input: &str) -> Option<SemVer> {
    let trimmed = input.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let without_build = stripped.split('+').next().unwrap_or(stripped);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p)),
        Some((c, _)) => (c, None),
        None => (without_build, None),
    };

    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    let prerelease = pre.map(|p| p.split('.').map(|s| s.to_string()).collect());
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn compare_semver(a: &SemVer, b: &SemVer) -> Ordering {
    match a
        .major
        .cmp(&b.major)
        .then_with(|| a.minor.cmp(&b.minor))
        .then_with(|| a.patch.cmp(&b.patch))
    {
        Ordering::Equal => match (&a.prerelease, &b.prerelease) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(pa), Some(pb)) => {
                for (sa, sb) in pa.iter().zip(pb.iter()) {
                    let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                        (Ok(na), Ok(nb)) => na.cmp(&nb),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        (Err(_), Err(_)) => sa.cmp(sb),
                    };
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
                pa.len().cmp(&pb.len())
            }
        },
        other => other,
    }
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(cand), Some(curr)) => compare_semver(&cand, &curr) == Ordering::Greater,
        _ => false,
    }
}

pub fn extract_sha256_from_notes(notes: &str) -> Option<String> {
    for line in notes.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("sha256") && !lower.contains("sha-256") {
            continue;
        }
        for token in line.split(|c: char| !c.is_ascii_hexdigit()) {
            if token.len() == 64 {
                return Some(token.to_ascii_lowercase());
            }
        }
    }
    None
}

/// Returns release notes suitable for display in the UI with raw SHA-256 lines stripped.
pub fn format_notes_for_display(notes: &str) -> String {
    let mut kept = Vec::new();
    for line in notes.lines() {
        let lower = line.to_ascii_lowercase();
        let is_sha_line = (lower.contains("sha256") || lower.contains("sha-256"))
            && line
                .split(|c: char| !c.is_ascii_hexdigit())
                .any(|t| t.len() == 64);
        if !is_sha_line {
            kept.push(line.trim_end());
        }
    }
    kept.join("\n").trim().to_string()
}

pub fn compute_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid expected SHA-256 digest format".to_string());
    }
    let actual = compute_sha256(bytes);
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "SHA-256 mismatch (expected {expected}, got {actual})"
        ))
    }
}

fn select_asset(assets: &[GhAsset]) -> Option<&GhAsset> {
    let exe_assets: Vec<&GhAsset> = assets
        .iter()
        .filter(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(".exe") && a.browser_download_url.starts_with("https://")
        })
        .collect();

    exe_assets
        .iter()
        .copied()
        .find(|a| a.name.to_ascii_lowercase().contains("setup"))
        .or_else(|| exe_assets.first().copied())
}

fn select_best_release(releases: &[GhRelease], channel: UpdateChannel) -> Option<UpdateInfo> {
    let allow_prerelease = channel == UpdateChannel::Beta;
    let mut best: Option<(SemVer, UpdateInfo)> = None;

    for rel in releases {
        if rel.draft {
            continue;
        }
        if rel.prerelease && !allow_prerelease {
            continue;
        }
        let Some(semver) = parse_semver(&rel.tag_name) else {
            continue;
        };
        let Some(asset) = select_asset(&rel.assets) else {
            continue;
        };
        let notes = rel.body.clone().unwrap_or_default();
        let expected_sha256 = extract_sha256_from_notes(&notes);
        let version = rel
            .tag_name
            .trim()
            .strip_prefix('v')
            .or_else(|| rel.tag_name.trim().strip_prefix('V'))
            .unwrap_or(rel.tag_name.trim())
            .to_string();

        let html_url = if rel.html_url.starts_with("https://") {
            rel.html_url.clone()
        } else {
            format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases")
        };

        let info = UpdateInfo {
            version,
            prerelease: rel.prerelease,
            download_url: asset.browser_download_url.clone(),
            html_url,
            asset_name: asset.name.clone(),
            release_notes: notes,
            expected_sha256,
        };

        match &best {
            Some((best_ver, _)) if compare_semver(&semver, best_ver) != Ordering::Greater => {}
            _ => best = Some((semver, info)),
        }
    }

    best.map(|(_, info)| info)
}

pub fn update_log_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("VoxPup").join("update.log");
    }
    std::env::temp_dir().join("voxpup-update.log")
}

fn utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Simple ISO-like UTC format using Howard Hinnant's civil-from-days algorithm.
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

pub fn log_event(stage: &str, message: &str) {
    let path = update_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{}] [{}] {}", utc_timestamp(), stage, message);
    }
}

fn new_hidden_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn fetch_json_https(url: &str) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err("Refusing non-HTTPS update URL".to_string());
    }
    let ua = format!("VoxPup/{CURRENT_VERSION}");
    let output = new_hidden_command("curl.exe")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "20",
            "-H",
            "Accept: application/json",
            "-A",
            &ua,
            url,
        ])
        .output()
        .map_err(|e| format!("Failed to launch curl.exe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Update check request failed ({}): {}",
            output.status,
            stderr.trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|e| format!("Invalid UTF-8 response: {e}"))
}

fn download_bytes_https(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("Refusing non-HTTPS download URL".to_string());
    }
    let ua = format!("VoxPup/{CURRENT_VERSION}");
    let tmp_path = std::env::temp_dir().join(format!("voxpup-dl-{}.tmp", std::process::id()));
    let tmp_str = tmp_path.to_string_lossy().into_owned();

    let output = new_hidden_command("curl.exe")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "180",
            "-A",
            &ua,
            "-o",
            &tmp_str,
            url,
        ])
        .output()
        .map_err(|e| format!("Failed to launch curl.exe: {e}"))?;

    if !output.status.success() {
        let _ = fs::remove_file(&tmp_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Download failed ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let bytes = fs::read(&tmp_path).map_err(|e| format!("Failed to read downloaded file: {e}"));
    let _ = fs::remove_file(&tmp_path);
    bytes
}

pub fn check_for_updates(channel: UpdateChannel) -> Result<Option<UpdateInfo>, String> {
    let url = match channel {
        UpdateChannel::Stable => {
            format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest")
        }
        UpdateChannel::Beta => {
            format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases?per_page=20")
        }
    };
    log_event(
        "CHECK",
        &format!(
            "Checking {} channel (current v{CURRENT_VERSION}) -> {url}",
            channel.label()
        ),
    );

    let body = fetch_json_https(&url).map_err(|e| {
        log_event("CHECK", &format!("Error: {e}"));
        e
    })?;

    let releases: Vec<GhRelease> = match channel {
        UpdateChannel::Stable => {
            let single: GhRelease = serde_json::from_str(&body)
                .map_err(|e| format!("Failed to parse release JSON: {e}"))?;
            vec![single]
        }
        UpdateChannel::Beta => serde_json::from_str(&body)
            .map_err(|e| format!("Failed to parse releases JSON: {e}"))?,
    };

    let Some(candidate) = select_best_release(&releases, channel) else {
        log_event("CHECK", "No matching release with installer asset found");
        return Ok(None);
    };

    if is_newer_version(&candidate.version, CURRENT_VERSION) {
        log_event(
            "CHECK",
            &format!(
                "Update available: v{} ({})",
                candidate.version,
                if candidate.prerelease { "Beta" } else { "Stable" }
            ),
        );
        Ok(Some(candidate))
    } else {
        log_event(
            "CHECK",
            &format!(
                "Already up to date (latest v{}, current v{CURRENT_VERSION})",
                candidate.version
            ),
        );
        Ok(None)
    }
}

pub fn download_and_verify(info: &UpdateInfo) -> Result<PathBuf, String> {
    log_event(
        "DOWNLOAD",
        &format!("Downloading {} from {}", info.asset_name, info.download_url),
    );
    let bytes = download_bytes_https(&info.download_url).map_err(|e| {
        log_event("DOWNLOAD", &format!("Error: {e}"));
        e
    })?;

    if let Some(ref expected) = info.expected_sha256 {
        log_event("VERIFY", &format!("Verifying SHA-256 against {expected}"));
        verify_sha256(&bytes, expected).map_err(|e| {
            log_event("VERIFY", &format!("Error: {e}"));
            e
        })?;
        log_event("VERIFY", "SHA-256 verified OK");
    } else {
        log_event("VERIFY", "No SHA-256 digest present in release notes");
    }

    let safe_name = info
        .asset_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let target = std::env::temp_dir().join(format!("voxpup-update-{safe_name}"));
    fs::write(&target, &bytes).map_err(|e| {
        let msg = format!("Failed to save downloaded update: {e}");
        log_event("DOWNLOAD", &msg);
        msg
    })?;
    log_event(
        "DOWNLOAD",
        &format!("Saved {} bytes to {}", bytes.len(), target.display()),
    );
    Ok(target)
}

fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub fn launch_apply_and_exit(info: &UpdateInfo, installer_path: &Path) -> Result<(), String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Failed to locate current exe: {e}"))?;
    let pid = std::process::id();
    let log_path = update_log_path();
    let lower_asset = info.asset_name.to_ascii_lowercase();
    let is_installer = lower_asset.contains("setup") || lower_asset.contains("installer");

    let script_path = std::env::temp_dir().join("voxpup_apply_update.ps1");
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$logPath = {log_q}
function Write-Log([string]$msg) {{
    try {{
        $dir = Split-Path -Parent $logPath
        if ($dir -and -not (Test-Path $dir)) {{ New-Item -ItemType Directory -Path $dir -Force | Out-Null }}
        $ts = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        Add-Content -Path $logPath -Value "[$ts] [APPLY] $msg" -Encoding UTF8
    }} catch {{}}
}}

$targetPid = {pid}
$installer = {inst_q}
$currentExe = {exe_q}
$isInstaller = {is_inst}

try {{
    Write-Log "Waiting for PID $targetPid to exit..."
    $proc = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
    if ($proc) {{
        $null = $proc.WaitForExit(20000)
    }}
    Start-Sleep -Milliseconds 300

    if ($isInstaller) {{
        $lowerExe = $currentExe.ToLowerInvariant()
        $needsAdmin = $lowerExe.Contains('\program files\') -or $lowerExe.Contains('\program files (x86)\')
        $argsList = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', '/CLOSEAPPLICATIONS', '/APPUPDATE=1')
        Write-Log "Launching silent installer (admin=$needsAdmin): $installer"
        if ($needsAdmin) {{
            $p = Start-Process -FilePath $installer -ArgumentList $argsList -Verb RunAs -PassThru -Wait
        }} else {{
            $p = Start-Process -FilePath $installer -ArgumentList $argsList -PassThru -Wait
        }}
        if ($p.ExitCode -ne 0) {{
            throw "Installer exited with code $($p.ExitCode)"
        }}
        Write-Log "Installer finished successfully."
    }} else {{
        $backup = "$currentExe.old"
        if (Test-Path $backup) {{ Remove-Item -Path $backup -Force -ErrorAction SilentlyContinue }}
        Write-Log "Replacing portable executable: $currentExe"
        Move-Item -Path $currentExe -Destination $backup -Force
        Move-Item -Path $installer -Destination $currentExe -Force
        Start-Process -FilePath $currentExe
        Write-Log "Portable update applied and relaunched."
    }}
}} catch {{
    $errMsg = $_.Exception.Message
    Write-Log "ERROR: $errMsg"
    try {{
        Add-Type -AssemblyName System.Windows.Forms
        [System.Windows.Forms.MessageBox]::Show(
            "VoxPup failed to apply the update:`n`n$errMsg`n`nSee update log at:`n$logPath",
            "VoxPup Update Error",
            [System.Windows.Forms.MessageBoxButtons]::OK,
            [System.Windows.Forms.MessageBoxIcon]::Error
        ) | Out-Null
    }} catch {{}}
}} finally {{
    try {{ Remove-Item -Path $PSCommandPath -Force -ErrorAction SilentlyContinue }} catch {{}}
}}
"#,
        log_q = ps_single_quote(&log_path.to_string_lossy()),
        pid = pid,
        inst_q = ps_single_quote(&installer_path.to_string_lossy()),
        exe_q = ps_single_quote(&current_exe.to_string_lossy()),
        is_inst = if is_installer { "$true" } else { "$false" },
    );

    fs::write(&script_path, script)
        .map_err(|e| format!("Failed to write update helper script: {e}"))?;

    log_event(
        "APPLY",
        &format!(
            "Spawning detached helper {} for v{}",
            script_path.display(),
            info.version
        ),
    );

    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-File",
        &script_path.to_string_lossy(),
    ]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.spawn()
        .map_err(|e| format!("Failed to launch update helper: {e}"))?;

    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_cases() {
        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("v0.2.0", "0.1.0"));
        assert!(is_newer_version("0.1.1-beta.2", "0.1.1-beta.1"));
        assert!(is_newer_version("0.1.1-beta.10", "0.1.1-beta.2"));
        assert!(is_newer_version("0.1.1", "0.1.1-beta.99"));
        assert!(!is_newer_version("0.1.1-beta.99", "0.1.1"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.0.9", "0.1.0"));
        assert!(is_newer_version("1.0.0+build.123", "0.9.9"));
    }

    #[test]
    fn sha256_verify_cases() {
        let data = b"voxpup-update-payload";
        let expected = compute_sha256(data);
        assert!(verify_sha256(data, &expected).is_ok());
        assert!(verify_sha256(data, &expected.to_ascii_uppercase()).is_ok());
        assert!(verify_sha256(b"tampered", &expected).is_err());
        assert!(verify_sha256(data, "not-a-hash").is_err());
    }

    #[test]
    fn extract_and_strip_sha256_from_notes() {
        let hash = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
        let notes = format!("## What's new\n- Faster GIF loading\n\nSHA256: {hash}\n");
        assert_eq!(extract_sha256_from_notes(&notes).as_deref(), Some(hash));
        assert_eq!(
            format_notes_for_display(&notes),
            "## What's new\n- Faster GIF loading"
        );
    }

    #[test]
    fn release_selection_respects_channel_and_setup_asset() {
        let releases = vec![
            GhRelease {
                tag_name: "v0.2.0-beta.2".into(),
                draft: false,
                prerelease: true,
                body: Some("Beta notes".into()),
                html_url: "https://github.com/DEADALWAYS-4545/VoxPup/releases/tag/v0.2.0-beta.2"
                    .into(),
                assets: vec![GhAsset {
                    name: "VoxPup-Setup-0.2.0-beta.2.exe".into(),
                    browser_download_url:
                        "https://github.com/DEADALWAYS-4545/VoxPup/releases/download/v0.2.0-beta.2/VoxPup-Setup-0.2.0-beta.2.exe"
                            .into(),
                }],
            },
            GhRelease {
                tag_name: "v0.1.5".into(),
                draft: false,
                prerelease: false,
                body: Some("Stable notes".into()),
                html_url: "https://github.com/DEADALWAYS-4545/VoxPup/releases/tag/v0.1.5".into(),
                assets: vec![
                    GhAsset {
                        name: "VoxPup.exe".into(),
                        browser_download_url:
                            "https://github.com/DEADALWAYS-4545/VoxPup/releases/download/v0.1.5/VoxPup.exe"
                                .into(),
                    },
                    GhAsset {
                        name: "VoxPup-Setup-0.1.5.exe".into(),
                        browser_download_url:
                            "https://github.com/DEADALWAYS-4545/VoxPup/releases/download/v0.1.5/VoxPup-Setup-0.1.5.exe"
                                .into(),
                    },
                ],
            },
            GhRelease {
                tag_name: "v0.3.0".into(),
                draft: true,
                prerelease: false,
                body: None,
                html_url: "https://github.com/DEADALWAYS-4545/VoxPup/releases/tag/v0.3.0".into(),
                assets: vec![GhAsset {
                    name: "VoxPup-Setup-0.3.0.exe".into(),
                    browser_download_url:
                        "https://github.com/DEADALWAYS-4545/VoxPup/releases/download/v0.3.0/VoxPup-Setup-0.3.0.exe"
                            .into(),
                }],
            },
        ];

        let stable = select_best_release(&releases, UpdateChannel::Stable).unwrap();
        assert_eq!(stable.version, "0.1.5");
        assert_eq!(stable.asset_name, "VoxPup-Setup-0.1.5.exe");

        let beta = select_best_release(&releases, UpdateChannel::Beta).unwrap();
        assert_eq!(beta.version, "0.2.0-beta.2");
        assert!(beta.prerelease);
    }
}

//! updater.rs - one-click self update from GitHub Releases.
//!
//! How it works (so you can explain it):
//!   1. Ask GitHub for the newest release of the repo:   GET /repos/<owner>/<repo>/releases/latest
//!   2. Find the file for this OS (e.g. dota-coach-windows-x64.exe) and its checksum file (<name>.sha256)
//!   3. Download both. If the SHA-256 of the download does not match the checksum, stop. Nothing is changed.
//!   4. Swap the exe: rename the running one to *.old (Windows allows renaming a running exe), write the new
//!      one in its place, start it, and exit. The new copy deletes the *.old file on startup.
//! The repo is the only trusted place. It is fixed when the app starts (--update-repo for forks), never from the browser,
//! the connection must be https, and the files must live under that repo's own /releases/download/ address.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::time::Duration;

pub const DEFAULT_REPO: &str = "damaso1123/dota-coach";

/// The exe's own path, captured once at startup. After we rename the running file during an update,
/// `current_exe()` can start returning the *renamed* path (on Linux/macOS), so we must not ask again later.
static EXE_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn remember_exe_path() {
    if let Ok(p) = std::env::current_exe() {
        let _ = EXE_PATH.set(p);
    }
}

fn exe_path() -> Result<std::path::PathBuf, String> {
    EXE_PATH.get().cloned().ok_or_else(|| "unknown exe path".to_string())
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// "owner/name" with only the characters GitHub allows. Anything else could smuggle a different address into the URL.
pub fn valid_repo(s: &str) -> bool {
    let ok = |p: &str| !p.is_empty() && p.len() <= 100 && !p.starts_with('.') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.');
    let mut parts = s.split('/');
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if ok(a) && ok(b))
}

/// Only plain x.y.z version numbers are accepted from a release tag.
pub fn valid_version(v: &str) -> bool {
    let p: Vec<&str> = v.split('.').collect();
    p.len() == 3 && p.iter().all(|x| !x.is_empty() && x.len() <= 6 && x.bytes().all(|b| b.is_ascii_digit()))
}

fn valid_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Test mode: GITHUB_API_BASE points the updater at a fake local server (plain http, any file address).
fn test_api() -> Option<String> {
    std::env::var("GITHUB_API_BASE").ok().filter(|s| !s.is_empty())
}

/// A download must come from this repo's own release files on github.com.
fn download_url_ok(url: &str, repo: &str) -> bool {
    test_api().is_some() || url.to_ascii_lowercase().starts_with(&format!("https://github.com/{}/releases/download/", repo.to_ascii_lowercase()))
}

fn asset_suffix() -> &'static str {
    if cfg!(windows) {
        "windows-x64.exe"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux-x64"
    }
}

/// 2.10.1 > 2.9.0 : compare numbers, not text
fn newer(a: &str, b: &str) -> bool {
    let nums = |s: &str| -> Vec<u64> { s.trim_start_matches('v').split('.').map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)).collect() };
    let (x, y) = (nums(a), nums(b));
    for i in 0..3 {
        let (p, q) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if p != q {
            return p > q;
        }
    }
    false
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(60)).https_only(test_api().is_none()).user_agent("dota-coach-updater").build()
}

struct Latest {
    version: String,
    notes: String,
    exe_url: String,
    sha_url: Option<String>,
}

fn latest_release(repo: &str) -> Result<Latest, String> {
    if !valid_repo(repo) {
        return Err("The update repository name is not valid.".into());
    }
    let api = test_api().unwrap_or_else(|| "https://api.github.com".into());
    let url = format!("{api}/repos/{repo}/releases/latest");
    let rel: Value = match agent().get(&url).set("accept", "application/vnd.github+json").call() {
        Ok(r) => r.into_json().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(404, _)) => return Err("No release has been published yet.".into()),
        Err(ureq::Error::Status(code, _)) => return Err(format!("GitHub answered {code}")),
        Err(e) => return Err(e.to_string()),
    };
    let version = rel["tag_name"].as_str().unwrap_or("").trim_start_matches('v').to_string();
    if !valid_version(&version) {
        return Err("The latest release has an odd version number, so I will not use it.".into());
    }
    let assets = rel["assets"].as_array().cloned().unwrap_or_default();
    let find = |pred: &dyn Fn(&str) -> bool| assets.iter().find(|a| pred(a["name"].as_str().unwrap_or(""))).and_then(|a| a["browser_download_url"].as_str()).map(String::from);
    let exe_name = assets.iter().filter_map(|a| a["name"].as_str()).find(|n| n.ends_with(asset_suffix())).map(String::from);
    let exe_url = exe_name.as_deref().and_then(|n| find(&|x| x == n)).ok_or("This release has no file for your system.")?;
    let sha_url = exe_name.as_deref().and_then(|n| find(&|x| x == format!("{n}.sha256"))); // checksum file next to it
    if !download_url_ok(&exe_url, repo) || sha_url.as_deref().map_or(false, |u| !download_url_ok(u, repo)) {
        return Err("The release files are not hosted in the expected GitHub repository. Update cancelled.".into());
    }
    let notes: String = rel["body"].as_str().unwrap_or("").lines().next().unwrap_or("").chars().take(200).collect();
    Ok(Latest { version, notes, exe_url, sha_url })
}

/// Same JSON shape the control panel already understands.
pub fn check(repo: &str) -> Result<Value, String> {
    let l = latest_release(repo)?;
    Ok(json!({ "configured": true, "current": current_version(), "latest": l.version, "notes": l.notes, "available": newer(&l.version, current_version()), "files": 1 }))
}

fn download(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let resp = agent().get(url).call().map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    resp.into_reader().take(limit).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Downloads, verifies and swaps the exe. Returns the new version. The caller restarts the app.
pub fn apply(repo: &str) -> Result<String, String> {
    let l = latest_release(repo)?;
    if !newer(&l.version, current_version()) {
        return Ok(current_version().to_string());
    }
    let sha_url = l.sha_url.ok_or("This release has no .sha256 checksum file, so I will not install it.")?;
    let want = String::from_utf8_lossy(&download(&sha_url, 4096)?).split_whitespace().next().unwrap_or("").to_lowercase();
    if !valid_sha(&want) {
        return Err("The checksum file is not a valid SHA-256. Update cancelled.".into());
    }
    let bytes = download(&l.exe_url, 150_000_000)?;
    let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        return Err("Checksum mismatch. Update cancelled, nothing was changed.".into());
    }
    if bytes.len() < 100_000 {
        return Err("Downloaded file looks too small to be the app. Update cancelled.".into());
    }

    let exe = exe_path()?;
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("Could not replace the exe: {e}"))?;
    if let Err(e) = std::fs::write(&exe, &bytes) {
        let _ = std::fs::rename(&old, &exe); // put the working copy back
        return Err(format!("Could not write the new exe: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755));
    }
    Ok(l.version)
}

/// Start the (new) exe again with the same arguments, then the caller exits.
/// `--restarted` tells the new copy not to open another browser window.
pub fn spawn_new_copy() {
    if let Ok(exe) = exe_path() {
        let mut args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--restarted").collect();
        args.push("--restarted".into());
        let _ = std::process::Command::new(exe).args(args).spawn();
    }
}

/// Called at startup: remove the leftover from the last update.
pub fn cleanup_old() {
    remember_exe_path();
    if let Ok(exe) = exe_path() {
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("2.10.0", "2.9.0"));
        assert!(newer("v3.0.0", "2.9.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn repo_names_are_strict() {
        assert!(valid_repo(DEFAULT_REPO));
        assert!(valid_repo("a/b.c-d_e"));
        for bad in ["", "a", "a/b/c", "/b", "a/", "a/..", "a/.b", "a b/c", "a/b?x=1", "a/b#x", "https://evil.example/x/y", "a/b@evil.example", "a\\b/c"] {
            assert!(!valid_repo(bad), "{bad}");
        }
    }

    #[test]
    fn versions_and_checksums_are_strict() {
        assert!(valid_version("0.1.0") && valid_version("10.20.30"));
        for bad in ["", "2.1", "2.1.0.1", "2.1.x", "v2.1.0", "2.1.0-beta", "../1.0.0", "2..0"] {
            assert!(!valid_version(bad), "{bad}");
        }
        assert!(valid_sha(&"a".repeat(64)) && !valid_sha(&"a".repeat(63)) && !valid_sha(&"g".repeat(64)));
    }

    #[test]
    fn downloads_must_come_from_the_pinned_repo() {
        std::env::remove_var("GITHUB_API_BASE");
        let r = "damaso1123/dota-coach";
        assert!(download_url_ok("https://github.com/damaso1123/dota-coach/releases/download/v0.1.0/dota-coach-windows-x64.exe", r));
        for bad in [
            "https://evil.example/damaso1123/dota-coach/releases/download/v1/x.exe",
            "http://github.com/damaso1123/dota-coach/releases/download/v1/x.exe",
            "https://github.com/other/repo/releases/download/v1/x.exe",
            "https://github.com.evil.example/damaso1123/dota-coach/releases/download/v1/x.exe",
            "https://github.com/damaso1123/dota-coach-evil/releases/download/v1/x.exe",
        ] {
            assert!(!download_url_ok(bad, r), "{bad}");
        }
    }
}

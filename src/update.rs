//! Startup update check against the public Noda GitHub release feed.
//!
//! The check is opt-in: the welcome window checkbox persists the choice in
//! `Preferences`. A checked box starts one background request, which fetches
//! the latest release, compares its tag with the running binary and downloads
//! the matching portable archive into the user's Downloads folder.
//!
//! Nothing is installed or launched automatically. Downloading an archive is
//! deliberately the only filesystem change: replacing a running executable is
//! unsafe on Windows and surprising everywhere else.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/MarcUrlus/Noda/releases/latest";
const RELEASES_URL: &str = "https://github.com/MarcUrlus/Noda/releases";
const USER_AGENT: &str = concat!("NodaUpdater/", env!("CARGO_PKG_VERSION"));

/// Result of one background update check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate { version: String },
    Downloaded { version: String, path: PathBuf },
    Failed(String),
}

impl UpdateOutcome {
    /// One-line message for the status bar and the small result window.
    pub fn message(&self) -> String {
        match self {
            Self::UpToDate { version } => {
                format!("Noda {version} is the latest release on GitHub.")
            }
            Self::Downloaded { version, path } => format!(
                "Noda {version} downloaded to {} — close Noda before replacing the current build.",
                path.display()
            ),
            Self::Failed(reason) => format!("Update check failed: {reason}"),
        }
    }
}

/// UI-side state for the background check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    Finished(UpdateOutcome),
}

/// Start a background check and return the channel that carries its outcome.
pub fn spawn_check() -> Receiver<UpdateOutcome> {
    let (tx, rx): (Sender<UpdateOutcome>, Receiver<UpdateOutcome>) = channel();
    let worker_tx = tx.clone();
    if let Err(error) = thread::Builder::new()
        .name("noda-update-check".into())
        .spawn(move || {
            let outcome = check_and_download().unwrap_or_else(|e| UpdateOutcome::Failed(e));
            let _ = worker_tx.send(outcome);
        })
    {
        let _ = tx.send(UpdateOutcome::Failed(format!(
            "cannot start update worker: {error}"
        )));
    }
    rx
}

fn agent() -> Result<ureq::Agent, String> {
    Ok(ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .build())
}

/// Fetch the latest public release and download the archive for this platform.
pub fn check_and_download() -> Result<UpdateOutcome, String> {
    let agent = agent()?;
    let response = agent
        .get(LATEST_RELEASE_URL)
        .call()
        .map_err(|e| format!("cannot read GitHub releases: {e}"))?;
    let release: Value = response
        .into_json()
        .map_err(|e| format!("cannot parse GitHub release: {e}"))?;
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if tag.is_empty() {
        return Err("GitHub returned a release without a tag".into());
    }
    let latest = version_tuple(&tag)
        .ok_or_else(|| format!("unrecognised release tag {tag:?}"))?;
    let current = version_tuple(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| "unrecognised running version".to_string())?;
    if latest <= current {
        return Ok(UpdateOutcome::UpToDate { version: tag });
    }

    let suffix = platform_asset_suffix()
        .ok_or_else(|| format!("no portable asset is published for this platform; see {RELEASES_URL}"))?;
    let (asset_name, asset_url) = find_asset(&release, suffix)
        .ok_or_else(|| format!("release {tag} has no {suffix} asset; see {RELEASES_URL}"))?;
    let path = download_asset(&agent, asset_url, asset_name)?;
    Ok(UpdateOutcome::Downloaded { version: tag, path })
}

/// Numeric part of a `vMAJOR.MINOR.PATCH` tag. Suffixes such as `-beta` are
/// ignored: Noda portable releases use plain numeric tags.
pub fn version_tuple(tag: &str) -> Option<(u32, u32, u32)> {
    let trimmed = tag.trim().trim_start_matches(|c| c == 'v' || c == 'V');
    let core = trimmed
        .split(|c| c == '-' || c == '+')
        .next()
        .unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut values = [0u32; 3];
    for (index, part) in parts.iter().enumerate() {
        values[index] = part.parse::<u32>().ok()?;
    }
    Some((values[0], values[1], values[2]))
}

/// Release-asset filename suffix for the current OS and architecture.
pub fn platform_asset_suffix() -> Option<&'static str> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Some("windows-x64.zip")
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some("linux-x86_64.tar.gz")
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("macos-arm64.zip")
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Some("macos-x86_64.zip")
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    )))]
    {
        None
    }
}

/// Find one asset by its platform suffix. Returns `(name, download_url)`.
pub fn find_asset<'a>(release: &'a Value, suffix: &str) -> Option<(&'a str, &'a str)> {
    let assets = release.get("assets")?.as_array()?;
    assets.iter().find_map(|asset| {
        let name = asset.get("name")?.as_str()?;
        if !name.ends_with(suffix) {
            return None;
        }
        let url = asset.get("browser_download_url")?.as_str()?;
        Some((name, url))
    })
}

fn download_dir() -> Result<PathBuf, String> {
    if let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")) {
        let dir = PathBuf::from(home).join("Downloads");
        fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        return Ok(dir);
    }
    let dir = env::temp_dir().join("noda-updates");
    fs::create_dir_all(&dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, extension),
        None => (name, "bin"),
    };
    dir.join(format!("{stem}-{stamp}.{extension}"))
}

fn download_asset(agent: &ureq::Agent, url: &str, name: &str) -> Result<PathBuf, String> {
    let dir = download_dir()?;
    let path = unique_path(&dir, name);
    let partial = path.with_extension(format!(
        "{}.part",
        path.extension().and_then(|e| e.to_str()).unwrap_or("bin")
    ));
    let response = agent
        .get(url)
        .call()
        .map_err(|e| format!("cannot download {name}: {e}"))?;
    let mut reader = response.into_reader();
    let result = (|| -> Result<(), String> {
        let mut file = fs::File::create(&partial)
            .map_err(|e| format!("cannot create {}: {e}", partial.display()))?;
        std::io::copy(&mut reader, &mut file)
            .map_err(|e| format!("cannot write {}: {e}", partial.display()))?;
        file.flush()
            .map_err(|e| format!("cannot flush {}: {e}", partial.display()))?;
        drop(file);
        fs::rename(&partial, &path)
            .map_err(|e| format!("cannot rename {}: {e}", partial.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json() -> Value {
        serde_json::json!({
            "tag_name": "v0.12.2",
            "assets": [
                {
                    "name": "Noda-Portable-0.12.2-windows-x64.zip",
                    "browser_download_url": "https://example.invalid/windows.zip"
                },
                {
                    "name": "Noda-Portable-0.12.2-linux-x86_64.tar.gz",
                    "browser_download_url": "https://example.invalid/linux.tar.gz"
                }
            ]
        })
    }

    #[test]
    fn version_tuple_orders_minor_versions_numerically() {
        assert_eq!(version_tuple("v0.11"), Some((0, 11, 0)));
        assert_eq!(version_tuple("v0.12"), Some((0, 12, 0)));
        assert_eq!(version_tuple("v0.12.1"), Some((0, 12, 1)));
        assert_eq!(version_tuple("V0.1.2-beta"), Some((0, 1, 2)));
        assert_eq!(version_tuple("junk"), None);
        assert_eq!(
            version_tuple(concat!("v", env!("CARGO_PKG_VERSION"))),
            version_tuple(env!("CARGO_PKG_VERSION"))
        );
        assert!(version_tuple("v99.0") > version_tuple(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn find_asset_matches_the_platform_suffix() {
        let release = release_json();
        let (name, url) = find_asset(&release, "windows-x64.zip").expect("windows asset");
        assert_eq!(name, "Noda-Portable-0.12.2-windows-x64.zip");
        assert_eq!(url, "https://example.invalid/windows.zip");
        assert!(find_asset(&release, "macos-arm64.zip").is_none());
    }

    #[test]
    #[ignore = "requires network access to GitHub"]
    fn github_release_feed_is_reachable() {
        let agent = agent().expect("agent");
        let response = agent.get(LATEST_RELEASE_URL).call().expect("GitHub API");
        let release: Value = response.into_json().expect("JSON release");
        assert!(release
            .get("tag_name")
            .and_then(Value::as_str)
            .map_or(false, |tag| !tag.is_empty()));
    }

    #[test]
    fn update_messages_are_explicit_about_what_happened() {
        let message = UpdateOutcome::Downloaded {
            version: "v0.11".into(),
            path: PathBuf::from("Downloads/Noda.zip"),
        }
        .message();
        assert!(message.contains("v0.11"));
        assert!(message.contains("Downloads/Noda.zip"));
    }
}

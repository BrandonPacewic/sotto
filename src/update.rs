//! Sotto's own updates, from its releases on GitHub.
//!
//! A release is looked for when Sotto starts or its window comes into view, once a day at most, and
//! fetched in the background. It is put in place when the user says so, or else on quitting.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::soloist::quiet;
#[cfg(target_os = "macos")]
use crate::soloist::run;

const LATEST: &str = "https://api.github.com/repos/BrandonPacewic/sotto/releases/latest";
const DOWNLOADS: &str = "https://github.com/BrandonPacewic/sotto/releases/download/";
const ASSET: &str = if cfg!(windows) {
    "SottoSetup.exe"
} else {
    "Sotto.dmg"
};
/// The soonest to look again by itself.
pub const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Update {
    /// Not looked yet.
    #[default]
    Unknown,
    Looking,
    Latest,
    /// Fetched and checked; only to be put in place.
    Ready(Ready),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub version: String,
    /// The new app, or the installer on Windows.
    file: PathBuf,
}

/// The app this runs from. `None` when it isn't installed as one, as with `cargo run`.
fn home() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    if cfg!(windows) {
        let folder = program.parent()?;
        return folder
            .join("Uninstall.exe")
            .exists()
            .then(|| folder.to_path_buf());
    }
    let app = program.ancestors().nth(3)?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

/// Whether Sotto can replace itself where it is: not from a disk image, for one.
pub fn possible() -> bool {
    let Some(home) = home() else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let folder = home
            .parent()
            .map(|p| std::ffi::CString::new(p.as_os_str().as_bytes()));
        // SAFETY: a valid, terminated path
        matches!(folder, Some(Ok(f)) if unsafe { libc::access(f.as_ptr(), libc::W_OK) } == 0)
    }
    #[cfg(not(unix))]
    home.exists()
}

/// Looks for a newer release and fetches it. Takes a while: not for the main thread.
pub fn look(cache: &Path) -> Update {
    let found = || -> Result<Update, String> {
        let answer = fetch(LATEST, &[])?;
        let release: Value = serde_json::from_slice(&answer).map_err(|e| e.to_string())?;
        let Some((version, url, digest)) = newer(&release, env!("CARGO_PKG_VERSION")) else {
            return Ok(Update::Latest);
        };
        let dir = cache.join("update");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join(ASSET);
        fetch(&url, &["-o".as_ref(), file.as_os_str()])?;
        let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
        if hex(&Sha256::digest(&bytes)) != digest {
            let _ = std::fs::remove_file(&file);
            return Err("The update didn't arrive intact.".into());
        }
        drop(bytes);
        let file = unpack(file, &version)?;
        Ok(Update::Ready(Ready { version, file }))
    };
    let update = found().unwrap_or_else(Update::Failed);
    log::info!("update: {update:?}");
    update
}

/// The version, address and SHA-256 of what `release` has for this system, if it is newer.
fn newer(release: &Value, than: &str) -> Option<(String, String, String)> {
    let version = release["tag_name"].as_str()?.trim_start_matches('v');
    if numbers(version)? <= numbers(than)? {
        return None;
    }
    let assets = release["assets"].as_array()?;
    let asset = assets.iter().find(|a| a["name"] == ASSET)?;
    let url = asset["browser_download_url"].as_str()?;
    let digest = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    // From nowhere else, whatever the answer says
    url.starts_with(DOWNLOADS)
        .then(|| (version.into(), url.into(), digest.to_lowercase()))
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.parse().ok());
    let all = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(all)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// By the system's curl, which follows redirects and knows the system's proxy and certificates.
fn fetch(url: &str, more: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
    let curl = if cfg!(windows) {
        "curl.exe"
    } else {
        "/usr/bin/curl"
    };
    let mut command = Command::new(curl);
    command
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "300",
        ])
        .args(["-A", concat!("Sotto/", env!("CARGO_PKG_VERSION"))])
        .args(more)
        .arg(url);
    let answer = quiet(&mut command)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !answer.status.success() {
        log::info!("{url}: {}", String::from_utf8_lossy(&answer.stderr).trim());
        return Err("GitHub can't be reached.".into());
    }
    Ok(answer.stdout)
}

#[cfg(not(target_os = "macos"))]
fn unpack(file: PathBuf, _: &str) -> Result<PathBuf, String> {
    Ok(file)
}

/// Takes the app out of the disk image, and makes sure that it is whole and what it should be.
#[cfg(target_os = "macos")]
fn unpack(image: PathBuf, version: &str) -> Result<PathBuf, String> {
    let dir = image.parent().ok_or("no folder")?;
    let (disk, app) = (dir.join("disk"), dir.join("Sotto.app"));
    run(Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-quiet",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&disk)
        .arg(&image))?;
    let copied = run(Command::new("/usr/bin/ditto")
        .arg(disk.join("Sotto.app"))
        .arg(&app));
    let _ = run(Command::new("/usr/bin/hdiutil")
        .args(["detach", "-quiet", "-force"])
        .arg(&disk));
    copied?;
    let _ = std::fs::remove_file(&image);
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(&app))?;
    let about = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .map_err(|e| e.to_string())?;
    if String::from_utf8_lossy(&about.stdout).trim() != version {
        return Err("The update isn't what it says it is.".into());
    }
    Ok(app)
}

/// Puts the new version in place. To be called last, as this one is to end right after.
pub fn install(update: &Ready, again: bool) -> Result<(), String> {
    let home = home().ok_or("Sotto isn't installed here.")?;
    log::info!("installing {} in {}", update.version, home.display());
    #[cfg(windows)]
    {
        let mut setup = Command::new(&update.file);
        setup.arg("/S");
        if again {
            setup.arg("/RUN");
        }
        setup.spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        let swapped = swap(&home, &update.file);
        // Even if it stays the old one
        if again {
            // Once this one has ended: until then macOS would just show it
            let wait =
                "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; exec /usr/bin/open \"$2\"";
            Command::new("/bin/sh")
                .args(["-c", wait, "sh", &std::process::id().to_string()])
                .arg(&home)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        swapped?;
    }
    Ok(())
}

/// Puts `new` where `old` is, or leaves everything as it was.
#[cfg(not(windows))]
fn swap(old: &Path, new: &Path) -> Result<(), String> {
    let aside = new.with_file_name("previous.app");
    let _ = std::fs::remove_dir_all(&aside);
    let why = |e: std::io::Error| {
        log::warn!("update: {e}");
        format!(
            "Sotto can't be replaced in {}.",
            old.parent().unwrap_or(old).display()
        )
    };
    std::fs::rename(old, &aside).map_err(why)?;
    if let Err(e) = std::fs::rename(new, old) {
        let _ = std::fs::rename(&aside, old);
        return Err(why(e));
    }
    // The programs in it still run; the files go when they end
    let _ = std::fs::remove_dir_all(&aside);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, url: &str) -> Value {
        let digest = format!("sha256:{}", "AB".repeat(32));
        json!({ "tag_name": tag, "assets": [
            { "name": "other.txt", "browser_download_url": "x", "digest": digest },
            { "name": ASSET, "browser_download_url": url, "digest": digest },
        ] })
    }

    #[test]
    fn only_a_newer_release_of_our_own_counts() {
        let url = format!("{DOWNLOADS}v1.10.0/{ASSET}");
        let (version, from, digest) = newer(&release("v1.10.0", &url), "1.9.3").unwrap();
        assert_eq!(
            (version.as_str(), from, digest),
            ("1.10.0", url.clone(), "ab".repeat(32))
        );
        for (tag, have) in [
            ("v1.10.0", "1.10.0"),
            ("v1.9.9", "1.10.0"),
            ("nightly", "1.0.0"),
            ("v2", "1.0.0"),
        ] {
            assert_eq!(newer(&release(tag, &url), have), None, "{tag} over {have}");
        }
        assert_eq!(
            newer(&release("v9.0.0", "https://example.com/Sotto.dmg"), "1.0.0"),
            None
        );
        let mut bare = release("v9.0.0", &url);
        bare["assets"][1]["digest"] = Value::Null;
        assert_eq!(newer(&bare, "1.0.0"), None);
        assert_eq!(newer(&json!({ "message": "rate limited" }), "1.0.0"), None);
    }

    #[test]
    fn digests_are_written_as_github_does() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(hex(&Sha256::digest(b"")), empty);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_failed_swap_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("sotto-swap-{}", std::process::id()));
        let (old, new) = (dir.join("apps/Sotto.app"), dir.join("cache/Sotto.app"));
        for (app, text) in [(&old, "old"), (&new, "new")] {
            std::fs::create_dir_all(app).unwrap();
            std::fs::write(app.join("version"), text).unwrap();
        }
        let version = || std::fs::read_to_string(old.join("version")).unwrap();
        assert!(swap(&old, &dir.join("cache/missing.app")).is_err());
        assert_eq!(version(), "old");
        swap(&old, &new).unwrap();
        assert_eq!(version(), "new");
        assert!(!dir.join("cache/previous.app").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

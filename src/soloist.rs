//! Spotify's own player without a face, which plays the music for Sotto.
//!
//! It is a program of its own, downloaded from Spotify for each user as its terms ask, started
//! and stopped by Sotto, and talked to over a local WebSocket.
//! <https://developer.spotify.com/documentation/soloist>

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::mpsc};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

/// How far the player is set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setup {
    /// Not on this computer.
    Missing,
    Downloading,
    /// Spotify wants a key from the user's own account.
    NoKey,
    Starting,
    /// To be picked once in a Spotify app on the same network.
    NotLinked,
    Ready,
    Failed(String),
}

/// What the player tells, in its own words.
pub enum Said {
    Setup(Setup),
    Json(Value),
    Installed(Result<(), String>),
}

pub struct Files {
    dir: PathBuf,
    data: PathBuf,
    cache: PathBuf,
}

pub const ARCHIVE: &str = if cfg!(windows) {
    "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip"
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    "https://soloist-builds.spotifycdn.com/soloist_release_arm64.tar.gz"
} else if cfg!(target_os = "linux") {
    "https://soloist-builds.spotifycdn.com/soloist_release_x86_64.tar.gz"
} else {
    "https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz"
};

impl Files {
    pub fn new(data: &Path, cache: &Path) -> Self {
        Self {
            dir: data.join("soloist"),
            data: data.join("soloist-data"),
            cache: cache.join("soloist"),
        }
    }

    fn program(&self) -> PathBuf {
        self.dir.join(if cfg!(windows) {
            "soloist.exe"
        } else {
            "soloist"
        })
    }

    pub fn setup(&self) -> Setup {
        if !self.program().exists() {
            Setup::Missing
        } else if !self.data.join("credentials").join("api_key").exists() {
            Setup::NoKey
        } else {
            Setup::Starting
        }
    }

    fn read(&self, name: &str) -> Option<String> {
        Some(
            std::fs::read_to_string(self.data.join(name))
                .ok()?
                .trim()
                .to_string(),
        )
    }

    /// The name Spotify knows it by.
    pub fn device_id(&self) -> Option<Box<str>> {
        self.read(".device_id").map(Into::into)
    }

    /// Makes way for a newer build.
    pub fn expired(&self) {
        let _ = std::fs::remove_file(self.program());
    }

    /// Whether it was linked to an account before.
    fn linked(&self) -> bool {
        self.data.join("settings").exists()
    }

    /// Removes the key and the sign-in.
    pub fn forget(&self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }

    /// Unpacks a downloaded archive, and takes it only if Spotify signed what is in it.
    pub fn install(&self, archive: &[u8]) -> Result<(), String> {
        let new = self.dir.with_extension("new");
        let _ = std::fs::remove_dir_all(&new);
        private_dir(&new)?;
        let file = new.join("archive");
        std::fs::write(&file, archive).map_err(|e| e.to_string())?;
        // Both systems come with a tar that reads zip files as well
        let tar = if cfg!(windows) {
            "tar.exe"
        } else if cfg!(target_os = "linux") {
            "tar"
        } else {
            "/usr/bin/tar"
        };
        run(Command::new(tar).arg("-xf").arg(&file).arg("-C").arg(&new))
            .map_err(|e| format!("The player couldn't be unpacked. {e}"))?;
        let _ = std::fs::remove_file(&file);
        let program = new.join(if cfg!(windows) {
            "soloist.exe"
        } else {
            "soloist"
        });
        if !signed(&program) {
            let _ = std::fs::remove_dir_all(&new);
            return Err(
                "The downloaded player isn't signed by Spotify, so Sotto won't run it.".into(),
            );
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        std::fs::rename(&new, &self.dir).map_err(|e| e.to_string())
    }

    /// Hands the key to the player, which keeps it. Sotto doesn't.
    pub fn save_key(&self, key: &str) -> Result<(), String> {
        let key = key.trim();
        if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("That doesn't look like a Soloist key.".into());
        }
        private_dir(&self.data)?;
        let mut child = quiet(&mut Command::new(self.program()))
            .args(["setup-api-key", "--data-dir"])
            .arg(&self.data)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            writeln!(stdin, "{key}").map_err(|e| e.to_string())?;
        }
        match child.wait() {
            Ok(s) if s.success() => Ok(()),
            _ => Err("The player didn't take the key.".into()),
        }
    }
}

fn private_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// No console window for it on Windows.
pub fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

pub fn run(command: &mut Command) -> Result<(), String> {
    match quiet(command).stdin(Stdio::null()).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(target_os = "macos")]
fn signed(program: &Path) -> bool {
    let by_spotify = "=anchor apple generic and certificate leaf[subject.OU] = \"2FNC3A47ZF\"";
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "-R", by_spotify])
        .arg(program))
    .inspect_err(|e| log::warn!("signature: {e}"))
    .is_ok()
}

#[cfg(windows)]
fn signed(program: &Path) -> bool {
    let check = "$s = Get-AuthenticodeSignature -LiteralPath $env:SOTTO_FILE; \
        if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'O=\"?Spotify') { exit 1 }";
    run(Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", check])
        .env("SOTTO_FILE", program))
    .is_ok()
}

/// Spotify signs no builds for Linux: that they come from its own address has to do.
#[cfg(target_os = "linux")]
fn signed(_: &Path) -> bool {
    true
}

/// A running player. Dropping it ends it.
pub struct Soloist {
    tx: mpsc::UnboundedSender<Value>,
    task: tokio::task::JoinHandle<()>,
}

pub struct Options {
    pub name: String,
    pub volume: u16,
    pub normalise: bool,
    pub cache_mb: u32,
}

impl Soloist {
    pub fn start(files: Arc<Files>, options: Options, said: mpsc::UnboundedSender<Said>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let _ = said.send(Said::Setup(live(&files, &options, &said, rx).await));
        });
        Self { tx, task }
    }

    pub fn send(&self, command: &str, mut fields: Value) {
        fields["type"] = "command".into();
        fields["command"] = command.into();
        let _ = self.tx.send(fields);
    }

    /// Lets it say goodbye to Spotify before it goes.
    pub async fn stop(self) {
        drop(self.tx);
        let _ = tokio::time::timeout(Duration::from_secs(4), self.task).await;
    }
}

/// Ends the player when Sotto is done with it, however that comes about.
struct Process {
    child: Child,
    /// Windows ends what is in the job when Sotto is gone, even if that was sudden.
    #[cfg(windows)]
    _job: Option<job::Job>,
}

#[cfg(windows)]
mod job {
    use std::{os::windows::io::AsRawHandle, process::Child};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
    };

    pub struct Job(HANDLE);

    // SAFETY: a job's handle may be used and closed by any thread
    unsafe impl Send for Job {}

    impl Job {
        pub fn with(child: &Child) -> Option<Self> {
            // SAFETY: plain calls with valid pointers; the handle is checked and owned by `Job`
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return None;
                }
                let job = Self(handle);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                );
                (set != 0 && AssignProcessToJobObject(handle, child.as_raw_handle()) != 0)
                    .then_some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: our own handle
            unsafe { CloseHandle(self.0) };
        }
    }
}

impl Process {
    fn end(&mut self) {
        #[cfg(unix)]
        // SAFETY: a signal to our own child, which was not waited for yet
        unsafe {
            libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM);
        }
        #[cfg(not(unix))]
        let _ = self.child.kill();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.end();
            for _ in 0..30 {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// A player that outlived a crashed Sotto holds on to the data directory.
fn end_leftover(files: &Files) {
    let Some(pid) = files
        .read("soloist.pid")
        .and_then(|p| p.parse::<u32>().ok())
    else {
        return;
    };
    #[cfg(unix)]
    {
        // The number may belong to something else by now
        #[cfg(target_os = "linux")]
        let ours = std::fs::read_link(format!("/proc/{pid}/exe"))
            .is_ok_and(|p| p.ends_with("soloist/soloist"));
        #[cfg(not(target_os = "linux"))]
        let ours = Command::new("/bin/ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .ends_with("/soloist")
            });
        if ours {
            // SAFETY: just a signal
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            std::thread::sleep(Duration::from_millis(700));
        }
    }
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let _ = run(Command::new("taskkill.exe").args([
            "/F",
            "/FI",
            &filter,
            "/FI",
            "IMAGENAME eq soloist.exe",
        ]));
    }
    let _ = std::fs::remove_file(files.data.join("ws.port"));
}

/// Runs the player until it ends, or `commands` does.
async fn live(
    files: &Files,
    options: &Options,
    said: &mpsc::UnboundedSender<Said>,
    mut commands: mpsc::UnboundedReceiver<Value>,
) -> Setup {
    end_leftover(files);
    if let Err(e) = private_dir(&files.data).and_then(|()| private_dir(&files.cache)) {
        return Setup::Failed(e);
    }
    let mut command = Command::new(files.program());
    #[cfg(target_os = "linux")]
    crate::platform::tie(&mut command);
    let started = quiet(&mut command)
        .args([
            "--device-name",
            &options.name,
            "--integrator-name",
            "sotto",
            "--ws",
            "127.0.0.1:0",
        ])
        .args(["--initial-volume", &percent(options.volume).to_string()])
        .args([
            "--volume-normalization",
            if options.normalise { "normal" } else { "off" },
        ])
        .args(["--cache-size", &options.cache_mb.max(100).to_string()])
        .arg("--data-dir")
        .arg(&files.data)
        .arg("--cache-dir")
        .arg(&files.cache)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut process = match started {
        Ok(child) => Process {
            #[cfg(windows)]
            _job: job::Job::with(&child),
            child,
        },
        Err(e) => return Setup::Failed(format!("The player didn't start. {e}")),
    };

    let mut socket = None;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok(Some(status)) = process.child.try_wait() {
            return ended(status.code());
        }
        let Some(port) = files.read("ws.port").filter(|p| !p.is_empty()) else {
            continue;
        };
        let address = format!("127.0.0.1:{port}");
        let Ok(stream) = TcpStream::connect(&address).await else {
            continue;
        };
        // Small buffers: a message is a few kilobytes
        let config = WebSocketConfig::default()
            .read_buffer_size(8 << 10)
            .write_buffer_size(0);
        let url = format!("ws://{address}");
        if let Ok((s, _)) =
            tokio_tungstenite::client_async_with_config(url, stream, Some(config)).await
        {
            socket = Some(s);
            break;
        }
    }
    let Some(mut socket) = socket else {
        return Setup::Failed("The player doesn't answer.".into());
    };

    // Not being signed in is normal at first, while it restores that
    let first = Duration::from_millis(if files.linked() { 6000 } else { 500 });
    let mut patience = Some(tokio::time::Instant::now() + first);
    let mut linked = false;
    loop {
        let waited = async {
            match patience {
                Some(until) => tokio::time::sleep_until(until).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = waited => {
                patience = None;
                if !linked {
                    let _ = said.send(Said::Setup(Setup::NotLinked));
                }
            }
            command = commands.recv() => match command {
                Some(c) => if socket.send(Message::text(c.to_string())).await.is_err() { break },
                None => break,
            },
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                    if v["type"] == "auth_state" {
                        linked = v["logged_in"] == true;
                        if linked {
                            let _ = said.send(Said::Setup(Setup::Ready));
                        } else {
                            patience = Some(tokio::time::Instant::now() + first);
                        }
                    }
                    let _ = said.send(Said::Json(v));
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            },
        }
    }
    // Ended by itself, or is to end now
    for _ in 0..10 {
        if let Ok(Some(status)) = process.child.try_wait() {
            return ended(status.code());
        }
        if commands.is_closed() {
            process.end();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Setup::Failed("The player stopped.".into())
}

fn ended(code: Option<i32>) -> Setup {
    match code {
        // Each build works for 90 days
        Some(10) => Setup::Missing,
        _ => Setup::Failed("The player stopped.".into()),
    }
}

pub fn percent(volume: u16) -> u32 {
    (volume as u32 * 100 + 32_767) / 65_535
}

pub fn from_percent(v: &Value) -> u16 {
    (v.as_f64().unwrap_or(0.0).clamp(0.0, 100.0) * 655.35).round() as u16
}

pub fn no_fields() -> Value {
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_survives_percent() {
        for p in 0..=100 {
            assert_eq!(percent(from_percent(&json!(p))), p);
        }
    }

    #[test]
    fn setup_goes_step_by_step() {
        let dir = std::env::temp_dir().join(format!("sotto-soloist-{}", std::process::id()));
        let files = Files::new(&dir, &dir.join("cache"));
        assert_eq!(files.setup(), Setup::Missing);
        std::fs::create_dir_all(&files.dir).unwrap();
        std::fs::write(files.program(), "").unwrap();
        assert_eq!(files.setup(), Setup::NoKey);
        assert!(files.save_key("two words").is_err());
        assert!(files.save_key("").is_err());
        std::fs::create_dir_all(files.data.join("credentials")).unwrap();
        std::fs::write(files.data.join("credentials/api_key"), "k").unwrap();
        assert_eq!(files.setup(), Setup::Starting);
        assert_eq!(ended(Some(10)), Setup::Missing);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_spotify_signs_the_player() {
        assert!(!signed(Path::new("/bin/ls")));
        let dir = std::env::temp_dir().join(format!("sotto-install-{}", std::process::id()));
        let files = Files::new(&dir, &dir.join("cache"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy("/bin/ls", dir.join("soloist")).unwrap();
        let archive = dir.join("a.tgz");
        run(Command::new("/usr/bin/tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&dir)
            .arg("soloist"))
        .unwrap();
        assert!(
            files
                .install(&std::fs::read(&archive).unwrap())
                .unwrap_err()
                .contains("signed")
        );
        assert!(!files.program().exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

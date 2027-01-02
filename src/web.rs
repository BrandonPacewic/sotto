//! Plain downloads, outside of the session with Spotify.

/// By the system's curl, which knows the system's proxy and certificates.
#[cfg(not(target_os = "linux"))]
pub fn get(url: &str, agent: &str) -> Result<Vec<u8>, String> {
    let curl = if cfg!(windows) {
        "curl.exe"
    } else {
        "/usr/bin/curl"
    };
    let answer = crate::soloist::quiet(&mut std::process::Command::new(curl))
        .args(["-fsSL", "--compressed", "--max-time", "300"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["-A", agent, url])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !answer.status.success() {
        return Err(String::from_utf8_lossy(&answer.stderr).trim().into());
    }
    Ok(answer.stdout)
}

/// Not every Linux comes with curl.
#[cfg(target_os = "linux")]
pub fn get(url: &str, agent: &str) -> Result<Vec<u8>, String> {
    let get = || {
        reqwest::blocking::Client::builder()
            .https_only(true)
            .timeout(std::time::Duration::from_secs(300))
            .user_agent(agent)
            .build()?
            .get(url)
            .send()?
            .error_for_status()?
            .bytes()
    };
    get().map(Into::into).map_err(|e| e.to_string())
}

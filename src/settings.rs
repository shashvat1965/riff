//! Behind the Settings window: validation and file writes for the Spotify
//! client ID and the Soloist API key, and the Soloist setup pipeline
//! (download, signature check, install, pair). The same steps as
//! `packaging/install-soloist.sh`, in Rust. No UI here.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;

use crate::auth;
use crate::soloist;

pub const DASHBOARD_URL: &str = "https://developer.spotify.com/dashboard";
/// The redirect URI a custom Spotify app has to register (see `auth::redirect_uri`).
pub const REDIRECT_URI: &str = "http://127.0.0.1:8989/login";
pub const SOLOIST_URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz";
/// Spotify's Apple developer team: only a Soloist signed by it is installed.
pub const SPOTIFY_TEAM_ID: &str = "2FNC3A47ZF";
/// Where Soloist comes from. `RIFF_SOLOIST_URL` swaps it, only together with
/// RIFF_SHOT, so tests can serve a fake archive and watch the signature check refuse it.
fn soloist_url() -> String {
    match std::env::var("RIFF_SOLOIST_URL") {
        Ok(u) if std::env::var_os("RIFF_SHOT").is_some() && !u.is_empty() => u,
        _ => SOLOIST_URL.to_string(),
    }
}

/// The real archive is ~50 MB; refuse anything absurd rather than fill the disk.
const MAX_DOWNLOAD: u64 = 400 * 1024 * 1024;

// ------------------------------------------------------------ client ID

/// Check what the user typed. `Ok(None)` is empty (use the shared default),
/// `Ok(Some(id))` a custom ID (lowercased), `Err` says what is wrong.
pub fn validate_client_id(input: &str) -> Result<Option<String>, &'static str> {
    let s = input.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if s.len() != 32 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("A client ID is 32 characters: 0-9 and a-f.");
    }
    Ok(Some(s.to_ascii_lowercase()))
}

/// The saved client ID in `dir` ("" when none).
pub fn read_client_id(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("client_id")).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Save (`Some`) or remove (`None`) the client ID file in `dir`.
pub fn write_client_id(dir: &Path, id: Option<&str>) -> std::io::Result<()> {
    let path = dir.join("client_id");
    match id {
        Some(id) => {
            std::fs::create_dir_all(dir)?;
            std::fs::write(&path, format!("{id}\n"))
        }
        None => match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

/// The client ID that signing in would use for what is saved in `dir`.
pub fn effective_client_id(saved: &str) -> String {
    match validate_client_id(saved) {
        Ok(Some(id)) => id,
        _ => auth::WEB_CLIENT_ID.to_string(),
    }
}

// ------------------------------------------------------------- API key

/// A Soloist API key looks like `spak_...`; returns it trimmed.
pub fn validate_api_key(input: &str) -> Result<String, &'static str> {
    let s = input.trim();
    if s.is_empty() {
        return Err("Paste your Soloist API key (it starts with spak_).");
    }
    if !s.starts_with("spak_") || s.len() <= 5 || s.chars().any(char::is_whitespace) {
        return Err("That doesn't look like a Soloist API key (spak_...).");
    }
    Ok(s.to_string())
}

/// The saved key, if any (never logged).
pub fn read_api_key() -> Option<String> {
    std::fs::read_to_string(soloist::key_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// ------------------------------------------------------------ signature

/// The `TeamIdentifier=` line of `codesign -dv` output.
pub fn parse_team_identifier(codesign_output: &str) -> Option<String> {
    codesign_output.lines().find_map(|l| l.trim().strip_prefix("TeamIdentifier=")).map(|t| t.trim().to_string())
}

/// Whether a binary passes: signed by Spotify's team and verified strictly.
pub fn signature_accepted(team: Option<&str>, verify_ok: bool) -> bool {
    team == Some(SPOTIFY_TEAM_ID) && verify_ok
}

/// Refuse any `soloist` that Spotify did not sign.
async fn verify_signature(bin: &Path) -> Result<()> {
    let details = Command::new("codesign").arg("-dv").arg(bin).stdin(Stdio::null()).kill_on_drop(true).output().await.context("run codesign")?;
    // codesign prints its description on stderr.
    let text = format!("{}{}", String::from_utf8_lossy(&details.stderr), String::from_utf8_lossy(&details.stdout));
    let team = parse_team_identifier(&text);
    let verify = Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(bin)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .context("run codesign --verify")?;
    if !signature_accepted(team.as_deref(), verify.success()) {
        bail!("The download isn't signed by Spotify (team '{}'), so Riff won't install it.", team.as_deref().unwrap_or("none"));
    }
    Ok(())
}

// ---------------------------------------------------------------- setup

/// Progress of "Set up playback", sent to the window.
#[derive(Clone, Debug, PartialEq)]
pub enum SetupEvent {
    /// What is happening now ("Downloading Soloist… 12 of 48 MB").
    Step(String),
    /// Soloist waits for the user to pick Riff in the Spotify app.
    Pairing,
    Done,
    Failed(String),
}

/// A fresh temp dir removed on drop (the downloaded archive and its contents
/// are untrusted until the signature check passes).
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<TempDir> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = std::env::temp_dir().join(format!("riff-soloist-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&path).with_context(|| format!("create {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(TempDir(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Download, verify, install and (when needed) pair Soloist, reporting to `tx`.
/// `api_key` is already validated. Runs on tokio; dropping the future (the
/// Cancel button) stops any child process it started.
pub async fn run_setup(api_key: String, tx: UnboundedSender<SetupEvent>) {
    let step = |s: &str| {
        let _ = tx.send(SetupEvent::Step(s.to_string()));
    };
    let result = async {
        if !soloist::supported() {
            bail!("Soloist is only available for Apple Silicon Macs.");
        }
        let tmp = TempDir::new()?;
        let tarball = tmp.0.join("soloist.tar.gz");
        download(&soloist_url(), &tarball, &tx).await?;

        step("Unpacking…");
        let out = tmp.0.join("x");
        std::fs::create_dir(&out)?;
        extract(&tarball, &out).await?;
        let bin = soloist::find_binary(&out).ok_or_else(|| anyhow!("The download didn't contain a soloist binary."))?;

        step("Checking Spotify's signature…");
        verify_signature(&bin).await?;

        step("Installing…");
        // It locks its data dir, so a running Soloist has to go first.
        tokio::task::spawn_blocking(soloist::stop_all).await.ok();
        soloist::install(&bin, &api_key)?;
        drop(tmp);
        if let Some(v) = soloist::version().await {
            step(&format!("Installed {v}."));
        }

        if soloist::is_paired() {
            return Ok(());
        }
        let _ = tx.send(SetupEvent::Pairing);
        soloist::pair().await?;
        if !soloist::is_paired() {
            bail!("Pairing finished, but Soloist has no saved login. Try again.");
        }
        Ok(())
    }
    .await;
    let _ = tx.send(match result {
        Ok(()) => SetupEvent::Done,
        Err(e) => SetupEvent::Failed(format!("{e:#}")),
    });
}

/// `soloist 1.4.0.26 build 1796040106 (2026-11-30 ...)` -> `v1.4.0.26`.
pub fn short_version(output: &str) -> String {
    let line = output.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    match line.split_whitespace().find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit())) {
        Some(v) => format!("v{v}"),
        None => line.chars().take(24).collect(),
    }
}

/// "12.3" for a byte count in MB.
fn mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

async fn download(url: &str, dest: &Path, tx: &UnboundedSender<SetupEvent>) -> Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).build()?;
    let mut resp = http.get(url).send().await.context("Couldn't reach Spotify's download server")?.error_for_status().context("Spotify's download server refused the request")?;
    let total = resp.content_length();
    if total.is_some_and(|t| t > MAX_DOWNLOAD) {
        bail!("The download is unexpectedly large; not continuing.");
    }
    let mut file = tokio::fs::File::create(dest).await?;
    let mut got = 0u64;
    let mut last = Instant::now() - Duration::from_secs(1);
    loop {
        // A stalled connection fails instead of hanging the window forever.
        let chunk = tokio::time::timeout(Duration::from_secs(60), resp.chunk()).await.context("The download stalled")?.context("The download was interrupted")?;
        let Some(chunk) = chunk else { break };
        got += chunk.len() as u64;
        if got > MAX_DOWNLOAD {
            bail!("The download is unexpectedly large; not continuing.");
        }
        file.write_all(&chunk).await?;
        if last.elapsed() >= Duration::from_millis(200) {
            last = Instant::now();
            let text = match total {
                Some(t) => format!("Downloading Soloist… {} of {} MB", mb(got), mb(t)),
                None => format!("Downloading Soloist… {} MB", mb(got)),
            };
            let _ = tx.send(SetupEvent::Step(text));
        }
    }
    file.flush().await?;
    if got == 0 {
        bail!("The download was empty.");
    }
    Ok(())
}

async fn extract(tarball: &Path, into: &Path) -> Result<()> {
    let out = Command::new("tar")
        .arg("-xzf")
        .arg(tarball)
        .arg("-C")
        .arg(into)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .context("run tar")?;
    if !out.status.success() {
        bail!("Couldn't unpack the download: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unique scratch dir under the system temp dir, removed on drop.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Scratch {
            let p = std::env::temp_dir().join(format!("riff-test-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Scratch(p)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn client_id_validation() {
        let good = "d420a117a32841c2b3474932e49fb54b";
        assert_eq!(validate_client_id(""), Ok(None));
        assert_eq!(validate_client_id("   "), Ok(None));
        assert_eq!(validate_client_id(good), Ok(Some(good.into())));
        assert_eq!(validate_client_id(&format!("  {good}\n")), Ok(Some(good.into())));
        assert_eq!(validate_client_id(&good.to_uppercase()), Ok(Some(good.into())));
        assert!(validate_client_id("d420a117").is_err()); // too short
        assert!(validate_client_id(&format!("{good}0")).is_err()); // too long
        assert!(validate_client_id("g420a117a32841c2b3474932e49fb54b").is_err()); // not hex
        assert!(validate_client_id("d420a117 a32841c2b3474932e49fb54").is_err()); // inner space
    }

    #[test]
    fn client_id_file_round_trip() {
        let dir = Scratch::new("cid");
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(read_client_id(&dir.0), "");
        write_client_id(&dir.0, Some(id)).unwrap();
        assert_eq!(read_client_id(&dir.0), id);
        // auth reads the same file (trimmed, one line).
        assert_eq!(std::fs::read_to_string(dir.0.join("client_id")).unwrap().trim(), id);
        write_client_id(&dir.0, None).unwrap();
        assert!(!dir.0.join("client_id").exists());
        assert_eq!(read_client_id(&dir.0), "");
        // Removing what isn't there is fine.
        write_client_id(&dir.0, None).unwrap();
        // A missing data dir is created.
        let nested = dir.0.join("a/b");
        write_client_id(&nested, Some(id)).unwrap();
        assert_eq!(read_client_id(&nested), id);
    }

    #[test]
    fn effective_client_id_falls_back_to_the_shared_one() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(effective_client_id(id), id);
        assert_eq!(effective_client_id(""), auth::WEB_CLIENT_ID);
        assert_eq!(effective_client_id("garbage"), auth::WEB_CLIENT_ID);
    }

    #[test]
    fn api_key_validation() {
        assert_eq!(validate_api_key("spak_abc123"), Ok("spak_abc123".into()));
        assert_eq!(validate_api_key("  spak_abc123\n"), Ok("spak_abc123".into()));
        assert!(validate_api_key("").is_err());
        assert!(validate_api_key("   ").is_err());
        assert!(validate_api_key("abc123").is_err());
        assert!(validate_api_key("spak_").is_err());
        assert!(validate_api_key("spak_ab cd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn api_key_file_is_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = Scratch::new("key");
        let path = dir.0.join("soloist/api_key");
        soloist::write_secret(&path, "spak_one").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "spak_one");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        // Replacing a key keeps it private, even if the old file was looser.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        soloist::write_secret(&path, "spak_two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "spak_two");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn codesign_output_parsing() {
        let out = "Executable=/tmp/x/soloist\nIdentifier=soloist\nFormat=Mach-O thin (arm64)\nCodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=30+7 location=embedded\nAuthority=Developer ID Application: Spotify AB (2FNC3A47ZF)\nTeamIdentifier=2FNC3A47ZF\nInfo.plist=not bound\n";
        assert_eq!(parse_team_identifier(out).as_deref(), Some("2FNC3A47ZF"));
        // Unsigned / ad-hoc binaries have no team.
        assert_eq!(parse_team_identifier("Executable=/x\nSignature=adhoc\nTeamIdentifier=not set\n").as_deref(), Some("not set"));
        assert_eq!(parse_team_identifier("/x: code object is not signed at all\n"), None);
        assert_eq!(parse_team_identifier(""), None);
        // Only the team line counts, not a lookalike inside another line.
        assert_eq!(parse_team_identifier("Authority=TeamIdentifier=2FNC3A47ZF\n"), None);
    }

    #[test]
    fn signature_needs_spotify_team_and_a_clean_verify() {
        assert!(signature_accepted(Some("2FNC3A47ZF"), true));
        assert!(!signature_accepted(Some("2FNC3A47ZF"), false));
        assert!(!signature_accepted(Some("AAAAAAAAAA"), true));
        assert!(!signature_accepted(Some("not set"), true));
        assert!(!signature_accepted(None, true));
    }

    #[test]
    fn soloist_status_from_files() {
        let dir = Scratch::new("status");
        let sol = dir.0.join("soloist");
        assert_eq!(soloist::status_in(&sol), soloist::Status::NotInstalled);
        std::fs::create_dir_all(sol.join("data")).unwrap();
        std::fs::write(sol.join("soloist"), b"#!/bin/sh\n").unwrap();
        assert_eq!(soloist::status_in(&sol), soloist::Status::NotPaired);
        // An unpaired run leaves files in the data dir; that is not a session.
        std::fs::write(sol.join("data/.device_id"), b"x").unwrap();
        std::fs::create_dir_all(sol.join("data/cache")).unwrap();
        std::fs::write(sol.join("api_key"), b"spak_x").unwrap();
        assert_eq!(soloist::status_in(&sol), soloist::Status::NotPaired);
        std::fs::create_dir_all(sol.join("data/settings")).unwrap();
        assert_eq!(soloist::status_in(&sol), soloist::Status::NotPaired);
        std::fs::write(sol.join("data/settings/prefs"), b"x").unwrap();
        assert_eq!(soloist::status_in(&sol), soloist::Status::Ready);
        // No key, no Ready.
        std::fs::remove_file(sol.join("api_key")).unwrap();
        assert_eq!(soloist::status_in(&sol), soloist::Status::NotPaired);
    }

    #[test]
    fn version_is_shortened() {
        assert_eq!(short_version("soloist 1.4.0.26 build 1796040106 (2026-11-30)\n"), "v1.4.0.26");
        assert_eq!(short_version("\n  1.2.3 \n"), "v1.2.3");
        assert_eq!(short_version("soloist dev"), "soloist dev");
        assert_eq!(short_version(""), "");
    }

    /// Needs macOS: a binary Spotify didn't sign must be refused, and the
    /// message names the team that did sign it.
    #[cfg(target_os = "macos")]
    #[test]
    fn unsigned_or_foreign_binaries_are_refused() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        // /bin/ls is Apple-signed (platform binary, no team id).
        let err = rt.block_on(verify_signature(Path::new("/bin/ls"))).unwrap_err().to_string();
        assert!(err.contains("isn't signed by Spotify"), "{err}");
        // A script has no signature at all.
        let dir = Scratch::new("sig");
        let fake = dir.0.join("soloist");
        std::fs::write(&fake, b"#!/bin/sh\necho hi\n").unwrap();
        let err = rt.block_on(verify_signature(&fake)).unwrap_err().to_string();
        assert!(err.contains("isn't signed by Spotify"), "{err}");
    }

    #[test]
    fn megabytes() {
        assert_eq!(mb(0), "0.0");
        assert_eq!(mb(1_572_864), "1.5");
    }
}

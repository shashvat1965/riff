//! Spotify Soloist backend.
//!
//! Soloist is Spotify's official headless Connect client. Riff launches it as a
//! background process and drives it over its local WebSocket control API
//! (`--ws 127.0.0.1:PORT`), so playback uses Spotify's own sanctioned audio path
//! instead of librespot (which Spotify now refuses audio keys to).
//!
//! The binary is not bundled (Spotify forbids redistribution); the user installs
//! it into `data_dir()/soloist/soloist` and supplies their own API key.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::auth;

pub const DEVICE_NAME: &str = "Riff";

pub fn soloist_dir() -> PathBuf {
    auth::data_dir().join("soloist")
}
pub fn binary_path() -> PathBuf {
    soloist_dir().join("soloist")
}
pub fn data_dir() -> PathBuf {
    soloist_dir().join("data")
}
pub fn key_path() -> PathBuf {
    soloist_dir().join("api_key")
}

pub fn is_installed() -> bool {
    binary_path().exists() && key_path().exists()
}

/// True once Soloist has a stored Connect session (i.e. it has been paired).
pub fn is_paired() -> bool {
    paired_in(&data_dir())
}

/// Pairing is inferred from a non-empty `settings/` dir under Soloist's data
/// dir (what packaging/install-soloist.sh checks). Any other file there
/// (`.device_id`, `cache`, ...) appears on an unpaired first run too.
pub fn paired_in(data: &std::path::Path) -> bool {
    data.join("settings").read_dir().map(|mut d| d.next().is_some()).unwrap_or(false)
}

/// Where Soloist stands, for the Settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    /// The binary is there but there is no API key or no stored session yet.
    NotPaired,
    Ready,
}

pub fn status() -> Status {
    status_in(&soloist_dir())
}

pub fn status_in(dir: &std::path::Path) -> Status {
    if !dir.join("soloist").exists() {
        Status::NotInstalled
    } else if dir.join("api_key").exists() && paired_in(&dir.join("data")) {
        Status::Ready
    } else {
        Status::NotPaired
    }
}

/// Soloist ships for Apple Silicon Macs only.
pub fn supported() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

/// `soloist --version` as `v1.4.0.26`, or None when it can't be run.
pub async fn version() -> Option<String> {
    let bin = binary_path();
    if !bin.exists() {
        return None;
    }
    let out = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new(&bin).arg("--version").stdin(Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).to_string();
    Some(crate::settings::short_version(&text)).filter(|v| !v.is_empty())
}

/// Write a secret (the API key) readable by this user only: the file is
/// created 0600, never briefly world-readable.
pub fn write_secret(path: &std::path::Path, content: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?; // a pre-existing file keeps its old mode otherwise
    }
    f.write_all(content.as_bytes())
}

fn read_api_key() -> Result<String> {
    let key = std::fs::read_to_string(key_path()).context("read Soloist API key")?;
    Ok(key.trim().to_string())
}

/// A raw event from Soloist's WebSocket (a parsed JSON object with a `type`).
pub type RawEvent = Value;

pub struct Soloist {
    child: parking_lot::Mutex<Child>,
    cmd_tx: mpsc::UnboundedSender<Value>,
}

/// PID of the running Soloist child, so the app can kill it on quit (process
/// exit doesn't run destructors, and an orphaned Soloist would keep holding
/// the Connect device).
pub static CHILD_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// PID of a `--pair` run in progress, killed on quit like the player.
static PAIR_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn kill_running() {
    for pid in [CHILD_PID.swap(0, std::sync::atomic::Ordering::SeqCst), PAIR_PID.swap(0, std::sync::atomic::Ordering::SeqCst)] {
        if pid != 0 {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
        }
    }
}

/// Stop every Soloist of ours (Riff's own child, a pairing run, leftovers):
/// it locks its data dir, so a new binary or session can't start before. Blocks
/// for up to a few seconds; call from a blocking context.
pub fn stop_all() {
    kill_running();
    kill_stale();
}

/// Soloist processes running our binary, with their parent pid.
fn soloist_procs() -> Vec<(u32, u32)> {
    let bin = binary_path();
    let Ok(out) = std::process::Command::new("pgrep").arg("-f").arg(bin.as_os_str()).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().parse::<u32>().ok())
        .filter_map(|pid| {
            let o = std::process::Command::new("ps").args(["-o", "ppid=", "-p", &pid.to_string()]).output().ok()?;
            let ppid = String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok()?;
            Some((pid, ppid))
        })
        .collect()
}

fn ps_field(pid: u32, field: &str) -> Option<String> {
    let o = std::process::Command::new("ps").args(["-o", field, "-p", &pid.to_string()]).output().ok()?;
    let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// The live app that owns a Soloist process: walk up past Soloist's own helper
/// processes to the first non-Soloist ancestor. None if the chain reaches
/// launchd (pid 1), i.e. its Riff is gone.
fn owner_of(ppid: u32) -> Option<u32> {
    let bin = binary_path().to_string_lossy().to_string();
    let mut cur = ppid;
    for _ in 0..8 {
        if cur <= 1 {
            return None;
        }
        let comm = ps_field(cur, "comm=")?;
        if comm != bin && !comm.ends_with("/soloist") {
            return Some(cur);
        }
        cur = ps_field(cur, "ppid=")?.parse().ok()?;
    }
    None
}

/// Pids of Soloists another running app owns (we must not touch those).
pub fn owned_by_other_riff() -> Vec<u32> {
    let me = std::process::id();
    soloist_procs()
        .into_iter()
        .filter(|&(_, ppid)| owner_of(ppid).is_some_and(|o| o != me))
        .map(|(pid, _)| pid)
        .collect()
}

/// Kill Soloist processes left over from a crashed Riff: ones whose parent
/// Riff is gone. A Soloist owned by another running Riff is left alone;
/// killing it silently broke that app's playback.
fn kill_stale() {
    let me = std::process::id();
    let orphans: Vec<u32> = soloist_procs()
        .into_iter()
        .filter(|&(_, ppid)| owner_of(ppid).is_none_or(|o| o == me))
        .map(|(pid, _)| pid)
        .collect();
    if orphans.is_empty() {
        return;
    }
    log::warn!("soloist: stopping {} leftover instance(s)", orphans.len());
    let alive = |pid: u32| std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().map(|s| s.success()).unwrap_or(false);
    for &pid in &orphans {
        let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
    }
    // It holds a lock on the data dir until it has fully exited; a new
    // instance started before then refuses to run.
    for i in 0..40 {
        if !orphans.iter().any(|&p| alive(p)) {
            return;
        }
        if i == 20 {
            for &pid in &orphans {
                let _ = std::process::Command::new("kill").args(["-9", &pid.to_string()]).status();
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

impl Soloist {
    /// Launch Soloist with the WebSocket API enabled, connect to it, and return
    /// a handle plus a receiver of raw server events. Must run on tokio.
    pub async fn start() -> Result<(Soloist, mpsc::UnboundedReceiver<RawEvent>)> {
        let bin = binary_path();
        if !bin.exists() {
            bail!("Soloist is not installed at {}", bin.display());
        }
        let key = read_api_key()?;
        let data = data_dir();
        std::fs::create_dir_all(&data).ok();
        // Another running Riff (e.g. the user's app while a test runs) owns
        // the data dir: don't steal or kill its player.
        let others = owned_by_other_riff();
        if !others.is_empty() {
            bail!("Soloist is in use by another running Riff (pid {:?})", others);
        }
        kill_stale();
        // Clear any stale port files from a previous crash.
        let _ = std::fs::remove_file(data.join("ws.port"));
        let _ = std::fs::remove_file(data.join("ws.addr"));

        let mut child = Command::new(&bin)
            .arg("--device-name")
            .arg(DEVICE_NAME)
            .arg("--api-key")
            .arg(&key)
            .arg("--data-dir")
            .arg(&data)
            .arg("--cache-dir")
            .arg(soloist_dir().join("cache"))
            // Soloist's cache is unbounded by default; it filled the disk once.
            .arg("--cache-size")
            .arg("1024")
            .arg("--ws")
            .arg("127.0.0.1:0") // OS picks a free port; discovered via ws.port
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("spawn soloist")?;

        if let Some(pid) = child.id() {
            CHILD_PID.store(pid, std::sync::atomic::Ordering::SeqCst);
        }
        // Forward Soloist's own stdout/stderr into the log for diagnostics.
        pipe_logs(child.stdout.take(), "soloist/out");
        pipe_logs(child.stderr.take(), "soloist/err");

        let (addr, port) = discover_ws(&data, &mut child).await?;
        let url = format!("ws://{addr}:{port}");
        log::info!("soloist: connecting to {url}");
        let (ws, _) = tokio_tungstenite::connect_async(&url).await.context("connect soloist ws")?;
        let (mut write, mut read) = ws.split();

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Value>();
        let (evt_tx, evt_rx) = mpsc::unbounded_channel::<RawEvent>();

        // Writer task: serialize outgoing commands.
        crate::rt::runtime().spawn(async move {
            while let Some(v) = cmd_rx.recv().await {
                let text = v.to_string();
                if write.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });
        // Reader task: parse incoming frames and forward JSON objects.
        crate::rt::runtime().spawn(async move {
            while let Some(msg) = read.next().await {
                match msg {
                    Ok(Message::Text(t)) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&t) {
                            if evt_tx.send(v).is_err() {
                                break;
                            }
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
            log::warn!("soloist: websocket closed");
        });

        Ok((Soloist { child: parking_lot::Mutex::new(child), cmd_tx }, evt_rx))
    }

    fn send(&self, command: &str, extra: Value) {
        let mut v = json!({ "type": "command", "command": command });
        if let (Value::Object(obj), Value::Object(ex)) = (&mut v, extra) {
            obj.extend(ex);
        }
        let _ = self.cmd_tx.send(v);
    }

    /// Play a Spotify URI (track, album, playlist or episode).
    pub fn play_uri(&self, uri: &str) {
        self.send("play", json!({ "uri": uri }));
    }
    pub fn resume(&self) {
        self.send("play", json!({}));
    }
    pub fn pause(&self) {
        self.send("pause", json!({}));
    }
    pub fn next(&self) {
        self.send("skip_next", json!({}));
    }
    pub fn previous(&self) {
        self.send("skip_prev", json!({}));
    }
    pub fn seek(&self, position_ms: u64) {
        self.send("seek", json!({ "position_ms": position_ms }));
    }
    /// 0..=100
    pub fn send_pub(&self, command: &str, args: Value) {
        self.send(command, args);
    }
    pub fn set_volume(&self, volume: u8) {
        self.send("set_volume", json!({ "volume": volume.min(100) }));
    }
    pub fn add_to_queue(&self, uri: &str) {
        self.send("add_to_queue", json!({ "uri": uri }));
    }
    /// Make this the active Connect device (required before `play` with a URI
    /// switches tracks rather than resuming whatever was last playing).
    pub fn activate(&self) {
        self.send("activate", json!({}));
    }
    pub fn get_state(&self) {
        self.send("get_state", json!({}));
    }

    /// Raw command channel, for delayed commands from spawned tasks.
    pub fn sender(&self) -> mpsc::UnboundedSender<Value> {
        self.cmd_tx.clone()
    }

    pub fn kill(&self) {
        let _ = self.child.lock().start_kill();
        CHILD_PID.store(0, std::sync::atomic::Ordering::SeqCst);
    }

    pub async fn shutdown(self) {
        self.kill();
    }
}

/// Soloist writes the bound WS address/port into its data dir once the server
/// is up. Poll for them; fail if the process exits first.
async fn discover_ws(data: &std::path::Path, child: &mut Child) -> Result<(String, u16)> {
    let addr_file = data.join("ws.addr");
    let port_file = data.join("ws.port");
    for _ in 0..200 {
        // 20s
        if let Some(status) = child.try_wait().ok().flatten() {
            bail!("soloist exited before opening its websocket (status {status})");
        }
        if let (Ok(a), Ok(p)) = (std::fs::read_to_string(&addr_file), std::fs::read_to_string(&port_file)) {
            let addr = a.trim();
            if let Ok(port) = p.trim().parse::<u16>() {
                let addr = if addr.is_empty() || addr == "0.0.0.0" { "127.0.0.1".to_string() } else { addr.to_string() };
                return Ok((addr, port));
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(anyhow!("soloist did not report its websocket port within 20s"))
}

fn pipe_logs<R>(stream: Option<R>, tag: &'static str)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let Some(stream) = stream else { return };
    crate::rt::runtime().spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            log::info!("[{tag}] {line}");
        }
    });
}

/// Run Soloist in pair mode: it logs in via Connect (the user picks it in a
/// Spotify app on the LAN), stores the session, and exits. Must run on tokio.
pub async fn pair() -> Result<()> {
    let bin = binary_path();
    let key = read_api_key()?;
    let data = data_dir();
    std::fs::create_dir_all(&data).ok();
    let mut child = Command::new(&bin)
        .arg("--device-name")
        .arg(DEVICE_NAME)
        .arg("--api-key")
        .arg(&key)
        .arg("--data-dir")
        .arg(&data)
        .arg("--pair")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Cancelling the pairing (dropping this future) must not leave it listening.
        .kill_on_drop(true)
        .spawn()
        .context("spawn soloist --pair")?;
    if let Some(pid) = child.id() {
        PAIR_PID.store(pid, std::sync::atomic::Ordering::SeqCst);
    }
    pipe_logs(child.stdout.take(), "soloist/pair");
    pipe_logs(child.stderr.take(), "soloist/pair");
    let waited = tokio::time::timeout(Duration::from_secs(300), child.wait()).await;
    PAIR_PID.store(0, std::sync::atomic::Ordering::SeqCst);
    let status = waited.context("pairing timed out after 5 min")??;
    if !status.success() {
        bail!("soloist pairing failed (status {status})");
    }
    Ok(())
}

/// Install the Soloist binary from an extracted download, and save the API key.
/// `extracted` is a path to the `soloist` executable (or a dir containing it).
pub fn install(extracted: &std::path::Path, api_key: &str) -> Result<()> {
    let dir = soloist_dir();
    std::fs::create_dir_all(&dir)?;
    let src = if extracted.is_dir() {
        let cand = extracted.join("soloist");
        if cand.exists() { cand } else { find_binary(extracted).ok_or_else(|| anyhow!("no `soloist` binary under {}", extracted.display()))? }
    } else {
        extracted.to_path_buf()
    };
    let dst = binary_path();
    // Copy next to the target and rename over it: overwriting a signed binary
    // in place makes macOS kill it on the next launch (stale signature cache),
    // and a rename also works while the old one is still running.
    let tmp = dir.join("soloist.new");
    let _ = std::fs::remove_file(&tmp);
    std::fs::copy(&src, &tmp).with_context(|| format!("copy {} -> {}", src.display(), tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, &dst).with_context(|| format!("replace {}", dst.display()))?;
    std::fs::create_dir_all(data_dir())?;
    write_secret(&key_path(), api_key.trim()).context("save the Soloist API key")?;
    Ok(())
}

pub(crate) fn find_binary(dir: &std::path::Path) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(found) = find_binary(&p) {
                return Some(found);
            }
        } else if p.file_name().and_then(|n| n.to_str()) == Some("soloist") {
            return Some(p);
        }
    }
    None
}

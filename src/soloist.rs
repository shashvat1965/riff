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
    // Soloist persists its session under the data dir; `ws.port` only appears
    // while running, so pairing is inferred from a non-empty data dir.
    data_dir()
        .read_dir()
        .map(|mut d| d.any(|e| e.as_ref().map(|e| e.file_name() != "ws.port" && e.file_name() != "ws.addr").unwrap_or(false)))
        .unwrap_or(false)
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

pub fn kill_running() {
    let pid = CHILD_PID.swap(0, std::sync::atomic::Ordering::SeqCst);
    if pid != 0 {
        let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
    }
}

/// Kill Soloist processes left over from a crashed Riff (only ours: matched by
/// our binary path).
fn kill_stale() {
    let bin = binary_path();
    let running = || {
        std::process::Command::new("pgrep")
            .arg("-f")
            .arg(bin.as_os_str())
            .output()
            .map(|o| !o.stdout.is_empty())
            .unwrap_or(false)
    };
    if !running() {
        return;
    }
    log::warn!("soloist: stopping a leftover instance");
    let _ = std::process::Command::new("pkill").arg("-f").arg(bin.as_os_str()).status();
    // It holds a lock on the data dir until it has fully exited; a new
    // instance started before then refuses to run.
    for i in 0..40 {
        if !running() {
            return;
        }
        if i == 20 {
            let _ = std::process::Command::new("pkill").arg("-9").arg("-f").arg(bin.as_os_str()).status();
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
        tokio::spawn(async move {
            while let Some(v) = cmd_rx.recv().await {
                let text = v.to_string();
                if write.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });
        // Reader task: parse incoming frames and forward JSON objects.
        tokio::spawn(async move {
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
    tokio::spawn(async move {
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
        .spawn()
        .context("spawn soloist --pair")?;
    pipe_logs(child.stdout.take(), "soloist/pair");
    pipe_logs(child.stderr.take(), "soloist/pair");
    let status = tokio::time::timeout(Duration::from_secs(300), child.wait())
        .await
        .context("pairing timed out after 5 min")??;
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
    std::fs::copy(&src, &dst).with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::write(key_path(), api_key.trim())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(key_path(), std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn find_binary(dir: &std::path::Path) -> Option<PathBuf> {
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

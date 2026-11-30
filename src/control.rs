//! Local control socket for testing the running app without touching the UI.
//!
//! A Unix socket at `data_dir()/control.sock` (mode 0600, so only this user
//! can use it). One command per line, one JSON reply per line:
//!
//!   state                      -> current track, playing, position, engine
//!   play <home|liked|lib:N|playlist:ID|album:ID|artist:ID>
//!   pause | resume | toggle | next | prev
//!   seek <ms> | volume <0.0-1.0>
//!
//! Example: `echo state | nc -U ~/Library/Application\ Support/riff/control.sock`

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{mpsc, oneshot};

pub struct Request {
    pub line: String,
    pub reply: oneshot::Sender<String>,
}

pub fn socket_path() -> std::path::PathBuf {
    crate::auth::data_dir().join("control.sock")
}

/// Start listening (on the tokio runtime); requests arrive on the returned
/// receiver, to be executed on the UI thread.
pub fn listen() -> mpsc::UnboundedReceiver<Request> {
    let (tx, rx) = mpsc::unbounded_channel::<Request>();
    crate::rt::runtime().spawn(async move {
        let path = socket_path();
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => {
                log::warn!("control: bind {}: {e}", path.display());
                return;
            }
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let tx = tx.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    let (reply_tx, reply_rx) = oneshot::channel();
                    if tx.send(Request { line, reply: reply_tx }).is_err() {
                        return;
                    }
                    let reply = reply_rx.await.unwrap_or_else(|_| "{\"error\":\"app gone\"}".into());
                    if write.write_all(format!("{reply}\n").as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    rx
}

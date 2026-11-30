//! Actions behind the Settings window. Lives under `app` so it can reach
//! Root's private state (engine restart).

use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{ClipboardItem, Context, Focusable as _, Window};

use super::Root;
use crate::auth;
use crate::rt;
use crate::settings::{self as logic, SetupEvent};
use crate::soloist::{self, Status};
use crate::ui::settings::Setup;
use crate::ui::text_input::TextInputEvent;

/// Headless test runs must not open browser windows or touch a real install.
fn in_shot_mode() -> bool {
    std::env::var_os("RIFF_SHOT").is_some()
}

/// The program and arguments that start a fresh copy of the running app: the
/// `.app` bundle through `open -n` when running from one, else the executable.
pub fn relaunch_command(exe: &Path) -> (std::path::PathBuf, Vec<std::ffi::OsString>) {
    match exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")) {
        Some(bundle) => ("open".into(), vec!["-n".into(), bundle.into()]),
        None => (exe.to_path_buf(), Vec::new()),
    }
}

impl Root {
    pub(super) fn wire_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.settings.client_input.clone();
        cx.subscribe_in(&client, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
            TextInputEvent::Change(_) => {
                this.settings.client_error = None;
                this.settings.client_saved = false;
                cx.notify();
            }
            TextInputEvent::Submit => this.save_client_id(cx),
            TextInputEvent::Escape => this.close_settings(window, cx),
        })
        .detach();
        let key = self.settings.key_input.clone();
        cx.subscribe_in(&key, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
            TextInputEvent::Change(_) => {
                this.settings.key_error = None;
                this.settings.key_saved_now = false;
                cx.notify();
            }
            TextInputEvent::Submit => this.save_api_key(cx),
            TextInputEvent::Escape => this.close_settings(window, cx),
        })
        .detach();
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.menu = None;
        self.settings.open = true;
        self.settings.client_error = None;
        self.settings.client_saved = false;
        self.settings.key_error = None;
        self.settings.key_saved_now = false;
        self.settings.key_input.update(cx, |i, cx| i.set_text("", cx));
        self.refresh_settings(cx);
        let id = self.settings.saved_client_id.clone();
        self.settings.client_input.update(cx, |i, cx| i.set_text(&id, cx));
        window.focus(&self.settings.client_input.focus_handle(cx));
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.open {
            return;
        }
        self.settings.open = false;
        // The key never lingers in memory-backed UI state once the window is gone.
        self.settings.key_input.update(cx, |i, cx| i.set_text("", cx));
        window.focus(&self.root_focus);
        cx.notify();
    }

    /// Opens on launch when Soloist isn't set up (a Mac that can run it, and
    /// not someone who explicitly chose librespot).
    pub(super) fn maybe_open_settings_on_launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let librespot = std::env::var("RIFF_BACKEND").ok().as_deref() == Some("librespot");
        if soloist::supported() && !librespot && soloist::status() != Status::Ready {
            self.open_settings(window, cx);
        }
    }

    /// Re-read what is on disk (client ID, key, install state) and the version.
    fn refresh_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.saved_client_id = logic::read_client_id(&auth::data_dir());
        self.settings.key_saved = logic::read_api_key().is_some();
        self.settings.status = soloist::status();
        if self.settings.status == Status::NotInstalled {
            self.settings.version = None;
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let v = rt::run(async { Ok(soloist::version().await) }).await.ok().flatten();
            this.update(cx, |this, cx| {
                this.settings.version = v;
                cx.notify();
            })
            .ok();
        });
        self.settings.tasks.push(task);
    }

    /// Scripted UI tests must not write into a real install: they only count
    /// with their own RIFF_DATA_DIR.
    fn writes_allowed(&self) -> bool {
        !(in_shot_mode() && std::env::var_os("RIFF_DATA_DIR").is_none())
    }

    pub fn open_external(&mut self, url: &str) {
        super::popups::open_url(url);
    }

    // ---------------------------------------------------------- client ID

    /// True when the saved client ID isn't the one this run signed in with
    /// (`auth::web_client_id` is fixed at launch).
    pub fn client_id_restart_needed(&self) -> bool {
        // RIFF_CLIENT_ID wins over the file, so editing the file changes nothing.
        std::env::var_os("RIFF_CLIENT_ID").is_none()
            && logic::effective_client_id(&self.settings.saved_client_id) != auth::web_client_id()
    }

    pub fn save_client_id(&mut self, cx: &mut Context<Self>) {
        let typed = self.settings.client_input.read(cx).text();
        let id = match logic::validate_client_id(&typed) {
            Ok(id) => id,
            Err(msg) => {
                self.settings.client_error = Some(msg.into());
                self.settings.client_saved = false;
                cx.notify();
                return;
            }
        };
        if !self.writes_allowed() {
            self.settings.client_error = Some("Skipped: a test run without RIFF_DATA_DIR never writes the real data dir.".into());
            cx.notify();
            return;
        }
        match logic::write_client_id(&auth::data_dir(), id.as_deref()) {
            Ok(()) => {
                self.settings.client_error = None;
                self.settings.client_saved = true;
                self.settings.saved_client_id = id.clone().unwrap_or_default();
                // Show the normalised form (trimmed, lower case).
                let shown = id.unwrap_or_default();
                self.settings.client_input.update(cx, |i, cx| i.set_text(&shown, cx));
                log::info!("settings: client id {}", if shown.is_empty() { "reset to the shared default" } else { "saved" });
            }
            Err(e) => {
                log::warn!("settings: saving the client id failed: {e}");
                self.settings.client_error = Some(format!("Couldn't save: {e}"));
            }
        }
        cx.notify();
    }

    pub fn copy_redirect_uri(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(logic::REDIRECT_URI.to_string()));
        let at = Instant::now();
        self.settings.copied_at = Some(at);
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            this.update(cx, |this, cx| {
                if this.settings.copied_at == Some(at) {
                    this.settings.copied_at = None;
                    cx.notify();
                }
            })
            .ok();
        });
        self.settings.tasks.push(task);
    }

    /// Start a fresh copy of Riff and quit this one.
    pub fn restart_app(&mut self, cx: &mut Context<Self>) {
        if in_shot_mode() {
            log::info!("restart (suppressed in RIFF_SHOT)");
            return;
        }
        let relaunched = std::env::current_exe().map_err(anyhow::Error::from).and_then(|exe| {
            let (program, args) = relaunch_command(&exe);
            use std::os::unix::process::CommandExt as _;
            std::process::Command::new(program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .process_group(0) // outlives this process
                .spawn()
                .map(|_| ())
                .map_err(anyhow::Error::from)
        });
        match relaunched {
            Ok(()) => cx.quit(),
            Err(e) => {
                log::warn!("restart failed: {e:#}");
                self.settings.client_error = Some(format!("Couldn't restart Riff ({e}). Quit and open it again."));
                cx.notify();
            }
        }
    }

    // -------------------------------------------------------- Soloist key

    /// Validate and save the typed key. Returns it on success.
    fn validate_typed_key(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let typed = self.settings.key_input.read(cx).text();
        match logic::validate_api_key(&typed) {
            Ok(k) => Some(k),
            Err(msg) => {
                self.settings.key_error = Some(msg.into());
                self.settings.key_saved_now = false;
                cx.notify();
                None
            }
        }
    }

    pub fn save_api_key(&mut self, cx: &mut Context<Self>) {
        if self.settings.setup.busy() {
            return;
        }
        let Some(key) = self.validate_typed_key(cx) else { return };
        if !self.writes_allowed() {
            self.settings.key_error = Some("Skipped: a test run without RIFF_DATA_DIR never writes the real data dir.".into());
            cx.notify();
            return;
        }
        match soloist::write_secret(&soloist::key_path(), &key) {
            Ok(()) => {
                log::info!("settings: Soloist API key saved");
                self.settings.key_error = None;
                self.settings.key_saved_now = true;
                self.settings.key_input.update(cx, |i, cx| i.set_text("", cx));
                self.refresh_settings(cx);
                // A running Soloist keeps the key it started with.
                if self.settings.status == Status::Ready {
                    self.start_engine(cx);
                }
            }
            Err(e) => {
                log::warn!("settings: saving the key failed: {e}");
                self.settings.key_error = Some(format!("Couldn't save the key: {e}"));
            }
        }
        cx.notify();
    }

    // -------------------------------------------------------- set up playback

    pub fn start_setup(&mut self, cx: &mut Context<Self>) {
        if self.settings.setup.busy() {
            return;
        }
        if !soloist::supported() {
            self.settings.setup = Setup::Failed("Soloist is only available for Apple Silicon Macs.".into());
            cx.notify();
            return;
        }
        if !self.writes_allowed() {
            self.settings.setup = Setup::Failed("Skipped: a test run without RIFF_DATA_DIR never installs into the real data dir.".into());
            cx.notify();
            return;
        }
        // The typed key wins; otherwise the saved one.
        let typed = self.settings.key_input.read(cx).text();
        let key = if typed.trim().is_empty() {
            match logic::read_api_key() {
                Some(k) => k,
                None => {
                    self.settings.key_error = Some("Paste your Soloist API key first.".into());
                    cx.notify();
                    return;
                }
            }
        } else {
            match self.validate_typed_key(cx) {
                Some(k) => k,
                None => return,
            }
        };
        self.settings.key_error = None;
        self.settings.key_saved_now = false;
        self.settings.setup = Setup::Running("Starting…".into());

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let handle = rt::runtime().spawn(logic::run_setup(key, tx));
        self.settings.setup_abort = Some(handle.abort_handle());
        let task = cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                let last = matches!(ev, SetupEvent::Done | SetupEvent::Failed(_));
                if this.update(cx, |this, cx| this.on_setup_event(ev, cx)).is_err() || last {
                    break;
                }
            }
        });
        self.settings.tasks.push(task);
        cx.notify();
    }

    /// Stop a setup in progress (drops the download or the pairing run).
    pub fn cancel_setup(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.settings.setup_abort.take() {
            h.abort();
        }
        // The pairing child dies with its future; make sure nothing lingers.
        soloist::kill_running();
        self.settings.setup = Setup::Idle;
        self.refresh_settings(cx);
        cx.notify();
    }

    fn on_setup_event(&mut self, ev: SetupEvent, cx: &mut Context<Self>) {
        match ev {
            SetupEvent::Step(text) => self.settings.setup = Setup::Running(text),
            SetupEvent::Pairing => {
                // Installed: the key was saved with it.
                self.settings.key_input.update(cx, |i, cx| i.set_text("", cx));
                self.settings.setup = Setup::Pairing;
                self.refresh_settings(cx);
            }
            SetupEvent::Done => {
                self.settings.setup_abort = None;
                self.settings.key_input.update(cx, |i, cx| i.set_text("", cx));
                self.settings.setup = Setup::Done;
                self.refresh_settings(cx);
                log::info!("settings: Soloist set up; restarting the playback engine");
                self.start_engine(cx);
            }
            SetupEvent::Failed(msg) => {
                self.settings.setup_abort = None;
                log::warn!("settings: setup failed: {msg}");
                self.settings.setup = Setup::Failed(msg);
                self.refresh_settings(cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn relaunches_the_bundle_or_the_binary() {
        let (prog, args) = relaunch_command(Path::new("/Applications/Riff.app/Contents/MacOS/riff"));
        assert_eq!(prog, PathBuf::from("open"));
        assert_eq!(args, vec![std::ffi::OsString::from("-n"), "/Applications/Riff.app".into()]);
        let (prog, args) = relaunch_command(Path::new("/Users/me/riff/target/debug/riff"));
        assert_eq!(prog, PathBuf::from("/Users/me/riff/target/debug/riff"));
        assert!(args.is_empty());
    }
}

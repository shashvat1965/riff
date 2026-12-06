mod api;
mod app;
mod auth;
mod control;
mod engine;
mod images;
mod media;
mod menus;
mod heal;
mod history;
mod pathfinder;
mod recent;
mod spot;
mod persist;
mod rt;
mod settings;
mod shot;
mod social;
mod soloist;
mod theme;
mod ui;

use std::borrow::Cow;

use gpui::{
    App, AppContext, Application, AssetSource, Bounds, SharedString, TitlebarOptions,
    WindowBounds, WindowOptions, point, px, size,
};

struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        fn icon_bytes(path: &str) -> Option<&'static [u8]> {
            match path {
                $(concat!("icons/", $name, ".svg") => Some(include_bytes!(concat!("../assets/icons/", $name, ".svg"))),)*
                _ => None,
            }
        }
    };
}

icons!(
    "check", "check_circle", "chevron_left", "chevron_right", "clock", "close", "device_computer",
    "device_phone", "device_speaker", "devices", "dots",
    "equalizer", "heart", "heart_filled", "home", "home_filled", "library", "list", "music",
    "friends", "next", "now_playing", "pause", "play", "plus", "plus_circle", "prev", "queue", "repeat", "repeat_one",
    "search", "shuffle", "user", "verified", "volume", "volume_low", "volume_mute", "podcast", "bookmark", "lyrics", "miniplayer", "fullscreen", "fullscreen_exit", "link",
    "add_circle", "pin", "browse",
    "m_queue_add", "m_jam", "m_profile_add", "m_pencil", "m_download", "m_downloaded", "m_lock", "m_collab", "m_exclude", "m_folder", "m_share", "m_radio", "m_artist", "m_album", "m_credits", "m_external", "m_report", "m_remove", "m_trash", "m_follow", "m_unfollow", "m_block", "m_pin", "m_private", "m_settings", "m_logout", "m_support", "m_embed", "m_link", "m_playlist", "m_search", "m_blend", "m_episodes", "m_submenu", "m_backspace",
);

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(icon_bytes(path).map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// Number of Root::render calls (idle should stay flat).
pub static RENDERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub static RENDER_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Accumulates time spent in Root::render (element-tree building only).
pub struct RenderTimer(std::time::Instant);
impl RenderTimer {
    pub fn start() -> Self {
        Self(std::time::Instant::now())
    }
}
impl Drop for RenderTimer {
    fn drop(&mut self) {
        RENDER_NS.fetch_add(self.0.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
}

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Log a startup milestone once, with ms since launch (`timing:` lines).
/// Like `mark`, but logs every occurrence.
pub fn mark_each(label: &str) {
    let ms = START.get().map(|s| s.elapsed().as_millis()).unwrap_or(0);
    log::info!("timing: {label} at {ms} ms");
}

pub fn mark(label: &str) {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if seen.iter().any(|l| l == label) {
        return;
    }
    seen.push(label.to_string());
    let ms = START.get().map(|s| s.elapsed().as_millis()).unwrap_or(0);
    log::info!("timing: {label} at {ms} ms");
}

/// `RIFF_PLAY=<spotify:track:uri>`, honoured only together with RIFF_SHOT:
/// plays that track silently (volume 0) so playback can be verified headlessly.
pub fn shot_play_uri() -> Option<String> {
    std::env::var_os("RIFF_SHOT")?;
    std::env::var("RIFF_PLAY").ok().filter(|u| !u.is_empty())
}

fn main() {
    START.get_or_init(std::time::Instant::now);
    let mut logger = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("riff=info,librespot=warn"),
    );
    // Launched from Finder/Dock there is no terminal: log to ~/Library/Logs/Riff.
    use std::io::IsTerminal as _;
    if !std::io::stderr().is_terminal() && std::env::var_os("RIFF_SHOT").is_none() {
        if let Some(dir) = dirs::home_dir().map(|h| h.join("Library/Logs/Riff")) {
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("riff.log")) {
                logger.target(env_logger::Target::Pipe(Box::new(f)));
            }
        }
    }
    logger.init();
    // Panics in callbacks from Cocoa abort the process with no message (the
    // app has no terminal). Log them with a backtrace, and don't orphan Soloist.
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        log::error!("PANIC: {info}\n{bt}");
        eprintln!("PANIC: {info}\n{bt}");
        soloist::kill_running();
    }));
    // Soloist probe: spawn Soloist, dump its websocket events, optionally play a
    // track silently, then exit. Used to verify the integration against the real
    // binary.  RIFF_SOLOIST_PROBE=1  [RIFF_PLAY=spotify:track:...]
    if std::env::var_os("RIFF_SOLOIST_PROBE").is_some() {
        rt::runtime().block_on(soloist_probe());
        return;
    }

    // Start tokio before the UI so backend calls never wait on it.
    rt::runtime();
    // Terminate/interrupt/hangup skip gpui's quit hooks; stop Soloist anyway so
    // it never outlives Riff (it would keep playing and lock its data dir).
    rt::runtime().spawn(async {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
            signal(SignalKind::hangup()),
        ) else {
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
            _ = hup.recv() => {}
        }
        soloist::kill_running();
        std::process::exit(0);
    });

    mark("main: runtime up");
    Application::new().with_assets(Assets).run(|cx: &mut App| {
        mark("app run callback");
        ui::text_input::bind_keys(cx);
        menus::init(cx);
        let shot = shot::config();
        let (w, h) = shot.as_ref().map(|s| (s.width, s.height)).unwrap_or((1400., 900.));
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Riff".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.), px(24.))),
                }),
                window_min_size: Some(size(px(960.), px(600.))),
                app_id: Some("io.riff.app".into()),
                // Shot mode: never show or focus; parked off-screen below.
                show: shot.is_none(),
                focus: shot.is_none(),
                ..Default::default()
            },
            |window, cx| {
                if shot.is_some() {
                    if let Err(e) = shot::park_offscreen(window) {
                        log::error!("shot: park: {e:#}");
                    }
                }
                if let Err(e) = shot::trim_drawables(window) {
                    log::warn!("trim drawables: {e:#}");
                }
                mark("window created");
                let root = cx.new(|cx| app::Root::new(window, cx));
                mark("Root::new done");
                root
            },
        )
        .expect("open window");
        mark("window opened");
        // Process exit doesn't run destructors: stop Soloist explicitly so it
        // doesn't linger holding the Connect device.
        cx.on_app_quit(|_| {
            soloist::kill_running();
            async {}
        })
        .detach();
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        if shot.is_none() {
            cx.activate(true);
        }
    });
}

async fn soloist_probe() {
    let play = std::env::var("RIFF_PLAY").ok().filter(|u| !u.is_empty());
    let secs: u64 = std::env::var("RIFF_PROBE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    let (sol, mut events) = match soloist::Soloist::start().await {
        Ok(x) => x,
        Err(e) => {
            eprintln!("soloist probe: {e:#}");
            return;
        }
    };
    log::info!("soloist probe: connected, listening {secs}s");
    // Commands bounce with "command requires authentication" until Soloist
    // restores its session; wait for auth_state.logged_in first.
    let login_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        match tokio::time::timeout_at(login_deadline, events.recv()).await {
            Ok(Some(v)) => {
                let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("?");
                log::info!("EVENT {ty}: {}", serde_json::to_string(&v).unwrap_or_default());
                if ty == "auth_state" && v.get("logged_in").and_then(|b| b.as_bool()) == Some(true) {
                    break;
                }
            }
            _ => {
                log::warn!("soloist probe: never logged in");
                sol.shutdown().await;
                return;
            }
        }
    }
    sol.get_state();
    if let Some(uri) = play {
        // Silent verification: start muted, then play.
        sol.set_volume(0);
        sol.activate();
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        log::info!("soloist probe: play {uri}");
        sol.play_uri(&uri);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            ev = events.recv() => match ev {
                Some(v) => {
                    let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("?");
                    // Print the full JSON of each event so the mapping can be built.
                    log::info!("EVENT {ty}: {}", serde_json::to_string(&v).unwrap_or_default());
                }
                None => { log::warn!("soloist probe: event stream ended"); break; }
            }
        }
    }
    sol.shutdown().await;
    log::info!("soloist probe: done");
}

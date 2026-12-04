//! Audio engine. Two backends behind one interface; the queue lives in the UI.
//!
//! - **Soloist** (preferred): Spotify's official headless Connect client,
//!   driven over its local WebSocket API. Its events are translated into
//!   librespot `PlayerEvent`s so the app's playback logic is backend-agnostic.
//! - **librespot**: the original in-process player. Spotify refuses audio keys
//!   to librespot on newer accounts, so it is only a fallback when Soloist is
//!   not installed (or `RIFF_BACKEND=librespot`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use librespot_core::authentication::Credentials;
use librespot_core::cache::Cache;
use librespot_core::config::SessionConfig;
use librespot_core::{Session, SpotifyUri};
use librespot_playback::audio_backend;
use librespot_playback::config::{AudioFormat, Bitrate, PlayerConfig};
use librespot_playback::mixer::softmixer::SoftMixer;
use librespot_playback::mixer::{Mixer, MixerConfig};
use librespot_playback::player::{Player, PlayerEvent};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::auth::{self, STREAM_CLIENT_ID, STREAM_SCOPES};
use crate::soloist::{self, Soloist};

pub type Events = UnboundedReceiver<PlayerEvent>;

pub struct Engine {
    inner: Inner,
    /// RIFF_SHOT + RIFF_PLAY runs must stay silent: the volume is pinned to 0.
    silent: bool,
}

enum Inner {
    Librespot(LibrespotBackend),
    Soloist(SoloistBackend),
}

impl Engine {
    /// Must run on the tokio runtime.
    pub async fn start(http: reqwest::Client) -> Result<(Arc<Engine>, Events)> {
        // Headless test runs (a RIFF_PLAY check or a click script) stay silent.
        let silent = crate::shot_play_uri().is_some() || std::env::var_os("RIFF_SCRIPT").is_some();
        let force_librespot = std::env::var("RIFF_BACKEND").ok().as_deref() == Some("librespot");
        if soloist::is_installed() && !force_librespot {
            match SoloistBackend::start(silent).await {
                Ok((b, events)) => {
                    log::info!("engine: using Soloist");
                    return Ok((Arc::new(Engine { inner: Inner::Soloist(b), silent }), events));
                }
                Err(err) => log::error!("engine: Soloist failed, falling back to librespot: {err:#}"),
            }
        }
        log::info!("engine: using librespot");
        let (b, events) = LibrespotBackend::start(http, silent).await?;
        Ok((Arc::new(Engine { inner: Inner::Librespot(b), silent }), events))
    }

    pub fn backend_name(&self) -> &'static str {
        match &self.inner {
            Inner::Librespot(_) => "librespot",
            Inner::Soloist(_) => "soloist",
        }
    }

    /// True once the backend's connection is gone and needs `reconnect`.
    pub fn session_invalid(&self) -> bool {
        match &self.inner {
            Inner::Librespot(b) => b.session.lock().is_invalid(),
            Inner::Soloist(_) => false,
        }
    }

    /// Must run on the tokio runtime.
    pub async fn reconnect(&self) -> Result<()> {
        match &self.inner {
            Inner::Librespot(b) => b.reconnect().await,
            Inner::Soloist(_) => Ok(()),
        }
    }

    pub fn load(&self, uri: &str, play: bool, position_ms: u32) {
        match &self.inner {
            Inner::Librespot(b) => match SpotifyUri::from_uri(uri) {
                Ok(id) => b.player.load(id, play, position_ms),
                Err(err) => log::warn!("bad uri {uri}: {err}"),
            },
            Inner::Soloist(b) => b.load(uri, play, position_ms),
        }
    }

    pub fn preload(&self, uri: &str) {
        if let Inner::Librespot(b) = &self.inner {
            if let Ok(id) = SpotifyUri::from_uri(uri) {
                b.player.preload(id);
            }
        }
    }

    pub fn play(&self) {
        match &self.inner {
            Inner::Librespot(b) => b.player.play(),
            Inner::Soloist(b) => b.play(),
        }
    }

    pub fn pause(&self) {
        match &self.inner {
            Inner::Librespot(b) => b.player.pause(),
            Inner::Soloist(b) => b.sol.pause(),
        }
    }

    pub fn seek(&self, ms: u32) {
        match &self.inner {
            Inner::Librespot(b) => b.player.seek(ms),
            Inner::Soloist(b) => b.seek(ms),
        }
    }

    /// 0.0 ..= 1.0
    pub fn set_volume(&self, v: f32) {
        if self.silent {
            return;
        }
        let v = v.clamp(0.0, 1.0);
        match &self.inner {
            Inner::Librespot(b) => b.mixer.set_volume((v * u16::MAX as f32) as u16),
            Inner::Soloist(b) => {
                let vol = (v * 100.0).round() as u8;
                b.state.lock().want_volume = Some(vol);
                b.sol.set_volume(vol);
            }
        }
    }

    pub fn shutdown(&self) {
        if let Inner::Soloist(b) = &self.inner {
            b.sol.kill();
        }
    }
}

// ------------------------------------------------------------------ librespot

struct LibrespotBackend {
    session: Mutex<Session>,
    player: Arc<Player>,
    mixer: Arc<SoftMixer>,
}

impl LibrespotBackend {
    async fn start(http: reqwest::Client, silent: bool) -> Result<(Self, Events)> {
        let cache = open_cache()?;
        let config = session_config();

        let mixer = Arc::new(SoftMixer::open(MixerConfig::default())?);
        if silent {
            mixer.set_volume(0);
        }
        let backend = audio_backend::find(None).context("no audio backend")?;
        let player_config = PlayerConfig {
            bitrate: Bitrate::Bitrate320,
            position_update_interval: Some(Duration::from_millis(1000)),
            ..Default::default()
        };
        // The player needs a session object up front; the real one replaces it below.
        let placeholder = Session::new(config.clone(), Some(cache.clone()));
        let player = Player::new(player_config, placeholder, mixer.get_soft_volume(), move || {
            backend(None, AudioFormat::default())
        });
        let events = player.get_player_event_channel();

        let session = match connect_cached(&cache, &config, &player).await {
            Some(s) => s,
            None => {
                let token = auth::login(&http, STREAM_CLIENT_ID, STREAM_SCOPES).await?;
                let creds = Credentials::with_access_token(token.access_token);
                connect_session(&cache, &config, creds, &player)
                    .await
                    .context("connect librespot session (Spotify Premium is required)")?
            }
        };
        Ok((LibrespotBackend { session: Mutex::new(session), player, mixer }, events))
    }

    async fn reconnect(&self) -> Result<()> {
        let cache = open_cache()?;
        let session = connect_cached(&cache, &session_config(), &self.player)
            .await
            .ok_or_else(|| anyhow!("cached credentials missing or rejected"))?;
        *self.session.lock() = session;
        Ok(())
    }
}

fn open_cache() -> Result<Cache> {
    let dir = auth::data_dir();
    Ok(Cache::new(
        Some(dir.join("librespot")),
        None,
        Some(dir.join("audio")),
        Some(2 * 1024 * 1024 * 1024),
    )?)
}

fn session_config() -> SessionConfig {
    SessionConfig {
        client_id: STREAM_CLIENT_ID.to_string(),
        ..Default::default()
    }
}

async fn connect_cached(cache: &Cache, config: &SessionConfig, player: &Arc<Player>) -> Option<Session> {
    let creds = cache.credentials()?;
    match connect_session(cache, config, creds, player).await {
        Ok(s) => Some(s),
        Err(err) => {
            log::warn!("cached streaming credentials rejected: {err:#}");
            None
        }
    }
}

async fn connect_session(cache: &Cache, config: &SessionConfig, creds: Credentials, player: &Arc<Player>) -> Result<Session> {
    let session = Session::new(config.clone(), Some(cache.clone()));
    session.connect(creds, true).await?;
    player.set_session(session.clone());
    Ok(session)
}

// -------------------------------------------------------------------- Soloist

/// What Riff asked for vs. what Soloist reports, shared with the event task.
#[derive(Default)]
struct SolState {
    /// The track Riff last loaded.
    requested: Option<String>,
    /// A `load(.., play=false, ..)` waiting for the first `play()`: starting
    /// playback just to pause it would leak a moment of audio.
    pending: Option<(String, u32)>,
    /// The track Soloist currently reports.
    current: Option<String>,
    status: String,
    position_ms: u32,
    /// Last position_sync: (position, when received, speed), to extrapolate.
    synced: Option<(u32, std::time::Instant, f64)>,
    active: bool,
    /// Volume Riff wants (0-100). Soloist ignores set_volume until it is the
    /// active device, so it is re-applied whenever it becomes active.
    want_volume: Option<u8>,
}

impl SolState {
    fn now_position(&self) -> u32 {
        match self.synced {
            Some((p, at, speed)) if speed > 0.0 => p + (at.elapsed().as_millis() as f64 * speed) as u32,
            Some((p, _, _)) => p,
            None => self.position_ms,
        }
    }
}

struct SoloistBackend {
    sol: Soloist,
    state: Arc<Mutex<SolState>>,
}

impl SoloistBackend {
    async fn start(silent: bool) -> Result<(Self, Events)> {
        let (sol, mut raw) = Soloist::start().await?;
        // Commands are rejected until the stored session is restored.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        let mut early = Vec::new();
        loop {
            match tokio::time::timeout_at(deadline, raw.recv()).await {
                Ok(Some(v)) => {
                    let logged_in = v.get("type").and_then(|t| t.as_str()) == Some("auth_state")
                        && v.get("logged_in").and_then(|b| b.as_bool()) == Some(true);
                    early.push(v);
                    if logged_in {
                        break;
                    }
                }
                Ok(None) => bail!("Soloist closed its connection during login"),
                Err(_) => {
                    sol.kill();
                    bail!("Soloist did not log in within 25 s (not paired yet?)");
                }
            }
        }
        if silent {
            sol.set_volume(0);
        }

        let state = Arc::new(Mutex::new(SolState::default()));
        let (tx, rx) = mpsc::unbounded_channel::<PlayerEvent>();
        let st = state.clone();
        let cmd = sol.sender();
        crate::rt::runtime().spawn(async move {
            for v in early {
                translate(&v, &st, &tx, &cmd);
            }
            while let Some(v) = raw.recv().await {
                translate(&v, &st, &tx, &cmd);
            }
            log::warn!("soloist: event stream ended");
        });
        Ok((SoloistBackend { sol, state }, rx))
    }

    fn ensure_active(&self) {
        if !self.state.lock().active {
            self.sol.activate();
        }
    }

    fn load(&self, uri: &str, play: bool, position_ms: u32) {
        {
            let mut st = self.state.lock();
            st.requested = Some(uri.to_string());
            if !play {
                st.pending = Some((uri.to_string(), position_ms));
                return;
            }
            st.pending = None;
        }
        self.start_track(uri, position_ms);
    }

    fn start_track(&self, uri: &str, position_ms: u32) {
        // No `activate` first: playing a URI makes Soloist the active device
        // by itself, and activating would resume the account's previous
        // track for a moment before switching (audible).
        self.sol.play_uri(uri);
        if position_ms > 1000 {
            // Seeking before the track has loaded is ignored; give it a moment.
            let tx = self.sol.sender();
            crate::rt::runtime().spawn(async move {
                tokio::time::sleep(Duration::from_millis(700)).await;
                let _ = tx.send(serde_json::json!({ "type": "command", "command": "seek", "position_ms": position_ms }));
            });
        }
    }

    fn play(&self) {
        let pending = self.state.lock().pending.take();
        match pending {
            Some((uri, pos)) => self.start_track(&uri, pos),
            None => {
                self.ensure_active();
                self.sol.resume();
            }
        }
    }

    fn seek(&self, ms: u32) {
        let mut st = self.state.lock();
        if let Some((_, pos)) = st.pending.as_mut() {
            *pos = ms;
            return;
        }
        drop(st);
        self.sol.seek(ms as u64);
    }
}

impl Drop for SoloistBackend {
    fn drop(&mut self) {
        self.sol.kill();
    }
}

/// The track URI an event reports. Soloist sends `"uri": ""` while it
/// resumes a session; that's "unknown", not a track change (treating it as one
/// faked an end-of-track and skipped the song).
fn uri_of(v: &Value) -> Option<String> {
    v.get("item")
        .and_then(|i| i.get("uri"))
        .and_then(|u| u.as_str())
        .filter(|u| !u.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod uri_tests {
    #[test]
    fn empty_uri_is_no_track() {
        assert_eq!(super::uri_of(&serde_json::json!({"item": {"uri": ""}})), None);
        assert_eq!(
            super::uri_of(&serde_json::json!({"item": {"uri": "spotify:track:x"}})).as_deref(),
            Some("spotify:track:x")
        );
    }
}

/// Map one Soloist WebSocket event onto librespot-style player events.
fn translate(v: &Value, st: &Mutex<SolState>, tx: &UnboundedSender<PlayerEvent>, cmd: &UnboundedSender<Value>) {
    let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    if log::log_enabled!(log::Level::Debug) && ty != "position_sync" {
        let mut raw = v.to_string();
        raw.truncate(300);
        log::debug!("soloist event: {raw}");
    }
    let mut s = st.lock();
    let id = |u: &str| SpotifyUri::from_uri(u).ok();
    let emit = |ev: PlayerEvent| {
        let _ = tx.send(ev);
    };
    match ty {
        "device_changed" | "auth_state" => {
            if let Some(a) = v.get("is_active").and_then(|b| b.as_bool()) {
                let became_active = a && !s.active;
                let lost_control = !a && s.active;
                s.active = a;
                // Another Spotify app took playback over: show Riff as paused
                // (and don't mistake what that app plays for our track ending).
                if lost_control {
                    if let Some(track_id) = s.current.clone().and_then(|u| SpotifyUri::from_uri(&u).ok()) {
                        let position_ms = s.now_position();
                        let _ = tx.send(PlayerEvent::Paused { play_request_id: 0, track_id, position_ms });
                    }
                }
                if became_active {
                    if let Some(vol) = s.want_volume {
                        let _ = cmd.send(serde_json::json!({ "type": "command", "command": "set_volume", "volume": vol }));
                    }
                    // Riff runs its own queue, shuffle and repeat and hands
                    // Soloist one track at a time. Soloist's own modes carry
                    // over from whatever app used the account last; with
                    // repeat-context on, a one-track context loops instead of
                    // ending, so Riff's next song never comes (and Spotify's
                    // app shows repeat on). Turn them all off.
                    for c in ["set_repeat_context", "set_repeat_track", "set_shuffle"] {
                        let _ = cmd.send(serde_json::json!({ "type": "command", "command": c, "enabled": false }));
                    }
                }
            }
        }
        "playback_state" | "track_changed" => {
            if let Some(u) = uri_of(v) {
                let prev = s.current.replace(u.clone());
                // Soloist moved off the track Riff asked for on its own (the
                // track finished and its context continued): that's Riff's
                // end-of-track, so Riff advances its own queue.
                // (No status check: at the boundary Soloist reports `buffering`.
                // Riff updates `requested` before loading anything itself, so a
                // change it caused never matches here.)
                if let (Some(prev), Some(req)) = (prev, s.requested.clone()) {
                    if prev == req && u != req && s.pending.is_none() && s.active {
                        if let Some(track_id) = id(&req) {
                            emit(PlayerEvent::EndOfTrack { play_request_id: 0, track_id });
                        }
                    }
                }
            }
            if ty == "playback_state" {
                if let Some(status) = v.get("status").and_then(|x| x.as_str()) {
                    s.status = status.to_string();
                }
                if let Some(p) = v.pointer("/position/position_ms").and_then(|x| x.as_u64()) {
                    s.position_ms = p as u32;
                }
                if let Some(a) = v.get("is_active").and_then(|b| b.as_bool()) {
                    s.active = a;
                }
            }
        }
        // Until Riff is the active device, Soloist reports the account's
        // session (e.g. the last track some other app left paused), not what
        // Riff restored. Don't let that overwrite Riff's track or position.
        "playback_changed" | "position_sync" if !s.active => {}
        "playback_changed" => {
            let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let was = std::mem::replace(&mut s.status, status.clone());
            let Some(cur) = s.current.clone() else { return };
            let Some(track_id) = id(&cur) else { return };
            let position_ms = s.now_position();
            // Freeze the clock at the pause point so the next sync starts there.
            s.synced = Some((position_ms, std::time::Instant::now(), if status == "playing" { 1.0 } else { 0.0 }));
            if status == "playing" && s.requested.as_deref() == Some(cur.as_str()) {
                crate::mark_each("requested track playing");
            } else if status == "playing" {
                crate::mark_each("OTHER track playing");
            }
            match status.as_str() {
                "playing" => emit(PlayerEvent::Playing { play_request_id: 0, track_id, position_ms }),
                "paused" => emit(PlayerEvent::Paused { play_request_id: 0, track_id, position_ms }),
                // The single track Riff asked for ran out with nothing after it.
                "idle" if was == "playing" && s.requested.as_deref() == Some(cur.as_str()) => {
                    emit(PlayerEvent::EndOfTrack { play_request_id: 0, track_id })
                }
                _ => {}
            }
        }
        "position_sync" => {
            let Some(p) = v.pointer("/position/position_ms").and_then(|x| x.as_u64()) else { return };
            s.position_ms = p as u32;
            let speed = v.pointer("/position/speed").and_then(|x| x.as_f64()).unwrap_or(0.0);
            // Buffering reports speed 0 at position 0; don't let it reset the clock.
            if speed > 0.0 || p > 0 {
                s.synced = Some((p as u32, std::time::Instant::now(), speed));
            }
            let Some(cur) = s.current.clone() else { return };
            let Some(track_id) = id(&cur) else { return };
            // Only report positions while actually advancing; buffering emits
            // speed 0 at position 0, which would yank the progress bar back.
            if speed > 0.0 {
                emit(PlayerEvent::PositionCorrection { play_request_id: 0, track_id, position_ms: p as u32 });
            }
        }
        "error" => {
            let msg = v.get("message").and_then(|m| m.as_str()).unwrap_or("");
            log::warn!("soloist: {msg}");
        }
        _ => {}
    }
}

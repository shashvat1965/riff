//! Audio engine: a librespot session + player playing through rodio.
//! Riff is its own playback device; the queue lives in the UI (`playback.rs`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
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
use tokio::sync::mpsc::UnboundedReceiver;

use crate::auth::{self, STREAM_CLIENT_ID, STREAM_SCOPES};

pub struct Engine {
    session: Mutex<Session>,
    player: Arc<Player>,
    mixer: Arc<SoftMixer>,
    /// RIFF_SHOT + RIFF_PLAY runs must stay silent: the volume is pinned to 0.
    silent: bool,
}

pub type Events = UnboundedReceiver<PlayerEvent>;

impl Engine {
    /// Must run on the tokio runtime.
    pub async fn start(http: reqwest::Client) -> Result<(Arc<Engine>, Events)> {
        let cache = open_cache()?;
        let config = session_config();
        let silent = crate::shot_play_uri().is_some();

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
        let engine = Engine {
            session: Mutex::new(session),
            player,
            mixer,
            silent,
        };
        Ok((Arc::new(engine), events))
    }

    /// True once librespot has torn the session down (network drop, server
    /// kick). The player is useless until `reconnect` succeeds.
    pub fn session_invalid(&self) -> bool {
        self.session.lock().is_invalid()
    }

    /// Open a fresh session from the cached credentials and hand it to the
    /// running player, so the event channel and mixer survive. Never opens the
    /// browser. Must run on the tokio runtime.
    pub async fn reconnect(&self) -> Result<()> {
        let cache = open_cache()?;
        let session = connect_cached(&cache, &session_config(), &self.player)
            .await
            .ok_or_else(|| anyhow!("cached credentials missing or rejected"))?;
        *self.session.lock() = session;
        Ok(())
    }

    pub fn load(&self, uri: &str, play: bool, position_ms: u32) {
        match SpotifyUri::from_uri(uri) {
            Ok(id) => self.player.load(id, play, position_ms),
            Err(err) => log::warn!("bad uri {uri}: {err}"),
        }
    }

    pub fn preload(&self, uri: &str) {
        if let Ok(id) = SpotifyUri::from_uri(uri) {
            self.player.preload(id);
        }
    }

    pub fn play(&self) {
        self.player.play();
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn seek(&self, ms: u32) {
        self.player.seek(ms);
    }

    /// 0.0 ..= 1.0
    pub fn set_volume(&self, v: f32) {
        if self.silent {
            return;
        }
        self.mixer.set_volume((v.clamp(0.0, 1.0) * u16::MAX as f32) as u16);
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

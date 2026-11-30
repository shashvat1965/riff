//! Audio engine: a librespot session + player playing through rodio.
//! Riff is its own playback device; the queue lives in the UI (`playback.rs`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use librespot_core::authentication::Credentials;
use librespot_core::cache::Cache;
use librespot_core::config::SessionConfig;
use librespot_core::{Session, SpotifyUri};
use librespot_playback::audio_backend;
use librespot_playback::config::{AudioFormat, Bitrate, PlayerConfig};
use librespot_playback::mixer::softmixer::SoftMixer;
use librespot_playback::mixer::{Mixer, MixerConfig};
use librespot_playback::player::{Player, PlayerEvent};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::auth::{self, STREAM_CLIENT_ID, STREAM_SCOPES};

pub struct Engine {
    pub session: Session,
    player: Arc<Player>,
    mixer: Arc<SoftMixer>,
}

pub type Events = UnboundedReceiver<PlayerEvent>;

impl Engine {
    /// Must run on the tokio runtime.
    pub async fn start(http: reqwest::Client) -> Result<(Arc<Engine>, Events)> {
        let dir = auth::data_dir();
        let cache = Cache::new(
            Some(dir.join("librespot")),
            None,
            Some(dir.join("audio")),
            Some(2 * 1024 * 1024 * 1024),
        )?;
        let config = SessionConfig {
            client_id: STREAM_CLIENT_ID.to_string(),
            ..Default::default()
        };

        let session = match cache.credentials() {
            Some(creds) => {
                let session = Session::new(config.clone(), Some(cache.clone()));
                match session.connect(creds, true).await {
                    Ok(()) => Some(session),
                    Err(err) => {
                        log::warn!("cached streaming credentials rejected: {err}");
                        None
                    }
                }
            }
            None => None,
        };
        let session = match session {
            Some(s) => s,
            None => {
                let token = auth::login(&http, STREAM_CLIENT_ID, STREAM_SCOPES).await?;
                let session = Session::new(config, Some(cache));
                session
                    .connect(Credentials::with_access_token(token.access_token), true)
                    .await
                    .context("connect librespot session (Spotify Premium is required)")?;
                session
            }
        };

        let mixer = Arc::new(SoftMixer::open(MixerConfig::default())?);
        let backend = audio_backend::find(None).context("no audio backend")?;
        let player_config = PlayerConfig {
            bitrate: Bitrate::Bitrate320,
            position_update_interval: Some(Duration::from_millis(1000)),
            ..Default::default()
        };
        let player = Player::new(player_config, session.clone(), mixer.get_soft_volume(), move || {
            backend(None, AudioFormat::default())
        });
        let events = player.get_player_event_channel();
        Ok((Arc::new(Engine { session, player, mixer }), events))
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
        self.mixer.set_volume((v.clamp(0.0, 1.0) * u16::MAX as f32) as u16);
    }
}

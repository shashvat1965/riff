//! macOS media integration: media keys (F7/F8/F9, AirPods, Control Center)
//! and the system Now Playing widget, via `souvlaki` (MPRemoteCommandCenter +
//! MPNowPlayingInfoCenter).
//!
//! The OS invokes the command handlers on its own threads, so they only push a
//! `MediaCmd` onto a channel; `Root` drains it on the gpui main thread.
//! Metadata is pushed through `Media::update`, which diffs against what was
//! last sent so it is cheap to call on every tick.

use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};

/// How far playback may drift from the extrapolated position before we
/// consider it a seek and re-publish the elapsed time.
const SEEK_TOLERANCE_MS: u64 = 1500;
/// `Seek(direction)` without an amount (some headsets) skips this far.
const DEFAULT_SKIP_MS: i64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaCmd {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    /// Absolute position.
    SeekTo(u64),
    /// Relative skip in milliseconds (negative = backwards).
    SeekBy(i64),
}

pub fn map_event(ev: MediaControlEvent) -> Option<MediaCmd> {
    let dir = |d: SeekDirection, ms: i64| if d == SeekDirection::Forward { ms } else { -ms };
    Some(match ev {
        MediaControlEvent::Play => MediaCmd::Play,
        MediaControlEvent::Pause => MediaCmd::Pause,
        MediaControlEvent::Toggle => MediaCmd::Toggle,
        MediaControlEvent::Next => MediaCmd::Next,
        MediaControlEvent::Previous => MediaCmd::Previous,
        MediaControlEvent::Stop => MediaCmd::Stop,
        MediaControlEvent::SetPosition(p) => MediaCmd::SeekTo(p.0.as_millis() as u64),
        MediaControlEvent::SeekBy(d, by) => MediaCmd::SeekBy(dir(d, by.as_millis() as i64)),
        MediaControlEvent::Seek(d) => MediaCmd::SeekBy(dir(d, DEFAULT_SKIP_MS)),
        _ => return None,
    })
}

/// Everything the Now Playing widget shows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct NowPlaying {
    /// None = nothing loaded.
    pub uri: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub playing: bool,
}

/// What `SyncState::plan` decided has to be re-published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub metadata: bool,
    pub playback: bool,
}

/// Pure diffing logic (no OS calls) so it can be unit-tested.
#[derive(Default)]
pub struct SyncState {
    last: Option<NowPlaying>,
    /// Elapsed position we last published, and the clock reading then.
    pushed_pos_ms: u64,
    pushed_at_ms: u64,
}

impl SyncState {
    pub fn plan(&mut self, np: &NowPlaying, now_ms: u64) -> Plan {
        let plan = match &self.last {
            None => Plan { metadata: np.uri.is_some(), playback: true },
            Some(prev) => {
                let track_changed = prev.uri != np.uri;
                let state_changed = prev.playing != np.playing;
                let expected = if prev.playing {
                    self.pushed_pos_ms + now_ms.saturating_sub(self.pushed_at_ms)
                } else {
                    self.pushed_pos_ms
                };
                let drifted = np.position_ms.abs_diff(expected) > SEEK_TOLERANCE_MS;
                Plan {
                    metadata: np.uri.is_some() && (track_changed || prev.duration_ms != np.duration_ms),
                    playback: track_changed || state_changed || drifted,
                }
            }
        };
        if plan.playback {
            self.pushed_pos_ms = np.position_ms;
            self.pushed_at_ms = now_ms;
        }
        self.last = Some(np.clone());
        plan
    }
}

pub struct Media {
    controls: MediaControls,
    sync: SyncState,
    started: Instant,
}

impl Media {
    /// Register with the system. Call on the main thread.
    pub fn new() -> Option<(Media, UnboundedReceiver<MediaCmd>)> {
        let mut controls = MediaControls::new(PlatformConfig {
            display_name: "Riff",
            dbus_name: "io.riff.app",
            hwnd: None,
        })
        .map_err(|e| log::warn!("media controls unavailable: {e}"))
        .ok()?;
        let (tx, rx) = unbounded();
        controls
            .attach(move |ev| {
                if let Some(cmd) = map_event(ev) {
                    let _ = tx.unbounded_send(cmd);
                }
            })
            .map_err(|e| log::warn!("attach media controls: {e}"))
            .ok()?;
        Some((Media { controls, sync: SyncState::default(), started: Instant::now() }, rx))
    }

    pub fn update(&mut self, np: &NowPlaying) {
        let now_ms = self.started.elapsed().as_millis() as u64;
        let plan = self.sync.plan(np, now_ms);
        if plan.metadata {
            let _ = self.controls.set_metadata(MediaMetadata {
                title: Some(&np.title),
                artist: Some(&np.artist),
                album: Some(&np.album),
                cover_url: np.cover_url.as_deref(),
                duration: Some(Duration::from_millis(np.duration_ms)),
            });
        }
        if plan.playback {
            let progress = Some(MediaPosition(Duration::from_millis(np.position_ms)));
            let _ = self.controls.set_playback(if np.uri.is_none() {
                MediaPlayback::Stopped
            } else if np.playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn np(uri: &str, pos: u64, playing: bool) -> NowPlaying {
        NowPlaying {
            uri: Some(uri.into()),
            title: "t".into(),
            duration_ms: 200_000,
            position_ms: pos,
            playing,
            ..Default::default()
        }
    }

    #[test]
    fn first_track_pushes_everything() {
        let mut s = SyncState::default();
        assert_eq!(s.plan(&np("a", 0, true), 0), Plan { metadata: true, playback: true });
    }

    #[test]
    fn steady_playback_is_not_republished() {
        let mut s = SyncState::default();
        s.plan(&np("a", 0, true), 0);
        assert_eq!(s.plan(&np("a", 250, true), 250), Plan { metadata: false, playback: false });
        assert_eq!(s.plan(&np("a", 5_000, true), 5_000), Plan { metadata: false, playback: false });
    }

    #[test]
    fn seek_and_pause_and_track_change_are_published() {
        let mut s = SyncState::default();
        s.plan(&np("a", 0, true), 0);
        // jumped 60s forward in 1s of wall clock
        assert!(s.plan(&np("a", 61_000, true), 1_000).playback);
        // pause
        let p = s.plan(&np("a", 62_000, false), 2_000);
        assert!(p.playback && !p.metadata);
        // paused and unchanged
        assert!(!s.plan(&np("a", 62_000, false), 3_000).playback);
        // next track
        assert_eq!(s.plan(&np("b", 0, true), 4_000), Plan { metadata: true, playback: true });
    }

    #[test]
    fn nothing_loaded_reports_stopped_without_metadata() {
        let mut s = SyncState::default();
        assert_eq!(s.plan(&NowPlaying::default(), 0), Plan { metadata: false, playback: true });
        assert_eq!(s.plan(&NowPlaying::default(), 10), Plan { metadata: false, playback: false });
    }

    #[test]
    fn events_map_to_commands() {
        assert_eq!(map_event(MediaControlEvent::Toggle), Some(MediaCmd::Toggle));
        assert_eq!(
            map_event(MediaControlEvent::SetPosition(MediaPosition(Duration::from_secs(3)))),
            Some(MediaCmd::SeekTo(3000))
        );
        assert_eq!(
            map_event(MediaControlEvent::Seek(SeekDirection::Backward)),
            Some(MediaCmd::SeekBy(-10_000))
        );
        assert_eq!(map_event(MediaControlEvent::Raise), None);
    }
}

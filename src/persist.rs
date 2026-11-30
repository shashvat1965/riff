//! Session state saved to `data_dir()/state.json` so Riff comes back the way
//! it was left: volume, shuffle/repeat, the queue and where in it we were.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::api::Track;
use crate::auth;

pub const SAVE_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedState {
    pub volume: f32,
    pub shuffle: bool,
    /// "off" | "context" | "track"
    pub repeat: String,
    pub queue: Vec<Track>,
    pub order: Vec<usize>,
    pub pos: Option<usize>,
    /// Route key, see `app::glue::route_key`.
    pub context_route: Option<String>,
    pub context_name: Option<String>,
    pub position_ms: u64,
    pub right_panel: bool,
}

impl Default for SavedState {
    fn default() -> Self {
        SavedState {
            volume: 0.7,
            shuffle: false,
            repeat: "off".into(),
            queue: Vec::new(),
            order: Vec::new(),
            pos: None,
            context_route: None,
            context_name: None,
            position_ms: 0,
            right_panel: true,
        }
    }
}

impl SavedState {
    /// Make a possibly hand-edited or truncated file safe to restore.
    pub fn sanitize(mut self) -> Self {
        if !self.volume.is_finite() {
            self.volume = 0.7;
        }
        self.volume = self.volume.clamp(0.0, 1.0);
        let n = self.queue.len();
        let mut seen = vec![false; n];
        let valid_order = self.order.len() == n
            && self.order.iter().all(|&i| i < n && !std::mem::replace(&mut seen[i], true));
        if !valid_order {
            self.order = (0..n).collect();
        }
        if self.pos.is_some_and(|p| p >= n) || n == 0 {
            self.pos = None;
        }
        if self.pos.is_none() {
            self.position_ms = 0;
        }
        self
    }
}

fn path() -> PathBuf {
    auth::data_dir().join("state.json")
}

pub fn load() -> Option<SavedState> {
    let bytes = std::fs::read(path()).ok()?;
    match serde_json::from_slice::<SavedState>(&bytes) {
        Ok(s) => Some(s.sanitize()),
        Err(err) => {
            log::warn!("ignoring unreadable state.json: {err}");
            None
        }
    }
}

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Atomic write (temp file + rename). Safe to call from any thread.
pub fn save(state: &SavedState) {
    // Headless screenshot runs must never overwrite the user's session.
    if std::env::var_os("RIFF_SHOT").is_some() {
        return;
    }
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = path();
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_vec(state)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(err) = result {
        log::warn!("save state.json: {err}");
    }
}

/// Cheap change detector for the parts of the state that matter, so we don't
/// clone and serialise the queue when nothing changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Fingerprint {
    pub volume_bits: u32,
    pub shuffle: bool,
    pub repeat: u8,
    pub right_panel: bool,
    pub playing: bool,
    pub queue_len: usize,
    pub first_uri: Option<String>,
    pub last_uri: Option<String>,
    pub order_head: Option<usize>,
    pub pos: Option<usize>,
    pub context: Option<String>,
    /// Position in 30 s buckets: long listens still get checkpointed.
    pub position_bucket: u64,
}

/// "At most once every `interval`" gate.
pub struct Debounce {
    interval: Duration,
    last: Option<Instant>,
    dirty: bool,
}

impl Debounce {
    pub fn new(interval: Duration) -> Self {
        Debounce { interval, last: None, dirty: false }
    }
    pub fn mark(&mut self) {
        self.dirty = true;
    }
    /// True when a save should happen now; consumes the dirty flag.
    pub fn due(&mut self, now: Instant) -> bool {
        if !self.dirty {
            return false;
        }
        if self.last.is_some_and(|l| now.duration_since(l) < self.interval) {
            return false;
        }
        self.dirty = false;
        self.last = Some(now);
        true
    }
}

pub struct Saver {
    pub debounce: Debounce,
    pub last: Option<Fingerprint>,
}

impl Saver {
    pub fn new() -> Self {
        Saver { debounce: Debounce::new(SAVE_INTERVAL), last: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(n: u32) -> Track {
        serde_json::from_value(serde_json::json!({
            "id": format!("id{n}"), "uri": format!("spotify:track:{n}"), "name": format!("Song {n}"),
            "duration_ms": 1000 * n,
            "artists": [{"id": "a", "name": "Artist"}],
            "album": {"id": "al", "name": "Album", "images": [{"url": "https://x/y.jpg", "width": 300}]},
        }))
        .unwrap()
    }

    #[test]
    fn round_trip() {
        let st = SavedState {
            volume: 0.35,
            shuffle: true,
            repeat: "track".into(),
            queue: vec![track(1), track(2), track(3)],
            order: vec![2, 0, 1],
            pos: Some(1),
            context_route: Some("playlist:abc".into()),
            context_name: Some("Mix".into()),
            position_ms: 42_000,
            right_panel: false,
        };
        let json = serde_json::to_string(&st).unwrap();
        let back: SavedState = serde_json::from_str(&json).unwrap();
        let back = back.sanitize();
        assert_eq!(back.volume, 0.35);
        assert!(back.shuffle && !back.right_panel);
        assert_eq!(back.repeat, "track");
        assert_eq!(back.order, vec![2, 0, 1]);
        assert_eq!(back.pos, Some(1));
        assert_eq!(back.position_ms, 42_000);
        assert_eq!(back.context_route.as_deref(), Some("playlist:abc"));
        assert_eq!(back.queue.len(), 3);
        assert_eq!(back.queue[1].uri, "spotify:track:2");
        assert_eq!(back.queue[1].album.as_ref().unwrap().images[0].url, "https://x/y.jpg");
    }

    #[test]
    fn missing_fields_use_defaults() {
        let st: SavedState = serde_json::from_str(r#"{"volume": 0.2}"#).unwrap();
        assert_eq!(st.volume, 0.2);
        assert!(st.right_panel);
        assert_eq!(st.repeat, "off");
    }

    #[test]
    fn sanitize_repairs_bad_indices() {
        let st = SavedState {
            queue: vec![track(1), track(2)],
            order: vec![0, 0],
            pos: Some(5),
            position_ms: 9,
            volume: 7.0,
            ..Default::default()
        }
        .sanitize();
        assert_eq!(st.order, vec![0, 1]);
        assert_eq!(st.pos, None);
        assert_eq!(st.position_ms, 0);
        assert_eq!(st.volume, 1.0);
    }

    #[test]
    fn debounce_limits_to_one_save_per_interval() {
        let mut d = Debounce::new(Duration::from_secs(2));
        let t0 = Instant::now();
        assert!(!d.due(t0), "clean state never saves");
        d.mark();
        assert!(d.due(t0), "first change saves immediately");
        d.mark();
        assert!(!d.due(t0 + Duration::from_millis(1900)));
        assert!(d.due(t0 + Duration::from_millis(2000)), "trailing change is flushed");
        assert!(!d.due(t0 + Duration::from_secs(10)), "flag consumed");
    }
}

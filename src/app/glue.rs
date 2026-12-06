//! Root's system integration: media keys / Now Playing, state persistence,
//! session reconnect and the menu-bar actions. Lives under `app` so it can use
//! Playback's private position helpers.

use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{Context, SharedString};

use super::{EngineState, Repeat, Root, Route};
use crate::media::{Media, MediaCmd, NowPlaying};
use crate::persist::{self, Fingerprint, SavedState};
use crate::rt;

const RECONNECT_ATTEMPTS: u32 = 8;

pub fn route_key(route: &Route) -> String {
    match route {
        Route::Home => "home".into(),
        Route::Search(_) => "search".into(),
        Route::Liked => "liked".into(),
        Route::Playlist(id) => format!("playlist:{id}"),
        Route::Album(id) => format!("album:{id}"),
        Route::Artist(id) => format!("artist:{id}"),
        Route::Show(id) => format!("show:{id}"),
        Route::Episode(id) => format!("episode:{id}"),
        Route::Episodes => "episodes".into(),
        Route::Browse(uri) => format!("browse:{uri}"),
        // A "Show all" grid is never a playback context; restore to Home.
        Route::Section(_) => "home".into(),
        Route::Folder(hash) => format!("folder:{hash}"),
    }
}

pub fn route_from_key(key: &str) -> Option<Route> {
    Some(match key.split_once(':') {
        None => match key {
            "home" => Route::Home,
            "search" => Route::Search(String::new()),
            "liked" => Route::Liked,
            "episodes" => Route::Episodes,
            _ => return None,
        },
        Some(("playlist", id)) => Route::Playlist(id.into()),
        Some(("album", id)) => Route::Album(id.into()),
        Some(("artist", id)) => Route::Artist(id.into()),
        Some(("show", id)) => Route::Show(id.into()),
        Some(("episode", id)) => Route::Episode(id.into()),
        Some(("browse", uri)) => Route::Browse(uri.into()),
        Some(("folder", hash)) => Route::Folder(hash.into()),
        Some(("search", q)) => Route::Search(q.into()),
        _ => return None,
    })
}

fn repeat_key(r: Repeat) -> &'static str {
    match r {
        Repeat::Off => "off",
        Repeat::Context => "context",
        Repeat::Track => "track",
    }
}

fn repeat_from_key(s: &str) -> Repeat {
    match s {
        "context" => Repeat::Context,
        "track" => Repeat::Track,
        _ => Repeat::Off,
    }
}

impl Root {
    /// Called once from `Root::new`.
    pub(super) fn init_glue(&mut self, cx: &mut Context<Self>) {
        self.restore_state();
        self.saver.last = Some(self.fingerprint());

        if let Some((media, mut rx)) = Media::new() {
            self.media = Some(media);
            let task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = rx.next().await {
                    if this.update(cx, |this, cx| this.on_media_cmd(cmd, cx)).is_err() {
                        break;
                    }
                }
            });
            self._tasks.push(task);
        }

        // Flush on quit (Cmd-Q, window close).
        cx.on_app_quit(|this, _| {
            this.save_now(true);
            async {}
        })
        .detach();

        crate::menus::bind_root(cx.weak_entity(), cx);
    }

    // ------------------------------------------------------------ ticking

    /// Runs on the 250 ms UI ticker.
    pub(super) fn glue_tick(&mut self, cx: &mut Context<Self>) {
        if let EngineState::Ready(e) = &self.engine {
            if !self.reconnecting && e.session_invalid() {
                self.reconnect(cx);
            }
        }
        self.preload_next();
        self.sync_media();
        self.maybe_save();
    }

    /// In a track's last 12 s, hand the next one to the engine so it starts
    /// without a gap (not for repeat-one, and not episodes, which resume
    /// mid-way).
    fn preload_next(&mut self) {
        let EngineState::Ready(e) = &self.engine else { return };
        if !e.wants_preload() || !self.playback.playing || self.playback.repeat == Repeat::Track {
            return;
        }
        let Some(cur) = self.playback.current() else { return };
        let left = cur.duration_ms.saturating_sub(self.playback.position_ms());
        if cur.duration_ms == 0 || left > 12_000 || left < 1_500 {
            return;
        }
        let Some(next) = self.playback.next_track() else { return };
        if next.uri != cur.uri && next.episode.is_none() && cur.episode.is_none() {
            e.preload(&next.uri.clone());
        }
    }

    // -------------------------------------------------------------- media

    fn sync_media(&mut self) {
        let Some(media) = self.media.as_mut() else { return };
        let pb = &self.playback;
        let np = match pb.current() {
            Some(t) => NowPlaying {
                uri: Some(t.uri.clone()),
                title: t.name.clone(),
                artist: t.artist_names(),
                album: t.album.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
                cover_url: t.image(640),
                duration_ms: t.duration_ms,
                position_ms: pb.position_ms(),
                playing: pb.playing,
            },
            None => NowPlaying::default(),
        };
        media.update(&np);
    }

    fn on_media_cmd(&mut self, cmd: MediaCmd, cx: &mut Context<Self>) {
        match cmd {
            MediaCmd::Play if !self.playback.playing => self.toggle_play(cx),
            MediaCmd::Pause | MediaCmd::Stop if self.playback.playing => self.toggle_play(cx),
            MediaCmd::Toggle => self.toggle_play(cx),
            MediaCmd::Next => self.next(false, cx),
            MediaCmd::Previous => self.previous(cx),
            MediaCmd::SeekTo(ms) => self.seek_ms(ms, cx),
            MediaCmd::SeekBy(delta) => {
                let target = (self.playback.position_ms() as i64 + delta).max(0) as u64;
                self.seek_ms(target, cx);
            }
            MediaCmd::Play | MediaCmd::Pause | MediaCmd::Stop => {}
        }
    }

    // -------------------------------------------------------- persistence

    fn restore_state(&mut self) {
        // Headless shot runs start empty unless RIFF_PLAY asks for playback.
        // RIFF_RESTORE=1 restores anyway (saving stays off in shot runs).
        if std::env::var_os("RIFF_SHOT").is_some()
            && crate::shot_play_uri().is_none()
            && std::env::var_os("RIFF_RESTORE").is_none()
        {
            return;
        }
        let Some(s) = persist::load() else { return };
        let pb = &mut self.playback;
        pb.volume = s.volume;
        pb.shuffle = s.shuffle;
        pb.repeat = repeat_from_key(&s.repeat);
        self.right_panel = s.right_panel;
        if s.queue.is_empty() {
            return;
        }
        pb.context = s.context_route.as_deref().and_then(route_from_key).map(|r| {
            let name: SharedString = s.context_name.clone().unwrap_or_default().into();
            (r, name)
        });
        pb.queue = s.queue;
        pb.order = s.order;
        pb.pos = s.pos;
        pb.set_position(s.position_ms, false);
    }

    fn fingerprint(&self) -> Fingerprint {
        let pb = &self.playback;
        Fingerprint {
            volume_bits: pb.volume.to_bits(),
            shuffle: pb.shuffle,
            repeat: pb.repeat as u8,
            right_panel: self.right_panel,
            playing: pb.playing,
            queue_len: pb.queue.len(),
            first_uri: pb.queue.first().map(|t| t.uri.clone()),
            last_uri: pb.queue.last().map(|t| t.uri.clone()),
            order_head: pb.order.first().copied(),
            pos: pb.pos,
            context: pb.context.as_ref().map(|(r, n)| format!("{}|{n}", route_key(r))),
            position_bucket: pb.position_ms() / 30_000,
        }
    }

    fn maybe_save(&mut self) {
        let fp = self.fingerprint();
        if self.saver.last.as_ref() != Some(&fp) {
            self.saver.last = Some(fp);
            self.saver.debounce.mark();
        }
        if self.saver.debounce.due(Instant::now()) {
            self.save_now(false);
        }
    }

    /// `sync`: write on this thread (quit path). Otherwise on a worker thread.
    pub(super) fn save_now(&mut self, sync: bool) {
        let pb = &self.playback;
        let state = SavedState {
            volume: pb.volume,
            shuffle: pb.shuffle,
            repeat: repeat_key(pb.repeat).into(),
            queue: pb.queue.clone(),
            order: pb.order.clone(),
            pos: pb.pos,
            context_route: pb.context.as_ref().map(|(r, _)| route_key(r)),
            context_name: pb.context.as_ref().map(|(_, n)| n.to_string()),
            position_ms: pb.position_ms(),
            right_panel: self.right_panel,
        };
        if sync {
            persist::save(&state);
        } else {
            std::thread::spawn(move || persist::save(&state));
        }
    }

    /// Engine just became ready: put the restored (or pre-clicked) track into
    /// librespot at its position, paused unless the user already pressed play.
    pub(super) fn on_engine_ready(&mut self) {
        if let (Some(uri), EngineState::Ready(e)) = (crate::shot_play_uri(), &self.engine) {
            // RIFF_PLAY=route plays the shot's page through the normal queue
            // instead (see run_shot); only a raw URI goes straight to the engine.
            if uri != "route" {
                e.load(&uri, true, 0);
            }
            return;
        }
        let Some(track) = self.playback.current() else { return };
        let uri = track.uri.clone();
        let pos = self.playback.position_ms() as u32;
        let play = self.playback.playing;
        if let EngineState::Ready(e) = &self.engine {
            e.load(&uri, play, pos);
        }
    }

    // ---------------------------------------------------------- reconnect

    pub(super) fn engine_session_dead(&self) -> bool {
        matches!(&self.engine, EngineState::Ready(e) if e.session_invalid())
    }

    /// Re-open the librespot session from cached credentials, then reload the
    /// current track at its position. The UI shows "Reconnecting…" meanwhile.
    pub(super) fn reconnect(&mut self, cx: &mut Context<Self>) {
        if self.reconnecting {
            return;
        }
        let EngineState::Ready(engine) = &self.engine else { return };
        let engine = engine.clone();
        let pos = self.playback.position_ms();
        let was_playing = self.playback.playing;
        self.playback.set_position(pos, false);
        self.reconnecting = true;
        log::warn!("librespot session lost; reconnecting");
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            let mut delay = 1;
            for attempt in 1..=RECONNECT_ATTEMPTS {
                let e = engine.clone();
                match rt::run(async move { e.reconnect().await }).await {
                    Ok(()) => {
                        this.update(cx, |this, cx| {
                            this.reconnecting = false;
                            if let Some(t) = this.playback.current().map(|t| t.uri.clone()) {
                                engine.load(&t, was_playing, pos as u32);
                                this.playback.set_position(pos, was_playing);
                            }
                            cx.notify();
                        })
                        .ok();
                        return;
                    }
                    Err(err) => {
                        log::warn!("reconnect attempt {attempt} failed: {err:#}");
                        cx.background_executor().timer(Duration::from_secs(delay)).await;
                        delay = (delay * 2).min(15);
                    }
                }
            }
            this.update(cx, |this, cx| {
                this.reconnecting = false;
                this.engine = EngineState::Failed("connection lost, restart Riff".into());
                cx.notify();
            })
            .ok();
        });
        self._tasks.push(task);
    }
}

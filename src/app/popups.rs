//! Actions behind the popover menus (devices, page "...", library "+", avatar).
//! Lives under `app` so it can reach Playback's private position helpers.

use std::time::{Duration, Instant};

use gpui::{ClipboardItem, Context, Pixels, Point, Window};

use super::{Load, Root, Route, Tile, TileKind};
use crate::api::{Device, Track};
use crate::rt;
use crate::ui::popup::{Action, Popup, PopupKind, next_playlist_name};

/// How often the devices icon re-checks which device is playing.
const DEVICE_POLL: Duration = Duration::from_secs(10);
/// An outside click closes the popover on mouse-down; the button's own click
/// follows within this window and must not reopen it.
const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// Headless test runs must not open browser windows or log out for real.
fn in_shot_mode() -> bool {
    std::env::var_os("RIFF_SHOT").is_some()
}

impl Root {
    /// Open `kind` at the click, or close it if it is already open.
    pub fn toggle_popup(&mut self, kind: PopupKind, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.popup.as_ref().is_some_and(|p| p.kind.key() == kind.key()) {
            self.popup = None;
            cx.notify();
            return;
        }
        if let Some((key, at_time)) = self.popup_dismissed.take() {
            if key == kind.key() && at_time.elapsed() < REOPEN_GUARD {
                return;
            }
        }
        self.menu = None;
        self.popup_sub = None;
        if kind == PopupKind::Devices {
            self.refresh_devices(cx);
        }
        self.prefetch_menu_state(&kind, cx);
        self.popup = Some(Popup { kind, at });
        cx.notify();
    }

    /// What a page menu shows that lives on Spotify's side: the taste-profile,
    /// Don't-play and follow states.
    pub fn prefetch_menu_state(&mut self, kind: &PopupKind, cx: &mut Context<Self>) {
        let route = match kind {
            PopupKind::Collection(r) => r.clone(),
            PopupKind::Item(t) => t.route.clone(),
            _ => return,
        };
        match route {
            Route::Playlist(id) => self.prefetch_collection("ignoreinrecs", format!("spotify:playlist:{id}"), cx),
            Route::Artist(id) => self.prefetch_collection("artistban", format!("spotify:artist:{id}"), cx),
            Route::Browse(uri) if uri.starts_with("spotify:user:") => {
                self.prefetch_following_user(uri.trim_start_matches("spotify:user:").to_string(), cx)
            }
            _ => {}
        }
    }

    /// Outside click: close and remember which popover, see REOPEN_GUARD.
    pub fn dismiss_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.popup.take() {
            self.popup_dismissed = Some((p.kind.key(), Instant::now()));
            cx.notify();
        }
    }

    pub fn run_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::QueueAll(route) => {
                let tracks = self.route_tracks(&route);
                self.add_tracks_to_queue(tracks, cx);
            }
            Action::GoToArtist(id) => self.navigate(Route::Artist(id), window, cx),
            Action::CopyLink(url) => cx.write_to_clipboard(ClipboardItem::new_string(url)),
            Action::OpenUrl(url) => open_url(&url),
            Action::NewPlaylist => self.create_playlist_with(Vec::new(), window, cx),
            Action::NewPlaylistWith(uris) => self.create_playlist_with(uris, window, cx),
            Action::QueueTrack(t) => self.add_to_queue(*t, cx),
            Action::GoTo(route) => self.navigate(route, window, cx),
            Action::AddToPlaylist { playlist, uris } => self.add_to_playlist(playlist, uris, cx),
            Action::AddPageToPlaylist { playlist, page } => {
                let uris = self.route_tracks(&page).into_iter().map(|t| t.uri).collect();
                self.add_to_playlist(playlist, uris, cx)
            }
            Action::RemoveFromPlaylist { playlist, uri } => self.remove_from_playlist(playlist, uri, cx),
            Action::ToggleLike(id) => self.toggle_like(id, cx),
            Action::ToggleEpisodeSaved(id) => {
                let t = crate::api::Track { id: Some(id), ..self.placeholder_track() };
                self.toggle_save_episode(&t, cx)
            }
            Action::ToggleInLibrary(tile) => self.toggle_in_library(*tile, cx),
            Action::ToggleFollowArtist(id) => self.toggle_follow(id, cx),
            Action::ToggleFollowShow(id) => {
                let show = match &self.library {
                    Load::Ready(tiles) => tiles.iter().find(|t| t.route == Route::Show(id.clone())).and_then(|t| {
                        serde_json::from_value::<crate::api::Show>(serde_json::json!({"id": id, "name": t.title.to_string()})).ok()
                    }),
                    _ => None,
                };
                let show = show.or_else(|| match self.collections.get(&format!("show:{id}")) {
                    Some(Load::Ready(c)) => c.show.clone(),
                    _ => None,
                });
                if let Some(show) = show {
                    self.toggle_follow_show(show, cx)
                }
            }
            Action::SetPlaylistPublic(id, public) => self.set_playlist_public(id, public, cx),
            Action::DeletePlaylist { id, name } => {
                self.confirm_delete = Some((id, name));
                cx.notify();
            }
            Action::ShowCredits => {
                self.right_panel = true;
                self.friends_view = false;
                cx.notify();
            }
            Action::Radio(seed) => self.go_to_radio(seed, window, cx),
            Action::Embed { title, code } => {
                self.dialog = Some(crate::ui::dialogs::Dialog::Embed { title, code });
                cx.notify();
            }
            Action::ToggleExclude(uri) => self.toggle_collection("ignoreinrecs", uri, cx),
            Action::ToggleArtistBan(uri) => self.toggle_collection("artistban", uri, cx),
            Action::InviteCollaborators(id) => self.invite_collaborators(id, cx),
            Action::EditDetails(id) => self.open_edit_details(id, window, cx),
            Action::MoveToFolder { playlist, folder } => self.move_to_folder(playlist, folder, cx),
            Action::NewFolder(with) => self.create_folder(with, window, cx),
            Action::RenameFolder(hash) => {
                let name = self.folder_name(&hash);
                self.open_folder_name(Some(hash), &name, window, cx)
            }
            Action::DeleteFolder(hash) => {
                let name = self.folder_name(&hash);
                self.dialog = Some(crate::ui::dialogs::Dialog::DeleteFolder { hash, name });
                cx.notify();
            }
            Action::StartJam(route) => self.start_jam(route, cx),
            Action::NewBlend => self.blend_invite(cx),
            Action::TogglePrivateSession => self.toggle_private_session(cx),
            Action::SetOnProfile(id, on) => self.set_on_profile(id, on, cx),
            Action::ToggleFollowUser(id) => self.toggle_follow_user(id, cx),
            Action::Settings => self.open_settings(window, cx),
            Action::LogOut => self.log_out(cx),
        }
    }

    fn placeholder_track(&self) -> crate::api::Track {
        serde_json::from_value(serde_json::json!({"uri": "", "name": ""})).expect("minimal track")
    }

    /// Add items to one of your playlists; its page reloads next time.
    pub fn add_to_playlist(&mut self, playlist: String, uris: Vec<String>, cx: &mut Context<Self>) {
        if uris.is_empty() {
            return;
        }
        self.collections.remove(&format!("playlist:{playlist}"));
        let api = self.api.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = rt::run(async move { api.add_to_playlist(&playlist, &uris).await }).await {
                log::warn!("add to playlist: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    /// Take a track off one of your playlists (it disappears at once).
    pub fn remove_from_playlist(&mut self, playlist: String, uri: String, cx: &mut Context<Self>) {
        if let Some(Load::Ready(c)) = self.collections.get_mut(&format!("playlist:{playlist}")) {
            c.tracks.retain(|t| t.uri != uri);
            c.list.reset(c.tracks.len() + 2);
        }
        let api = self.api.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = rt::run(async move { api.remove_from_playlist(&playlist, &uri).await }).await {
                log::warn!("remove from playlist: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    pub fn set_playlist_public(&mut self, id: String, public: bool, cx: &mut Context<Self>) {
        if let Some(p) = self.my_playlists.iter_mut().find(|p| p.id == id) {
            p.public = Some(public);
        }
        let api = self.api.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = rt::run(async move { api.set_playlist_public(&id, public).await }).await {
                log::warn!("make playlist public={public}: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    /// "Delete" in Spotify unfollows your own playlist: it leaves Your Library.
    pub fn delete_playlist(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        let route = Route::Playlist(id.clone());
        if let Load::Ready(tiles) = &mut self.library {
            tiles.retain(|t| t.route != route);
        }
        self.my_playlists.retain(|p| p.id != id);
        if *self.route() == route {
            self.navigate(Route::Home, window, cx);
        }
        let api = self.api.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = rt::run(async move { api.set_followed_playlist(&id, false).await }).await {
                log::warn!("delete playlist: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    /// Append tracks to the user queue, in page order.
    pub fn add_tracks_to_queue(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        if tracks.is_empty() {
            return;
        }
        self.playback.user_queue.extend(tracks);
        // Nothing playing yet: the queue's first track starts, like a single add does.
        if self.playback.current().is_none() {
            self.next(false, cx);
        }
        cx.notify();
    }

    // ------------------------------------------------------------ devices

    fn apply_devices(&mut self, res: anyhow::Result<Vec<Device>>, cx: &mut Context<Self>) {
        match res {
            Ok(list) => {
                self.devices.other_active = list.iter().any(|d| d.is_active && !d.is_this_device());
                self.devices.list = Load::Ready(list);
            }
            Err(e) => {
                log::warn!("devices: {e:#}");
                if !matches!(self.devices.list, Load::Ready(_)) {
                    self.devices.list = Load::Failed(format!("{e:#}"));
                }
            }
        }
        cx.notify();
    }

    /// Fetch the device list (the popover shows the previous list meanwhile).
    pub fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run(async move { api.devices().await }).await;
            this.update(cx, |this, cx| this.apply_devices(res, cx)).ok();
        })
        .detach();
    }

    /// Background refresh so the devices icon is green while another device plays.
    pub(super) fn start_device_poll(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                // Not before the Web API login exists: a request would start one.
                let ready = this.update(cx, |this, _| matches!(this.library, Load::Ready(_))).unwrap_or(false);
                if ready {
                    let Ok(api) = this.update(cx, |this, _| this.api.clone()) else { return };
                    let res = rt::run(async move { api.devices().await }).await;
                    if this.update(cx, |this, cx| this.apply_devices(res, cx)).is_err() {
                        return;
                    }
                    cx.background_executor().timer(DEVICE_POLL).await;
                }
            }
        });
        self._tasks.push(task);
    }

    /// Move playback to `device` (PUT /v1/me/player). Spotify answers 204 even
    /// for a stale device that never takes over, so Riff waits until the device
    /// list shows the target active before it stops its own audio; otherwise it
    /// keeps playing and says the device didn't connect.
    pub fn transfer_to(&mut self, device: Device, cx: &mut Context<Self>) {
        let Some(id) = device.id.clone() else { return };
        if device.is_active {
            return;
        }
        let leaving = !device.is_this_device();
        let name = device.name.clone();
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let target = id.clone();
            let api2 = api.clone();
            if let Err(e) = rt::run(async move { api2.transfer_playback(&target).await }).await {
                log::warn!("transfer playback: {e:#}");
                this.update(cx, |this, cx| {
                    this.play_notice = Some(format!("Couldn't connect to {name}"));
                    cx.notify();
                })
                .ok();
                return;
            }
            // Confirm: poll the device list for up to ~6 s.
            let mut confirmed = false;
            let mut last = None;
            for _ in 0..6 {
                cx.background_executor().timer(Duration::from_millis(1000)).await;
                let api3 = api.clone();
                let res = rt::run(async move { api3.devices().await }).await;
                if let Ok(list) = &res {
                    confirmed = list.iter().any(|d| d.is_active && d.id.as_deref() == Some(id.as_str()));
                }
                last = Some(res);
                if confirmed {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                if let Some(res) = last {
                    this.apply_devices(res, cx);
                }
                if !confirmed {
                    log::warn!("transfer playback: {name} never became active");
                    this.play_notice = Some(format!("Couldn't connect to {name}"));
                } else if leaving {
                    // The other device took over and our player already
                    // stopped. Don't send a pause: as a Connect client it would
                    // pause the session on the new device too.
                    let pos = this.playback.position_ms();
                    this.playback.set_position(pos, false);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------ library

    /// Library "+" -> "Create a new playlist": make "My Playlist #N", put it
    /// first in the library and open it.
    pub fn create_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_playlist_with(Vec::new(), window, cx)
    }

    /// A new "My Playlist #N", holding `uris` (empty for a blank one).
    pub fn create_playlist_with(&mut self, uris: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(me) = self.me.clone() else {
            log::warn!("create playlist: profile not loaded yet");
            return;
        };
        let name = match &self.library {
            Load::Ready(tiles) => {
                next_playlist_name(tiles.iter().filter(|t| t.kind == TileKind::Playlist).map(|t| t.title.as_ref()))
            }
            _ => return,
        };
        let api = self.api.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt::run(async move {
                let p = api.create_playlist(&me.id, &name).await?;
                if !uris.is_empty() {
                    api.add_to_playlist(&p.id, &uris).await?;
                }
                anyhow::Ok(p)
            })
            .await;
            let p = match res {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("create playlist: {e:#}");
                    return;
                }
            };
            log::info!("created playlist {} ({})", p.name, p.id);
            let mut p = p;
            this.update_in(cx, |this, window, cx| {
                // The create response carries only the owner's id; show the name.
                if p.owner.display_name.is_none() {
                    p.owner.display_name = this.me.as_ref().and_then(|m| m.display_name.clone());
                }
                // Right after Liked Songs, which always leads the list.
                if let Load::Ready(tiles) = &mut this.library {
                    tiles.insert(tiles.len().min(1), Tile::playlist(&p));
                }
                let route = Route::Playlist(p.id.clone());
                if let Some(key) = route.collection_key() {
                    // Open instantly on the (empty) page rather than a skeleton.
                    let owner = this.me_name();
                    let page =
                        this.make_collection(route.clone(), "Playlist", p.name.clone().into(), None, owner, p.image(640), Vec::new(), true);
                    this.collections.insert(key, Load::Ready(page));
                }
                this.navigate(route, window, cx);
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------- avatar

    /// Delete the Web API login and quit; the next launch asks to sign in again.
    pub fn log_out(&mut self, cx: &mut Context<Self>) {
        let dir = crate::auth::data_dir();
        // A scripted UI test must never delete a real login: it only counts
        // when pointed at its own data dir.
        if in_shot_mode() && std::env::var_os("RIFF_DATA_DIR").is_none() {
            log::warn!("log out: skipped in a RIFF_SHOT run without RIFF_DATA_DIR");
        } else {
            match crate::auth::delete_web_token_in(&dir) {
                Ok(had) => log::info!("log out: token {} in {}", if had { "deleted" } else { "not found" }, dir.display()),
                Err(e) => log::warn!("log out: deleting the token failed: {e}"),
            }
        }
        cx.quit();
    }
}

/// Open a page in the default browser (only logged in headless test runs).
pub(super) fn open_url(url: &str) {
    if in_shot_mode() {
        log::info!("open url (suppressed in RIFF_SHOT): {url}");
    } else {
        open::that_in_background(url);
    }
}

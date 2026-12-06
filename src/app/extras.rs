//! The menu actions that use Spotify's own endpoints (spot.rs): radio,
//! folders, Add to profile, collaborator / Blend invites, Jam, taste-profile
//! exclusion, Don't play this artist, Edit details, Private session, plus the
//! toast that confirms them.

use std::time::Duration;

use gpui::{AppContext as _, ClipboardItem, Context, Focusable as _, SharedString, Window};

use super::{Load, Root, Route};
use crate::rt;
use crate::ui::dialogs::Dialog;
use crate::ui::text_input::TextInput;

/// How long a toast stays up.
const TOAST: Duration = Duration::from_secs(3);

impl Root {
    /// Spotify's blue notice above the player bar.
    pub fn toast(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        let n = self.toast.as_ref().map_or(1, |(_, n)| n + 1);
        self.toast = Some((msg.into(), n));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST).await;
            this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|(_, m)| *m == n) {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn copy_with_toast(&mut self, text: String, msg: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.toast(msg.to_string(), cx);
    }

    // ------------------------------------------------------------- rootlist

    pub fn load_rootlist(&mut self, cx: &mut Context<Self>) {
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            match rt::run(async move { social.rootlist().await }).await {
                Ok(r) => {
                    this.update(cx, |this, cx| {
                        this.rootlist = Some(r);
                        cx.notify();
                    })
                    .ok();
                }
                Err(e) => log::warn!("rootlist: {e:#}"),
            }
        })
        .detach();
    }

    /// Run a rootlist edit, then reload the folders. `done` names the toast.
    fn rootlist_edit<F, Fut>(&mut self, done: Option<String>, cx: &mut Context<Self>, f: F)
    where
        F: FnOnce(std::sync::Arc<crate::social::Social>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let s2 = social.clone();
            let res = rt::run(async move { f(s2).await }).await;
            let root = rt::run(async move { social.rootlist().await }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        if let Some(msg) = done {
                            this.toast(msg, cx);
                        }
                    }
                    Err(e) => {
                        log::warn!("library change: {e:#}");
                        this.toast("Couldn't update Your Library", cx);
                    }
                }
                if let Ok(r) = root {
                    this.rootlist = Some(r);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn folder_name(&self, hash: &str) -> String {
        self.rootlist.as_ref().and_then(|r| r.folder(hash)).map(|f| f.name.clone()).unwrap_or_default()
    }

    /// "Create folder": a "New Folder" at the top, then its name dialog.
    pub fn create_folder(&mut self, with_playlist: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let social = self.social.clone();
        cx.spawn_in(window, async move |this, cx| {
            let s2 = social.clone();
            let res = rt::run(async move {
                let first = s2.rootlist().await.ok().and_then(|r| r.items.first().cloned());
                let hash = s2.create_folder("New Folder", first.as_deref()).await?;
                if let Some(p) = with_playlist {
                    s2.move_to_folder(&p, Some(&hash)).await?;
                }
                anyhow::Ok(hash)
            })
            .await;
            let root = rt::run(async move { social.rootlist().await }).await;
            this.update_in(cx, |this, window, cx| {
                if let Ok(r) = root {
                    this.rootlist = Some(r);
                }
                match res {
                    Ok(hash) => this.open_folder_name(Some(hash), "New Folder", window, cx),
                    Err(e) => {
                        log::warn!("create folder: {e:#}");
                        this.toast("Couldn't create the folder", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn open_folder_name(&mut self, hash: Option<String>, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut i = TextInput::new("Folder name", cx);
            i.set_text(name, cx);
            i.select_all_text(cx);
            i
        });
        cx.subscribe_in(&input, window, |this, _, ev: &crate::ui::text_input::TextInputEvent, window, cx| match ev {
            crate::ui::text_input::TextInputEvent::Submit => this.submit_dialog(window, cx),
            crate::ui::text_input::TextInputEvent::Escape => this.close_dialog(cx),
            _ => {}
        })
        .detach();
        window.focus(&input.focus_handle(cx));
        self.dialog = Some(Dialog::FolderName { hash, input });
        cx.notify();
    }

    pub fn rename_folder(&mut self, hash: String, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() || name == self.folder_name(&hash) {
            return;
        }
        // Show the new name at once.
        if let Some(f) = self.rootlist.as_mut().and_then(|r| r.folders.iter_mut().find(|f| f.hash == hash)) {
            f.name = name.clone();
        }
        self.rootlist_edit(None, cx, move |s| async move { s.rename_folder(&hash, &name).await });
    }

    pub fn delete_folder(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        let Some(root) = self.rootlist.clone() else { return };
        if *self.route() == Route::Folder(hash.clone()) {
            self.navigate(Route::Home, window, cx);
        }
        if self.lib.folder.as_deref() == Some(hash.as_str()) {
            self.lib.folder = None;
        }
        self.rootlist_edit(Some("Removed from Your Library".into()), cx, move |s| async move {
            s.remove_folder(&root, &hash).await
        });
    }

    pub fn move_to_folder(&mut self, playlist: String, folder: Option<String>, cx: &mut Context<Self>) {
        let msg = match &folder {
            Some(h) => format!("Moved to {}", self.folder_name(h)),
            None => "Removed from folder".to_string(),
        };
        self.rootlist_edit(Some(msg), cx, move |s| async move { s.move_to_folder(&playlist, folder.as_deref()).await });
    }

    pub fn set_on_profile(&mut self, playlist: String, on: bool, cx: &mut Context<Self>) {
        if let Some(r) = self.rootlist.as_mut() {
            if on {
                r.published.insert(playlist.clone());
            } else {
                r.published.remove(&playlist);
            }
        }
        let msg = if on { "Added to profile" } else { "Removed from profile" };
        self.rootlist_edit(Some(msg.into()), cx, move |s| async move { s.set_on_profile(&playlist, on).await });
    }

    // ---------------------------------------------------------------- radio

    pub fn go_to_radio(&mut self, seed: String, window: &mut Window, cx: &mut Context<Self>) {
        let social = self.social.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt::run(async move { social.radio(&seed).await }).await;
            this.update_in(cx, |this, window, cx| match res {
                Ok(id) => this.navigate(Route::Playlist(id), window, cx),
                Err(e) => {
                    log::warn!("radio: {e:#}");
                    this.toast("Couldn't start radio", cx);
                }
            })
            .ok();
        })
        .detach();
    }

    // ----------------------------------------------------------- collections

    /// Load the Exclude / Don't-play state an open menu shows.
    pub fn prefetch_collection(&mut self, set: &'static str, uri: String, cx: &mut Context<Self>) {
        let map = if set == "artistban" { &self.banned } else { &self.excluded };
        if map.contains_key(&uri) {
            return;
        }
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let u = uri.clone();
            if let Ok(v) = rt::run(async move { social.collection_contains(set, &[u]).await }).await {
                this.update(cx, |this, cx| {
                    let map = if set == "artistban" { &mut this.banned } else { &mut this.excluded };
                    map.insert(uri, v.first().copied().unwrap_or(false));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn toggle_collection(&mut self, set: &'static str, uri: String, cx: &mut Context<Self>) {
        let map = if set == "artistban" { &mut self.banned } else { &mut self.excluded };
        let on = !map.get(&uri).copied().unwrap_or(false);
        map.insert(uri.clone(), on);
        let msg = match (set, on) {
            ("artistban", true) => "We won't play this artist",
            ("artistban", false) => "This artist can play again",
            (_, true) => "Excluded from your taste profile",
            (_, false) => "Included in your taste profile",
        };
        self.toast(msg, cx);
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let u = uri.clone();
            if let Err(e) = rt::run(async move { social.collection_set(set, &u, on).await }).await {
                log::warn!("{set} {uri}: {e:#}");
                this.update(cx, |this, cx| {
                    let map = if set == "artistban" { &mut this.banned } else { &mut this.excluded };
                    map.insert(uri, !on);
                    this.toast("Something went wrong", cx);
                })
                .ok();
            }
        })
        .detach();
    }

    // ---------------------------------------------------------- invitations

    pub fn invite_collaborators(&mut self, playlist: String, cx: &mut Context<Self>) {
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run(async move { social.collaborator_link(&playlist).await }).await;
            this.update(cx, |this, cx| match res {
                Ok(link) => this.copy_with_toast(link, "Invite link copied to clipboard", cx),
                Err(e) => {
                    log::warn!("collaborator link: {e:#}");
                    this.toast("Couldn't create an invite link", cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn blend_invite(&mut self, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::Blend { link: None });
        cx.notify();
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run(async move { social.blend_invite().await }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(link) => {
                        if let Some(Dialog::Blend { link: l }) = this.dialog.as_mut() {
                            *l = Some(link);
                        }
                    }
                    Err(e) => {
                        log::warn!("blend invite: {e:#}");
                        this.dialog = None;
                        this.toast("Couldn't create a Blend invite", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------------ Jam

    /// "Start a Jam": host one on Riff's device and show its invite.
    pub fn start_jam(&mut self, queue: Option<Route>, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::Jam);
        cx.notify();
        if let Some(route) = queue {
            let tracks = self.route_tracks(&route);
            if self.playback.current().is_none() && !tracks.is_empty() {
                self.play_tracks(tracks, 0, Some((route, "".into())), cx);
            }
        }
        let device = match &self.devices.list {
            Load::Ready(list) => list.iter().find(|d| d.is_this_device()).and_then(|d| d.id.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run(async move { social.jam_start(&device).await }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(j) => {
                        this.jam = Some(j);
                        this.poll_jam(cx);
                    }
                    Err(e) => {
                        log::warn!("start jam: {e:#}");
                        this.dialog = None;
                        this.toast("Couldn't start a Jam", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn end_jam(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        let Some(j) = self.jam.take() else {
            cx.notify();
            return;
        };
        self.toast("Jam ended", cx);
        let social = self.social.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = rt::run(async move { social.jam_end(&j.session_id).await }).await {
                log::warn!("end jam: {e:#}");
            }
        })
        .detach();
    }

    /// Every few seconds while the Jam dialog is open, see who has joined.
    fn poll_jam(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let open = this
                    .update(cx, |this, _| this.jam.is_some() && matches!(this.dialog, Some(Dialog::Jam)))
                    .unwrap_or(false);
                if !open {
                    return;
                }
                if this.update(cx, |this, cx| this.refresh_jam(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Who has joined: re-read while the Jam dialog is open.
    pub fn refresh_jam(&mut self, cx: &mut Context<Self>) {
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(j) = rt::run(async move { social.jam_current().await }).await {
                this.update(cx, |this, cx| {
                    if this.jam.is_some() {
                        this.jam = j;
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    // -------------------------------------------------------------- profile

    pub fn prefetch_following_user(&mut self, user: String, cx: &mut Context<Self>) {
        if self.following_users.contains_key(&user) {
            return;
        }
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let u = user.clone();
            if let Ok(f) = rt::run(async move { api.following_user(&u).await }).await {
                this.update(cx, |this, cx| {
                    this.following_users.insert(user, f);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn toggle_follow_user(&mut self, user: String, cx: &mut Context<Self>) {
        let on = !self.following_users.get(&user).copied().unwrap_or(false);
        self.following_users.insert(user.clone(), on);
        cx.notify();
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let u = user.clone();
            if let Err(e) = rt::run(async move { api.set_following_user(&u, on).await }).await {
                log::warn!("follow user: {e:#}");
                this.update(cx, |this, cx| {
                    this.following_users.insert(user, !on);
                    this.toast("Something went wrong", cx);
                })
                .ok();
            }
        })
        .detach();
    }

    // -------------------------------------------------------- Edit details

    pub fn open_edit_details(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let (name, desc, image) = match self.collections.get(&format!("playlist:{id}")) {
            Some(Load::Ready(c)) => (
                c.title.to_string(),
                c.description.as_ref().map(|d| d.to_string()).unwrap_or_default(),
                c.image.clone(),
            ),
            _ => {
                let p = self.my_playlists.iter().find(|p| p.id == id);
                (
                    p.map(|p| p.name.clone()).unwrap_or_default(),
                    p.and_then(|p| p.description.clone()).unwrap_or_default(),
                    p.and_then(|p| p.image(300)),
                )
            }
        };
        let name_in = cx.new(|cx| {
            let mut i = TextInput::new("Add a name", cx);
            i.set_text(&name, cx);
            i
        });
        let desc_in = cx.new(|cx| {
            let mut i = TextInput::new("Add an optional description", cx);
            i.set_text(&desc, cx);
            i
        });
        for input in [&name_in, &desc_in] {
            cx.subscribe_in(input, window, |this, _, ev: &crate::ui::text_input::TextInputEvent, window, cx| match ev {
                crate::ui::text_input::TextInputEvent::Submit => this.submit_dialog(window, cx),
                crate::ui::text_input::TextInputEvent::Escape => this.close_dialog(cx),
                _ => {}
            })
            .detach();
        }
        window.focus(&name_in.focus_handle(cx));
        self.dialog = Some(Dialog::Details { id, name: name_in, desc: desc_in, image, new_image: None, error: None });
        cx.notify();
    }

    pub fn choose_cover(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose photo".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                if let Some(Dialog::Details { new_image, error, .. }) = this.dialog.as_mut() {
                    *new_image = Some(path);
                    *error = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn save_details(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Details { id, name, desc, new_image, .. }) = self.dialog.as_ref() else { return };
        let (id, new_name, new_desc, new_image) =
            (id.clone(), name.read(cx).text().trim().to_string(), desc.read(cx).text().trim().to_string(), new_image.clone());
        if new_name.is_empty() {
            if let Some(Dialog::Details { error, .. }) = self.dialog.as_mut() {
                *error = Some("Playlist name is required.".into());
            }
            cx.notify();
            return;
        }
        // The cover is checked before the dialog closes: Spotify takes JPEGs
        // up to 256 KB, so the photo is squared, resized and re-encoded here.
        let jpeg = match new_image.as_ref().map(|p| cover_jpeg(p)) {
            Some(Err(e)) => {
                log::warn!("cover: {e:#}");
                if let Some(Dialog::Details { error, .. }) = self.dialog.as_mut() {
                    *error = Some("That photo couldn't be read. Try a JPEG or PNG.".into());
                }
                cx.notify();
                return;
            }
            Some(Ok(b)) => Some(b),
            None => None,
        };
        self.dialog = None;
        // Show the new name at once.
        if let Some(p) = self.my_playlists.iter_mut().find(|p| p.id == id) {
            p.name = new_name.clone();
            p.description = Some(new_desc.clone()).filter(|d| !d.is_empty());
        }
        if let Load::Ready(tiles) = &mut self.library {
            if let Some(t) = tiles.iter_mut().find(|t| t.route == Route::Playlist(id.clone())) {
                t.title = new_name.clone().into();
            }
        }
        if let Some(Load::Ready(c)) = self.collections.get_mut(&format!("playlist:{id}")) {
            c.title = new_name.clone().into();
            c.description = Some(new_desc.clone().into()).filter(|d: &SharedString| !d.is_empty());
        }
        cx.notify();
        let api = self.api.clone();
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let pid = id.clone();
            let res = rt::run(async move {
                api.set_playlist_details(&pid, &new_name, &new_desc).await?;
                if let Some(b) = jpeg {
                    social.set_playlist_cover(&pid, b).await?;
                }
                anyhow::Ok(())
            })
            .await;
            this.update(cx, |this, cx| {
                if let Err(e) = res {
                    log::warn!("edit details: {e:#}");
                    this.toast("Couldn't save your changes", cx);
                }
                // Reload the page for the new cover.
                this.collections.remove(&format!("playlist:{id}"));
                let route = Route::Playlist(id);
                if *this.route() == route {
                    this.ensure_loaded(&route, false, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------- dialogs

    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if self.dialog.take().is_some() {
            cx.notify();
        }
    }

    /// Enter in a dialog: Save / Rename / Create.
    pub fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.dialog.as_ref() {
            Some(Dialog::Details { .. }) => self.save_details(cx),
            Some(Dialog::FolderName { hash, input }) => {
                let name = input.read(cx).text();
                let hash = hash.clone();
                self.dialog = None;
                window.focus(&self.root_focus);
                if let Some(h) = hash {
                    self.rename_folder(h, name, cx);
                }
                cx.notify();
            }
            Some(Dialog::DeleteFolder { hash, .. }) => {
                let h = hash.clone();
                self.delete_folder(h, window, cx);
            }
            _ => self.close_dialog(cx),
        }
    }

    // ------------------------------------------------------ private session

    pub fn toggle_private_session(&mut self, cx: &mut Context<Self>) {
        self.private_session = !self.private_session;
        self.toast(if self.private_session { "Private session started" } else { "Private session ended" }, cx);
    }
}

/// A square 640 px JPEG under Spotify's 256 KB cover limit.
fn cover_jpeg(path: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    let img = image::open(path)?;
    let side = img.width().min(img.height());
    let img = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    let img = img.resize_exact(640, 640, image::imageops::FilterType::Lanczos3).to_rgb8();
    for q in [90u8, 80, 70, 60, 50, 40] {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q).encode_image(&img)?;
        if out.len() <= 256 * 1024 {
            return Ok(out);
        }
    }
    anyhow::bail!("photo too large even at low quality")
}

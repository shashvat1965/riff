//! The "Queue" view of the right panel. Two tabs, as in Spotify: "Queue"
//! (now playing, the user queue "Next in queue", the upcoming context tracks
//! "Next from: ...") and "Recently played" (see `crate::history`).

use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::{When, icon, icon_button};
use crate::api::Track;
use crate::app::Root;
use crate::theme;

const UPCOMING_CAP: usize = 50;

/// Refetch the server's list on opening the tab when it is older than this.
const RECENT_TTL: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueTab {
    #[default]
    Queue,
    Recent,
}

#[derive(Clone, Copy)]
enum Jump {
    None,
    User(usize),
    Order(usize),
    /// Play the recently-played list from this row.
    Recent(usize),
}

impl Root {
    fn queue_row(
        &mut self,
        id: impl Into<SharedString>,
        ix: usize,
        track: &Track,
        current: bool,
        jump: Jump,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let cover = self.cover(track.image(64).as_deref(), px(48.), px(4.), false, cx);
        let title_color = if current { theme::green() } else { theme::text() };
        let id: gpui::SharedString = id.into();
        let hkey: gpui::SharedString = format!("{id}-{ix}").into();
        let ht = self.hover_t(&hkey);
        // Spotify darkens the cover and shows play on hover (not on the playing row).
        let play_t = if current { 0. } else { ht };
        let cover = div()
            .relative()
            .flex_none()
            .size(px(48.))
            .child(cover)
            .when(play_t > 0., |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size(px(48.))
                        .rounded(px(4.))
                        .bg(super::fade(gpui::rgba(0x00000080), play_t))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("play", px(16.), super::fade(gpui::white(), play_t))),
                )
            });
        div()
            .id((id, ix))
            .on_hover(self.on_hover_fade(hkey, cx))
            .flex()
            .items_center()
            .gap_3()
            .p_2()
            .rounded_md()
            .cursor_pointer()
            .bg(super::fade(theme::row_hover(), ht))
            .child(cover)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_base().text_color(title_color).child(track.name.clone()))
                    .child(div().truncate().text_sm().text_color(theme::subdued()).child(track.artist_names())),
            )
            .on_click(cx.listener(move |this, _, _, cx| match jump {
                Jump::User(i) => this.jump_user_queue(i, cx),
                Jump::Order(k) => this.jump_order(k, cx),
                Jump::Recent(i) => this.play_recent(i, cx),
                Jump::None => {}
            }))
            .on_mouse_down(MouseButton::Right, Root::menu_handler(track.clone(), cx))
            .into_any_element()
    }

    /// Recently played, newest first: Riff's own plays merged with Spotify's list.
    pub fn recent_tracks(&self) -> Vec<Track> {
        crate::history::merge(&self.play_history.entries, &self.server_recent)
    }

    /// The current track started playing: put it at the top of the history.
    pub fn note_played(&mut self) {
        let Some(track) = self.playback.current().cloned() else { return };
        // Private session: nothing is remembered.
        if self.private_session {
            return;
        }
        if self.play_history.record(&track, chrono::Utc::now().timestamp_millis()) {
            let snapshot = crate::history::History { entries: self.play_history.entries.clone() };
            std::thread::spawn(move || snapshot.save());
        }
    }

    fn play_recent(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tracks = self.recent_tracks();
        self.play_tracks(tracks, ix, None, cx);
    }

    pub fn set_queue_tab(&mut self, tab: QueueTab, cx: &mut Context<Self>) {
        self.queue_tab = tab;
        cx.notify();
        if tab == QueueTab::Recent && self.server_recent_at.is_none_or(|at| at.elapsed() > RECENT_TTL) {
            self.server_recent_at = Some(std::time::Instant::now());
            let api = self.api.clone();
            cx.spawn(async move |this, cx| {
                let res = crate::rt::run(async move { api.recently_played().await }).await;
                this.update(cx, |this, cx| match res {
                    Ok(plays) => {
                        this.server_recent = plays;
                        cx.notify();
                    }
                    Err(e) => log::warn!("recently played: {e:#}"),
                })
                .ok();
            })
            .detach();
        }
    }

    fn recent_body(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let tracks = self.recent_tracks();
        let playing_uri = self.playback.current().map(|t| t.uri.clone());
        let mut body = div()
            .id("recent-scroll")
            .flex_1()
            .overflow_y_scroll()
            .px_2()
            .pb_4()
            .flex()
            .flex_col()
            .gap_1();
        if tracks.is_empty() {
            body = body.child(div().p_4().text_color(theme::subdued()).child("Tracks you play will show up here."));
        }
        for (i, t) in tracks.iter().enumerate() {
            let current = playing_uri.as_deref() == Some(t.uri.as_str());
            body = body.child(self.queue_row("q-recent", i, t, current, Jump::Recent(i), cx));
        }
        body.into_any_element()
    }

    fn queue_tab_button(&self, tab: QueueTab, label: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.queue_tab == tab;
        div()
            .id(label)
            .pb_1()
            .border_b_2()
            .border_color(if active { theme::green().into() } else { gpui::transparent_black() })
            .font_weight(FontWeight::BOLD)
            .text_base()
            .text_color(if active { theme::text() } else { theme::subdued() })
            .cursor_pointer()
            .hover(|s| s.text_color(theme::text()))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.set_queue_tab(tab, cx)))
    }

    pub fn render_queue_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.queue_tab {
            QueueTab::Queue => self.queue_body(cx),
            QueueTab::Recent => self.recent_body(cx),
        };
        div()
            .w(px(320.))
            .flex_none()
            .h_full()
            .rounded_lg()
            .bg(theme::surface())
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(self.queue_tab_button(QueueTab::Queue, "Queue", cx))
                            .child(self.queue_tab_button(QueueTab::Recent, "Recently played", cx)),
                    )
                    .child(icon_button("q-close", "close", px(16.), false).on_click(cx.listener(|this, _, _, cx| {
                        this.right_panel = false;
                        cx.notify();
                    }))),
            )
            .child(body)
    }

    fn queue_body(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let current = self.playback.current().cloned();
        let user: Vec<Track> = self.playback.user_queue.iter().cloned().collect();
        let upcoming: Vec<(usize, Track)> =
            self.playback.upcoming(UPCOMING_CAP).into_iter().map(|(k, t)| (k, t.clone())).collect();
        let ctx_name = self.playback.context.as_ref().map(|(_, n)| n.clone());

        let heading = |text: SharedString| div().px_2().pt_2().font_weight(FontWeight::BOLD).text_base().child(text);

        let mut body = div()
            .id("queue-scroll")
            .flex_1()
            .overflow_y_scroll()
            .px_2()
            .pb_4()
            .flex()
            .flex_col()
            .gap_1();

        match &current {
            Some(t) => {
                body = body
                    .child(heading("Now playing".into()))
                    .child(self.queue_row("q-now", 0, t, true, Jump::None, cx));
            }
            None => {
                body = body.child(
                    div().p_4().text_color(theme::subdued()).child("Nothing playing. Add tracks to your queue or start a playlist."),
                );
            }
        }

        if !user.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading("Next in queue".into()))
                    .child(
                        div()
                            .id("q-clear")
                            .px_2()
                            .pt_2()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::subdued())
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme::text()))
                            .child("Clear queue")
                            .on_click(cx.listener(|this, _, _, cx| this.clear_user_queue(cx))),
                    ),
            );
            for (i, t) in user.iter().enumerate() {
                body = body.child(self.queue_row("q-user", i, t, false, Jump::User(i), cx));
            }
        }

        if !upcoming.is_empty() {
            let title: SharedString = match &ctx_name {
                Some(n) => format!("Next from: {n}").into(),
                None => "Next up".into(),
            };
            body = body.child(heading(title));
            for (i, (k, t)) in upcoming.iter().enumerate() {
                body = body.child(self.queue_row("q-next", i, t, false, Jump::Order(*k), cx));
            }
        }

        body.into_any_element()
    }
}

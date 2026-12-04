//! The "Queue" view of the right panel: now playing, the user queue ("Next in
//! queue") and the upcoming context tracks ("Next from: ...").

use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::{When, icon_button};
use crate::api::Track;
use crate::app::Root;
use crate::theme;

const UPCOMING_CAP: usize = 50;

#[derive(Clone, Copy)]
enum Jump {
    None,
    User(usize),
    Order(usize),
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
        let cover = self.cover(track.image(64).as_deref(), px(40.), px(4.), false, cx);
        let title_color = if current { theme::green() } else { theme::text() };
        let id: gpui::SharedString = id.into();
        let hkey: gpui::SharedString = format!("{id}-{ix}").into();
        let ht = self.hover_t(&hkey);
        div()
            .id((id, ix))
            .on_hover(self.on_hover_fade(hkey, cx))
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .bg(super::fade(theme::row_hover(), ht))
            .child(cover)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_color(title_color).child(track.name.clone()))
                    .child(div().truncate().text_sm().text_color(theme::subdued()).child(track.artist_names())),
            )
            .on_click(cx.listener(move |this, _, _, cx| match jump {
                Jump::User(i) => this.jump_user_queue(i, cx),
                Jump::Order(k) => this.jump_order(k, cx),
                Jump::None => {}
            }))
            .on_mouse_down(MouseButton::Right, Root::menu_handler(track.clone(), cx))
            .into_any_element()
    }

    pub fn render_queue_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .child(div().font_weight(FontWeight::BOLD).text_base().child("Queue"))
                    .child(icon_button("q-close", "close", px(16.), false).on_click(cx.listener(|this, _, _, cx| {
                        this.right_panel = false;
                        cx.notify();
                    }))),
            )
            .when(true, |d| d.child(body))
    }
}

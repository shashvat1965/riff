//! Bottom player bar and the right-hand "Now playing" panel.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, canvas, div, px,
};

use super::{PopupKind, When, fraction, icon, icon_button};
use crate::app::{Drag, EngineState, Repeat, Root, fmt_ms};
use crate::theme;

impl Root {
    pub fn render_player_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let track = self.playback.current().cloned();
        let playing = self.playback.playing;
        let dur = track.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        let pos = self.playback.position_ms();
        let frac = self.seek_preview.unwrap_or(if dur > 0 { pos as f32 / dur as f32 } else { 0. });
        let shown_pos = if self.seek_preview.is_some() { (frac * dur as f32) as u64 } else { pos };

        // ---- left: track info
        let left = match &track {
            Some(t) => {
                let cover = self.cover(t.image(64).as_deref(), px(56.), px(4.), false, cx);
                let liked = self.is_liked(t);
                let album_route = t.album.as_ref().and_then(|a| a.id.clone()).map(crate::app::Route::Album);
                let artist_route = t.artists.first().and_then(|a| a.id.clone()).map(crate::app::Route::Artist);
                let id = t.id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .child(cover)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("bar-title")
                                    .truncate()
                                    .text_sm()
                                    .hover(|s| s.underline())
                                    .cursor_pointer()
                                    .child(t.name.clone())
                                    .when(album_route.is_some(), |d| {
                                        let r = album_route.clone().unwrap();
                                        d.on_click(cx.listener(move |this, _, w, cx| this.navigate(r.clone(), w, cx)))
                                    }),
                            )
                            .child(
                                div()
                                    .id("bar-artist")
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme::subdued())
                                    .hover(|s| s.text_color(theme::text()).underline())
                                    .cursor_pointer()
                                    .child(t.artist_names())
                                    .when(artist_route.is_some(), |d| {
                                        let r = artist_route.clone().unwrap();
                                        d.on_click(cx.listener(move |this, _, w, cx| this.navigate(r.clone(), w, cx)))
                                    }),
                            ),
                    )
                    .child(
                        bar_button("bar-like", if liked { "check_circle" } else { "add_circle" }, liked)
                            .ml_1()
                            .when(id.is_some(), |d| {
                                let id = id.clone().unwrap();
                                d.on_click(cx.listener(move |this, _, _, cx| this.toggle_like(id.clone(), cx)))
                            }),
                    )
                    .into_any_element()
            }
            None => match &self.engine {
                EngineState::Connecting => status_text("Connecting to Spotify…"),
                EngineState::Failed(e) => status_text(&format!("Playback unavailable: {e}")),
                EngineState::Ready(_) => div().into_any_element(),
            },
        };

        let left = if let (Some(msg), false) = (&self.play_notice, self.reconnecting) {
            div().flex().items_center().gap_3().min_w_0().child(left).child(status_text(msg)).into_any_element()
        } else if !self.reconnecting {
            left
        } else if track.is_some() {
            div().flex().items_center().gap_3().min_w_0().child(left).child(status_text("Reconnecting…")).into_any_element()
        } else {
            status_text("Reconnecting…")
        };

        // ---- center: transport + progress
        let repeat_icon = if self.playback.repeat == Repeat::Track { "repeat_one" } else { "repeat" };
        let seek_bounds = self.seek_bounds.clone();
        // Measured on open.spotify.com: 32 px buttons 8 px apart, 16 px either side of play.
        let controls = div()
            .flex()
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        toggle_with_dot("bar-shuffle", "shuffle", self.playback.shuffle)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
                    )
                    .child(bar_button("bar-prev", "prev", false).on_click(cx.listener(|this, _, _, cx| this.previous(cx)))),
            )
            .child(
                div()
                    .id("bar-play")
                    .size(px(32.))
                    .rounded_full()
                    .bg(theme::text())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::rgb(0xf0f0f0)))
                    .child(icon(if playing { "pause" } else { "play" }, px(16.), gpui::black()))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(bar_button("bar-next", "next", false).on_click(cx.listener(|this, _, _, cx| this.next(false, cx))))
                    .child(
                        toggle_with_dot("bar-repeat", repeat_icon, self.playback.repeat != Repeat::Off)
                            .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat(cx))),
                    ),
            );

        let progress = div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .text_xs()
            .text_color(theme::subdued())
            .child(div().w(px(TIME_W)).flex_none().text_right().child(bar_time(shown_pos, track.is_some())))
            .child(slider(
                "seek",
                frac,
                self.drag == Some(Drag::Seek),
                seek_bounds,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.drag = Some(Drag::Seek);
                    this.seek_preview = Some(fraction(this.seek_bounds.get(), ev.position.x));
                    cx.notify();
                }),
            ))
            .child(div().w(px(TIME_W)).flex_none().child(bar_time(dur, track.is_some())));

        // ---- right: panel toggles + volume
        let vol = self.playback.volume;
        let vol_icon = if vol <= 0.001 { "volume_mute" } else if vol < 0.5 { "volume_low" } else { "volume" };
        let np_open = self.right_panel && !self.queue_view && !self.friends_view;
        let queue_open = self.right_panel && self.queue_view && !self.friends_view;
        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .child(
                toggle_with_dot("bar-np", "now_playing", np_open).on_click(cx.listener(|this, _, _, cx| {
                    this.right_panel = !(this.right_panel && !this.queue_view && !this.friends_view);
                    this.friends_view = false;
                    this.queue_view = false;
                    cx.notify();
                })),
            )
            .child(
                toggle_with_dot("bar-lyrics", "lyrics", self.lyrics_view)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_lyrics(cx))),
            )
            .child(
                toggle_with_dot("bar-queue", "queue", queue_open).on_click(cx.listener(|this, _, _, cx| {
                    this.right_panel = !(this.right_panel && this.queue_view && !this.friends_view);
                    this.friends_view = false;
                    this.queue_view = true;
                    cx.notify();
                })),
            )
            .child(
                bar_button("bar-devices", "devices", self.devices.other_active)
                    .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                        this.toggle_popup(PopupKind::Devices, ev.position(), cx)
                    })),
            )
            .child(bar_button("bar-vol", vol_icon, false).on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))))
            .child(
                div().w(px(93.)).flex_none().child(slider(
                    "volume",
                    vol,
                    self.drag == Some(Drag::Volume),
                    self.volume_bounds.clone(),
                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        this.drag = Some(Drag::Volume);
                        let f = fraction(this.volume_bounds.get(), ev.position.x);
                        this.set_volume(f, cx);
                    }),
                )),
            )
            .child(
                bar_button("bar-mini", "miniplayer", false)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_mini(window, cx))),
            )
            .child(
                bar_button("bar-full", "fullscreen", false)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_fullscreen(window, cx))),
            );

        // Spotify's split: 30% | 40% (at most 722 px) | 30%, sides at least 180 px.
        div()
            .h(px(72.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .child(div().w(gpui::relative(0.3)).min_w(px(180.)).child(left))
            .child(
                div()
                    .w(gpui::relative(0.4))
                    .max_w(px(722.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    // Nothing to play: Spotify greys the controls out.
                    .when(track.is_none(), |d| d.opacity(0.4))
                    .child(controls)
                    .child(progress),
            )
            .child(div().w(gpui::relative(0.3)).min_w(px(180.)).child(right))
    }

    pub fn render_now_playing_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let track = self.playback.current().cloned();
        let ctx_name = self
            .playback
            .context
            .as_ref()
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| "Now playing".into());
        let next = self.playback.next_track().cloned();

        let body = match &track {
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::subdued())
                .child("Nothing playing")
                .into_any_element(),
            Some(t) => {
                let cover = self.cover(t.image(640).as_deref(), px(288.), px(8.), false, cx);
                let extras = self.render_np_extras(t, cx);
                let liked = self.is_liked(t);
                let id = t.id.clone();
                let next_el = next.map(|n| {
                    let c = self.cover(n.image(64).as_deref(), px(48.), px(4.), false, cx);
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_4()
                        .rounded_lg()
                        .bg(theme::elevated())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().font_weight(FontWeight::BOLD).text_base().child("Next in queue"))
                                .child(
                                    div()
                                        .id("np-open-queue")
                                        .text_sm()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme::subdued())
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(theme::text()).underline())
                                        .child("Open queue")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.queue_view = true;
                                            this.friends_view = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("np-next")
                                .flex()
                                .items_center()
                                .gap_3()
                                .p_2()
                                .rounded_md()
                                .hover(|s| s.bg(theme::row_hover()))
                                .cursor_pointer()
                                .child(c)
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().child(n.name.clone()))
                                        .child(div().truncate().text_color(theme::subdued()).child(n.artist_names())),
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.next(false, cx))),
                        )
                });
                div()
                    .id("np-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_4()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(cover)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().text_2xl().font_weight(FontWeight::BOLD).child(t.name.clone()))
                                    .child(div().truncate().text_base().text_color(theme::subdued()).child(t.artist_names())),
                            )
                            .child(
                                icon_button("np-like", if liked { "check_circle" } else { "add_circle" }, px(20.), liked)
                                    .when(id.is_some(), |d| {
                                        let id = id.clone().unwrap();
                                        d.on_click(cx.listener(move |this, _, _, cx| this.toggle_like(id.clone(), cx)))
                                    }),
                            ),
                    )
                    .children(extras)
                    .children(next_el)
                    .into_any_element()
            }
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
                    .child(div().truncate().font_weight(FontWeight::BOLD).text_base().child(ctx_name))
                    .child(
                        icon_button("np-close", "close", px(16.), false).on_click(cx.listener(|this, _, _, cx| {
                            this.right_panel = false;
                            cx.notify();
                        })),
                    ),
            )
            .child(body)
    }
}

fn status_text(s: &str) -> AnyElement {
    div().text_xs().text_color(theme::subdued()).line_clamp(2).child(s.to_string()).into_any_element()
}

/// Player-bar times are 50 px wide (measured), right/left aligned around the bar.
const TIME_W: f32 = 50.;

/// A bar time, or Spotify's "-:--" placeholder when nothing is loaded.
pub(super) fn bar_time(ms: u64, has_track: bool) -> String {
    if has_track { fmt_ms(ms) } else { "-:--".into() }
}

/// A 32 px player-bar button around a 16 px glyph, as on Spotify.
pub(super) fn bar_button(id: impl Into<gpui::ElementId>, name: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    icon_button(id, name, px(16.), active).size(px(32.))
}

/// Shuffle/repeat: green when active, with a dot underneath (Spotify style).
pub(super) fn toggle_with_dot(id: &'static str, name: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    toggle_with_dot_sized(id, name, active, px(16.))
}

/// [`toggle_with_dot`] with a bigger glyph (Full screen, Miniplayer).
pub(super) fn toggle_with_dot_sized(id: &'static str, name: &str, active: bool, glyph: gpui::Pixels) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .child(icon_button((id, 0usize), name, glyph, active).size(glyph + px(16.)))
        .when(active, |d| {
            d.child(div().absolute().bottom(px(1.)).size(px(4.)).rounded_full().bg(theme::green()))
        })
}

/// Thin track with a white fill that turns green on hover, plus a knob.
pub(super) fn slider(
    id: &'static str,
    frac: f32,
    dragging: bool,
    bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    on_down: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let frac = frac.clamp(0., 1.);
    let group: gpui::SharedString = format!("slider-{id}").into();
    div()
        .id(id)
        .group(group.clone())
        .flex_1()
        .h(px(12.))
        .flex()
        .items_center()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_down)
        .child(
            div()
                .relative()
                .w_full()
                .h(px(4.))
                .rounded_full()
                // Spotify's track: 30% white.
                .bg(gpui::rgba(0xffffff4d))
                .child(
                    canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(gpui::relative(frac))
                        .rounded_full()
                        .when_else(dragging, |d| d.bg(theme::green()), |d| d.bg(theme::text()))
                        .group_hover(group.clone(), |s| s.bg(theme::green())),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(-4.))
                        .left(gpui::relative(frac))
                        .ml(px(-6.))
                        .size(px(12.))
                        .rounded_full()
                        .bg(theme::text())
                        .shadow_md()
                        .opacity(if dragging { 1. } else { 0. })
                        .group_hover(group, |s| s.opacity(1.)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_time_placeholder_without_track() {
        assert_eq!(bar_time(61_000, true), "1:01");
        assert_eq!(bar_time(0, false), "-:--");
    }
}

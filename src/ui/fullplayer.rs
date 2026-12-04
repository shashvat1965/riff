//! The views that take over from the normal layout: the Lyrics page (in the
//! main panel), Full screen and the Miniplayer.

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, point, px, size,
};

use super::player::{bar_time, slider, toggle_with_dot_sized};
use super::{When, fraction, icon, icon_button};
use crate::app::{Drag, Repeat, Root};
use crate::social::LyricLine;
use crate::theme;

/// Fraction of the lyrics panel above the current line.
const LYRIC_ANCHOR: f32 = 0.33;

/// The line being sung at `pos` (None for unsynced lyrics or before the first line).
pub fn current_line(lines: &[LyricLine], pos: u64) -> Option<usize> {
    if !lines.iter().any(|l| l.start_ms > 0) {
        return None;
    }
    lines.iter().rposition(|l| l.start_ms <= pos)
}

/// A colour for a full-bleed background: the cover's hue, mid dark, a bit saturated.
fn backdrop(c: Option<Hsla>) -> Hsla {
    match c {
        Some(c) => Hsla { h: c.h, s: c.s.max(0.35).min(0.7), l: 0.32, a: 1.0 },
        None => Hsla { h: 0.0, s: 0.0, l: 0.2, a: 1.0 },
    }
}

impl Root {
    pub fn toggle_lyrics(&mut self, cx: &mut Context<Self>) {
        self.lyrics_view = !self.lyrics_view;
        self.lyrics_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// Spotify's full-panel lyrics: big lines on the cover's colour, the sung
    /// line bright and kept a third of the way down, click a line to seek.
    pub fn render_lyrics_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.playback.current().cloned() else {
            return super::pages::centered_message("Nothing playing", Some("Play a song to see its lyrics.".into()));
        };
        let color = backdrop(self.image_color(track.image(64).as_deref(), cx));
        let info = self.ensure_np_info(&track, cx);
        let lines = match info {
            None => {
                return div().size_full().bg(color).into_any_element();
            }
            Some(i) => i.lyrics,
        };
        if lines.is_empty() {
            return div()
                .size_full()
                .bg(color)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Looks like we don't have the lyrics for this song."))
                .child(div().text_color(gpui::rgba(0xffffffb3)).child(track.name.clone()))
                .into_any_element();
        }
        let pos = self.playback.position_ms();
        let cur = current_line(&lines, pos);
        let synced = lines.iter().any(|l| l.start_ms > 0);

        // Ease the scroll toward the current line instead of jumping.
        if let Some(c) = cur {
            if let (Some(item), view) = (self.lyrics_scroll.bounds_for_item(c), self.lyrics_scroll.bounds()) {
                let off = self.lyrics_scroll.offset();
                // Child bounds are in unscrolled content space.
                let item_top = f32::from(item.top() - view.top());
                let max = f32::from(self.lyrics_scroll.max_offset().height);
                let target = -(item_top - f32::from(view.size.height) * LYRIC_ANCHOR).clamp(0., max.max(0.));
                let now = f32::from(off.y);
                if (target - now).abs() > 0.5 {
                    let next = now + (target - now) * 0.18;
                    self.lyrics_scroll.set_offset(point(off.x, px(next)));
                    window.request_animation_frame();
                }
            }
        }

        // Lines are direct children of the scroll view, so the scroll handle
        // can find each one's bounds.
        let mut col = div()
            .id("lyrics-scroll")
            .size_full()
            .bg(color)
            .overflow_y_scroll()
            .track_scroll(&self.lyrics_scroll)
            .flex()
            .flex_col()
            .gap_4()
            .px_10()
            .pt_10()
            .pb(px(400.));
        for (i, l) in lines.iter().enumerate() {
            let past = cur.is_some_and(|c| i < c);
            let now = cur == Some(i);
            let text_color: Hsla = if !synced || now {
                gpui::white().into()
            } else if past {
                Hsla { a: 0.7, ..gpui::white().into() }
            } else {
                Hsla { a: 0.85, ..gpui::black().into() }
            };
            let start = l.start_ms;
            let words = if l.words.trim().is_empty() { "♪".to_string() } else { l.words.clone() };
            col = col.child(
                div()
                    .id(("lyric", i))
                    .text_size(px(32.))
                    .line_height(px(42.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(text_color)
                    .when(synced, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.text_color(gpui::white()).underline())
                            .on_click(cx.listener(move |this, _, _, cx| this.seek_ms(start, cx)))
                    })
                    .child(words),
            );
        }
        col.into_any_element()
    }

    /// Shuffle, previous, play, next, repeat: shared by Full screen and the
    /// Miniplayer. `big` scales the play button.
    fn transport(&mut self, prefix: &'static str, big: f32, cx: &mut Context<Self>) -> Div {
        let playing = self.playback.playing;
        let repeat_icon = if self.playback.repeat == Repeat::Track { "repeat_one" } else { "repeat" };
        // Every side control shares one glyph size, scaled with the play button.
        let side = (big * 0.4).round();
        let ids: [&'static str; 5] = match prefix {
            "fs" => ["fs-shuffle", "fs-prev", "fs-play", "fs-next", "fs-repeat"],
            _ => ["mini-shuffle", "mini-prev", "mini-play", "mini-next", "mini-repeat"],
        };
        div()
            .flex()
            .items_center()
            .justify_center()
            .gap_5()
            .child(toggle_with_dot_sized(ids[0], "shuffle", self.playback.shuffle, px(side)).on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))))
            .child(icon_button(ids[1], "prev", px(side), false).on_click(cx.listener(|this, _, _, cx| this.previous(cx))))
            .child(
                div()
                    .id(ids[2])
                    .size(px(big))
                    .rounded_full()
                    .bg(theme::text())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::white()))
                    .child(icon(if playing { "pause" } else { "play" }, px(big * 0.45), gpui::black()))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(icon_button(ids[3], "next", px(side), false).on_click(cx.listener(|this, _, _, cx| this.next(false, cx))))
            .child(
                toggle_with_dot_sized(ids[4], repeat_icon, self.playback.repeat != Repeat::Off, px(side))
                    .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat(cx))),
            )
    }

    fn progress_row(&mut self, cx: &mut Context<Self>) -> Div {
        let has_track = self.playback.current().is_some();
        let dur = self.playback.current().map(|t| t.duration_ms).unwrap_or(0);
        let pos = self.playback.position_ms();
        let frac = self.seek_preview.unwrap_or(if dur > 0 { pos as f32 / dur as f32 } else { 0. });
        let shown = if self.seek_preview.is_some() { (frac * dur as f32) as u64 } else { pos };
        div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .text_xs()
            .text_color(gpui::rgba(0xffffffb3))
            .child(div().w(px(40.)).text_right().child(bar_time(shown, has_track)))
            .child(slider(
                "seek",
                frac,
                self.drag == Some(Drag::Seek),
                self.seek_bounds.clone(),
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.drag = Some(Drag::Seek);
                    this.seek_preview = Some(fraction(this.seek_bounds.get(), ev.position.x));
                    cx.notify();
                }),
            ))
            .child(div().w(px(40.)).child(bar_time(dur, has_track)))
    }

    // ------------------------------------------------------------ full screen

    pub fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fullscreen = !self.fullscreen;
        self.fullscreen_seen = false;
        if self.fullscreen != window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    /// Spotify's full screen mode: the cover's colour edge to edge, big cover
    /// and title bottom-left, controls along the bottom.
    pub fn render_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Left native full screen another way (green button, Esc in macOS).
        if window.is_fullscreen() {
            self.fullscreen_seen = true;
        } else if self.fullscreen_seen {
            self.fullscreen = false;
            self.fullscreen_seen = false;
        }
        let track = self.playback.current().cloned();
        let vh = f32::from(window.viewport_size().height);
        let cover_sz = (vh * 0.36).clamp(160., 420.);
        let color = backdrop(track.as_ref().and_then(|t| self.image_color(t.image(64).as_deref(), cx)));
        let cover = self.cover(track.as_ref().and_then(|t| t.image(640)).as_deref(), px(cover_sz), px(8.), false, cx);
        let ctx_name = self.playback.context.as_ref().map(|(_, n)| n.clone());
        let title = track.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| "Nothing playing".into());
        let artist = track.as_ref().map(|t| t.artist_names()).unwrap_or_default();
        let transport = self.transport("fs", 56., cx);
        let progress = self.progress_row(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p_10()
            .bg(linear_gradient(180., linear_color_stop(color, 0.), linear_color_stop(gpui::black(), 1.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .when_some(ctx_name, |d, n| {
                                d.child(div().text_xs().font_weight(FontWeight::BOLD).child("PLAYING FROM"))
                                    .child(div().text_base().font_weight(FontWeight::BOLD).child(n))
                            }),
                    )
                    .child(
                        icon_button("fs-exit", "fullscreen_exit", px(22.), false)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_fullscreen(window, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_8()
                            .child(div().shadow_2xl().child(cover))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(64.))
                                            .line_height(px(70.))
                                            .font_weight(FontWeight::BLACK)
                                            .line_clamp(2)
                                            .child(title),
                                    )
                                    .child(div().text_2xl().text_color(gpui::rgba(0xffffffb3)).child(artist)),
                            ),
                    )
                    .child(progress)
                    .child(transport),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ miniplayer

    pub fn toggle_mini(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mini.take() {
            Some(old) => {
                if let Err(e) = crate::shot::set_mini_window(window, false) {
                    log::warn!("miniplayer: {e:#}");
                }
                window.resize(old);
            }
            None => {
                if window.is_fullscreen() {
                    window.toggle_fullscreen();
                    self.fullscreen = false;
                }
                self.mini = Some(window.viewport_size());
                if let Err(e) = crate::shot::set_mini_window(window, true) {
                    log::warn!("miniplayer: {e:#}");
                }
                window.resize(size(px(320.), px(440.)));
            }
        }
        cx.notify();
    }

    /// A small floating window: the cover, what's playing, the controls.
    pub fn render_mini(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let track = self.playback.current().cloned();
        let vw = f32::from(window.viewport_size().width);
        let vh = f32::from(window.viewport_size().height);
        let art = (vw - 32.).min(vh - 202.).max(80.);
        let cover = self.cover(track.as_ref().and_then(|t| t.image(640)).as_deref(), px(art), px(8.), false, cx);
        let color = backdrop(track.as_ref().and_then(|t| self.image_color(t.image(64).as_deref(), cx)));
        let liked = track.as_ref().is_some_and(|t| self.is_liked(t));
        let like_id = track.as_ref().and_then(|t| t.id.clone());
        let transport = self.transport("mini", 40., cx);
        let progress = self.progress_row(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .px_4()
            .pt(px(48.))
            .pb_3()
            .bg(linear_gradient(180., linear_color_stop(color, 0.), linear_color_stop(theme::base(), 1.)))
            .child(
                div()
                    .absolute()
                    .top(px(6.))
                    .right(px(8.))
                    .child(
                        icon_button("mini-exit", "fullscreen", px(16.), false)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_mini(window, cx))),
                    ),
            )
            .child(div().shadow_2xl().child(cover))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_base()
                                    .font_weight(FontWeight::BOLD)
                                    .child(track.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| "Nothing playing".into())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(gpui::rgba(0xffffffb3))
                                    .child(track.as_ref().map(|t| t.artist_names()).unwrap_or_default()),
                            ),
                    )
                    .when_some(like_id, |d, id| {
                        d.child(
                            icon_button("mini-like", if liked { "check_circle" } else { "add_circle" }, px(16.), liked)
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_like(id.clone(), cx))),
                        )
                    }),
            )
            .child(progress)
            .child(transport)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(ms: u64) -> LyricLine {
        LyricLine { start_ms: ms, words: "x".into() }
    }

    #[test]
    fn picks_the_sung_line() {
        let lines = vec![l(1000), l(5000), l(9000)];
        assert_eq!(current_line(&lines, 500), None);
        assert_eq!(current_line(&lines, 1000), Some(0));
        assert_eq!(current_line(&lines, 8999), Some(1));
        assert_eq!(current_line(&lines, 20_000), Some(2));
        // Unsynced lyrics (all zero) never highlight.
        assert_eq!(current_line(&[l(0), l(0)], 3000), None);
    }
}

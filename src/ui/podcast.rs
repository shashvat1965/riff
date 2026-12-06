//! Podcasts: episode rows (show pages, Your Episodes, search) and the
//! episode page. Episodes are `Track`s with `episode` set.

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, linear_color_stop, linear_gradient, px,
};

use super::pages::{RowSource, centered_message};
use super::{When, big_play, icon, icon_button, skeleton};
use crate::api::Track;
use crate::app::{Load, Root, Route, fmt_episode_len};
use crate::theme;

/// Spotify's outlined pill ("Follow" / "Following").
pub fn outline_pill(id: impl Into<gpui::ElementId>, label: &str) -> Stateful<Div> {
    div()
        .id(id)
        .px_4()
        .py(px(6.))
        .rounded_full()
        .border_1()
        .border_color(gpui::rgba(0xffffff80))
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .cursor_pointer()
        .hover(|s| s.border_color(gpui::white()).text_color(gpui::white()))
        .child(label.to_string())
}

/// The "Your Episodes" cover: a green bookmark on deep green.
pub fn episodes_cover(size: gpui::Pixels, radius: gpui::Pixels) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(radius)
        .bg(gpui::rgb(0x056952))
        .child(icon("bookmark", size * 0.38, theme::green()))
}

/// "Dec 3 • 1 hr 12 min", or the time left once you've started it.
pub fn episode_meta_line(t: &Track) -> String {
    let Some(ep) = t.episode.as_ref() else { return String::new() };
    let today = chrono::Local::now().date_naive();
    let date = ep.release_date.as_deref().map(|d| crate::app::fmt_episode_date(d, today)).unwrap_or_default();
    let len = if ep.fully_played {
        "Played".to_string()
    } else if ep.resume_ms > 0 && t.duration_ms > ep.resume_ms {
        format!("{} left", fmt_episode_len(t.duration_ms - ep.resume_ms))
    } else {
        fmt_episode_len(t.duration_ms)
    };
    if date.is_empty() { len } else { format!("{date} • {len}") }
}

impl Root {
    /// One episode in a list: cover, title, (show), description, then date,
    /// length / progress and the save + play buttons. Clicking opens it.
    pub fn render_episode_row(
        &mut self,
        source: RowSource,
        ix: usize,
        track: &Track,
        with_show: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(ep) = track.episode.clone() else { return div().into_any_element() };
        let current = self.playback.current().is_some_and(|t| t.uri == track.uri);
        let playing = current && self.playback.playing;
        let cover = self.cover(track.image(240).as_deref(), px(112.), px(8.), false, cx);
        let id_prefix: SharedString = match &source {
            RowSource::Collection(k) => format!("ep-{k}").into(),
            RowSource::ArtistTop(id) => format!("ep-top-{id}").into(),
            RowSource::Search | RowSource::SearchEpisodes => "ep-search".into(),
        };
        let route = track.id.clone().map(Route::Episode);
        let show_route = ep.show_id.clone().map(Route::Show);
        let show_name = track.artists.first().map(|a| a.name.clone()).unwrap_or_default();
        let saved = track.id.as_ref().is_some_and(|id| self.saved_episode_ids.contains(id));
        let progress = (!ep.fully_played && ep.resume_ms > 0 && track.duration_ms > 0)
            .then(|| (ep.resume_ms as f32 / track.duration_ms as f32).clamp(0.02, 1.));
        let src = source.clone();
        let save_track = track.clone();

        div()
            .id((id_prefix.clone(), ix))
            .group("ep-row")
            .mx_6()
            .border_t_1()
            .border_color(theme::divider())
            .child(
                div()
                    .id((SharedString::from(format!("{id_prefix}-open")), ix))
                    .p_4()
                    .my_1()
                    .flex()
                    .gap_4()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::row_hover()))
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::BOLD)
                                    .line_clamp(2)
                                    .text_color(if current { theme::green() } else { theme::text() })
                                    .child(track.name.clone()),
                            )
                            .when(with_show && !show_name.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id((SharedString::from(format!("{id_prefix}-show")), ix))
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::text())
                                        .truncate()
                                        .hover(|s| s.underline())
                                        .child(show_name.clone())
                                        .when_some(show_route.clone(), |d, r| {
                                            d.on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.navigate(r.clone(), window, cx)
                                            }))
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme::subdued())
                                    .line_clamp(2)
                                    .child(ep.description.clone()),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_sm()
                                            .text_color(theme::subdued())
                                            .when(track.explicit, |d| d.child(explicit_badge()))
                                            .when(ep.fully_played, |d| d.child(icon("check_circle", px(16.), theme::green())))
                                            .child(episode_meta_line(track))
                                            .when_some(progress, |d, p| {
                                                d.child(
                                                    div()
                                                        .w(px(96.))
                                                        .h(px(4.))
                                                        .rounded_full()
                                                        .bg(gpui::rgba(0xffffff4d))
                                                        .child(div().h_full().w(px(96. * p)).rounded_full().bg(theme::text())),
                                                )
                                            }),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        icon_button(
                                            (SharedString::from(format!("{id_prefix}-save")), ix),
                                            if saved { "check_circle" } else { "plus" },
                                            px(20.),
                                            saved,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_save_episode(&save_track, cx)
                                        })),
                                    )
                                    .child(
                                        div()
                                            .id((SharedString::from(format!("{id_prefix}-play")), ix))
                                            .size(px(32.))
                                            .rounded_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .bg(theme::text())
                                            .hover(|s| s.bg(gpui::white()))
                                            .child(icon(if playing { "pause" } else { "play" }, px(14.), gpui::black()))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if playing {
                                                    this.toggle_play(cx)
                                                } else if current {
                                                    this.toggle_play(cx)
                                                } else {
                                                    this.play_from(&src, ix, cx)
                                                }
                                            })),
                                    ),
                            ),
                    )
                    .when_some(route, |d, r| {
                        d.on_click(cx.listener(move |this, _, window, cx| this.navigate(r.clone(), window, cx)))
                    }),
            )
            .into_any_element()
    }

    /// Save / unsave an episode to Your Episodes (optimistic).
    pub fn toggle_save_episode(&mut self, track: &Track, cx: &mut Context<Self>) {
        let Some(id) = track.id.clone() else { return };
        let save = !self.saved_episode_ids.contains(&id);
        if save {
            self.saved_episode_ids.insert(id.clone());
        } else {
            self.saved_episode_ids.remove(&id);
        }
        // Your Episodes reloads next time it opens.
        self.collections.remove("episodes");
        let api = self.api.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = crate::rt::run(async move { api.set_saved_episode(&id, save).await }).await {
                log::warn!("save episode: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    pub fn render_episode_page(&mut self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let route = Route::Episode(id.to_string());
        let track = match self.episodes.get(id) {
            Some(Load::Ready(t)) => t.clone(),
            Some(Load::Failed(err)) => return centered_message("Couldn't load this episode", Some(err.clone())),
            Some(Load::Loading) => return skeleton::collection_page(),
            None => {
                self.ensure_loaded(&route, false, cx);
                return skeleton::collection_page();
            }
        };
        let Some(ep) = track.episode.clone() else { return div().into_any_element() };
        let image = track.image(640);
        let color: Hsla = self
            .image_color(image.as_deref(), cx)
            .unwrap_or(Hsla { h: 0.0, s: 0.0, l: 0.33, a: 1.0 });
        let dark = Hsla { l: color.l * 0.4, ..color };
        let cover_sz = if self.main_w < 640. { 160. } else { 232. };
        let cover = div().shadow_2xl().child(self.cover(image.as_deref(), px(cover_sz), px(8.), false, cx));
        let current = self.playback.current().is_some_and(|t| t.uri == track.uri);
        let playing = current && self.playback.playing;
        let saved = self.saved_episode_ids.contains(id);
        let show_name = track.artists.first().map(|a| a.name.clone()).unwrap_or_default();
        let show_route = ep.show_id.clone().map(Route::Show);
        let chars = track.name.chars().count().max(1) as f32;
        let avail = (self.main_w - 48. - cover_sz - 48.).max(120.);
        let title_size = px((avail / (chars * 0.55)).clamp(28., 72.));
        let play_route = route.clone();
        let save_track = track.clone();

        div()
            .id("episode-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .h(px(340.))
                    .flex()
                    .items_end()
                    .gap_6()
                    .px_6()
                    .pb_6()
                    .bg(linear_gradient(180., linear_color_stop(color, 0.), linear_color_stop(dark, 1.)))
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Podcast Episode"))
                            .child(
                                div()
                                    .text_size(title_size)
                                    .line_height(title_size * 1.1)
                                    .font_weight(FontWeight::BLACK)
                                    .line_clamp(3)
                                    .child(track.name.clone()),
                            )
                            .child(
                                div()
                                    .id("episode-show-link")
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .child(show_name)
                                    .when_some(show_route.clone(), |d, r| {
                                        d.on_click(cx.listener(move |this, _, window, cx| this.navigate(r.clone(), window, cx)))
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(Hsla { a: 0.6, ..dark }, 0.),
                        linear_color_stop(theme::surface(), 1.),
                    ))
                    .px_6()
                    .pb_10()
                    .child(
                        div()
                            .pt_6()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .text_color(theme::subdued())
                            .when(track.explicit, |d| d.child(explicit_badge()))
                            .child(episode_meta_line(&track)),
                    )
                    .child(
                        div()
                            .h(px(96.))
                            .flex()
                            .items_center()
                            .gap_6()
                            .child(big_play("episode-play", px(56.), playing).on_click(cx.listener(
                                move |this, _, _, cx| this.play_route(&play_route, cx),
                            )))
                            .child(
                                icon_button("episode-save", if saved { "check_circle" } else { "plus" }, px(28.), saved)
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_save_episode(&save_track, cx))),
                            )
                            .child(icon_button("episode-more", "dots", px(28.), false).on_click(cx.listener({
                                let t = track.clone();
                                move |this, ev: &gpui::ClickEvent, _, cx| {
                                    this.open_menu(t.clone(), ev.position(), cx)
                                }
                            }))),
                    )
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).mb_4().child("Episode Description"))
                    .child(
                        div()
                            .max_w(px(720.))
                            .text_base()
                            .line_height(px(24.))
                            .text_color(theme::subdued())
                            .child(ep.description.clone()),
                    )
                    .when_some(show_route, |d, r| {
                        d.child(
                            div().mt_8().child(outline_pill("episode-all", "See all episodes").on_click(
                                cx.listener(move |this, _, window, cx| this.navigate(r.clone(), window, cx)),
                            )),
                        )
                    }),
            )
            .into_any_element()
    }
}

pub(super) fn explicit_badge() -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .rounded(px(2.))
        .bg(theme::subdued())
        .text_color(gpui::black())
        .text_size(px(9.))
        .font_weight(FontWeight::BOLD)
        .child("E")
}

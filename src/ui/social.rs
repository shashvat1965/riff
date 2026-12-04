//! Friend activity panel, and the extra "About the artist" and "Credits"
//! cards in Now playing. Data comes from `crate::social`.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, FontWeight, ObjectFit, StyledImage, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::{When, icon_button};
use crate::api::Track;
use crate::app::{Load, Root, Route};
use crate::rt;
use crate::social::{About, Credit, Friend, LyricLine, ago};
use crate::theme;

/// How often the open Friend activity panel refreshes (Spotify's app: ~1-2 min).
const FRIENDS_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub struct NpInfo {
    pub credits: Vec<Credit>,
    pub about: Option<About>,
    pub lyrics: Vec<LyricLine>,
    pub artist_name: String,
    pub artist_id: Option<String>,
}

fn artist_id_of(uri: &str) -> Option<String> {
    uri.strip_prefix("spotify:artist:").map(str::to_string)
}

pub(super) fn route_for(uri: &str) -> Option<Route> {
    let mut it = uri.split(':');
    let (_, kind, id) = (it.next()?, it.next()?, it.next()?);
    match kind {
        "album" => Some(Route::Album(id.to_string())),
        "playlist" => Some(Route::Playlist(id.to_string())),
        "artist" => Some(Route::Artist(id.to_string())),
        _ => None,
    }
}

impl Root {
    /// Fetch friend activity if the panel is open and the data is stale.
    fn ensure_friends(&mut self, cx: &mut Context<Self>) {
        let stale = self.friends_at.is_none_or(|t| t.elapsed() >= FRIENDS_EVERY);
        if !stale || self.friends_loading {
            return;
        }
        self.friends_loading = true;
        let social = self.social.clone();
        let fetch = rt::run(async move { social.friends().await });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                this.friends_loading = false;
                this.friends_at = Some(Instant::now());
                this.friends = Some(match result {
                    Ok(f) => Load::Ready(f),
                    Err(e) => {
                        log::warn!("friend activity: {e:#}");
                        Load::Failed(format!("{e:#}"))
                    }
                });
                cx.notify();
                // Keep it fresh while the panel stays open, even when nothing
                // else redraws (paused).
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(FRIENDS_EVERY).await;
                    this.update(cx, |this, cx| {
                        if this.right_panel && this.friends_view {
                            this.ensure_friends(cx);
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .ok();
        })
        .detach();
    }

    /// Credits and the main artist's bio for the playing track, once per track.
    pub(super) fn ensure_np_info(&mut self, track: &Track, cx: &mut Context<Self>) -> Option<NpInfo> {
        let id = track.id.clone()?;
        if let Some(v) = self.np_info.get(&id) {
            return v.clone();
        }
        self.np_info.insert(id.clone(), None);
        let artist = track.artists.first().cloned();
        let social = self.social.clone();
        let api = self.api.clone();
        let tid = id.clone();
        let fetch = rt::run(async move {
            let artist_id = artist.as_ref().and_then(|a| a.id.clone());
            let (credits, about, lyrics, photo) = tokio::join!(
                social.credits(&tid),
                async {
                    match &artist_id {
                        Some(a) => social.artist_about(a).await.map(Some),
                        None => Ok(None),
                    }
                },
                social.lyrics(&tid),
                async {
                    match &artist_id {
                        Some(a) => api.artist_image(a).await.ok().flatten(),
                        None => None,
                    }
                },
            );
            let about = about.map(|a| {
                a.map(|mut a| {
                    // The Web API photo is the one Spotify's app shows.
                    if photo.is_some() {
                        a.image = photo;
                    }
                    a
                })
            });
            anyhow::Ok(NpInfo {
                credits: credits.unwrap_or_else(|e| {
                    log::warn!("credits {tid}: {e:#}");
                    Vec::new()
                }),
                about: about.unwrap_or_else(|e| {
                    log::warn!("artist bio: {e:#}");
                    None
                }),
                lyrics: lyrics.unwrap_or_else(|e| {
                    log::warn!("lyrics {tid}: {e:#}");
                    Vec::new()
                }),
                artist_name: artist.map(|a| a.name).unwrap_or_default(),
                artist_id,
            })
        });
        cx.spawn(async move |this, cx| {
            let info = fetch.await.ok();
            this.update(cx, |this, cx| {
                // Only the last few tracks matter; keep the map small.
                if this.np_info.len() > 20 {
                    this.np_info.clear();
                }
                this.np_info.insert(id, info);
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    /// "About the artist" and "Credits" cards under the Now playing cover.
    pub fn render_np_extras(&mut self, track: &Track, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(info) = self.ensure_np_info(track, cx) else { return Vec::new() };
        // Follow buttons: one request for the artist and everyone credited.
        let mut ids: Vec<String> = info.artist_id.iter().cloned().collect();
        ids.extend(info.credits.iter().take(6).filter_map(|c| c.artist_uri.as_deref().and_then(artist_id_of)));
        self.ensure_following(ids, cx);
        let mut out = Vec::new();
        if !info.lyrics.is_empty() {
            out.push(self.render_lyrics_preview(&info.lyrics, cx));
        }
        if let Some(about) = info.about.as_ref().filter(|a| !a.bio.is_empty() || a.image.is_some()) {
            let image = about.image.as_deref().and_then(|u| self.image(Some(u), 288., cx));
            let mut bio: String = about.bio.chars().take(320).collect();
            if about.bio.chars().count() > 320 {
                bio = format!("{}…", bio.trim_end());
            }
            let artist_route = info.artist_id.clone().map(Route::Artist);
            out.push(
                div()
                    .id("np-about")
                    .rounded_lg()
                    .overflow_hidden()
                    .bg(theme::elevated())
                    .cursor_pointer()
                    .when_some(image, |d, img| {
                        d.child(
                            div()
                                .relative()
                                .h(px(180.))
                                .overflow_hidden()
                                .child(gpui::img(img).size_full().object_fit(ObjectFit::Cover))
                                .child(
                                    div()
                                        .absolute()
                                        .top_3()
                                        .left_4()
                                        .font_weight(FontWeight::BOLD)
                                        .text_base()
                                        .child("About the artist"),
                                ),
                        )
                    })
                    .child(
                        div()
                            .p_4()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).text_base().child(info.artist_name.clone()))
                                    .when_some(info.artist_id.clone(), |d, id| d.child(self.follow_pill("np-about-follow", 0, id, cx))),
                            )
                            .when(!bio.is_empty(), |d| d.child(div().text_sm().text_color(theme::subdued()).child(bio))),
                    )
                    .when_some(artist_route, |d, route| {
                        d.on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))
                    })
                    .into_any_element(),
            );
        }
        if !info.credits.is_empty() {
            let mut card = div()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded_lg()
                .bg(theme::elevated())
                .child(div().font_weight(FontWeight::BOLD).text_base().child("Credits"));
            for (ix, c) in info.credits.iter().take(6).enumerate() {
                let route = c.artist_uri.as_deref().and_then(route_for);
                let follow = c.artist_uri.as_deref().and_then(artist_id_of).map(|id| self.follow_pill("np-credit-follow", ix, id, cx));
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id(("np-credit", ix))
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().text_sm().child(c.name.clone()))
                                .child(div().truncate().text_xs().text_color(theme::subdued()).child(c.roles.join(" • ")))
                                .when_some(route, |d, route| {
                                    d.cursor_pointer().hover(|s| s.underline()).on_click(cx.listener(
                                        move |this, _, window, cx| this.navigate(route.clone(), window, cx),
                                    ))
                                }),
                        )
                        .children(follow),
                );
            }
            out.push(card.into_any_element());
        }
        out
    }

    /// Spotify's small outlined Follow / Following button for an artist.
    fn follow_pill(&mut self, id: &'static str, ix: usize, artist_id: String, cx: &mut Context<Self>) -> AnyElement {
        let Some(following) = self.following.get(&artist_id).copied().flatten() else {
            return div().into_any_element();
        };
        div()
            .id((id, ix))
            .flex_none()
            .px_3()
            .py(px(4.))
            .rounded_full()
            .border_1()
            .border_color(gpui::rgba(0xffffff80))
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .hover(|s| s.border_color(gpui::white()))
            .child(if following { "Following" } else { "Follow" })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_follow(artist_id.clone(), cx)
            }))
            .into_any_element()
    }

    /// A few lines around the playing position, like Spotify's "Lyrics preview".
    fn render_lyrics_preview(&mut self, lines: &[LyricLine], _cx: &mut Context<Self>) -> AnyElement {
        let pos = self.playback.position_ms();
        let synced = lines.iter().any(|l| l.start_ms > 0);
        let current = if synced { lines.iter().rposition(|l| l.start_ms <= pos) } else { None };
        let start = current.map(|c| c.saturating_sub(1)).unwrap_or(0).min(lines.len().saturating_sub(5));
        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_lg()
            .bg(theme::elevated())
            .child(div().font_weight(FontWeight::BOLD).text_base().child("Lyrics preview"));
        for (i, l) in lines.iter().enumerate().skip(start).take(5) {
            let now = Some(i) == current;
            card = card.child(
                div()
                    .text_base()
                    .font_weight(FontWeight::BOLD)
                    .text_color(if now { theme::text() } else { theme::subdued() })
                    .child(l.words.clone()),
            );
        }
        card.into_any_element()
    }

    pub fn render_friends_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_friends(cx);
        let body: AnyElement = match self.friends.clone() {
            None | Some(Load::Loading) => message("Loading…"),
            Some(Load::Failed(e)) => message(if e.contains("no saved playback login") {
                "Friend activity needs the playback login. Play something once to sign in."
            } else {
                "Couldn't load friend activity."
            }),
            Some(Load::Ready(friends)) if friends.is_empty() => {
                message("Follow friends on Spotify to see what they're listening to.")
            }
            Some(Load::Ready(friends)) => {
                let rows: Vec<AnyElement> =
                    friends.iter().enumerate().map(|(ix, f)| self.friend_row(ix, f, cx)).collect();
                div()
                    .id("friends-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows)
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
                    .child(div().font_weight(FontWeight::BOLD).text_base().child("Friend Activity"))
                    .child(icon_button("friends-close", "close", px(16.), false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.right_panel = false;
                            this.friends_view = false;
                            cx.notify();
                        },
                    ))),
            )
            .child(body)
    }

    fn friend_row(&mut self, ix: usize, f: &Friend, cx: &mut Context<Self>) -> AnyElement {
        let avatar = self.cover(f.user.image_url.as_deref(), px(40.), px(20.), true, cx);
        let live = f.playing;
        let when = ago(f.timestamp);
        let track: Option<Track> = serde_json::from_value(serde_json::json!({
            "id": f.track.uri.rsplit(':').next(),
            "uri": f.track.uri,
            "name": f.track.name,
            "artists": [{"id": f.track.artist.uri.rsplit(':').next(), "name": f.track.artist.name}],
            "album": {"name": f.track.context.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
                      "images": f.track.image_url.as_ref().map(|u| vec![serde_json::json!({"url": u, "width": 300})]).unwrap_or_default()},
        }))
        .ok();
        let ctx = f.track.context.clone();
        let ctx_route = ctx.as_ref().and_then(|c| route_for(&c.uri));
        let artist_route = route_for(&f.track.artist.uri);
        let play_track = track.clone();
        div()
            .id(("friend", ix))
            .group("friend-row")
            .flex()
            .gap_3()
            .p_2()
            .rounded_md()
            .hover(|s| s.bg(theme::row_hover()))
            // Spotify: hover the avatar to play what they're listening to.
            .child(
                div()
                    .id(("friend-avatar", ix))
                    .relative()
                    .flex_none()
                    .size(px(40.))
                    .child(avatar)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size(px(40.))
                            .rounded_full()
                            .bg(gpui::rgba(0x00000099))
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.)
                            .group_hover("friend-row", |s| s.opacity(1.))
                            .cursor_pointer()
                            .child(super::icon("play", px(16.), gpui::white())),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(t) = play_track.clone() {
                            this.play_tracks(vec![t], 0, None, cx)
                        }
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_2()
                            .child(div().truncate().font_weight(FontWeight::BOLD).child(f.user.name.clone()))
                            .child(if live {
                                // Spotify marks friends playing right now with an equalizer.
                                super::icon("equalizer", px(14.), theme::green()).into_any_element()
                            } else {
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme::subdued())
                                    .child(SharedString::from(when))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .id(("friend-track", ix))
                            .truncate()
                            .text_sm()
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(format!("{} • {}", f.track.name, f.track.artist.name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(t) = track.clone() {
                                    this.play_tracks(vec![t], 0, None, cx)
                                }
                            })),
                    )
                    .when_some(ctx, |d, c| {
                        d.child(
                            div()
                                .id(("friend-ctx", ix))
                                .truncate()
                                .text_xs()
                                .text_color(theme::subdued())
                                .when(ctx_route.is_some() || artist_route.is_some(), |d| {
                                    let route = ctx_route.clone().or(artist_route.clone()).unwrap();
                                    d.cursor_pointer().hover(|s| s.underline()).on_click(cx.listener(
                                        move |this, _, window, cx| this.navigate(route.clone(), window, cx),
                                    ))
                                })
                                .child(c.name),
                        )
                    }),
            )
            .into_any_element()
    }
}

fn message(text: &str) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .text_sm()
        .text_center()
        .text_color(theme::subdued())
        .child(SharedString::from(text.to_string()))
        .into_any_element()
}

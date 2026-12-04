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
use crate::social::{About, CreditRole, Friend, ago};
use crate::theme;

/// How often the open Friend activity panel refreshes (Spotify's app: ~1-2 min).
const FRIENDS_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub struct NpInfo {
    pub credits: Vec<CreditRole>,
    pub about: Option<About>,
    pub artist_name: String,
    pub artist_id: Option<String>,
}

fn route_for(uri: &str) -> Option<Route> {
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
    fn ensure_np_info(&mut self, track: &Track, cx: &mut Context<Self>) -> Option<NpInfo> {
        let id = track.id.clone()?;
        if let Some(v) = self.np_info.get(&id) {
            return v.clone();
        }
        self.np_info.insert(id.clone(), None);
        let artist = track.artists.first().cloned();
        let social = self.social.clone();
        let tid = id.clone();
        let fetch = rt::run(async move {
            let artist_id = artist.as_ref().and_then(|a| a.id.clone());
            let (credits, about) = tokio::join!(social.credits(&tid), async {
                match &artist_id {
                    Some(a) => social.artist_about(a).await.map(Some),
                    None => Ok(None),
                }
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
        let mut out = Vec::new();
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
                            .child(div().font_weight(FontWeight::BOLD).text_base().child(info.artist_name.clone()))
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
            for role in info.credits.iter().take(6) {
                card = card.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().child(role.names.join(", ")))
                        .child(div().text_xs().text_color(theme::subdued()).child(role.title.clone())),
                );
            }
            out.push(card.into_any_element());
        }
        out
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
        let when = ago(f.timestamp);
        let live = when == "now";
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
        div()
            .id(("friend", ix))
            .flex()
            .gap_3()
            .p_2()
            .rounded_md()
            .hover(|s| s.bg(theme::row_hover()))
            .child(avatar)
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
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(if live { theme::green() } else { theme::subdued() })
                                    .child(SharedString::from(when)),
                            ),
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

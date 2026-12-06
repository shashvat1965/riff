//! Rendering for the root view. Layout mirrors the Spotify desktop client:
//! top bar, library sidebar | main view | now-playing panel, player bar.

mod library;
pub mod menu;
pub mod popup;
pub mod dialogs;
mod pages;
mod fullplayer;
mod player;
pub mod podcast;
pub mod queue;
mod skeleton;
pub mod social;
pub mod search;
pub mod settings;
pub mod text_input;

pub use library::LibraryUi;
pub use popup::PopupKind;
pub use search::SearchUi;

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    Focusable, KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Pixels,
    Render, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Svg, Window,
    div, img, linear_color_stop, linear_gradient, px, svg,
};

use crate::app::{Drag, Root, Route, Tile, TileKind};
use crate::theme;

pub fn icon(name: &str, size: Pixels, color: impl Into<gpui::Hsla>) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(size)
        .flex_none()
        .text_color(color.into())
}

/// A round icon button that brightens on hover.
pub fn icon_button(
    id: impl Into<ElementId>,
    name: &str,
    size: Pixels,
    active: bool,
) -> Stateful<Div> {
    let color = if active { theme::green() } else { theme::subdued() };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size + px(12.))
        .rounded_full()
        .cursor_pointer()
        .text_color(color)
        .hover(|s| if active { s.text_color(theme::green_hover()) } else { s.text_color(theme::text()) })
        .child(
            svg()
                .path(SharedString::from(format!("icons/{name}.svg")))
                .size(size)
                .text_color(color)
                .hover(|s| if active { s } else { s.text_color(theme::text()) }),
        )
}

/// Green circular play/pause button (page headers, card hovers).
pub fn big_play(id: impl Into<ElementId>, size: Pixels, playing: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded_full()
        .bg(theme::green())
        .shadow_lg()
        .cursor_pointer()
        .hover(|s| s.bg(theme::green_hover()))
        .child(icon(if playing { "pause" } else { "play" }, size * 0.42, gpui::black()))
}

pub fn placeholder_cover(size: Pixels, radius: Pixels, round: bool, name: &str) -> Div {
    let d = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .bg(theme::highlight())
        .child(icon(name, size * 0.4, theme::dim()));
    if round { d.rounded_full() } else { d.rounded(radius) }
}

pub fn liked_cover(size: Pixels, radius: Pixels) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(radius)
        .bg(linear_gradient(
            135.,
            linear_color_stop(theme::liked_from(), 0.),
            linear_color_stop(theme::liked_to(), 1.),
        ))
        .child(icon("heart_filled", size * 0.38, gpui::white()))
}

/// A folder's cover: Spotify's folder glyph on a dark square.
pub fn folder_cover(size: Pixels, radius: Pixels) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(radius)
        .bg(gpui::rgb(0x282828))
        .child(icon("m_folder", size * 0.42, theme::subdued()))
}

impl Root {
    pub fn cover(
        &mut self,
        url: Option<&str>,
        size: Pixels,
        radius: Pixels,
        round: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.image_faded(url, f32::from(size), cx) {
            Some((image, alpha)) => cover_img_faded(image, size, radius, round, alpha).into_any_element(),
            None => placeholder_cover(size, radius, round, if round { "user" } else { "music" })
                .into_any_element(),
        }
    }

    pub fn tile_cover(&mut self, tile: &Tile, size: Pixels, radius: Pixels, cx: &mut Context<Self>) -> AnyElement {
        if tile.kind == TileKind::Liked {
            return liked_cover(size, radius).into_any_element();
        }
        if tile.kind == TileKind::Folder {
            return folder_cover(size, radius).into_any_element();
        }
        if tile.route == Route::Episodes {
            return podcast::episodes_cover(size, radius).into_any_element();
        }
        self.cover(tile.image.as_deref(), size, radius, matches!(tile.kind, TileKind::Artist | TileKind::Profile), cx)
    }

    fn render_top_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_home = *self.route() == Route::Home;
        let searching = self.search_focus.is_focused(window);
        // The field's own text: after the clear button or Escape it is empty
        // while the last query's results stay on screen.
        let query = self.search_ui.input.read(cx).text();
        let recent = if searching && query.is_empty() { self.render_recent_searches(cx) } else { None };
        // RIFF_DEMO (README screenshots): no profile photo, just the initial.
        let avatar = if std::env::var_os("RIFF_DEMO").is_some() {
            None
        } else {
            self.me.as_ref().and_then(|m| crate::api::pick_image(&m.images, 64))
        };
        let initial: SharedString = self
            .me_name()
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default()
            .into();
        let avatar_el = match self.image(avatar.as_deref(), 32., cx) {
            Some(image) => cover_img(image, px(32.), px(16.), true).into_any_element(),
            None => div()
                .size(px(32.))
                .rounded_full()
                .bg(rgb_hex(0xf573a0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(gpui::black())
                .font_weight(FontWeight::BOLD)
                .child(initial)
                .into_any_element(),
        };

        // The desktop app's global nav: bare chevrons, grey, white on hover.
        let nav_arrow = |id: &'static str, name: &str, enabled: bool| {
            let color = if enabled { theme::subdued() } else { theme::dim() };
            div()
                .id(id)
                .size(px(32.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(color)
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.text_color(theme::text())))
                .child(
                    svg()
                        .path(SharedString::from(format!("icons/{name}.svg")))
                        .size(px(16.))
                        .text_color(color)
                        .when(enabled, |d| d.hover(|s| s.text_color(theme::text()))),
                )
        };

        div()
            .relative()
            .h(px(64.))
            .flex_none()
            .flex()
            .items_center()
            .px_2()
            .gap_2()
            // Traffic lights live in the top-left corner.
            .child(div().w(px(72.)).flex_none())
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        nav_arrow("back", "chevron_left", self.can_back())
                            .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                    )
                    .child(
                        nav_arrow("forward", "chevron_right", self.can_forward())
                            .on_click(cx.listener(|this, _, _, cx| this.forward(cx))),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        div()
                            .id("home")
                            .size(px(48.))
                            .rounded_full()
                            .bg(theme::elevated())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::highlight()))
                            .child(icon(
                                if on_home { "home_filled" } else { "home" },
                                px(24.),
                                if on_home { theme::text() } else { theme::subdued() },
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.navigate(Route::Home, window, cx)
                            })),
                    )
                    .child(
                        // Spotify's field: #1f1f1f pill, #2a2a2a on hover or focus,
                        // a 1px white-10% ring on hover and a 2px white ring when
                        // focused (drawn as an overlay so the text doesn't move).
                        div()
                            .id("search-box")
                            .group("search-box")
                            .relative()
                            .w(px(474.))
                            .h(px(48.))
                            .rounded_full()
                            .when_else(searching, |d| d.bg(theme::highlight()), |d| d.bg(theme::elevated()))
                            .hover(|s| s.bg(theme::highlight()))
                            .flex()
                            .items_center()
                            .pl_3()
                            .cursor_text()
                            .child(icon("search", px(24.), if searching { theme::text() } else { theme::subdued() }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .ml_3()
                                    .overflow_hidden()
                                    .text_base()
                                    .text_color(theme::text())
                                    .child(self.search_ui.input.clone()),
                            )
                            // Spotify's focused, empty field shows its shortcut as
                            // keycaps just after the placeholder.
                            .when(searching && query.is_empty(), |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left(px(254.))
                                        .top(px(12.))
                                        .flex()
                                        .gap_1()
                                        .children(["⌘", "L"].map(keycap)),
                                )
                            })
                            .when(searching && query.is_empty(), |d| d.children(recent))
                            .when(!query.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("clear-search")
                                        .flex_none()
                                        .px_3()
                                        .cursor_pointer()
                                        .child(icon("close", px(24.), theme::subdued()))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.clear_search_field(cx);
                                            window.focus(&this.search_focus);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id("browse-button")
                                    .flex_none()
                                    .h(px(24.))
                                    .pl_3()
                                    .pr_4()
                                    .border_l_1()
                                    .border_color(gpui::rgb(0x7c7c7c))
                                    .cursor_pointer()
                                    .child(icon("browse", px(24.), theme::subdued()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.run_search("", window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full()
                                    .rounded_full()
                                    .when_else(
                                        searching,
                                        |d| d.border_2().border_color(theme::text()),
                                        |d| {
                                            d.border_1()
                                                .border_color(gpui::transparent_black())
                                                .group_hover("search-box", |s| s.border_color(gpui::rgba(0xffffff1a)))
                                        },
                                    ),
                            )
                            // Spotify: clicking the field only focuses it; the page
                            // changes once something is typed.
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, _| {
                                window.focus(&this.search_focus);
                            })),
                    ),
            )
            // Spotify's private-session badge: a blue lock and label.
            .when(self.private_session, |d| {
                d.child(
                    div()
                        .id("private-badge")
                        .h(px(32.))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_1()
                        .rounded_full()
                        .bg(gpui::rgb(0x0d72ea))
                        .cursor_pointer()
                        .text_size(px(14.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(gpui::white())
                        .child(icon("m_private", px(16.), gpui::white()))
                        .child("Private session")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_private_session(cx))),
                )
            })
            .child(
                icon_button("friends", "friends", px(16.), self.right_panel && self.friends_view)
                    .size(px(32.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let open = this.right_panel && this.friends_view;
                        this.right_panel = !open;
                        this.friends_view = !open;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("avatar")
                    .size(px(48.))
                    .rounded_full()
                    .bg(theme::elevated())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::highlight()))
                    .child(avatar_el)
                    .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                        this.toggle_popup(PopupKind::Account, ev.position(), cx)
                    })),
            )
    }

    fn on_root_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        // While a text field has focus only the focus shortcuts apply; the
        // rest would fire alongside the typed character.
        if self.settings.open {
            // The Settings window is modal: Escape closes it, nothing else reaches the app behind.
            if ks.key == "escape" {
                self.close_settings(window, cx);
            }
            return;
        }
        if self.dialog.is_some() {
            // Typing goes to the dialog's fields; Escape closes it.
            if ks.key == "escape" {
                self.close_dialog(cx);
            }
            return;
        }
        if self.confirm_delete.is_some() {
            if ks.key == "escape" {
                self.confirm_delete = None;
                cx.notify();
            }
            return;
        }
        // An open menu takes its own shortcut hints (Q, S, ⌫) before anything else.
        if self.popup.is_some() && !ks.modifiers.platform && ks.key != "escape" && self.popup_shortcut(&ks.key, window, cx) {
            return;
        }
        if self.about.is_some() && ks.key == "escape" {
            self.about = None;
            cx.notify();
            return;
        }
        let typing = self.search_focus.is_focused(window) || self.lib.input.focus_handle(cx).is_focused(window);
        if typing && !matches!((ks.key.as_str(), ks.modifiers.platform), ("k", true) | ("l", true)) {
            return;
        }
        match (ks.key.as_str(), ks.modifiers.platform) {
            ("escape", _) if self.fullscreen => self.toggle_fullscreen(window, cx),
            ("escape", _) => self.close_menu(cx),
            // ⌘K (Spotify desktop) and ⌘⇧L (the web player): focus the field
            // and select its text, staying on the current page.
            ("k", true) | ("l", true) => {
                window.focus(&self.search_focus);
                self.search_ui.input.update(cx, |i, cx| i.select_all_text(cx));
            }
            ("[", true) => self.back(cx),
            ("]", true) => self.forward(cx),
            _ => {}
        }
    }

    fn on_drag_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.end_drag(cx);
            return;
        }
        match drag {
            Drag::Seek => {
                self.seek_preview = Some(fraction(self.seek_bounds.get(), ev.position.x));
                cx.notify();
            }
            Drag::Volume => {
                let f = fraction(self.volume_bounds.get(), ev.position.x);
                self.set_volume(f, cx);
            }
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take() == Some(Drag::Seek) {
            if let Some(f) = self.seek_preview.take() {
                self.seek_fraction(f, cx);
            }
        }
        cx.notify();
    }
}

pub fn fraction(bounds: gpui::Bounds<Pixels>, x: Pixels) -> f32 {
    let w = bounds.size.width;
    if w <= px(0.) {
        return 0.;
    }
    ((x - bounds.origin.x) / w).clamp(0., 1.)
}

pub fn cover_img(image: Arc<gpui::RenderImage>, size: Pixels, radius: Pixels, round: bool) -> Div {
    cover_img_faded(image, size, radius, round, 1.)
}

/// `cover_img` with the picture at `alpha` over its backing (fade-in).
pub fn cover_img_faded(image: Arc<gpui::RenderImage>, size: Pixels, radius: Pixels, round: bool, alpha: f32) -> Div {
    // Fixed clip box: a bare img lays out at its intrinsic aspect, so wide or portrait
    // art (playlist photos, artist portraits) spilled out of its square.
    let i = img(image).size(size).flex_none().object_fit(ObjectFit::Cover).opacity(alpha);
    // gpui's overflow clip is rectangular, so the img carries the rounding itself.
    let i = if round { i.rounded_full() } else { i.rounded(radius) };
    // Dark backing so transparent art (e.g. text logos) still reads as a tile.
    let boxed = div().size(size).flex_none().overflow_hidden().bg(theme::highlight());
    if round { boxed.rounded_full().child(i) } else { boxed.rounded(radius).child(i) }
}

/// A square cover rounded on the left only (home shortcut tiles).
pub fn cover_img_left(image: Arc<gpui::RenderImage>, size: Pixels, radius: Pixels, alpha: f32) -> Div {
    let i = img(image).size(size).flex_none().object_fit(ObjectFit::Cover).opacity(alpha).rounded_l(radius);
    div().size(size).flex_none().overflow_hidden().bg(theme::highlight()).rounded_l(radius).child(i)
}

pub fn rgb_hex(hex: u32) -> gpui::Rgba {
    gpui::rgb(hex)
}

/// `.when` / `.when_else` without pulling in gpui's FluentBuilder at every call site.
pub trait When: Sized {
    fn when_some<T>(self, v: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match v {
            Some(v) => f(self, v),
            None => self,
        }
    }
    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
    fn when_else(self, cond: bool, a: impl FnOnce(Self) -> Self, b: impl FnOnce(Self) -> Self) -> Self {
        if cond { a(self) } else { b(self) }
    }
}
impl<T: IntoElement> When for T {}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::mark("first render");
        crate::RENDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _render_timer = crate::RenderTimer::start();
        for image in self.images.update(cx, |images, _| images.sweep()) {
            window.drop_image(image).ok();
        }
        if let Some((url, step)) = self.login_prompt.clone() {
            return self.render_login(url, step).into_any_element();
        }
        let takeover = if self.mini.is_some() {
            Some(self.render_mini(window, cx))
        } else if self.fullscreen {
            Some(self.render_fullscreen(window, cx))
        } else {
            None
        };
        if let Some(view) = takeover {
            return div()
                .id("root")
                .key_context("Root")
                .track_focus(&self.root_focus)
                .on_key_down(cx.listener(Self::on_root_key))
                .on_mouse_move(cx.listener(Self::on_drag_move))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.drag.is_some() {
                        this.end_drag(cx)
                    }
                }))
                .relative()
                .size_full()
                .bg(theme::base())
                .text_color(theme::text())
                .font_family(theme::FONT)
                .text_sm()
                .child(view)
                .into_any_element();
        }
        let top = self.render_top_bar(window, cx).into_any_element();
        let library = self.render_library(cx).into_any_element();
        self.panel_v = self.panel_value();
        let main = self.render_main(window, cx);
        let main = self.page_fade(main);
        let pv = self.panel_v;
        let right = (pv > 0.001).then(|| {
            let panel = if self.friends_view {
                self.render_friends_panel(cx).into_any_element()
            } else if self.queue_view {
                self.render_queue_panel(cx).into_any_element()
            } else {
                self.render_now_playing_panel(cx).into_any_element()
            };
            // Slides open/closed: the slot grows from nothing (eating the 8 px gap too).
            div()
                .flex_none()
                .h_full()
                .w(px(320. * pv))
                .ml(px(-8. * (1. - pv)))
                .overflow_hidden()
                .child(div().h_full().w(px(320.)).opacity(pv.powf(0.5)).child(panel))
                .into_any_element()
        });
        let menu = self.render_menu(cx);
        let popup = self.render_popup(window, cx);
        let settings = self.render_settings(window, cx);
        let about = self.render_about_dialog(window, cx);
        let confirm = self.render_confirm_delete(cx);
        let dialog = self.render_dialog(window, cx);
        let toast = self.render_toast();
        let bar = self.render_player_bar(cx).into_any_element();

        let root = div()
            .id("root")
            .key_context("Root")
            .track_focus(&self.root_focus)
            .on_key_down(cx.listener(Self::on_root_key))
            .on_mouse_move(cx.listener(Self::on_drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.drag.is_some() {
                    this.end_drag(cx)
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::base())
            .text_color(theme::text())
            .font_family(theme::FONT)
            .text_sm()
            .child(top)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2()
                    .px_2()
                    .child(library)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded_lg()
                            .bg(theme::surface())
                            .overflow_hidden()
                            .child(main),
                    )
                    .children(right),
            )
            .child(bar)
            .children(menu)
            .children(popup)
            .children(settings)
            .children(about)
            .children(confirm)
            .children(dialog)
            .children(toast)
            .into_any_element();
        if std::mem::take(&mut self.animating) {
            window.request_animation_frame();
        }
        root
    }
}

const HOVER_SECS: f32 = 0.14;

/// Bar heights (0..=1) of the playing equaliser `secs` into playback. Each
/// bar mixes two sines at unrelated rates so the bounce never visibly loops,
/// like Spotify's animated equaliser.
pub fn eq_levels(secs: f32) -> [f32; 4] {
    const RATE: [(f32, f32); 4] = [(1.9, 3.3), (2.6, 1.7), (2.2, 3.9), (3.1, 2.1)];
    const PHASE: [f32; 4] = [0.0, 1.3, 2.9, 4.1];
    let tau = std::f32::consts::TAU;
    std::array::from_fn(|i| {
        let (a, b) = RATE[i];
        let w = 0.6 * (tau * a * secs + PHASE[i]).sin() + 0.4 * (tau * b * secs + PHASE[i] * 1.7).sin();
        0.2 + 0.8 * (0.5 + 0.5 * w)
    })
}

impl Root {
    /// Spotify's green equaliser that bounces in place of a playing row's
    /// number. Keeps frames coming while it is on screen.
    pub fn playing_equalizer(&mut self, size: Pixels) -> Div {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let secs = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
        self.animating = true;
        let s = f32::from(size);
        let bar = s / 7.;
        div()
            .size(size)
            .flex_none()
            .flex()
            .items_end()
            .justify_between()
            .px(px(bar / 2.))
            .children(eq_levels(secs).map(|l| div().w(px(bar)).h(px(s * l)).bg(theme::green())))
    }
}

/// `c` at `t` of its opacity (a hover colour fading in over nothing).
pub fn fade(c: impl Into<gpui::Hsla>, t: f32) -> gpui::Hsla {
    let c: gpui::Hsla = c.into();
    gpui::Hsla { a: c.a * t, ..c }
}

/// From `a` to `b` by `t`, in RGB.
pub fn mix(a: impl Into<gpui::Hsla>, b: impl Into<gpui::Hsla>, t: f32) -> gpui::Hsla {
    let (x, y) = (gpui::Rgba::from(a.into()), gpui::Rgba::from(b.into()));
    let l = |p: f32, q: f32| p + (q - p) * t;
    gpui::Rgba { r: l(x.r, y.r), g: l(x.g, y.g), b: l(x.b, y.b), a: l(x.a, y.a) }.into()
}

impl Root {
    /// How hovered the element `key` is, 0..=1. Hover styles in gpui snap;
    /// this eases in and out over 140 ms like Spotify's, and turns around
    /// smoothly from wherever it is. Pair with [`Root::on_hover_fade`].
    pub fn hover_t(&mut self, key: &str) -> f32 {
        let Some(&(on, from, at)) = self.hover_anim.get(key) else { return 0. };
        let t = (at.elapsed().as_secs_f32() / HOVER_SECS).min(1.);
        let to = if on { 1. } else { 0. };
        if t < 1. {
            self.animating = true;
        } else if !on {
            self.hover_anim.remove(key);
        }
        from + (to - from) * ease_out_cubic(t)
    }

    /// Record hover changes of `key` for [`Root::hover_t`].
    pub fn on_hover_fade(
        &self,
        key: SharedString,
        cx: &mut Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, hovered: &bool, _, cx| {
            let now = this.hover_t(&key);
            this.hover_anim.insert(key.clone(), (*hovered, now, std::time::Instant::now()));
            cx.notify();
        })
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

impl Root {
    /// The right panel's openness this frame, eased; restarts from wherever
    /// it is when the panel is toggled mid-animation.
    fn panel_value(&mut self) -> f32 {
        const DUR: f32 = 0.24;
        let value = |(target, from, at): (bool, f32, std::time::Instant)| {
            let to = if target { 1. } else { 0. };
            from + (to - from) * ease_out_cubic(at.elapsed().as_secs_f32() / DUR)
        };
        // No slide at launch: the panel is just there.
        if crate::RENDERS.load(std::sync::atomic::Ordering::Relaxed) < 3 {
            let v = if self.right_panel { 1. } else { 0. };
            self.panel_anim = (self.right_panel, v, std::time::Instant::now() - std::time::Duration::from_secs(5));
            return v;
        }
        if self.panel_anim.0 != self.right_panel {
            let now = value(self.panel_anim);
            self.panel_anim = (self.right_panel, now, std::time::Instant::now());
        }
        if self.panel_anim.2.elapsed().as_secs_f32() < DUR {
            self.animating = true;
        }
        value(self.panel_anim)
    }

    /// Fade (and lift 8 px) the main view in whenever what it shows changes:
    /// a new page, or a page's content replacing its loading skeleton.
    fn page_fade(&mut self, main: AnyElement) -> AnyElement {
        const DUR: f32 = 0.18;
        let key = format!("{}|{}|{}", crate::app::route_key_pub(self.route()), self.main_loading(), self.lyrics_view);
        if self.page_anim.0 != key {
            let first = self.page_anim.0.is_empty();
            self.page_anim = (key, std::time::Instant::now());
            if first {
                self.page_anim.1 -= std::time::Duration::from_secs(5);
            }
        }
        let t = self.page_anim.1.elapsed().as_secs_f32() / DUR;
        if t >= 1. {
            return main;
        }
        self.animating = true;
        let e = ease_out_cubic(t);
        div().relative().size_full().top(px(8. * (1. - e))).opacity(e).child(main).into_any_element()
    }

    /// Whether the main view is showing a loading skeleton.
    fn main_loading(&self) -> bool {
        match self.route() {
            Route::Home => matches!(self.home, crate::app::Load::Loading),
            Route::Artist(id) => !matches!(self.artists.get(id), Some(crate::app::Load::Ready(_))),
            Route::Episode(id) => !matches!(self.episodes.get(id), Some(crate::app::Load::Ready(_))),
            Route::Browse(uri) => !matches!(self.browse_pages.get(uri), Some(crate::app::Load::Ready(_))),
            r => match r.collection_key() {
                Some(k) => !matches!(self.collections.get(&k), Some(crate::app::Load::Ready(_))),
                None => false,
            },
        }
    }
}

impl Root {
    /// Shown while a browser OAuth login is pending (first launch, or after
    /// the saved login expires). Spotify needs two approvals: library, then
    /// playback.
    fn render_login(&mut self, url: String, step: &'static str) -> impl IntoElement {
        let (n, what) = if step == "library" {
            ("1", "your library, playlists and search")
        } else {
            ("2", "playback on this Mac")
        };
        let open_url = url.clone();
        div()
            .id("login")
            .size_full()
            .bg(theme::base())
            .text_color(theme::text())
            .font_family(theme::FONT)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(440.))
                    .p_8()
                    .rounded_lg()
                    .bg(theme::surface())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_4()
                    .child(icon("music", px(48.), theme::green()))
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Log in to Spotify"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::subdued())
                            .text_center()
                            .child(format!("Step {n} of 2: allow Riff to use {what}. A Spotify page opened in your browser; approve it there and come back.")),
                    )
                    .child(
                        div()
                            .id("login-open")
                            .mt_2()
                            .px_8()
                            .py_3()
                            .rounded_full()
                            .bg(theme::green())
                            .hover(|s| s.bg(theme::green_hover()))
                            .text_color(gpui::black())
                            .font_weight(FontWeight::BOLD)
                            .cursor_pointer()
                            .child("Open login page again")
                            .on_click(move |_, _, _| { open::that_in_background(open_url.as_str()); }),
                    )
                    .child(
                        div()
                            .id("login-copy")
                            .text_xs()
                            .text_color(theme::dim())
                            .hover(|s| s.text_color(theme::text()))
                            .cursor_pointer()
                            .child("Copy link")
                            .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::eq_levels;

    #[test]
    fn equalizer_bars_stay_visible_and_move_independently() {
        let mut moved = [false; 4];
        let first = eq_levels(0.);
        for k in 0..600 {
            let l = eq_levels(k as f32 / 60.);
            assert!(l.iter().all(|&h| (0.2..=1.0).contains(&h)), "{l:?}");
            for i in 0..4 {
                moved[i] |= (l[i] - first[i]).abs() > 0.3;
            }
            // Never all the same height: it should read as separate bars.
            assert!(l.iter().any(|&h| (h - l[0]).abs() > 0.01));
        }
        assert!(moved.iter().all(|&m| m));
    }
}

/// One key of a shortcut hint, boxed like Spotify's (24 tall, 1px
/// grey border, 4px radius).
fn keycap(key: &'static str) -> gpui::Div {
    div()
        .h(px(24.))
        .min_w(px(24.))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(gpui::rgb(0x7c7c7c))
        .text_sm()
        .text_color(theme::subdued())
        .child(key)
}

//! The Settings window: a centred modal over a dimmed backdrop (not a route).
//! Spotify client ID, and Soloist (API key + one-click playback setup).

use std::time::Instant;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Rgba,
    SharedString, StatefulInteractiveElement, Styled, Window, deferred, div, px, rgb, rgba,
};

use super::text_input::TextInput;
use super::{When, icon};
use crate::app::Root;
use crate::settings as logic;
use crate::soloist::{self, Status};
use crate::theme;

/// Where "Set up playback" stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Setup {
    Idle,
    /// Download / unpack / verify / install; the text is the current step.
    Running(String),
    /// Waiting for the user to pick Riff in the Spotify app.
    Pairing,
    Done,
    Failed(String),
}

impl Setup {
    pub fn busy(&self) -> bool {
        matches!(self, Setup::Running(_) | Setup::Pairing)
    }
}

/// Settings-window state hung off `Root`.
pub struct SettingsUi {
    pub open: bool,
    pub client_input: Entity<TextInput>,
    pub key_input: Entity<TextInput>,
    pub client_error: Option<String>,
    /// "Saved." right after a successful save (cleared on the next edit).
    pub client_saved: bool,
    pub key_error: Option<String>,
    pub key_saved_now: bool,
    /// A key file exists (its content is never shown).
    pub key_saved: bool,
    pub status: Status,
    pub version: Option<String>,
    /// What is in `data_dir()/client_id` right now.
    pub saved_client_id: String,
    pub setup: Setup,
    pub copied_at: Option<Instant>,
    pub(crate) setup_abort: Option<tokio::task::AbortHandle>,
    pub(crate) tasks: Vec<gpui::Task<()>>,
}

impl SettingsUi {
    pub fn new(cx: &mut Context<Root>) -> Self {
        SettingsUi {
            open: false,
            client_input: cx.new(|cx| TextInput::new("32-character client ID", cx)),
            key_input: cx.new(|cx| TextInput::new_masked("spak_…", cx)),
            client_error: None,
            client_saved: false,
            key_error: None,
            key_saved_now: false,
            key_saved: false,
            status: Status::NotInstalled,
            version: None,
            saved_client_id: String::new(),
            setup: Setup::Idle,
            copied_at: None,
            setup_abort: None,
            tasks: Vec::new(),
        }
    }
}

const RED: u32 = 0xf15e6c;
const AMBER: u32 = 0xffa42b;

fn muted(text: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(14.)).text_color(theme::subdued()).child(text.into())
}

fn section_title(text: &str) -> gpui::Div {
    div().text_size(px(18.)).font_weight(FontWeight::BOLD).child(SharedString::from(text.to_string()))
}

/// Pill button; `primary` is the green call to action.
fn button(id: &'static str, label: &str, primary: bool, enabled: bool) -> gpui::Stateful<gpui::Div> {
    let b = div()
        .id(id)
        .h(px(36.))
        .px_4()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_size(px(14.))
        .font_weight(FontWeight::BOLD)
        .child(SharedString::from(label.to_string()));
    let b = if primary {
        b.bg(theme::green()).text_color(gpui::black()).when(enabled, |b| b.hover(|s| s.bg(theme::green_hover())))
    } else {
        b.border_1().border_color(theme::dim()).text_color(theme::text()).when(enabled, |b| b.hover(|s| s.border_color(theme::text())))
    };
    if enabled { b.cursor_pointer() } else { b.opacity(0.4) }
}

/// Underlined text link.
fn link(id: &'static str, label: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .text_size(px(14.))
        .text_color(theme::text())
        .underline()
        .cursor_pointer()
        .hover(|s| s.text_color(theme::green()))
        .child(SharedString::from(label.to_string()))
}

fn field(focused: bool, error: bool) -> gpui::Div {
    let border: Rgba = if error {
        rgb(RED)
    } else if focused {
        theme::text()
    } else {
        theme::dim()
    };
    div()
        .h(px(40.))
        .px_3()
        .flex()
        .items_center()
        .rounded(px(4.))
        .bg(theme::surface())
        .border_1()
        .border_color(border)
        .text_size(px(14.))
        .text_color(theme::text())
        .cursor_text()
}

fn dot(color: Rgba) -> gpui::Div {
    div().size(px(10.)).flex_none().rounded_full().bg(color)
}

impl Root {
    pub fn render_settings(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.settings.open {
            return None;
        }
        let s = &self.settings;
        let view_h = f32::from(window.viewport_size().height);
        let client_focused = s.client_input.focus_handle(cx).is_focused(window);
        let key_focused = s.key_input.focus_handle(cx).is_focused(window);

        // ---------------------------------------------------- client ID
        let restart_needed = self.client_id_restart_needed();
        let copied = s.copied_at.is_some();
        let client_section = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Spotify client ID"))
            .child(muted("Optional. Your own Spotify app gives Riff its own rate limit."))
            .child(field(client_focused, s.client_error.is_some()).child(div().flex_1().min_w_0().child(s.client_input.clone())))
            .children(s.client_error.clone().map(|e| div().text_size(px(13.)).text_color(rgb(RED)).child(SharedString::from(e))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(button("client-save", "Save", true, true).on_click(cx.listener(|this, _, _, cx| this.save_client_id(cx))))
                    .child(
                        link("client-dashboard", "Open the Spotify dashboard")
                            .on_click(cx.listener(|this, _, _, _| this.open_external(logic::DASHBOARD_URL))),
                    )
                    .when(s.client_saved && s.client_error.is_none(), |d| {
                        d.child(div().flex().items_center().gap_1().text_size(px(14.)).text_color(theme::green()).child(icon("check", px(16.), theme::green())).child("Saved"))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(muted("Register this redirect URI in your Spotify app:"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .h(px(32.))
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .rounded(px(4.))
                                    .bg(theme::surface())
                                    .text_size(px(13.))
                                    .text_color(theme::text())
                                    .child(logic::REDIRECT_URI),
                            )
                            .child(
                                button("copy-redirect", if copied { "Copied" } else { "Copy" }, false, true)
                                    .h(px(32.))
                                    .on_click(cx.listener(|this, _, _, cx| this.copy_redirect_uri(cx))),
                            ),
                    ),
            )
            .when(restart_needed, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .p_3()
                        .rounded(px(4.))
                        .bg(rgba(0xffa42b26))
                        .child(dot(rgb(AMBER)))
                        .child(div().flex_1().min_w_0().text_size(px(14.)).child("Restart Riff to sign in with the new client ID"))
                        .child(button("restart", "Restart", true, true).on_click(cx.listener(|this, _, _, cx| this.restart_app(cx)))),
                )
            });

        // ----------------------------------------------------- Soloist
        let (status_color, status_label) = match s.status {
            Status::NotInstalled => (theme::dim(), "Not installed"),
            Status::NotPaired => (rgb(AMBER), "Installed, not paired"),
            Status::Ready => (theme::green(), "Ready"),
        };
        let busy = s.setup.busy();
        let supported = soloist::supported();
        let setup_line: Option<AnyElement> = match &s.setup {
            Setup::Idle => None,
            Setup::Running(text) => Some(
                div().flex().items_center().gap_2().text_size(px(14.)).child(dot(theme::green())).child(SharedString::from(text.clone())).into_any_element(),
            ),
            Setup::Pairing => Some(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .p_3()
                    .rounded(px(4.))
                    .bg(rgba(0x1ed76026))
                    .text_size(px(14.))
                    .child(div().pt_1().child(dot(theme::green())))
                    .child(div().flex_1().min_w_0().child("Open Spotify on your phone (same Wi-Fi), tap the devices icon and pick Riff"))
                    .into_any_element(),
            ),
            Setup::Done => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(14.))
                    .text_color(theme::green())
                    .child(icon("check", px(16.), theme::green()))
                    .child("Playback is set up.")
                    .into_any_element(),
            ),
            Setup::Failed(msg) => {
                Some(div().text_size(px(14.)).text_color(rgb(RED)).child(SharedString::from(msg.clone())).into_any_element())
            }
        };
        let key_hint: SharedString = if s.key_saved { "Saved".into() } else { "No key yet".into() };
        let playback_section = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(section_title("Playback"))
                    .child(div().flex_1())
                    .child(dot(status_color))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child(status_label))
                    .children(s.version.clone().map(|v| div().text_size(px(13.)).text_color(theme::subdued()).child(SharedString::from(v)))),
            )
            .child(muted("Riff plays audio through Spotify Soloist, Spotify's own headless player. It needs your Soloist API key (Premium)."))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child("Soloist API key"))
                    .when(s.key_saved, |d| {
                        d.child(div().flex().items_center().gap_1().text_size(px(14.)).text_color(theme::green()).child(icon("check", px(16.), theme::green())).child(key_hint.clone()))
                    })
                    .when(!s.key_saved, |d| d.child(div().text_size(px(14.)).text_color(theme::dim()).child(key_hint.clone()))),
            )
            .child(field(key_focused, s.key_error.is_some()).child(div().flex_1().min_w_0().child(s.key_input.clone())))
            .children(s.key_error.clone().map(|e| div().text_size(px(13.)).text_color(rgb(RED)).child(SharedString::from(e))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(button("key-save", "Save key", false, !busy).on_click(cx.listener(|this, _, _, cx| this.save_api_key(cx))))
                    .child(
                        link("soloist-key-link", "Get a Soloist API key")
                            .on_click(cx.listener(|this, _, _, _| this.open_external(logic::DASHBOARD_URL))),
                    )
                    .when(s.key_saved_now && s.key_error.is_none(), |d| {
                        d.child(div().flex().items_center().gap_1().text_size(px(14.)).text_color(theme::green()).child(icon("check", px(16.), theme::green())).child("Key saved"))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .pt_2()
                    .child(
                        button("setup-playback", if busy { "Setting up…" } else { "Set up playback" }, true, !busy && supported)
                            .on_click(cx.listener(|this, _, _, cx| this.start_setup(cx))),
                    )
                    .when(busy, |d| d.child(button("setup-cancel", "Cancel", false, true).on_click(cx.listener(|this, _, _, cx| this.cancel_setup(cx)))))
                    .when(!supported, |d| d.child(muted("Soloist is only available for Apple Silicon Macs."))),
            )
            .children(setup_line)
            .when(matches!(s.setup, Setup::Idle), |d| {
                d.child(div().text_size(px(13.)).text_color(theme::dim()).child(
                    "Downloads Soloist from Spotify, checks that Spotify signed it, installs it and pairs it with your account.",
                ))
            });

        let card = div()
            .id("settings-card")
            .occlude()
            .w(px(560.))
            .max_h(px((view_h - 48.).max(240.)))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(rgb(0x282828))
            .text_color(theme::text())
            .shadow_lg()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_6()
                    .pt_5()
                    .pb_3()
                    .child(div().flex_1().text_size(px(24.)).font_weight(FontWeight::BOLD).child("Settings"))
                    .child(
                        div()
                            .id("settings-close")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::row_hover()))
                            .child(icon("close", px(20.), theme::subdued()))
                            .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pb_6()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(client_section)
                    .child(div().h(px(1.)).flex_none().bg(theme::divider()))
                    .child(playback_section),
            );

        Some(
            deferred(
                div()
                    .id("settings-backdrop")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x000000b3))
                    .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .child(card),
            )
            .with_priority(20)
            .into_any_element(),
        )
    }
}

//! Spotify's dialogs for the new menu items: Edit details, a folder's name,
//! deleting a folder, Embed, a Blend invite and the Jam you host; plus the
//! blue toast above the player bar.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, Window, deferred, div, px, rgb, rgba,
};

use super::text_input::TextInput;
use super::{When, icon};
use crate::app::Root;
use crate::theme;

pub enum Dialog {
    Details {
        id: String,
        name: Entity<TextInput>,
        desc: Entity<TextInput>,
        image: Option<String>,
        new_image: Option<PathBuf>,
        error: Option<SharedString>,
    },
    /// Naming a folder (`hash` None: never; a folder is created first, then named).
    FolderName { hash: Option<String>, input: Entity<TextInput> },
    DeleteFolder { hash: String, name: String },
    Embed { title: String, code: String },
    /// The invite link, once Spotify has made it.
    Blend { link: Option<String> },
    Jam,
}

const CARD: u32 = 0x282828;
const FIELD: u32 = 0x3e3e3e;

fn pill(id: &'static str, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(48.))
        .px_8()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .text_size(px(16.))
        .font_weight(FontWeight::BOLD)
        .when_else(
            primary,
            |d| d.bg(gpui::white()).text_color(gpui::black()).hover(|s| s.bg(rgb(0xf0f0f0))),
            |d| d.text_color(theme::text()).hover(|s| s.text_color(gpui::white())),
        )
        .child(label)
}

fn field(child: impl IntoElement, height: f32) -> gpui::Div {
    div()
        .w_full()
        .h(px(height))
        .px_3()
        .pt(px(if height > 48. { 10. } else { 0. }))
        .flex()
        .when(height <= 48., |d| d.items_center())
        .rounded(px(4.))
        .bg(rgb(FIELD))
        .text_size(px(14.))
        .text_color(theme::text())
        .overflow_hidden()
        .child(child)
}

impl Root {
    fn dialog_card(&self, width: f32, title: &str, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("dialog-card")
            .occlude()
            .w(px(width))
            .p_6()
            .rounded(px(8.))
            .bg(rgb(CARD))
            .shadow_lg()
            .text_color(theme::text())
            .flex()
            .flex_col()
            .gap_4()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(SharedString::from(title.to_string())))
                    .child(
                        div()
                            .id("dialog-close")
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff1a)))
                            .child(icon("close", px(16.), theme::subdued()))
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    ),
            )
    }

    pub fn render_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let card: AnyElement = match dialog {
            Dialog::Details { id: _, name, desc, image, new_image, error } => {
                let (name, desc, image, new_image, error) =
                    (name.clone(), desc.clone(), image.clone(), new_image.clone(), error.clone());
                // The chosen photo shows at once; otherwise the current cover.
                let cover = match &new_image {
                    Some(p) => gpui::img(p.clone()).size(px(180.)).rounded(px(4.)).object_fit(gpui::ObjectFit::Cover).into_any_element(),
                    None => self.cover(image.as_deref(), px(180.), px(4.), false, cx),
                };
                self.dialog_card(524., "Edit details", cx)
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(
                                div()
                                    .id("details-cover")
                                    .group("details-cover")
                                    .relative()
                                    .flex_none()
                                    .size(px(180.))
                                    .rounded(px(4.))
                                    .shadow_lg()
                                    .cursor_pointer()
                                    .child(cover)
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .size_full()
                                            .rounded(px(4.))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .justify_center()
                                            .gap_2()
                                            .bg(rgba(0x000000b3))
                                            .invisible()
                                            .group_hover("details-cover", |s| s.visible())
                                            .child(icon("m_pencil", px(48.), theme::text()))
                                            .child(div().text_size(px(16.)).child("Choose photo")),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.choose_cover(cx))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(field(name, 40.))
                                    .child(field(desc, 132.)),
                            ),
                    )
                    .when_some(error, |d, e| {
                        d.child(div().text_size(px(14.)).text_color(rgb(0xf3727f)).child(e))
                    })
                    .child(
                        div().flex().justify_end().child(
                            pill("details-save", "Save", true).on_click(cx.listener(|this, _, _, cx| this.save_details(cx))),
                        ),
                    )
                    .child(div().text_size(px(11.)).font_weight(FontWeight::BOLD).child(
                        "By proceeding, you agree to give Spotify access to the image you choose to upload. Please make sure you have the right to upload the image.",
                    ))
                    .into_any_element()
            }
            Dialog::FolderName { input, .. } => {
                let input = input.clone();
                self.dialog_card(420., "Rename folder", cx)
                    .child(field(input, 40.))
                    .child(div().flex().justify_end().child(
                        pill("folder-save", "Save", true)
                            .on_click(cx.listener(|this, _, window, cx| this.submit_dialog(window, cx))),
                    ))
                    .into_any_element()
            }
            Dialog::DeleteFolder { hash, name } => {
                let hash = hash.clone();
                div()
                    .id("dialog-card")
                    .occlude()
                    .w(px(420.))
                    .p_8()
                    .rounded(px(8.))
                    .bg(gpui::white())
                    .text_color(gpui::black())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(div().text_size(px(24.)).line_height(px(29.)).font_weight(FontWeight::BOLD).child("Delete from Your Library?"))
                    .child(
                        div()
                            .text_size(px(14.))
                            .flex()
                            .flex_wrap()
                            .child("This will delete\u{a0}")
                            .child(div().font_weight(FontWeight::BOLD).child(SharedString::from(name.clone())))
                            .child("\u{a0}and the playlists in it from Your Library."),
                    )
                    .child(
                        div()
                            .pt_6()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("folder-cancel")
                                    .h(px(48.))
                                    .px_8()
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::BOLD)
                                    .hover(|s| s.bg(rgba(0x0000000f)))
                                    .child("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                            )
                            .child(
                                div()
                                    .id("folder-delete")
                                    .h(px(48.))
                                    .px_8()
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme::green())
                                    .hover(|s| s.bg(theme::green_hover()))
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("Delete")
                                    .on_click(cx.listener(move |this, _, window, cx| this.delete_folder(hash.clone(), window, cx))),
                            ),
                    )
                    .into_any_element()
            }
            Dialog::Embed { title, code } => {
                let (title, code) = (title.clone(), code.clone());
                let copy = code.clone();
                self.dialog_card(560., &title, cx)
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(theme::subdued())
                            .child("Paste this code into a web page to show a Spotify player for it."),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded(px(4.))
                            .bg(rgb(0x121212))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .font_family("Menlo")
                            .text_color(theme::text())
                            .child(SharedString::from(code)),
                    )
                    .child(div().flex().justify_end().child(
                        div()
                            .id("embed-copy")
                            .h(px(40.))
                            .px_6()
                            .flex()
                            .items_center()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme::green())
                            .hover(|s| s.bg(theme::green_hover()))
                            .text_color(gpui::black())
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .child("Copy")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dialog = None;
                                this.copy_with_toast(copy.clone(), "Embed code copied to clipboard", cx);
                            })),
                    ))
                    .into_any_element()
            }
            Dialog::Blend { link } => {
                let link = link.clone();
                self.dialog_card(460., "Invite friends to Blend", cx)
                    .child(div().text_size(px(14.)).text_color(theme::subdued()).child(
                        "Send this link to a friend. When they join, Spotify makes a playlist that mixes your tastes, and it updates every day.",
                    ))
                    .child(link_box(link.as_deref()))
                    .child(div().flex().justify_end().child(
                        pill("blend-copy", "Copy link", true).when_some(link, |d, link| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.dialog = None;
                                this.copy_with_toast(link.clone(), "Invite link copied to clipboard", cx);
                            }))
                        }),
                    ))
                    .into_any_element()
            }
            Dialog::Jam => {
                let jam = self.jam.clone();
                let link = jam.as_ref().map(|j| j.link.clone());
                let mut members = div().flex().flex_col().gap_2();
                for m in jam.iter().flat_map(|j| j.members.iter()) {
                    let face = self.cover(m.image.as_deref(), px(32.), px(16.), true, cx);
                    members = members.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(face)
                            .child(div().text_size(px(14.)).child(SharedString::from(m.name.clone()))),
                    );
                }
                self.dialog_card(460., "Jam", cx)
                    .child(div().text_size(px(14.)).text_color(theme::subdued()).child(
                        "Friends who open this link can add songs and listen along with you, playing on Riff.",
                    ))
                    .child(link_box(link.as_deref()))
                    .when(jam.is_some(), |d| {
                        d.child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child("In this Jam")).child(members)
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(pill("jam-end", "End Jam", false).on_click(cx.listener(|this, _, _, cx| this.end_jam(cx))))
                            .child(pill("jam-copy", "Copy link", true).when_some(link, |d, link| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_with_toast(link.clone(), "Invite link copied to clipboard", cx);
                                }))
                            })),
                    )
                    .into_any_element()
            }
        };
        let _ = window;
        Some(
            deferred(
                div()
                    .id("dialog-backdrop")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x000000b3))
                    .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                    .child(card),
            )
            .with_priority(20)
            .into_any_element(),
        )
    }

    pub fn render_toast(&mut self) -> Option<AnyElement> {
        let (msg, _) = self.toast.clone()?;
        Some(
            deferred(
                div()
                    .absolute()
                    .bottom(px(104.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_4()
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(rgb(0x4687d6))
                            .shadow_lg()
                            .text_size(px(14.))
                            .text_color(gpui::white())
                            .child(msg),
                    ),
            )
            .with_priority(30)
            .into_any_element(),
        )
    }
}

fn link_box(link: Option<&str>) -> gpui::Div {
    div()
        .h(px(40.))
        .px_3()
        .flex()
        .items_center()
        .rounded(px(4.))
        .bg(rgb(FIELD))
        .text_size(px(14.))
        .text_color(if link.is_some() { theme::text() } else { theme::subdued() })
        .overflow_hidden()
        .child(div().truncate().child(SharedString::from(link.unwrap_or("Making a link…").to_string())))
}

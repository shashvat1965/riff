//! Loading skeletons: grey placeholder blocks that pulse while a page loads.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Div, FontWeight, IntoElement, ParentElement, Rgba, Styled, div, pulsating_between, px,
};

use super::When;
use crate::theme;

fn block_color() -> Rgba {
    theme::highlight()
}

/// A grey rounded rectangle; `w` of `None` fills the available width.
pub fn block(w: Option<f32>, h: f32, radius: f32) -> Div {
    let d = div().h(px(h)).flex_none().rounded(px(radius)).bg(block_color());
    match w {
        Some(w) => d.w(px(w)),
        None => d.w_full(),
    }
}

fn circle(size: f32) -> Div {
    div().size(px(size)).flex_none().rounded_full().bg(block_color())
}

/// Wraps a whole skeleton in one shared pulse so every block breathes together.
fn pulse(id: &'static str, content: Div) -> AnyElement {
    content
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1400)).repeat().with_easing(pulsating_between(0.45, 1.0)),
            |el, v| el.opacity(v),
        )
        .into_any_element()
}

fn track_rows(n: usize, with_album: bool) -> Div {
    let mut rows = div().flex().flex_col().px_6();
    for i in 0..n {
        let title_w = 140. + ((i * 53) % 120) as f32;
        rows = rows.child(
            div()
                .h(px(56.))
                .px_4()
                .flex()
                .items_center()
                .gap_4()
                .child(block(Some(16.), 14., 3.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(block(Some(40.), 40., 4.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(block(Some(title_w), 14., 4.))
                                .child(block(Some(90.), 11., 4.)),
                        ),
                )
                .when(with_album, |d| d.child(div().flex_1().child(block(Some(120.), 12., 4.))))
                .child(block(Some(36.), 12., 4.)),
        );
    }
    rows
}

/// Playlist / album / Liked Songs page.
pub fn collection_page() -> AnyElement {
    pulse(
        "sk-collection",
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(340.))
                    .flex_none()
                    .flex()
                    .items_end()
                    .gap_6()
                    .px_6()
                    .pb_6()
                    .bg(theme::elevated())
                    .child(block(Some(232.), 232., 6.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(block(Some(60.), 12., 4.))
                            .child(block(Some(420.), 64., 8.))
                            .child(block(Some(260.), 14., 4.)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_6()
                    .p_6()
                    .child(circle(56.))
                    .child(circle(32.))
                    .child(circle(32.)),
            )
            .child(track_rows(9, true)),
    )
}

pub fn artist_page() -> AnyElement {
    pulse(
        "sk-artist",
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(380.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .gap_3()
                    .px_6()
                    .pb_6()
                    .bg(theme::elevated())
                    .child(block(Some(130.), 14., 4.))
                    .child(block(Some(520.), 84., 10.))
                    .child(block(Some(160.), 14., 4.)),
            )
            .child(div().flex().items_center().gap_6().p_6().child(circle(56.)).child(block(Some(96.), 32., 16.)))
            .child(div().px_6().pb_2().child(block(Some(100.), 24., 6.)))
            .child(track_rows(5, false)),
    )
}

fn card_row(n: usize, round: bool) -> Div {
    let mut row = div().flex().gap_1().overflow_hidden();
    for _ in 0..n {
        row = row.child(
            div()
                .w(px(184.))
                .flex_none()
                .p_3()
                .flex()
                .flex_col()
                .gap_3()
                .child(if round { block(Some(160.), 160., 80.) } else { block(Some(160.), 160., 6.) })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(block(Some(120.), 14., 4.))
                        .child(block(Some(80.), 12., 4.)),
                ),
        );
    }
    row
}

pub fn home_page() -> AnyElement {
    let mut shortcuts = div().flex().flex_col().gap_2();
    for _ in 0..2 {
        let mut row = div().flex().gap_2();
        for _ in 0..4 {
            row = row.child(div().flex_1().child(block(None, 48., 4.)));
        }
        shortcuts = shortcuts.child(row);
    }
    pulse(
        "sk-home",
        div()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pt_4()
            .child(div().flex().gap_2().child(block(Some(44.), 32., 16.)).child(block(Some(72.), 32., 16.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(block(Some(260.), 28., 6.)))
                    .child(shortcuts),
            )
            .child(div().flex().flex_col().gap_2().child(block(Some(180.), 24., 6.)).child(card_row(8, false)))
            .child(div().flex().flex_col().gap_2().child(block(Some(220.), 24., 6.)).child(card_row(8, true))),
    )
}

/// Section grid page.
pub fn grid_page() -> AnyElement {
    let mut rows = div().flex().flex_col().gap_1();
    for _ in 0..3 {
        rows = rows.child(card_row(8, false));
    }
    pulse(
        "sk-grid",
        div().size_full().overflow_hidden().flex().flex_col().gap_4().p_6().child(block(Some(220.), 28., 6.)).child(rows),
    )
}

/// `n` titled card rows, for a Home section that is still loading.
pub fn card_rows(n: usize) -> AnyElement {
    let mut col = div().flex().flex_col().gap_8();
    for i in 0..n {
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(block(Some(160. + 40. * i as f32), 24., 6.))
                .child(card_row(8, false)),
        );
    }
    pulse("sk-card-rows", col)
}

/// Episode rows on a show page / Your Episodes while loading.
pub fn episode_rows(n: usize) -> Div {
    let mut rows = div().flex().flex_col().px_6();
    for _ in 0..n {
        rows = rows.child(
            div()
                .py_4()
                .px_4()
                .flex()
                .gap_4()
                .child(block(Some(112.), 112., 8.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(block(Some(320.), 16., 4.))
                        .child(block(None, 12., 4.))
                        .child(block(Some(200.), 12., 4.)),
                ),
        );
    }
    rows
}

//! `PropertyRow`: one labeled line of a side column, as a project Overview's Properties card
//! or a card's rail keeps them. The label is 12px muted on an 88px column, the value 13px/500
//! in the primary ink, wrapping under itself when it is long; a monospaced value keeps its
//! own face. The row is one 30px line tall at rest.

use gpui::{
    AnyElement, App, Div, FontWeight, IntoElement, RenderOnce, SharedString, div, prelude::*, px,
};

use crate::theme::Theme;

/// A label and its value, one line of a side column.
#[derive(IntoElement)]
pub struct PropertyRow {
    label: SharedString,
    value: AnyElement,
    mono: bool,
}

impl PropertyRow {
    pub fn new(label: impl Into<SharedString>, value: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            value: value.into_any_element(),
            mono: false,
        }
    }

    /// Plain text as the row's value.
    pub fn text(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        let value: SharedString = value.into();
        Self::new(label, crate::wrap::wrap_text(value))
    }

    /// A value in the monospaced face, for ids, paths, and slugs.
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// The row frame alone, for a caller that draws its own two columns.
    pub fn frame(cx: &App) -> Div {
        row_frame(Theme::global(cx))
    }
}

impl RenderOnce for PropertyRow {
    fn render(self, _: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        row_frame(&theme)
            .child(
                div()
                    .w(px(88.0))
                    .flex_none()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(theme.color_text_muted)
                    .child(self.label),
            )
            .child(
                div()
                    .flex_auto()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(13.0))
                    .line_height(px(19.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.color_text_primary)
                    .when(self.mono, |value| value.font_family(theme.font_mono))
                    .child(self.value),
            )
    }
}

fn row_frame(theme: &Theme) -> Div {
    div()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(30.0))
        .flex()
        .items_start()
        .gap(px(4.0))
        .py(px(4.0))
        .child(div().w(px(0.0)).h(px(0.0)))
        .text_color(theme.color_text_primary)
}

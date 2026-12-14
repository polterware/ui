//! A discard prompt: the row a create dialog shows when Escape or Close would throw away a
//! draft it still holds. It asks before the draft is lost, with Keep editing and Discard, and
//! sits above the dialog's fields on the warning tone.

use gpui::{FontWeight, IntoElement, SharedString, div, prelude::*, px};

use crate::Handler;
use crate::button::{Button, ButtonKind, ButtonSize};
use crate::icons::{Icon, icon_colored};
use crate::theme::{StatusTone, Theme, tone_color};

/// The question a dialog asks before it throws a draft away.
pub const DISCARD_QUESTION: &str = "Discard this draft?";

/// The prompt `message` with `keep` (Keep editing) and `discard` (Discard) after it.
pub fn discard_prompt(
    id: impl Into<SharedString>,
    message: impl Into<SharedString>,
    keep: Handler,
    discard: Handler,
    theme: &Theme,
) -> impl IntoElement {
    let id = id.into();
    let ink = tone_color(theme, StatusTone::Warn);
    div()
        .id(SharedString::from(format!("{id}-prompt")))
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.0))
        .rounded(px(theme.radius_control))
        .border_1()
        .border_color(theme.color_border)
        .bg(theme.color_surface_hover)
        .px(px(12.0))
        .py(px(8.0))
        .child(icon_colored(Icon::AlertDiamond, 16.0, ink))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .line_height(px(18.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.color_text_primary)
                .child(message.into()),
        )
        .child(
            Button::new(
                SharedString::from(format!("{id}-keep")),
                ButtonKind::Secondary,
            )
            .size(ButtonSize::Sm)
            .label("Keep editing")
            .on_click_rc(keep),
        )
        .child(
            Button::new(
                SharedString::from(format!("{id}-discard")),
                ButtonKind::Danger,
            )
            .size(ButtonSize::Sm)
            .label("Discard")
            .on_click_rc(discard),
        )
}

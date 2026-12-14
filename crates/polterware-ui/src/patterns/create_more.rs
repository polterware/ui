//! `Create more`: the small switch and its label that keep a create dialog open for the
//! next record, as the Composer's footer lays it out (a [`Switch`] 8px from a 12.5px
//! secondary label). A click on the label turns the switch, so the whole row is the target.

use gpui::{AnyElement, App, Entity, IntoElement, SharedString, div, prelude::*, px};

use crate::switch::Switch;
use crate::theme::Theme;

/// The label a create dialog offers (`Create more`).
pub const CREATE_MORE_LABEL: &str = "Create more";

/// `switch` and its label, `id` naming the clickable row, side by side 8px apart; a click on
/// the label toggles `switch`.
pub fn create_more(id: impl Into<SharedString>, switch: Entity<Switch>, cx: &App) -> AnyElement {
    let theme = *Theme::global(cx);
    let toggled = switch.clone();
    let id: SharedString = id.into();
    let selector = id.clone();
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .text_color(theme.color_text_secondary)
        .child(switch)
        .child(
            div()
                .id(id)
                .debug_selector(move || selector.to_string())
                .cursor_pointer()
                .child(CREATE_MORE_LABEL)
                .on_click(move |_, window, cx| {
                    toggled.update(cx, |switch, cx| switch.toggle(window, cx));
                }),
        )
        .into_any_element()
}

/// Whether the create-more switch is on.
pub fn create_more_on(switch: &Entity<Switch>, cx: &App) -> bool {
    switch.read(cx).is_on()
}

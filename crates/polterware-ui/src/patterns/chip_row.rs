//! `ChipRow`: the row of chips under a record's name, such as a project Overview's status,
//! lead agent, and dates. The chips wrap 6px apart into as many lines as they need and sit
//! centered on their line.

use gpui::{AnyElement, IntoElement, RenderOnce, SharedString, div, prelude::*, px};

/// A wrapping row of chips.
#[derive(IntoElement)]
pub struct ChipRow {
    id: SharedString,
    chips: Vec<AnyElement>,
}

impl ChipRow {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            chips: Vec::new(),
        }
    }

    pub fn chip(mut self, chip: impl IntoElement) -> Self {
        self.chips.push(chip.into_any_element());
        self
    }

    pub fn chips(mut self, chips: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.chips
            .extend(chips.into_iter().map(IntoElement::into_any_element));
        self
    }
}

impl RenderOnce for ChipRow {
    fn render(self, _: &mut gpui::Window, _: &mut gpui::App) -> impl IntoElement {
        div()
            .id(self.id)
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .children(self.chips)
    }
}

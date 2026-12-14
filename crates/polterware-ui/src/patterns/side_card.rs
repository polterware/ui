//! `SideCard`: a titled card for the column beside a record, as a project Overview keeps its
//! Properties, Milestones, and Activity. The card is the surface material with the control
//! edge and the card radius, padded `12px`: an optional 14px mark, the 13px/600 title, and the
//! caller's action at the heading's end, then the card's rows 2px apart under a 12px gap.
//!
//! A card with nothing to show reads one muted line instead of rows, so the column never
//! leaves a blank box.

use gpui::{AnyElement, FontWeight, IntoElement, RenderOnce, SharedString, div, prelude::*, px};

use crate::icon_tile::{IconTile, TileTone};
use crate::icons::Icon;
use crate::theme::Theme;

/// A side column's card: its heading, then its rows.
#[derive(IntoElement)]
pub struct SideCard {
    id: SharedString,
    title: SharedString,
    icon: Option<Icon>,
    action: Option<AnyElement>,
    empty: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl SideCard {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            icon: None,
            action: None,
            empty: None,
            children: Vec::new(),
        }
    }

    /// A mark before the title.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A control at the heading's end, such as a count or a quiet button.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    /// What the card reads while it holds no rows.
    pub fn empty(mut self, text: impl Into<SharedString>) -> Self {
        self.empty = Some(text.into());
        self
    }

    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.children
            .extend(children.into_iter().map(IntoElement::into_any_element));
        self
    }
}

impl RenderOnce for SideCard {
    fn render(self, _: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        let body: AnyElement = if !self.children.is_empty() {
            div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(self.children)
                .into_any_element()
        } else if let Some(empty) = self.empty {
            div()
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(theme.color_text_muted)
                .child(empty)
                .into_any_element()
        } else {
            div().into_any_element()
        };
        div()
            .id(self.id)
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(12.0))
            .rounded(px(theme.radius_card))
            .bg(theme.color_surface)
            .border_1()
            .border_color(theme.color_border)
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(self.icon.map(|icon| {
                        div()
                            .flex_none()
                            .child(IconTile::new(icon).size(20.0, 13.0).tone(TileTone::Neutral))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.color_text_primary)
                            .child(self.title),
                    )
                    .children(self.action),
            )
            .child(body)
    }
}

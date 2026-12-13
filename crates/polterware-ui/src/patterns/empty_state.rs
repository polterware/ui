//! `EmptyState` (`.pw-empty-state`): the quiet state a page or a list shows when it has nothing
//! yet, or nothing under its filters. A muted icon, a 15px/600 title, an optional muted line,
//! and an optional action, centered in the room it fills. [`EmptyState`] stands on the page;
//! [`empty_state_list`] is its compact form for a narrow column such as a sidebar.

use gpui::{AnyElement, App, IntoElement, SharedString, div, prelude::*, px};

use crate::icons::{Icon, icon_colored};
use crate::theme::Theme;

/// A page's empty state, centered.
#[derive(IntoElement)]
pub struct EmptyState {
    icon: Option<Icon>,
    title: SharedString,
    body: Option<SharedString>,
    action: Option<AnyElement>,
}

impl EmptyState {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            title: title.into(),
            body: None,
            action: None,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn body(mut self, body: impl Into<SharedString>) -> Self {
        self.body = Some(body.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut gpui::Window, cx: &mut App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        empty_state_column(self.icon, self.title, self.body, self.action, &theme)
            .size_full()
            .min_h(px(200.0))
            .flex_1()
            .p(px(theme.space_6))
    }
}

fn empty_state_column(
    icon: Option<Icon>,
    title: SharedString,
    body: Option<SharedString>,
    action: Option<AnyElement>,
    theme: &Theme,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(theme.space_2))
        .text_center()
        .children(icon.map(|icon| {
            div().flex_none().mb(px(theme.space_1)).child(icon_colored(
                icon,
                28.0,
                theme.color_text_disabled,
            ))
        }))
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.color_text_primary)
                .child(title),
        )
        .children(body.map(|body| {
            div()
                .max_w(px(52.0 * 13.0))
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(theme.color_text_muted)
                .child(body)
        }))
        .children(action.map(|action| div().mt(px(theme.space_2)).child(action)))
}

/// A list's empty state, for a narrow column: the icon over one muted line, centered with
/// room above and below.
pub fn empty_state_list(
    text: impl Into<SharedString>,
    icon: Option<Icon>,
    cx: &App,
) -> impl IntoElement {
    let theme = *Theme::global(cx);
    div()
        .w_full()
        .py(px(theme.space_6))
        .px(px(theme.space_2))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(theme.space_2))
        .text_center()
        .children(icon.map(|icon| {
            div()
                .flex_none()
                .child(icon_colored(icon, 22.0, theme.color_text_disabled))
        }))
        .child(
            div()
                .text_size(px(theme.font_size_sm))
                .text_color(theme.color_text_muted)
                .child(text.into()),
        )
}

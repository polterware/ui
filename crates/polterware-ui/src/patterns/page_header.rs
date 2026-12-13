//! `PageHeader` (`.pw-page-header`): the head of a list page, one 44px row plus an optional
//! row of pill tabs under it. The row starts with the page's place (an optional parent crumb,
//! `/`, then the page's name in 15px/600), a star for Favorites, and a "…" menu; the spare
//! width drags the window; the caller's actions sit at the end. The tab row is the shared
//! [`Tabs`] track, the pill row every list page keeps under its header.
//!
//! The header is opaque and stays out of the scroll: a page's table runs under a fade that
//! starts below it, so no solid band is ever laid over scrolled content.

use std::rc::Rc;

use gpui::{AnyElement, App, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px};

use crate::button::{Button, ButtonKind, ButtonSize};
use crate::icons::Icon;
use crate::tabs::Tabs;
use crate::theme::{Theme, tw};
use crate::window_drag::WindowDragRegion;
use crate::{Handler, ValueHandler};

/// A page header, its place named at the start and its actions at the end.
#[derive(IntoElement)]
pub struct PageHeader {
    id: SharedString,
    title: SharedString,
    parent: Option<(SharedString, Handler)>,
    favorite: Option<bool>,
    favorite_tooltip: SharedString,
    on_favorite: Option<Handler>,
    on_more: Option<Handler>,
    more_tooltip: SharedString,
    actions: Vec<AnyElement>,
    tabs: Vec<SharedString>,
    selected_tab: usize,
    on_tab: Option<ValueHandler<usize>>,
    leading: Option<AnyElement>,
}

impl PageHeader {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            parent: None,
            favorite: None,
            favorite_tooltip: "Add to favorites".into(),
            on_favorite: None,
            on_more: None,
            more_tooltip: "Page actions".into(),
            actions: Vec::new(),
            tabs: Vec::new(),
            selected_tab: 0,
            on_tab: None,
            leading: None,
        }
    }

    /// A crumb before the title, `/` between them, that goes back to the parent page.
    pub fn parent(
        mut self,
        label: impl Into<SharedString>,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.parent = Some((label.into(), Rc::new(on_click)));
        self
    }

    /// The Favorites star, lit while the page is starred. `None` hides it.
    pub fn favorite(mut self, starred: bool) -> Self {
        self.favorite = Some(starred);
        self
    }

    pub fn favorite_tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.favorite_tooltip = text.into();
        self
    }

    pub fn on_favorite(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_favorite = Some(Rc::new(handler));
        self
    }

    /// The "…" menu. `None` hides it.
    pub fn on_more(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_more = Some(Rc::new(handler));
        self
    }

    pub fn more_tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.more_tooltip = text.into();
        self
    }

    /// An element at the end of the row, such as a filter, a display menu, or a details toggle.
    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
        self
    }

    /// An element before the title, such as the page's icon.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// The pill tabs under the row; the caller keeps the selection.
    pub fn tab(mut self, label: impl Into<SharedString>) -> Self {
        self.tabs.push(label.into());
        self
    }

    pub fn selected_tab(mut self, index: usize) -> Self {
        self.selected_tab = index;
        self
    }

    pub fn on_tab(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_tab = Some(Rc::new(handler));
        self
    }
}

/// The shared pill row (`PillTabs`): the `Tabs` track a page header and a toolbar draw.
pub fn pill_tabs(id: impl Into<SharedString>) -> Tabs {
    Tabs::new(id)
}

impl RenderOnce for PageHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        let starred = self.favorite.unwrap_or(false);
        let mut place = div().flex().items_center().gap(px(6.0)).min_w(px(0.0));
        if let Some(leading) = self.leading {
            place = place.child(leading);
        }
        if let Some((label, on_click)) = self.parent {
            place = place
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "page-header-parent-{}",
                            self.id
                        )))
                        .flex_none()
                        .max_w(px(220.0))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(12.5))
                        .text_color(theme.color_text_muted)
                        .cursor_pointer()
                        .hover(|crumb| crumb.text_color(theme.color_text_primary))
                        .on_click(move |_, window, cx| on_click(window, cx))
                        .child(label),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(2.0))
                        .text_size(px(12.5))
                        .text_color(theme.color_text_disabled)
                        .child("/"),
                );
        }
        place = place.child(
            div()
                .flex_none()
                .max_w(px(360.0))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.color_text_primary)
                .child(self.title.clone()),
        );

        let star = match (self.favorite, self.on_favorite) {
            (Some(_), Some(handler)) => Some(
                Button::new(
                    SharedString::from(format!("page-header-star-{}", self.id)),
                    ButtonKind::Ghost,
                )
                .size(ButtonSize::Icon)
                .icon(if starred { Icon::StarFill } else { Icon::Star })
                .tooltip(self.favorite_tooltip.clone())
                .selected(starred)
                .on_click(move |window, cx| handler(window, cx)),
            ),
            _ => None,
        };
        let more = self.on_more.map(|handler| {
            Button::new(
                SharedString::from(format!("page-header-more-{}", self.id)),
                ButtonKind::Ghost,
            )
            .size(ButtonSize::Icon)
            .icon(Icon::MoreHorizontal)
            .tooltip(self.more_tooltip.clone())
            .on_click(move |window, cx| handler(window, cx))
        });

        let row = div()
            .flex_none()
            .h(px(theme.page_header_height))
            .w_full()
            .flex()
            .items_center()
            .gap(px(theme.space_2))
            .pl(px(24.0))
            .pr(px(12.0))
            .child(place)
            .children(star)
            .children(more)
            .child(div().flex_1().h_full().window_drag_region())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(theme.space_2))
                    .children(self.actions),
            );

        let tabs = if self.tabs.is_empty() {
            None
        } else {
            let mut tabs = Tabs::new(SharedString::from(format!("page-header-tabs-{}", self.id)))
                .selected(self.selected_tab);
            for label in self.tabs {
                tabs = tabs.tab(label);
            }
            if let Some(handler) = self.on_tab {
                tabs = tabs.on_select(move |index, window, cx| handler(index, window, cx));
            }
            Some(
                div()
                    .flex_none()
                    .w_full()
                    .px(px(24.0))
                    .pb(px(tw(1.5)))
                    .child(tabs),
            )
        };

        div()
            .id(self.id.clone())
            .flex_none()
            .w_full()
            .flex()
            .flex_col()
            .child(row)
            .children(tabs)
    }
}

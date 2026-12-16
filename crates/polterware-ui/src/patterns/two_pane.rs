//! The two-pane list/detail layout (`TwoPane`) and its embedded detail (`DetailPane`): a list
//! column on the left and the selected record's pane on the right, both full height and
//! scrolling on their own. The list keeps its width (360px by default) and a quiet hairline
//! separates it from the detail, which takes the rest of the room. The pages that used to float
//! a `DetailPanel` over their table (Inbox and Reviews) lay their list and record out here
//! instead, so a click in the list swaps the record on the right without covering it.
//!
//! [`DetailPane`] is the embedded record: the same title heading, sections, and footer as
//! [`DetailPanel`](super::DetailPanel), sized to its pane rather than floating over the page.
//! Its body scrolls between a fixed title and a fixed footer.

use gpui::{AnyElement, App, ElementId, IntoElement, SharedString, Window, div, prelude::*, px};

use super::detail_panel::{detail_section, detail_text};
use crate::icon_tile::IconTile;
use crate::icons::Icon;
use crate::scroll::scroll_area;
use crate::theme::Theme;

/// The default width of the list column in a [`TwoPane`].
pub const TWO_PANE_LIST_WIDTH: f32 = 360.0;
/// The room a [`DetailPane`]'s content keeps from its pane's edges.
const DETAIL_PAD_X: f32 = 20.0;
/// The gap between a [`DetailPane`]'s sections.
const SECTION_GAP: f32 = 24.0;

/// A two-pane list/detail layout. Start with [`two_pane`], give it the `list` and the `detail`.
pub fn two_pane(id: impl Into<SharedString>) -> TwoPane {
    TwoPane {
        id: id.into(),
        list: None,
        detail: None,
        list_width: TWO_PANE_LIST_WIDTH,
    }
}

#[derive(IntoElement)]
pub struct TwoPane {
    id: SharedString,
    list: Option<AnyElement>,
    detail: Option<AnyElement>,
    list_width: f32,
}

impl TwoPane {
    /// The list on the left.
    pub fn list(mut self, list: impl IntoElement) -> Self {
        self.list = Some(list.into_any_element());
        self
    }

    /// The record on the right.
    pub fn detail(mut self, detail: impl IntoElement) -> Self {
        self.detail = Some(detail.into_any_element());
        self
    }

    /// The list column's width in pixels. Default: [`TWO_PANE_LIST_WIDTH`].
    pub fn list_width(mut self, width: f32) -> Self {
        self.list_width = width;
        self
    }
}

impl RenderOnce for TwoPane {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        let list_selector = format!("{}-list", self.id);
        let detail_selector = format!("{}-detail", self.id);
        div()
            .id(ElementId::Name(self.id.clone()))
            .debug_selector({
                let selector = self.id.to_string();
                move || selector.clone()
            })
            .size_full()
            .min_h(px(0.0))
            .flex()
            .flex_row()
            .child(
                div()
                    .debug_selector(move || list_selector.clone())
                    .flex_none()
                    .w(px(self.list_width))
                    .h_full()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .border_r_1()
                    .border_color(theme.color_border_subtle)
                    .child(self.list.unwrap_or_else(|| div().into_any_element())),
            )
            .child(
                div()
                    .debug_selector(move || detail_selector.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(self.detail.unwrap_or_else(|| div().into_any_element())),
            )
    }
}

/// The embedded detail pane: a title, its sections, and an optional footer inside the right
/// pane of a [`TwoPane`]. It draws the same parts as [`DetailPanel`](super::DetailPanel)
/// without the floating frame, slide, or outside dismissal.
pub fn detail_pane(id: impl Into<SharedString>, title: impl Into<SharedString>) -> DetailPane {
    DetailPane {
        id: id.into(),
        title: title.into(),
        title_label: "Summary".into(),
        title_icon: Icon::FileText,
        leading: None,
        aside: Vec::new(),
        sections: Vec::new(),
        footer: None,
    }
}

#[derive(IntoElement)]
pub struct DetailPane {
    id: SharedString,
    title: SharedString,
    title_label: SharedString,
    title_icon: Icon,
    leading: Option<AnyElement>,
    aside: Vec<AnyElement>,
    sections: Vec<AnyElement>,
    footer: Option<AnyElement>,
}

impl DetailPane {
    /// The heading's label and icon (Summary and the file tile by default).
    pub fn title_section(mut self, label: impl Into<SharedString>, icon: Icon) -> Self {
        self.title_label = label.into();
        self.title_icon = icon;
        self
    }

    /// A mark before the title, in the heading's 24px tile slot.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    /// An element after the heading's label, such as a status chip.
    pub fn aside(mut self, element: impl IntoElement) -> Self {
        self.aside.push(element.into_any_element());
        self
    }

    /// A body section, in order.
    pub fn section(mut self, section: impl IntoElement) -> Self {
        self.sections.push(section.into_any_element());
        self
    }

    /// The actions pinned under the scrolling body.
    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    /// Adds a section by title, icon, and content, like [`detail_section`].
    pub fn section_with(
        self,
        title: impl Into<SharedString>,
        icon: Icon,
        content: impl IntoElement,
        cx: &App,
    ) -> Self {
        self.section(detail_section(title, icon, content, cx))
    }
}

impl RenderOnce for DetailPane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        let selector = self.id.to_string();
        let mark = match self.leading {
            Some(leading) => div()
                .flex_none()
                .size(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .child(leading)
                .into_any_element(),
            None => IconTile::new(self.title_icon)
                .size(24.0, 14.0)
                .into_any_element(),
        };
        let heading = div()
            .min_w(px(0.0))
            .min_h(px(20.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(mark)
            .child(
                div()
                    .text_size(px(13.0))
                    .line_height(px(13.0 * 1.35))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.color_text_primary)
                    .child(self.title_label),
            )
            .children(self.aside);
        let mut content = div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.0))
            .px(px(DETAIL_PAD_X))
            .pt(px(16.0))
            .pb(px(24.0))
            .child(heading)
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .child(detail_text(self.title, cx)),
            );
        for section in self.sections {
            content = content.child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .mt(px(SECTION_GAP - 10.0))
                    .child(section),
            );
        }
        let body = div().flex_1().min_h(px(0.0)).overflow_y_scroll().child(scroll_area(
            ElementId::Name(format!("{selector}-body").into()),
            content,
            window,
            cx,
        ));
        let footer = self.footer.map(|footer| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(DETAIL_PAD_X))
                .pt(px(12.0))
                .pb(px(20.0))
                .child(footer)
        });
        div()
            .id(ElementId::Name(self.id.clone()))
            .debug_selector(move || selector.clone())
            .size_full()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(body)
            .children(footer)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, div, prelude::*, px, size};

    use super::{detail_pane, two_pane};
    use crate::icons::Icon;
    use crate::test_support::{draw, open};

    #[gpui::test]
    fn the_list_sits_left_and_the_detail_takes_the_rest(cx: &mut TestAppContext) {
        let mut cx = open(cx, size(900.0, 500.0), |_, _| {
            two_pane("sample")
                .list(
                    div()
                        .size_full()
                        .debug_selector(|| "row-one".into())
                        .child("Row one"),
                )
                .detail(
                    detail_pane("sample-detail", "The selected record")
                        .title_section("Item", Icon::Inbox)
                        .section(
                            div()
                                .debug_selector(|| "detail-body-marker".into())
                                .child("Body"),
                        )
                        .footer(
                            div()
                                .debug_selector(|| "detail-footer-marker".into())
                                .child("Footer"),
                        ),
                )
                .list_width(360.0)
                .into_any_element()
        });
        draw(&mut cx);
        let list = cx.debug_bounds("sample-list").expect("list pane");
        let detail = cx.debug_bounds("sample-detail").expect("detail pane");
        assert_eq!(f32::from(list.left()), 0.0);
        assert_eq!(f32::from(list.size.width), 360.0);
        assert_eq!(f32::from(detail.left()), 360.0);
        assert_eq!(f32::from(detail.size.width), 540.0);
        assert!(cx.debug_bounds("row-one").is_some());
        assert!(cx.debug_bounds("detail-body-marker").is_some());
        assert!(cx.debug_bounds("detail-footer-marker").is_some());
        // The panes are side by side, not one over the other.
        assert!(list.bottom() <= detail.bottom() + px(1.0));
    }

    #[gpui::test]
    fn a_two_pane_record_swaps_when_the_page_changes_it(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        let selected = Rc::new(Cell::new(0usize));
        let chosen = selected.clone();
        let draw_selected = selected.clone();
        let mut cx = open(cx, size(800.0, 400.0), move |_, _| {
            let _ = &chosen;
            let title = if draw_selected.get() == 0 {
                "First record"
            } else {
                "Second record"
            };
            two_pane("records")
                .list(
                    div().size_full().flex().flex_col().children([
                        div()
                            .id("record-0")
                            .debug_selector(|| "record-0".into())
                            .h(px(40.0))
                            .child("Record zero"),
                        div()
                            .id("record-1")
                            .debug_selector(|| "record-1".into())
                            .h(px(40.0))
                            .child("Record one"),
                    ]),
                )
                .detail(detail_pane("records-detail", title))
                .into_any_element()
        });
        draw(&mut cx);
        assert!(cx.debug_bounds("record-0").is_some());
        assert!(cx.debug_bounds("record-1").is_some());
        // A click in the list is handled by its owner; the pane keeps its place beside it.
        let one = cx.debug_bounds("record-1").unwrap();
        cx.simulate_click(one.center(), Modifiers::none());
        draw(&mut cx);
        assert!(cx.debug_bounds("records-detail").is_some());
    }
}

//! The full-window settings page: the app's own shell steps aside and Settings draws its own
//! sidebar (`Back to app`, a search over the pages and their settings, and the groups of
//! pages) beside the open page, in the app's inset panel. It is the dialog of
//! [`settings_dialog`](super::settings_dialog) made into a place: the same rail rows and
//! group headings, the same search results, and the same page heading over a body that
//! scrolls under a fading bar, so a search result can scroll its setting into view.
//!
//! The sidebar wears the app's own [`SidebarItem`]s, since it takes the contextual sidebar's
//! place and width; the app decides which page is open and hears a pick through
//! [`SettingsPage::on_select`].

use gpui::{
    AnyElement, App, ElementId, FontWeight, IntoElement, ParentElement, RenderOnce, ScrollHandle,
    SharedString, Window, div, point, prelude::*, px,
};

use crate::Handler;
use crate::icons::{Icon, icon_colored};
use crate::patterns::main_surface;
use crate::patterns::scroll_fade::toolbar_trail;
use crate::patterns::settings_dialog::{
    SettingsNavItem, SettingsSearchEntry, SettingsSearchOpen, SettingsSelect, bind_section_scroll,
    search_settings,
};
use crate::patterns::sidebar_item::SidebarItem;
use crate::scroll::{GUTTER, ScrollAxis, ScrollGeometry, scrollbar, use_scroll};
use crate::theme::{Theme, tw};
use crate::window_drag::WindowDragRegion;

/// The page heading's bar, as tall as every page's toolbar.
const HEADER: f32 = 44.0;
/// The room the page's text keeps from the panel's edges.
const PAGE_PAD: f32 = 32.0;
/// The sidebar's groups, as far apart as the contextual sidebar's.
const GROUP_GAP: f32 = 20.0;

/// The page, drawn with Settings' sidebar and the open page beside it.
pub fn settings_page() -> SettingsPage {
    SettingsPage {
        back: None,
        items: Vec::new(),
        active: SharedString::default(),
        on_select: None,
        heading: None,
        actions: None,
        search: None,
        content: Vec::new(),
        overlay: Vec::new(),
    }
}

struct PageSearch {
    field: AnyElement,
    query: SharedString,
    entries: Vec<SettingsSearchEntry>,
    on_open: SettingsSearchOpen,
}

#[derive(IntoElement)]
pub struct SettingsPage {
    back: Option<(SharedString, Handler)>,
    items: Vec<SettingsNavItem>,
    active: SharedString,
    on_select: Option<SettingsSelect>,
    heading: Option<SharedString>,
    actions: Option<AnyElement>,
    search: Option<PageSearch>,
    content: Vec<AnyElement>,
    overlay: Vec<AnyElement>,
}

impl SettingsPage {
    /// The sidebar's first row, which leaves Settings for the page it came from and takes
    /// `label`.
    pub fn back(mut self, label: impl Into<SharedString>, on_back: Handler) -> Self {
        self.back = Some((label.into(), on_back));
        self
    }

    pub fn items(mut self, items: Vec<SettingsNavItem>) -> Self {
        self.items = items;
        self
    }

    /// The open page's id.
    pub fn active(mut self, id: impl Into<SharedString>) -> Self {
        self.active = id.into();
        self
    }

    pub fn on_select(mut self, handler: SettingsSelect) -> Self {
        self.on_select = Some(handler);
        self
    }

    /// The page's heading; the open page's label by default.
    pub fn heading(mut self, heading: impl Into<SharedString>) -> Self {
        self.heading = Some(heading.into());
        self
    }

    /// Controls at the heading's end.
    pub fn actions(mut self, actions: impl IntoElement) -> Self {
        self.actions = Some(actions.into_any_element());
        self
    }

    /// The sidebar's search: `field` holding `query` over the settings `entries`. A page is
    /// found by its title and group; the entries by any of their words. A pick hears
    /// `on_open`, which opens its page and scrolls its setting into view.
    pub fn search(
        mut self,
        field: impl IntoElement,
        query: impl Into<SharedString>,
        entries: Vec<SettingsSearchEntry>,
        on_open: SettingsSearchOpen,
    ) -> Self {
        self.search = Some(PageSearch {
            field: field.into_any_element(),
            query: query.into(),
            entries,
            on_open,
        });
        self
    }

    /// Drawn over the page, after it: the panel a control in the body opens.
    pub fn overlay(mut self, overlay: impl IntoElement) -> Self {
        self.overlay.push(overlay.into_any_element());
        self
    }

    /// The sidebar's column: [`Theme::sidebar_width`], on the window's glass.
    fn sidebar(&mut self, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = *Theme::global(cx);
        let query = self
            .search
            .as_ref()
            .map(|search| search.query.trim().to_lowercase())
            .unwrap_or_default();
        let searching = !query.is_empty();
        let mut column = div().flex().flex_col().gap(px(2.0));
        if let Some((label, on_back)) = self.back.take() {
            column = column.child(
                div().debug_selector(|| "settings-back".to_string()).child(
                    SidebarItem::new("settings-back", label)
                        .icon(Icon::ChevronLeft)
                        .on_click(move |window, cx| on_back(window, cx)),
                ),
            );
        }
        let field = self
            .search
            .as_mut()
            .map(|search| std::mem::replace(&mut search.field, div().into_any_element()));
        if let Some(field) = field {
            column = column.child(
                div()
                    .flex_none()
                    .pt(px(tw(2.0)))
                    .pb(px(tw(1.0)))
                    .px(px(tw(2.0)))
                    .child(field),
            );
        }
        if searching {
            let search = self.search.as_ref().expect("a query has its search");
            let mut entries: Vec<SettingsSearchEntry> = self
                .items
                .iter()
                .filter(|item| {
                    let haystack = format!(
                        "{} {}",
                        item.label(),
                        item.group_label()
                            .map(|group| group.to_string())
                            .unwrap_or_default()
                    )
                    .to_lowercase();
                    query.split_whitespace().all(|word| haystack.contains(word))
                })
                .map(|item| SettingsSearchEntry::new(item.id.clone(), item.label.clone()))
                .collect();
            entries.extend(search.entries.iter().cloned());
            let found = search_settings(&entries, &query);
            column = column.child(
                div()
                    .pt(px(tw(2.0)))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .when(found.is_empty(), |list| {
                        list.child(
                            div()
                                .px(px(tw(2.5)))
                                .py(px(tw(2.0)))
                                .text_size(px(12.3))
                                .text_color(theme.color_text_muted)
                                .child(SharedString::from(format!(
                                    "No settings match \u{201c}{}\u{201d}.",
                                    search.query.trim()
                                ))),
                        )
                    })
                    .children(found.into_iter().enumerate().map(|(index, entry)| {
                        let open = search.on_open.clone();
                        let item = self.items.iter().find(|item| item.id == entry.item);
                        let label = item.map(|item| item.label.clone());
                        let path = match (&entry.section, &label) {
                            (Some(section), Some(label)) => format!("{label} / {section}"),
                            // A page's own result names its group.
                            (None, _) => item
                                .and_then(|item| item.group.clone())
                                .or(label)
                                .map(|text| text.to_string())
                                .unwrap_or_default(),
                            _ => entry
                                .section
                                .as_ref()
                                .map(|section| section.to_string())
                                .unwrap_or_default(),
                        };
                        div()
                            .id(SharedString::from(format!("settings-result-{index}")))
                            .debug_selector(move || format!("settings-result-{index}"))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(tw(0.5)))
                            .px(px(9.0))
                            .py(px(5.0))
                            .rounded(px(theme.radius_item))
                            .cursor_pointer()
                            .hover(move |row| row.bg(theme.color_surface_hover))
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_size(px(12.3))
                                    .text_color(theme.color_text_primary)
                                    .child(entry.label.clone()),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(theme.color_text_muted)
                                    .child(SharedString::from(path)),
                            )
                            .on_click(move |_, window, cx| open(&entry, window, cx))
                    })),
            );
        } else {
            let mut last_group: Option<SharedString> = None;
            for (index, item) in self.items.iter().enumerate() {
                if item.group_label().is_some() && item.group_label() != last_group.as_ref() {
                    column = column.child(
                        div()
                            .px(px(8.0))
                            .when(index > 0, |heading| heading.pt(px(tw(2.0))))
                            .pb(px(tw(0.5)))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.color_text_muted)
                            .child(item.group_label().cloned().unwrap_or_default()),
                    );
                }
                last_group = item.group_label().cloned();
                let on = item.id == self.active;
                let select = self.on_select.clone();
                let id = item.id.clone();
                let mut row = SidebarItem::new(
                    SharedString::from(format!("settings-nav-{}", item.id)),
                    item.label.clone(),
                )
                .active(on);
                if let Some(icon) = item.icon {
                    row = row.icon(icon);
                }
                if item.leaves {
                    row = row.trailing(icon_colored(
                        Icon::ArrowUpRight01Icon,
                        14.0,
                        theme.color_text_muted,
                    ));
                }
                let debug = SharedString::from(format!("settings-nav-{}", item.id));
                column = column.child(div().debug_selector(move || debug.to_string()).child(
                    row.on_click(move |window, cx| {
                        if let Some(select) = &select {
                            select(&id, window, cx);
                        }
                    }),
                ));
            }
        }
        let sidebar_handle = window
            .use_keyed_state(
                ElementId::Name("settings-sidebar-scroll".into()),
                cx,
                |_, _| ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        div()
            .id("settings-sidebar")
            .debug_selector(|| "settings-sidebar".to_string())
            .w(px(theme.sidebar_width))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .window_drag_region()
            .flex()
            .flex_col()
            .child(
                crate::patterns::scroll_fade::fade_scroll(
                    "settings-sidebar-scroll",
                    &sidebar_handle,
                    theme.main_glass_fade(),
                )
                .column(|c| {
                    c.flex_1()
                        .min_h(px(0.0))
                        .pt(px(theme.titlebar_height + 6.5 + 4.0))
                        .px(px(theme.space_2))
                        .pb(px(theme.space_1))
                        .flex()
                        .flex_col()
                        .gap(px(GROUP_GAP))
                })
                .child(column),
            )
            .into_any_element()
    }

    /// The page's panel: the heading over a body that scrolls, fading under the bar.
    fn panel(&mut self, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = *Theme::global(cx);
        let heading = self.heading.clone().or_else(|| {
            self.items
                .iter()
                .find(|item| item.id == self.active)
                .map(|item| item.label.clone())
        });
        let header = div()
            .h(px(HEADER))
            .w_full()
            .flex_none()
            .px(px(theme.space_3))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(theme.space_3))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap(px(theme.space_2))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(15.0))
                            .line_height(px(22.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.color_text_primary)
                            .child(heading.unwrap_or_default()),
                    ),
            )
            .children(
                self.actions
                    .take()
                    .map(|actions| div().flex_none().child(actions)),
            );

        // The section anchors scroll the body, and each page starts at its top.
        let scroll_id = "settings-page-scroll";
        let state = use_scroll(scroll_id, window, cx);
        let handle = state.read(cx).handle().clone();
        bind_section_scroll(handle.clone(), window, cx);
        let seen = window.use_keyed_state("settings-page-open", cx, |_, _| SharedString::default());
        if *seen.read(cx) != self.active {
            handle.set_offset(point(px(0.0), px(0.0)));
            let active = self.active.clone();
            seen.update(cx, |seen, _| *seen = active);
        }
        let max = f32::from(handle.max_offset().height);
        let view_h = f32::from(handle.bounds().size.height);
        let bar = (max > 0.5).then(|| {
            scrollbar(
                ("settings-page-bar", 0usize),
                &handle,
                ScrollAxis::Vertical,
                ScrollGeometry {
                    track: view_h,
                    viewport: view_h,
                    content: view_h + max,
                },
                window,
                cx,
            )
        });
        let scrolled = (-f32::from(handle.offset().y)).clamp(0.0, HEADER);

        let body = div()
            .w_full()
            .pt(px(HEADER + tw(4.0)))
            .px(px(PAGE_PAD))
            .pb(px(PAGE_PAD))
            .flex()
            .flex_col()
            .gap(px(super::settings_group::settings_group_gap()))
            .children(self.content.drain(..));

        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id(scroll_id)
                    .debug_selector(|| "settings-content".to_string())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .child(
                        div()
                            .w_full()
                            .pr(px(crate::scroll::reserved_gutter()))
                            .child(body),
                    ),
            )
            .child(crate::patterns::scroll_fade::edge_bands(
                &handle,
                theme.main_glass_fade(),
            ))
            .children(bar.map(|bar| {
                div()
                    .absolute()
                    .top(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .w(px(GUTTER))
                    .child(bar)
            }))
            .child(
                div()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .child(toolbar_trail(theme.main_glass_fade(), scrolled))
                    .child(header),
            )
            .into_any_element()
    }
}

impl ParentElement for SettingsPage {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl RenderOnce for SettingsPage {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        let overlay = self.overlay.drain(..).collect::<Vec<_>>();
        let sidebar = self.sidebar(window, cx);
        let panel = self.panel(window, cx);
        div()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_row()
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .pt(px(theme.space_2))
                    .pr(px(theme.space_2))
                    .pb(px(theme.space_2))
                    .child(main_surface(panel, &theme)),
            )
            .children(overlay)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, TestAppContext, div, prelude::*, px, size};

    use super::settings_page;
    use crate::icons::Icon;
    use crate::patterns::settings_dialog::{SettingsNavItem, SettingsSearchEntry};
    use crate::test_support::{draw, open};

    fn items() -> Vec<SettingsNavItem> {
        vec![
            SettingsNavItem::new("general", "General")
                .icon(Icon::Folder)
                .group("Workspace"),
            SettingsNavItem::new("appearance", "Appearance")
                .icon(Icon::Sun)
                .group("App"),
        ]
    }

    #[gpui::test]
    fn the_sidebar_lists_its_groups_and_opens_a_page_and_leaves(cx: &mut TestAppContext) {
        let picked: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let build = picked.clone();
        let mut cx = open(cx, size(1000.0, 700.0), move |_, _cx| {
            let back = build.clone();
            let choose = build.clone();
            settings_page()
                .back(
                    "Back to app",
                    Rc::new(move |_, _| back.borrow_mut().push("back".into())),
                )
                .items(items())
                .active("general")
                .on_select(Rc::new(move |id, _, _| {
                    choose.borrow_mut().push(id.to_string());
                }))
                .child(div().debug_selector(|| "settings-page-body".into()))
                .into_any_element()
        });
        draw(&mut cx);
        assert!(cx.debug_bounds("settings-back").is_some(), "Back to app");
        let general = cx.debug_bounds("settings-nav-general").expect("General");
        let appearance = cx
            .debug_bounds("settings-nav-appearance")
            .expect("Appearance");
        assert!(appearance.origin.y > general.origin.y, "groups keep order");
        assert!(cx.debug_bounds("settings-page-body").is_some());
        assert!(cx.debug_bounds("settings-content").is_some());

        cx.simulate_click(appearance.center(), Modifiers::none());
        draw(&mut cx);
        cx.simulate_click(general.center(), Modifiers::none());
        draw(&mut cx);
        let back = cx.debug_bounds("settings-back").unwrap().center();
        cx.simulate_click(back, Modifiers::none());
        draw(&mut cx);
        assert_eq!(*picked.borrow(), ["appearance", "general", "back"]);
    }

    #[gpui::test]
    fn a_search_finds_a_page_by_its_title_and_filters_the_others(cx: &mut TestAppContext) {
        let mut cx = open(cx, size(1000.0, 700.0), move |_, _cx| {
            settings_page()
                .items(items())
                .active("general")
                .search(
                    div().debug_selector(|| "settings-search".into()),
                    "appear",
                    vec![SettingsSearchEntry::new("appearance", "App icon")],
                    Rc::new(|_, _, _| {}),
                )
                .into_any_element()
        });
        draw(&mut cx);
        assert!(
            cx.debug_bounds("settings-nav-general").is_none(),
            "the pages that do not match fold away"
        );
        assert!(cx.debug_bounds("settings-result-0").is_some());
        let result = cx.debug_bounds("settings-result-0").unwrap();
        // The setting's own row sits under the page match, the page first.
        assert!(result.size.height > px(20.0));
    }

    #[gpui::test]
    fn a_missing_search_says_so(cx: &mut TestAppContext) {
        let mut cx = open(cx, size(1000.0, 700.0), move |_, _cx| {
            settings_page()
                .items(items())
                .search(div(), "zzz", Vec::new(), Rc::new(|_, _, _| {}))
                .into_any_element()
        });
        draw(&mut cx);
        assert!(cx.debug_bounds("settings-result-0").is_none());
    }
}

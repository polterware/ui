//! `FilterPopover`, `FilterOptionsPanel`, and `ActiveFilterBar` (`filter-popover.tsx`,
//! `filter-options-panel.tsx`, `active-filter-bar.tsx`) over [`crate::filter`].
//!
//! The root menu, 260 wide, opens 6px under its trigger: a search header (`px-3 py-2.5`, 13px,
//! the F key chip when the page gives it the shortcut) over a bottom hairline, then the fields
//! as 33px `MenuItem` rows in 13px secondary text: an `OptionTile`, the label, and a muted
//! chevron, each group of fields that share a section (`fieldSections`) a list of its own,
//! padded `p-1.5` under a `border-t` hairline across the menu. One hover highlight glides
//! between the rows and one selected marker sits on the field whose values are open. Hovering a field opens its values 4px beside its row after
//! 120ms, on the left when the right has no room, and leaving closes them after 180ms; a click
//! opens them at once with their search focused. Typing in the root search lists the matching
//! fields and then `Field › Value` shortcuts.
//!
//! The values panel, 240 wide, lists 32px rows in 12px: a 14px checkbox (a radio for a single
//! field), then the option's tile and label. On a field of several values a click anywhere on
//! the row toggles its checkbox and keeps the menu open, as gpui-kit's multiple `Select` does,
//! until a press outside or on its trigger closes it; on a single field a click picks and
//! closes.
//!
//! The bar is a recessed track (radius 14, 2px in, 8px from the page) of segmented pills,
//! `[icon Field] [operator] [value] [×]`, then `+` and Clear. The pill's value opens the same
//! values panel with the checked rows first and the field's label as the placeholder; a
//! negatable field's operator opens a menu of is / is not.
//!
//! Every surface enters like `popup-motion.ts`: a fade over the fast spring's duration and a
//! 4px slide from its anchor on the fast spring, and it leaves on the fast exit tween. The
//! menus' slight vertical scale is left out, as GPUI cannot scale an element. Each surface is
//! drawn deferred, at the window position its anchor recorded in the last frame.
//!
//! A page may add display rows ([`DisplayRow`]: Group by, Sort by, Show) under the fields,
//! in a section of their own under a hairline, drawn and hovered as the field rows are, with
//! the current value muted at the end. A display row opens the same values panel beside it,
//! as radio groups (a hairline between two), with no search: a pick only reports itself
//! ([`DisplayPick`]) and leaves the menu open; it makes no clause and no pill. A Reset to
//! defaults row ends the section.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Corner, DispatchPhase, Entity, EventEmitter, Focusable,
    FontWeight, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render,
    SharedString, Window, anchored, canvas, div, point, prelude::*, px,
};

use crate::overlay::deferred;

use super::aim::{AIM_DELAY, MenuAim};
use super::button::{Button, ButtonKind, ButtonSize};
use super::checkbox::checkbox_mark;
use super::ellipsis::ellipsis;
use super::icon_tile::IconTile;
use super::icons::{Icon, icon_colored};
use super::material::{self, Edge, face};
use super::pointer::{PointerTiming, track, track_with_hover, use_pointer_timed};
use super::radio_group::radio_mark;
use super::text_input::TextInput;
use super::tooltip::tooltip;
use crate::filter::{
    FilterKind, FilterOption, FilterSpec, Filters, SearchRow, operator_label, operators,
    option_sections, search_rows, value_summary,
};
use crate::motion::{Curve, SpringTier, Tween};
use crate::theme::{Ease, Theme, fade, mix};
use crate::{Handler, ValueHandler};

const ROOT_W: f32 = 260.0;
const PANEL_W: f32 = 240.0;
/// `min-w-32` on the operator menu.
const OPERATOR_MIN_W: f32 = 104.0;
/// `Popover`'s gutter, the submenu's, and Ark Menu's default.
const GUTTER: f32 = 6.0;
const SUB_GUTTER: f32 = 4.0;
const MENU_GUTTER: f32 = 8.0;
/// The window's overflow padding, and `max-h-[calc(100vh-64px)]`.
const WINDOW_MARGIN: f32 = 8.0;
const PANEL_INSET_Y: f32 = 64.0;
const SLIDE: f32 = 4.0;
/// The search header: `px-3 py-2.5` around a 19.5px line, over a 1px hairline.
const SEARCH_PAD_X: f32 = 9.75;
const SEARCH_PAD_Y: f32 = 8.125;
const SEARCH_LINE: f32 = 19.5;
const HEADER_H: f32 = SEARCH_PAD_Y * 2.0 + SEARCH_LINE + 1.0;
/// `p-1.5` around a list.
const LIST_PAD: f32 = 4.875;
/// A `MenuItem`: `py-2` around a 20px tile; `px-2.5`, `gap-2`.
const FIELD_ROW_H: f32 = 33.0;
/// Between two sections: the first list's bottom padding, the `border-t`, the next list's top.
const SECTION_GAP: f32 = LIST_PAD * 2.0 + 1.0;
const FIELD_ROW_PAD_X: f32 = 8.125;
const FIELD_ROW_GAP: f32 = 6.5;
/// A value row: `6px 8px` around a 20px tile.
const OPTION_ROW_H: f32 = 32.0;
/// A Dropdown row: `py-2` around an 18px line, `gap-1` apart.
const MENU_ROW_H: f32 = 31.0;
const MENU_ROW_GAP: f32 = 3.25;
/// The bar's pills: 4px apart, each a 22.4px segment row inside 2px of frame and face.
const PILL_RADIUS: f32 = 13.2;
const TRACK_RADIUS: f32 = 14.0;
const OPEN_DELAY: Duration = Duration::from_millis(120);
const CLOSE_DELAY: Duration = Duration::from_millis(180);
/// Motion's `easeOut` and `easeIn`.
const EASE_OUT: Ease = Ease(0.0, 0.0, 0.58, 1.0);
const EASE_IN: Ease = Ease(0.42, 0.0, 1.0, 1.0);

/// One field a page filters by: the model's spec, the icon its tile and pill show, and the
/// group (`section`) the root menu lists it in.
#[derive(Clone, Debug)]
pub struct FilterField {
    pub spec: FilterSpec,
    pub icon: Option<Icon>,
    pub section: Option<SharedString>,
    pub option_icons: std::collections::HashMap<String, Icon>,
}

impl FilterField {
    pub fn new(spec: FilterSpec, icon: Option<Icon>) -> Self {
        Self {
            spec,
            icon,
            section: None,
            option_icons: Default::default(),
        }
    }

    /// Per-value glyphs, as Electron FilterField options; absent values use the label initial.
    pub fn option_icons(mut self, icons: impl IntoIterator<Item = (String, Icon)>) -> Self {
        self.option_icons = icons.into_iter().collect();
        self
    }

    /// `section`: fields that share one are listed together, each group a padded list of its
    /// own under a hairline, in the order the groups first appear.
    pub fn section(mut self, section: impl Into<SharedString>) -> Self {
        self.section = Some(section.into());
        self
    }
}

/// The clauses changed, or a surface the bar draws opened or closed.
pub struct FiltersChanged;

/// A row of the menu's Display section (Group by, Sort by, Show): its values are radio
/// groups, one value checked in each, and picking one reports [`DisplayPick`] instead of
/// filtering.
#[derive(Clone, Debug)]
pub struct DisplayRow {
    pub id: String,
    pub label: String,
    pub icon: Icon,
    /// The radio groups, in order, with a hairline between two.
    pub groups: Vec<Vec<FilterOption>>,
    /// The value checked in each group.
    pub values: Vec<String>,
}

impl DisplayRow {
    pub fn new(id: impl Into<String>, label: impl Into<String>, icon: Icon) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon,
            groups: Vec::new(),
            values: Vec::new(),
        }
    }

    /// One more radio group, `value` checked in it.
    pub fn group(mut self, options: Vec<FilterOption>, value: impl Into<String>) -> Self {
        self.groups.push(options);
        self.values.push(value.into());
        self
    }

    /// The label of the first group's checked value, shown muted at the row's end.
    fn summary(&self) -> Option<String> {
        let value = self.values.first()?;
        self.groups
            .first()?
            .iter()
            .find(|option| &option.id == value)
            .map(|option| option.label.clone())
    }
}

/// A display row's pick, or its section's Reset to defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayPick {
    /// `row` now has `value` checked in the group that holds it.
    Value {
        row: String,
        value: String,
    },
    Reset,
}

/// The section the display rows' stand-in fields share, apart from any page's sections.
const DISPLAY_SECTION: &str = "\u{1}display";

/// One surface's presence: `popup-motion.ts`'s fade and slide.
struct Popup {
    open: bool,
    alpha: Tween,
    slide: Tween,
}

impl Popup {
    fn new() -> Self {
        Self {
            open: false,
            alpha: Tween::new(0.0),
            slide: Tween::new(0.0),
        }
    }

    fn set(&mut self, open: bool) {
        if self.open == open {
            return;
        }
        self.open = open;
        let fast = SpringTier::Fast;
        if open {
            self.alpha
                .animate_to(1.0, fast.duration(), Curve::Ease(EASE_OUT));
            self.slide.animate_to(1.0, fast.duration(), fast.curve());
        } else {
            self.alpha
                .animate_to(0.0, fast.exit_duration(), Curve::Ease(EASE_IN));
            self.slide
                .animate_to(0.0, fast.exit_duration(), Curve::Ease(EASE_IN));
        }
    }

    fn visible(&self) -> bool {
        self.open || self.alpha.is_animating() || self.alpha.value() > 0.001
    }

    fn animating(&self) -> bool {
        self.alpha.is_animating() || self.slide.is_animating()
    }

    /// How far the surface still sits toward its anchor.
    fn offset(&self) -> f32 {
        SLIDE * (1.0 - self.slide.value().clamp(0.0, 1.0))
    }
}

/// `FluidHoverHighlight` in a menu list: one fill that snaps onto the first row it lights,
/// slides between rows on the fast spring, and fades out on the fast exit.
struct Glide {
    index: Option<usize>,
    y: Tween,
    alpha: Tween,
}

impl Glide {
    fn new() -> Self {
        Self {
            index: None,
            y: Tween::new(0.0),
            alpha: Tween::new(0.0),
        }
    }

    fn to(&mut self, index: Option<usize>, pitch: f32) {
        self.glide_to(index, index.map_or(0.0, |index| index as f32 * pitch));
    }

    /// Glides to row `index`, whose top is `y`.
    fn glide_to(&mut self, index: Option<usize>, y: f32) {
        if self.index == index {
            return;
        }
        let fast = SpringTier::Fast;
        match index {
            Some(_) => {
                if self.alpha.value() < 0.01 {
                    self.y.snap(y);
                } else {
                    self.y.animate_to(y, fast.duration(), fast.curve());
                }
                self.alpha
                    .animate_to(1.0, fast.duration(), Curve::Ease(EASE_OUT));
            }
            None => self
                .alpha
                .animate_to(0.0, fast.exit_duration(), Curve::Ease(EASE_IN)),
        }
        self.index = index;
    }

    fn leave(&mut self, index: usize) {
        if self.index == Some(index) {
            self.to(None, 0.0);
        }
    }

    fn reset(&mut self) {
        self.index = None;
        self.alpha.snap(0.0);
    }

    fn animating(&self) -> bool {
        self.y.is_animating() || self.alpha.is_animating()
    }

    fn fill(&self, height: f32, color: gpui::Rgba, theme: &Theme) -> Option<AnyElement> {
        let alpha = self.alpha.value();
        (alpha > 0.001).then(|| {
            div()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .top(px(self.y.value()))
                .h(px(height))
                .rounded(px(theme.radius_item))
                .bg(fade(color, alpha))
                .into_any_element()
        })
    }
}

/// Where the anchors and surfaces sat in the last frame, in window coordinates.
#[derive(Default)]
struct Geometry {
    trigger: Option<Bounds<Pixels>>,
    add: Option<Bounds<Pixels>>,
    root: Option<Bounds<Pixels>>,
    sub: Option<Bounds<Pixels>>,
    values: Option<Bounds<Pixels>>,
    operator: Option<Bounds<Pixels>>,
    pills: HashMap<String, Bounds<Pixels>>,
    operator_segments: HashMap<String, Bounds<Pixels>>,
    value_segments: HashMap<String, Bounds<Pixels>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    /// The toolbar's icon button: `bottom-end`.
    Trigger,
    /// The bar's `+`: `bottom-start`.
    Add,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Surface {
    Root,
    Sub,
    Values,
    Operator,
}

pub struct FilterPopover {
    display: Option<Entity<crate::display_options::DisplayOptions>>,
    /// The Display section's rows; `fields` ends with a single-value stand-in for each.
    display_rows: Vec<DisplayRow>,
    /// How many of `fields` are the page's: the rest stand in for `display_rows`.
    host_fields: usize,
    id: SharedString,
    label: SharedString,
    shortcut: bool,
    fields: Vec<FilterField>,
    filters: Filters,
    root: Popup,
    anchor: Anchor,
    root_search: Entity<TextInput>,
    root_hover: Glide,
    root_selected: Glide,
    sub: Popup,
    /// The field whose values are open and its row in the root list; it stays while the
    /// panel fades out.
    sub_field: Option<(usize, usize)>,
    sub_search: Entity<TextInput>,
    /// The clause the open values edit, so further checks edit the same pill.
    session: Option<String>,
    timer: u64,
    values: Popup,
    values_clause: Option<String>,
    values_search: Entity<TextInput>,
    /// The values checked when the pill's panel opened, listed first.
    pinned: Vec<String>,
    operator: Popup,
    operator_clause: Option<String>,
    operator_hover: Glide,
    focus_next: Option<Surface>,
    geometry: Rc<RefCell<Geometry>>,
    /// The pointer's way to the open submenu: the field rows it crosses wait for it.
    aim: Rc<RefCell<MenuAim>>,
    /// The field row under the pointer. Moving from one row to the next may report the
    /// new row's enter before the old one's leave, and that leave must not undo the enter.
    hovered_row: Option<usize>,
    /// Draws the icon button; off for a control that shows only its `pills`.
    trigger: bool,
}

impl EventEmitter<FiltersChanged> for FilterPopover {}
impl EventEmitter<DisplayPick> for FilterPopover {}

impl FilterPopover {
    /// `label` is the trigger's name ("Run filters"); `shortcut` gives this control the F key.
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        shortcut: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let root_search = Self::search_input("Add filter…".into(), Surface::Root, cx);
        let sub_search = Self::search_input("Filter…".into(), Surface::Sub, cx);
        let values_search = Self::search_input("Filter…".into(), Surface::Values, cx);
        Self {
            id: id.into(),
            label: label.into(),
            shortcut,
            display: None,
            display_rows: Vec::new(),
            host_fields: 0,
            fields: Vec::new(),
            filters: Filters::default(),
            root: Popup::new(),
            anchor: Anchor::Trigger,
            root_search,
            root_hover: Glide::new(),
            root_selected: Glide::new(),
            sub: Popup::new(),
            sub_field: None,
            sub_search,
            session: None,
            timer: 0,
            values: Popup::new(),
            values_clause: None,
            values_search,
            pinned: Vec::new(),
            operator: Popup::new(),
            operator_clause: None,
            operator_hover: Glide::new(),
            focus_next: None,
            geometry: Rc::new(RefCell::new(Geometry::default())),
            aim: Rc::new(RefCell::new(MenuAim::default())),
            hovered_row: None,
            trigger: true,
        }
    }

    /// `FilterPopover.display`: the List's controls at the end of the root menu.
    pub fn set_display(
        &mut self,
        display: Option<Entity<crate::display_options::DisplayOptions>>,
        cx: &mut Context<Self>,
    ) {
        if display.is_none()
            && let Some(previous) = &self.display
        {
            previous.update(cx, |previous, cx| previous.close(cx));
        }
        self.display = display;
    }

    /// No icon button: the control draws only its panels, for `pills`, whose fields always
    /// hold a value. It takes no F key.
    pub fn without_trigger(mut self) -> Self {
        self.trigger = false;
        self.shortcut = false;
        self
    }

    /// A bare search whose Enter and Escape reach this control.
    fn search_input(
        placeholder: SharedString,
        surface: Surface,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let submit = cx.weak_entity();
        let cancel = cx.weak_entity();
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .bare()
                .placeholder(placeholder)
                .on_submit(move |_, window, cx| {
                    let _ = submit.update(cx, |this, cx| this.submit(surface, window, cx));
                })
                .on_cancel(move |_, cx| {
                    let _ = cancel.update(cx, |this, cx| this.escape(surface, cx));
                })
        });
        cx.observe(&input, move |this, _, cx| this.query_changed(surface, cx))
            .detach();
        input
    }

    pub fn filters(&self) -> &Filters {
        &self.filters
    }

    pub fn fields(&self) -> &[FilterField] {
        &self.fields[..self.host_fields]
    }

    /// The fields for the page's current data. Clauses whose field is gone stay, as the bar
    /// only draws the ones it knows.
    pub fn set_fields(&mut self, fields: Vec<FilterField>) {
        self.host_fields = fields.len();
        self.fields = fields;
        self.append_display_fields();
    }

    /// The Display section's rows, under the fields; an empty list drops the section.
    /// Subscribe to [`DisplayPick`] for changes and Reset; filter clauses stay untouched.
    pub fn set_display_rows(&mut self, rows: Vec<DisplayRow>, cx: &mut Context<Self>) {
        self.display_rows = rows;
        self.fields.truncate(self.host_fields);
        self.append_display_fields();
        cx.notify();
    }

    pub fn display_rows(&self) -> &[DisplayRow] {
        &self.display_rows
    }

    /// One single-value field per display row after the page's, so the rows share the
    /// fields' drawing, hover, and submenu.
    fn append_display_fields(&mut self) {
        let stand_ins = self.display_rows.iter().map(|row| FilterField {
            spec: FilterSpec::multi(
                format!("display:{}", row.id),
                row.label.clone(),
                row.groups.iter().flatten().cloned().collect(),
            )
            .single(),
            icon: Some(row.icon),
            section: Some(DISPLAY_SECTION.into()),
            option_icons: Default::default(),
        });
        self.fields.extend(stand_ins.collect::<Vec<_>>());
        if let Some((field, _)) = self.sub_field
            && field >= self.fields.len()
        {
            self.sub_field = None;
            self.sub.set(false);
        }
    }

    pub fn is_open(&self) -> bool {
        self.root.open || self.values.open || self.operator.open
    }

    /// The F shortcut: the root menu under the toolbar's trigger, when that trigger is drawn.
    pub fn open_from_shortcut(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.shortcut || self.geometry.borrow().trigger.is_none() {
            return false;
        }
        if !self.root.open {
            self.open_root(Anchor::Trigger, cx);
        }
        true
    }

    /// Closes every surface, as Escape on each would.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.close_values();
        self.close_operator();
        self.close_root(cx);
    }

    /// Adds a pill for `field` holding `values`, as picking them from the menu would.
    pub fn add_filter(&mut self, field: &str, values: &[String], cx: &mut Context<Self>) {
        let Some(index) = self.field_index(field) else {
            return;
        };
        let spec = self.fields[index].spec.clone();
        self.filters.add(&spec, values);
        self.changed(cx);
    }

    /// Replaces `field`'s pills with one holding `values` (none when empty), as a page does
    /// when another field's pick leaves this one's value out of place.
    pub fn set_filter(&mut self, field: &str, values: &[String], cx: &mut Context<Self>) {
        self.filters.clauses.retain(|clause| clause.field != field);
        if !values.is_empty()
            && let Some(index) = self.field_index(field)
        {
            let spec = self.fields[index].spec.clone();
            self.filters.add(&spec, values);
        }
        if self
            .values_clause
            .as_ref()
            .is_some_and(|clause| !self.filters.clauses.iter().any(|kept| &kept.id == clause))
        {
            self.close_values();
        }
        self.changed(cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.filters.clear();
        self.close_values();
        self.close_operator();
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(FiltersChanged);
        cx.notify();
    }

    fn open_root(&mut self, anchor: Anchor, cx: &mut Context<Self>) {
        self.close_values();
        self.close_operator();
        self.anchor = anchor;
        self.root.set(true);
        self.root_hover.reset();
        self.root_selected.reset();
        self.focus_next = Some(Surface::Root);
        self.root_search
            .update(cx, |input, cx| input.set_text("", cx));
        self.changed(cx);
    }

    fn toggle_root(&mut self, anchor: Anchor, cx: &mut Context<Self>) {
        if self.root.open && self.anchor == anchor {
            self.close_root(cx);
        } else {
            self.open_root(anchor, cx);
        }
    }

    /// `closeRoot`: the menu, its open values, the session, and the query.
    fn close_root(&mut self, cx: &mut Context<Self>) {
        if let Some(display) = &self.display {
            display.update(cx, |display, cx| display.close(cx));
        }
        self.timer += 1;
        self.aim.borrow_mut().reset();
        self.root.set(false);
        self.sub.set(false);
        self.session = None;
        self.root_hover.to(None, FIELD_ROW_H);
        self.root_search
            .update(cx, |input, cx| input.set_text("", cx));
        self.changed(cx);
    }

    fn close_values(&mut self) {
        self.values.set(false);
    }

    fn close_operator(&mut self) {
        self.operator.set(false);
    }

    fn query(&self, surface: Surface, cx: &App) -> String {
        let input = match surface {
            Surface::Root => &self.root_search,
            Surface::Sub => &self.sub_search,
            Surface::Values => &self.values_search,
            Surface::Operator => return String::new(),
        };
        input.read(cx).text().to_string()
    }

    fn query_changed(&mut self, surface: Surface, cx: &mut Context<Self>) {
        if surface == Surface::Root && !self.query(Surface::Root, cx).is_empty() {
            // `onInput`: typing closes the open values.
            self.timer += 1;
            self.sub.set(false);
            if let Some(display) = &self.display {
                display.update(cx, |display, cx| display.close(cx));
            }
        }
        cx.notify();
    }

    fn escape(&mut self, surface: Surface, cx: &mut Context<Self>) {
        match surface {
            Surface::Root | Surface::Sub => self.close_root(cx),
            Surface::Values => {
                self.close_values();
                self.changed(cx);
            }
            Surface::Operator => {
                self.close_operator();
                self.changed(cx);
            }
        }
    }

    /// Enter in a search: the root's first result, or the values' first option.
    fn submit(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        match surface {
            Surface::Root => {
                let query = self.query(Surface::Root, cx);
                let specs: Vec<&FilterSpec> = self.fields[..self.host_fields]
                    .iter()
                    .map(|field| &field.spec)
                    .collect();
                match search_rows(&specs, &query).first() {
                    Some(SearchRow::Field(field)) => self.open_field(*field, 0, true, cx),
                    Some(SearchRow::Value(field, option)) => {
                        let id = self.fields[*field].spec.options[*option].id.clone();
                        self.add_value(*field, &id, cx);
                    }
                    None => {}
                }
            }
            Surface::Sub => {
                let Some((field, _)) = self.sub_field else {
                    return;
                };
                if self.display_row(field).is_some() {
                    return;
                }
                let query = self.query(Surface::Sub, cx);
                let first = option_sections(&self.fields[field].spec, &query, &[], false)
                    .into_iter()
                    .flatten()
                    .next()
                    .map(|option| option.id.clone());
                if let Some(id) = first {
                    self.select_in_submenu(field, &id, cx);
                }
            }
            Surface::Values => {
                let Some((field, clause)) = self.values_target() else {
                    return;
                };
                let query = self.query(Surface::Values, cx);
                let first = option_sections(&self.fields[field].spec, &query, &self.pinned, true)
                    .into_iter()
                    .flatten()
                    .next()
                    .map(|option| option.id.clone());
                if let Some(id) = first {
                    self.filters.set_values(&clause, vec![id]);
                    self.close_values();
                    self.changed(cx);
                }
            }
            Surface::Operator => {}
        }
        let _ = window;
    }

    fn open_field(&mut self, field: usize, row: usize, focus: bool, cx: &mut Context<Self>) {
        self.timer += 1;
        if self.sub_field.map(|(open, _)| open) != Some(field) || !self.sub.open {
            self.session = None;
            self.sub_search
                .update(cx, |input, cx| input.set_text("", cx));
        }
        self.sub_field = Some((field, row));
        self.sub.set(true);
        // A display row's values have no search to focus.
        if focus && self.display_row(field).is_none() {
            self.focus_next = Some(Surface::Sub);
        }
        cx.notify();
    }

    /// Opens `open`'s submenu, or closes the open one, once the pointer has rested on it:
    /// a field row's hover, or leaving the rows.
    fn schedule(&mut self, open: Option<(usize, usize)>, cx: &mut Context<Self>) {
        let delay = if open.is_some() {
            OPEN_DELAY
        } else {
            CLOSE_DELAY
        };
        self.schedule_after(open, delay, cx);
    }

    fn schedule_after(
        &mut self,
        open: Option<(usize, usize)>,
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        self.timer += 1;
        let timer = self.timer;
        let moves = self.aim.borrow().moves();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.timer != timer || !this.root.open {
                    return;
                }
                this.settle_hover(open, moves, cx);
            });
        })
        .detach();
    }

    /// A hover's timer has run out: while the pointer is still on its way to the open
    /// submenu (it moved since, toward it), the rows it crossed wait and look again; a
    /// pointer that rests or turns away gets the row it is on, or the submenu closes.
    fn settle_hover(&mut self, open: Option<(usize, usize)>, moves: u64, cx: &mut Context<Self>) {
        let leaves_the_submenu =
            self.sub.open && open.map(|(field, _)| field) != self.shown_field();
        let on_its_way = {
            let aim = self.aim.borrow();
            aim.moves() != moves && aim.aiming()
        };
        if leaves_the_submenu && on_its_way {
            self.schedule_after(open, AIM_DELAY, cx);
            return;
        }
        match open {
            Some((field, row)) => self.open_field(field, row, false, cx),
            None => {
                self.sub.set(false);
                cx.notify();
            }
        }
    }

    /// How many section breaks the root menu draws above row `row`: none while it searches,
    /// as its matches are one list.
    fn breaks_before(&self, row: usize, cx: &App) -> usize {
        if !self.query(Surface::Root, cx).trim().is_empty() {
            return 0;
        }
        self.fields
            .iter()
            .take(row + 1)
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| pair[0].section != pair[1].section)
            .count()
    }

    /// The top of the root menu's row `row` inside its list.
    fn root_row_y(&self, row: usize, cx: &App) -> f32 {
        row as f32 * FIELD_ROW_H + self.breaks_before(row, cx) as f32 * SECTION_GAP
    }

    /// The field whose submenu is open.
    fn shown_field(&self) -> Option<usize> {
        self.sub
            .open
            .then_some(self.sub_field.map(|(field, _)| field))
            .flatten()
    }

    fn hover_field(&mut self, field: usize, row: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered_row = Some(row);
            let y = self.root_row_y(row, cx);
            self.root_hover.glide_to(Some(row), y);
            // A row crossed on the way to another field's submenu waits longer, and then
            // only takes over if the pointer has come to rest on it.
            let crossing =
                self.shown_field().is_some_and(|open| open != field) && self.aim.borrow().aiming();
            if crossing {
                self.schedule_after(Some((field, row)), AIM_DELAY, cx);
            } else {
                self.schedule(Some((field, row)), cx);
            }
        } else {
            self.root_hover.leave(row);
            // Only the row the pointer is on: a leave reported after the next row's enter
            // keeps that row's open.
            if self.hovered_row == Some(row) {
                self.hovered_row = None;
                self.schedule(None, cx);
            }
        }
        cx.notify();
    }

    fn hover_row(&mut self, row: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            let y = self.root_row_y(row, cx);
            self.root_hover.glide_to(Some(row), y);
        } else {
            self.root_hover.leave(row);
        }
        cx.notify();
    }

    fn hover_sub(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            // `clearTimers`: the pointer reached the values.
            self.timer += 1;
        } else if self.sub.open {
            self.schedule(None, cx);
        }
    }

    /// The clause the submenu edits: its session clause, or the field's only pill.
    fn edited_clause(&self, field: usize) -> Option<String> {
        let spec = &self.fields[field].spec;
        self.session
            .as_ref()
            .filter(|id| self.filters.clause(id).is_some())
            .cloned()
            .or_else(|| {
                self.filters
                    .single_clause(spec)
                    .map(|clause| clause.id.clone())
            })
    }

    /// `addValue`: a root shortcut adds just this value and closes.
    fn add_value(&mut self, field: usize, value: &str, cx: &mut Context<Self>) {
        let spec = self.fields[field].spec.clone();
        match self
            .filters
            .single_clause(&spec)
            .map(|clause| clause.id.clone())
        {
            Some(existing) => self.filters.set_values(&existing, vec![value.to_string()]),
            None => {
                self.filters.add(&spec, &[value.to_string()]);
            }
        }
        self.close_root(cx);
    }

    /// A label click in the submenu: only this value, then close.
    fn select_in_submenu(&mut self, field: usize, value: &str, cx: &mut Context<Self>) {
        if self.display_row(field).is_some() {
            self.pick_display(field, value, cx);
            return;
        }
        let spec = self.fields[field].spec.clone();
        match self.edited_clause(field) {
            Some(clause) => self.filters.set_values(&clause, vec![value.to_string()]),
            None => {
                self.filters.add(&spec, &[value.to_string()]);
            }
        }
        self.close_root(cx);
    }

    /// A checkbox in the submenu: edit the session's pill and stay open.
    fn toggle_in_submenu(
        &mut self,
        field: usize,
        value: &str,
        checked: bool,
        cx: &mut Context<Self>,
    ) {
        let spec = self.fields[field].spec.clone();
        match self.edited_clause(field) {
            Some(clause) => {
                self.session = Some(clause.clone());
                self.filters.toggle(&clause, &spec, value, checked);
            }
            None if checked => {
                let id = self.filters.add(&spec, &[value.to_string()]);
                self.session = Some(id);
            }
            None => return,
        }
        self.changed(cx);
    }

    fn field_index(&self, field: &str) -> Option<usize> {
        self.fields[..self.host_fields]
            .iter()
            .position(|item| item.spec.id == field)
    }

    /// The display row field `field` stands in for.
    fn display_row(&self, field: usize) -> Option<&DisplayRow> {
        field
            .checked_sub(self.host_fields)
            .and_then(|index| self.display_rows.get(index))
    }

    /// A display row's value: checked in its group, reported, and the menu stays open.
    fn pick_display(&mut self, field: usize, value: &str, cx: &mut Context<Self>) {
        let Some(index) = field.checked_sub(self.host_fields) else {
            return;
        };
        let Some(row) = self.display_rows.get_mut(index) else {
            return;
        };
        let Some(group) = row
            .groups
            .iter()
            .position(|options| options.iter().any(|option| option.id == value))
        else {
            return;
        };
        if row.values[group] == value {
            return;
        }
        row.values[group] = value.to_string();
        let pick = DisplayPick::Value {
            row: row.id.clone(),
            value: value.to_string(),
        };
        cx.emit(pick);
        cx.notify();
    }

    fn reset_display(&mut self, cx: &mut Context<Self>) {
        self.timer += 1;
        self.sub.set(false);
        cx.emit(DisplayPick::Reset);
        cx.notify();
    }

    /// The field and clause of the open pill's values, while the clause still exists.
    fn values_target(&self) -> Option<(usize, String)> {
        let id = self.values_clause.as_ref()?;
        let clause = self.filters.clause(id)?;
        Some((self.field_index(&clause.field)?, id.clone()))
    }

    fn toggle_values(&mut self, clause: &str, cx: &mut Context<Self>) {
        if self.values.open && self.values_clause.as_deref() == Some(clause) {
            self.close_values();
        } else {
            self.close_root(cx);
            self.close_operator();
            self.pinned = self
                .filters
                .clause(clause)
                .map(|clause| clause.values.clone())
                .unwrap_or_default();
            self.values_clause = Some(clause.to_string());
            // The pill's search names its field.
            let label = self
                .values_target()
                .map(|(field, _)| SharedString::from(self.fields[field].spec.label.clone()))
                .unwrap_or_else(|| "Filter…".into());
            self.values_search = Self::search_input(label, Surface::Values, cx);
            self.values.set(true);
            self.focus_next = Some(Surface::Values);
        }
        self.changed(cx);
    }

    fn toggle_operator(&mut self, clause: &str, cx: &mut Context<Self>) {
        if self.operator.open && self.operator_clause.as_deref() == Some(clause) {
            self.close_operator();
        } else {
            self.close_root(cx);
            self.close_values();
            self.operator_clause = Some(clause.to_string());
            self.operator_hover.reset();
            self.operator.set(true);
        }
        self.changed(cx);
    }

    fn remove(&mut self, clause: &str, cx: &mut Context<Self>) {
        self.filters.remove(clause);
        if self.values_clause.as_deref() == Some(clause) {
            self.close_values();
        }
        if self.operator_clause.as_deref() == Some(clause) {
            self.close_operator();
        }
        self.changed(cx);
    }

    /// A press outside a surface closes it, unless it lands on its anchor or a surface that
    /// belongs with it (the root and its values hold each other open).
    fn press_outside(&mut self, surface: Surface, position: Point<Pixels>, cx: &mut Context<Self>) {
        let inside = |bounds: Option<Bounds<Pixels>>| bounds.is_some_and(|b| b.contains(&position));
        let keep = {
            let geometry = self.geometry.borrow();
            match surface {
                Surface::Root | Surface::Sub => {
                    inside(geometry.root)
                        || (self.sub.open && inside(geometry.sub))
                        || inside(geometry.trigger)
                        || inside(geometry.add)
                }
                Surface::Values => {
                    inside(geometry.values)
                        || self
                            .values_clause
                            .as_ref()
                            .is_some_and(|id| inside(geometry.value_segments.get(id).copied()))
                }
                Surface::Operator => {
                    inside(geometry.operator)
                        || self
                            .operator_clause
                            .as_ref()
                            .is_some_and(|id| inside(geometry.operator_segments.get(id).copied()))
                }
            }
        };
        if keep
            || self
                .display
                .as_ref()
                .is_some_and(|display| display.read(cx).contains_menu(position, cx))
        {
            return;
        }
        match surface {
            Surface::Root | Surface::Sub if self.root.open => self.close_root(cx),
            Surface::Values if self.values.open => {
                self.close_values();
                self.changed(cx);
            }
            Surface::Operator if self.operator.open => {
                self.close_operator();
                self.changed(cx);
            }
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.root.animating()
            || self.sub.animating()
            || self.values.animating()
            || self.operator.animating()
            || self.root_hover.animating()
            || self.root_selected.animating()
            || self.operator_hover.animating()
    }
}

/// Records an element's window bounds into the shared geometry.
fn probe(
    geometry: &Rc<RefCell<Geometry>>,
    slot: impl Fn(&mut Geometry, Bounds<Pixels>) + 'static,
) -> impl IntoElement {
    let geometry = geometry.clone();
    canvas(
        move |bounds, _, _| slot(&mut geometry.borrow_mut(), bounds),
        |_, _, _, _| {},
    )
    .absolute()
    .top(px(0.0))
    .left(px(0.0))
    .size_full()
}

/// `.pw-filter-popover-kbd`: 1px 5px inside a 1px hairline, radius 4, 10px muted.
fn key_chip(label: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(5.0))
        .py(px(1.0))
        .border_1()
        .border_color(theme.color_border_subtle)
        .rounded(px(4.0))
        .text_size(px(10.0))
        .line_height(px(14.0))
        .text_color(theme.color_text_muted)
        .child(label)
}

/// A search header: `px-3 py-2.5` over the bottom hairline.
fn search_header(
    input: &Entity<TextInput>,
    key: Option<&'static str>,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(9.75))
        .px(px(SEARCH_PAD_X))
        .py(px(SEARCH_PAD_Y))
        .border_b_1()
        .border_color(theme.color_border_subtle)
        .child(div().flex_1().min_w(px(0.0)).child(input.clone()))
        .children(key.map(|key| key_chip(key, theme)))
}

/// A list's empty line: `px-2 py-3`, centered, 12px muted.
fn empty_line(text: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(6.5))
        .py(px(9.75))
        .text_center()
        .text_size(px(12.0))
        .line_height(px(18.0))
        .text_color(theme.color_text_muted)
        .child(text)
}

/// The floating surface every panel shares (`surface-panel-float`): opaque, radius 16, the
/// float drop and the quiet edge. Call after its children, so the edge paints on top.
fn surface_panel(element: gpui::Stateful<gpui::Div>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    material::floating_panel(
        element.bg(theme.color_surface_subtle),
        theme.radius_menu,
        theme,
    )
}

impl FilterPopover {
    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(surface) = self.focus_next.take() else {
            return;
        };
        let input = match surface {
            Surface::Root => &self.root_search,
            Surface::Sub => &self.sub_search,
            Surface::Values => &self.values_search,
            Surface::Operator => return,
        };
        input.read(cx).focus_handle(cx).focus(window);
    }

    /// One root row: an `OptionTile`, its text, and the chevron of a field.
    #[allow(clippy::too_many_arguments)]
    fn menu_row(
        &self,
        key: String,
        row: usize,
        tile: IconTile,
        text: AnyElement,
        chevron: bool,
        selected: bool,
        on_hover: ValueHandler<bool>,
        on_click: Handler,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *Theme::global(cx);
        let id = SharedString::from(format!("{}-{key}", self.id));
        let pointer = use_pointer_timed(id.clone(), PointerTiming::item(&theme), window, cx);
        let hover = pointer.read(cx).hover_color();
        let ink = if selected {
            theme.color_text_primary
        } else {
            mix(theme.color_text_secondary, theme.color_text_primary, hover)
        };
        let element = div()
            .id(id.clone())
            // Tests find a row by its id (a no-op outside gpui's test support).
            .debug_selector({
                let id = id.clone();
                move || id.to_string()
            })
            .relative()
            .h(px(FIELD_ROW_H))
            .px(px(FIELD_ROW_PAD_X))
            .flex()
            .items_center()
            .gap(px(FIELD_ROW_GAP))
            .rounded(px(theme.radius_item))
            .cursor_pointer()
            .text_size(px(13.0))
            .line_height(px(19.5))
            .text_color(ink)
            .child(tile)
            .child(div().flex_1().min_w(px(0.0)).child(text))
            .when(chevron, |element| {
                element.child(icon_colored(
                    Icon::ChevronRight,
                    14.0,
                    theme.color_text_muted,
                ))
            })
            .on_click(move |_, window, cx| on_click(window, cx));
        let _ = row;
        track_with_hover(element, &pointer, true, Some(on_hover)).into_any_element()
    }

    fn root_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.root.visible() {
            return None;
        }
        let theme = *Theme::global(cx);
        let anchor = {
            let geometry = self.geometry.borrow();
            match self.anchor {
                Anchor::Trigger => geometry.trigger,
                Anchor::Add => geometry.add,
            }
        }?;
        let (corner, position) = match self.anchor {
            Anchor::Trigger => (
                Corner::TopRight,
                point(anchor.right(), anchor.bottom() + px(GUTTER)),
            ),
            Anchor::Add => (
                Corner::TopLeft,
                point(anchor.left(), anchor.bottom() + px(GUTTER)),
            ),
        };
        let entity = cx.entity();
        let query = self.query(Surface::Root, cx);
        let specs: Vec<&FilterSpec> = self.fields[..self.host_fields]
            .iter()
            .map(|field| &field.spec)
            .collect();
        let open_field = self
            .sub_field
            .filter(|_| self.sub.open)
            .map(|(field, _)| field);

        // Each row: (field, option) and whether it is a field row.
        let rows: Vec<SearchRow> = if query.trim().is_empty() {
            (0..self.fields.len()).map(SearchRow::Field).collect()
        } else {
            search_rows(&specs, &query)
        };
        let searching = !query.trim().is_empty();
        let root_scroll = window
            .use_keyed_state(
                gpui::ElementId::Name(format!("{}-root-list-scroll", self.id).into()),
                cx,
                |_, _| gpui::ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        let selected_row = rows.iter().enumerate().find_map(|(index, row)| match row {
            SearchRow::Field(field) if Some(*field) == open_field => Some(index),
            SearchRow::Value(..) if index == 0 => Some(index),
            _ => None,
        });
        let selected_y = selected_row.map_or(0.0, |row| self.root_row_y(row, cx));
        self.root_selected.glide_to(selected_row, selected_y);

        let mut list = div().relative().flex().flex_col();
        if let Some(fill) = self
            .root_hover
            .fill(FIELD_ROW_H, theme.color_surface_hover, &theme)
        {
            list = list.child(fill);
        }
        if let Some(fill) =
            self.root_selected
                .fill(FIELD_ROW_H, theme.color_surface_selected, &theme)
        {
            list = list.child(fill);
        }
        for (index, row) in rows.iter().enumerate() {
            // `fieldSections`: a hairline across the menu between two groups of fields.
            if !searching
                && index > 0
                && self.fields[index].section != self.fields[index - 1].section
            {
                list = list.child(
                    div()
                        .h(px(SECTION_GAP))
                        .mx(px(-LIST_PAD))
                        .flex()
                        .items_center()
                        .child(div().w_full().h(px(1.0)).bg(theme.color_border_subtle)),
                );
            }
            let element = match *row {
                SearchRow::Field(field) => {
                    let spec = &self.fields[field].spec;
                    let tile = IconTile::option(self.fields[field].icon, &spec.label);
                    let hover_entity = entity.clone();
                    let click_entity = entity.clone();
                    let label = ellipsis(SharedString::from(spec.label.clone()));
                    let text = match self.display_row(field).and_then(DisplayRow::summary) {
                        // A display row: its label, then its value muted at the end.
                        Some(value) => div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_none().child(label))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .justify_end()
                                    .text_size(px(12.0))
                                    .text_color(theme.color_text_muted)
                                    .child(ellipsis(SharedString::from(value))),
                            )
                            .into_any_element(),
                        None => label.into_any_element(),
                    };
                    self.menu_row(
                        self.display_row(field).map_or_else(
                            || format!("field-{field}"),
                            |row| format!("display-{}", row.id),
                        ),
                        index,
                        tile,
                        text,
                        true,
                        Some(field) == open_field,
                        Rc::new(move |hovered, _, cx| {
                            hover_entity
                                .update(cx, |this, cx| this.hover_field(field, index, hovered, cx));
                        }),
                        Rc::new(move |_, cx| {
                            click_entity
                                .update(cx, |this, cx| this.open_field(field, index, true, cx));
                        }),
                        window,
                        cx,
                    )
                }
                SearchRow::Value(field, option) => {
                    let spec = &self.fields[field].spec;
                    let item = &spec.options[option];
                    let tile = IconTile::option(
                        self.fields[field]
                            .option_icons
                            .get(&item.id)
                            .copied()
                            .or(self.fields[field].icon),
                        &item.label,
                    );
                    let text = div()
                        .flex()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.color_text_muted)
                                .child(SharedString::from(format!("{} › ", spec.label))),
                        )
                        .child(
                            div()
                                .min_w(px(0.0))
                                .child(ellipsis(SharedString::from(item.label.clone()))),
                        )
                        .into_any_element();
                    let value = item.id.clone();
                    let hover_entity = entity.clone();
                    let click_entity = entity.clone();
                    self.menu_row(
                        format!("value-{field}-{option}"),
                        index,
                        tile,
                        text,
                        false,
                        index == 0,
                        Rc::new(move |hovered, _, cx| {
                            hover_entity.update(cx, |this, cx| this.hover_row(index, hovered, cx));
                        }),
                        Rc::new(move |_, cx| {
                            click_entity.update(cx, |this, cx| this.add_value(field, &value, cx));
                        }),
                        window,
                        cx,
                    )
                }
            };
            list = list.child(element);
        }
        if !searching && !self.display_rows.is_empty() {
            let index = rows.len();
            let hover_entity = entity.clone();
            let click_entity = entity.clone();
            list = list.child(self.menu_row(
                "display-reset".into(),
                index,
                IconTile::option(Some(Icon::RefreshCw), "Reset to defaults"),
                ellipsis(SharedString::from("Reset to defaults")).into_any_element(),
                false,
                false,
                Rc::new(move |hovered, _, cx| {
                    hover_entity.update(cx, |this, cx| {
                        this.hover_row(index, hovered, cx);
                        // Leaving the rows above for this one closes their values.
                        if hovered && this.sub.open {
                            this.schedule(None, cx);
                        }
                    });
                }),
                Rc::new(move |_, cx| {
                    click_entity.update(cx, |this, cx| this.reset_display(cx));
                }),
                window,
                cx,
            ));
        }
        let body = if rows.is_empty() {
            empty_line(
                if searching {
                    "No filters found."
                } else {
                    "No filters available."
                },
                &theme,
            )
            .into_any_element()
        } else {
            div().p(px(LIST_PAD)).child(list).into_any_element()
        };
        let alpha = self.root.alpha.value().clamp(0.0, 1.0);
        let offset = self.root.offset();
        let geometry = self.geometry.clone();
        let viewport = f32::from(window.viewport_size().height);
        let panel = surface_panel(
            div()
                .id(SharedString::from(format!("{}-root", self.id)))
                .relative()
                .top(px(-offset))
                .w(px(if self.display.is_some() {
                    320.0
                } else {
                    ROOT_W
                }))
                .max_h(px((viewport - PANEL_INSET_Y).max(120.0)))
                .flex()
                .flex_col()
                .occlude()
                .opacity(alpha)
                .text_color(theme.color_text_primary)
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.press_outside(Surface::Root, event.position, cx)
                }))
                .child(search_header(
                    &self.root_search,
                    self.shortcut.then_some("F"),
                    &theme,
                ))
                .child(
                    crate::patterns::scroll_fade::fade_scroll(
                        SharedString::from(format!("{}-root-list", self.id)),
                        &root_scroll,
                        theme.color_surface_subtle,
                    )
                    .column(|c| c.min_h(px(0.0)))
                    .child(body)
                    .when(!searching, |body| {
                        body.children(self.display.as_ref().map(|display| {
                            div()
                                .border_t_1()
                                .border_color(theme.color_border_subtle)
                                .child(
                                    div()
                                        .px(px(14.0))
                                        .pt(px(10.0))
                                        .text_size(px(11.0))
                                        .text_color(theme.color_text_muted)
                                        .child("Display"),
                                )
                                .child(display.clone())
                        }))
                    }),
                )
                .child(probe(&geometry, |geometry, bounds| {
                    geometry.root = Some(bounds)
                })),
            &theme,
        );
        Some(
            deferred(
                anchored()
                    .position(position)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(WINDOW_MARGIN))
                    .child(panel),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }

    /// `FilterOptionsPanel` for the submenu or a pill's values.
    #[allow(clippy::too_many_arguments)]
    fn options_panel(
        &self,
        surface: Surface,
        field: usize,
        values: &[String],
        checked_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = *Theme::global(cx);
        let entity = cx.entity();
        let search = match surface {
            Surface::Sub => &self.sub_search,
            _ => &self.values_search,
        };
        let display = self.display_row(field);
        let query = if display.is_some() {
            String::new()
        } else {
            self.query(surface, cx)
        };
        let spec = &self.fields[field].spec;
        let multi = spec.kind == FilterKind::Multi;
        let pinned: &[String] = if checked_first { &self.pinned } else { &[] };
        let sections = match display {
            Some(row) => row
                .groups
                .iter()
                .map(|group| group.iter().collect())
                .collect(),
            None => option_sections(spec, &query, pinned, checked_first),
        };
        let first = sections
            .first()
            .and_then(|section| section.first())
            .map(|option| option.id.clone());
        let mut list = div().p(px(LIST_PAD)).flex().flex_col();
        if sections.iter().all(|section| section.is_empty()) {
            list = div().child(empty_line("No matches.", &theme));
        }
        for (section_index, section) in sections.iter().enumerate() {
            if section_index > 0 {
                list = list.child(div().my(px(3.25)).h(px(1.0)).bg(theme.color_border_subtle));
            }
            for option in section {
                let checked = values.contains(&option.id);
                let active = !query.trim().is_empty() && first.as_deref() == Some(&option.id);
                let id = SharedString::from(format!(
                    "{}-{surface:?}-{}-{}",
                    self.id, spec.id, option.id
                ));
                let pointer =
                    use_pointer_timed(id.clone(), PointerTiming::item(&theme), window, cx);
                let (hover, hover_color) = {
                    let state = pointer.read(cx);
                    (state.hover(), state.hover_color())
                };
                let fill = if active { 1.0 } else { hover };
                let ink = if checked || active {
                    theme.color_text_primary
                } else {
                    mix(
                        theme.color_text_secondary,
                        theme.color_text_primary,
                        hover_color,
                    )
                };
                let value = option.id.clone();
                let mut row = div()
                    .id(id.clone())
                    .relative()
                    .h(px(OPTION_ROW_H))
                    .flex()
                    .items_center()
                    .rounded(px(theme.radius_item))
                    .bg(fade(theme.color_surface_hover, fill))
                    .text_color(ink);
                if multi {
                    let toggle_entity = entity.clone();
                    let toggle_value = value.clone();
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("{id}-check")))
                            .flex_none()
                            .pl(px(8.0))
                            .pr(px(2.0))
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                let value = toggle_value.clone();
                                toggle_entity.update(cx, |this, cx| {
                                    this.toggle_option(surface, field, &value, !checked, cx)
                                });
                            })
                            .child(checkbox_mark(checked, 14.0, &theme)),
                    );
                }
                let select_entity = entity.clone();
                let body_id = SharedString::from(format!("{id}-body"));
                let body = div()
                    .id(body_id.clone())
                    .debug_selector({
                        let body_id = body_id.clone();
                        move || body_id.to_string()
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .rounded(px(theme.radius_item))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    // A field of several values toggles the row's checkbox and stays open, as
                    // gpui-kit's multiple `Select` does; one of a single value picks and closes.
                    .on_click(move |_, _, cx| {
                        let value = value.clone();
                        select_entity.update(cx, |this, cx| {
                            if multi {
                                this.toggle_option(surface, field, &value, !checked, cx)
                            } else {
                                this.select_option(surface, field, &value, cx)
                            }
                        });
                    })
                    .when(!multi, |body| body.child(radio_mark(checked, 16.0, &theme)))
                    .child(IconTile::option(
                        self.fields[field].option_icons.get(&option.id).copied(),
                        &option.label,
                    ))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .when(!multi, |label| label.flex_1())
                            .child(ellipsis(SharedString::from(option.label.clone()))),
                    )
                    .children(option.trailing.clone().map(|trailing| {
                        div()
                            .flex_none()
                            .when(multi, |trailing| trailing.flex_1())
                            .text_size(px(11.0))
                            .text_color(theme.color_text_muted)
                            .child(SharedString::from(trailing))
                    }));
                row = row.child(body);
                list = list.child(track(row, &pointer, true));
            }
        }
        let viewport = f32::from(window.viewport_size().height);
        let list_scroll = window
            .use_keyed_state(
                gpui::ElementId::Name(format!("{}-{surface:?}-list-scroll", self.id).into()),
                cx,
                |_, _| gpui::ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        div()
            .relative()
            .w(px(PANEL_W))
            .max_h(px((viewport - PANEL_INSET_Y).max(120.0)))
            .flex()
            .flex_col()
            .occlude()
            .text_color(theme.color_text_primary)
            .when(display.is_none(), |panel| {
                panel.child(search_header(search, None, &theme))
            })
            .child(
                crate::patterns::scroll_fade::fade_scroll(
                    SharedString::from(format!("{}-{surface:?}-list", self.id)),
                    &list_scroll,
                    theme.color_surface_subtle,
                )
                .column(|c| c.min_h(px(0.0)))
                .child(list),
            )
    }

    fn toggle_option(
        &mut self,
        surface: Surface,
        field: usize,
        value: &str,
        checked: bool,
        cx: &mut Context<Self>,
    ) {
        match surface {
            Surface::Sub => self.toggle_in_submenu(field, value, checked, cx),
            _ => {
                let Some((field, clause)) = self.values_target() else {
                    return;
                };
                let spec = self.fields[field].spec.clone();
                self.filters.toggle(&clause, &spec, value, checked);
                if self.filters.clause(&clause).is_none() {
                    self.close_values();
                }
                self.changed(cx);
            }
        }
    }

    fn select_option(
        &mut self,
        surface: Surface,
        field: usize,
        value: &str,
        cx: &mut Context<Self>,
    ) {
        match surface {
            Surface::Sub => self.select_in_submenu(field, value, cx),
            _ => {
                let Some((_, clause)) = self.values_target() else {
                    return;
                };
                self.filters.set_values(&clause, vec![value.to_string()]);
                self.close_values();
                self.changed(cx);
            }
        }
    }

    fn sub_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.sub.visible() || !self.root.visible() {
            return None;
        }
        let (field, row) = self.sub_field?;
        if field >= self.fields.len() {
            return None;
        }
        let theme = *Theme::global(cx);
        let root = self.geometry.borrow().root?;
        let row_top = f32::from(root.top()) + HEADER_H + LIST_PAD + self.root_row_y(row, cx);
        let row_left = f32::from(root.left()) + LIST_PAD;
        let row_right = f32::from(root.right()) - LIST_PAD;
        let viewport = f32::from(window.viewport_size().width);
        let right = row_right + SUB_GUTTER;
        // `right-start`, flipped to `left-start` when the window has no room.
        let (x, toward) = if right + PANEL_W <= viewport - WINDOW_MARGIN {
            (right, -1.0)
        } else {
            (row_left - SUB_GUTTER - PANEL_W, 1.0)
        };
        let values = match self.display_row(field) {
            Some(row) => row.values.clone(),
            None => self
                .edited_clause(field)
                .and_then(|id| self.filters.clause(&id).map(|clause| clause.values.clone()))
                .unwrap_or_default(),
        };
        let alpha = self.sub.alpha.value().clamp(0.0, 1.0);
        let offset = self.sub.offset() * toward;
        let geometry = self.geometry.clone();
        let entity = cx.entity();
        let panel = surface_panel(
            self.options_panel(Surface::Sub, field, &values, false, window, cx)
                .id(SharedString::from(format!("{}-sub", self.id)))
                .left(px(offset))
                .opacity(alpha)
                .on_hover(move |hovered, _, cx| {
                    entity.update(cx, |this, cx| this.hover_sub(*hovered, cx));
                })
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.press_outside(Surface::Sub, event.position, cx)
                }))
                .child(probe(&geometry, |geometry, bounds| {
                    geometry.sub = Some(bounds)
                })),
            &theme,
        );
        Some(
            deferred(
                anchored()
                    .position(point(px(x), px(row_top)))
                    .anchor(Corner::TopLeft)
                    .snap_to_window_with_margin(px(WINDOW_MARGIN))
                    .child(panel),
            )
            .with_priority(7)
            .into_any_element(),
        )
    }

    fn values_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.values.visible() {
            return None;
        }
        let (field, clause) = self.values_target()?;
        let pill = self.geometry.borrow().pills.get(&clause).copied()?;
        let theme = *Theme::global(cx);
        let values = self
            .filters
            .clause(&clause)
            .map(|clause| clause.values.clone())
            .unwrap_or_default();
        let alpha = self.values.alpha.value().clamp(0.0, 1.0);
        let offset = self.values.offset();
        let geometry = self.geometry.clone();
        let panel = surface_panel(
            self.options_panel(Surface::Values, field, &values, true, window, cx)
                .id(SharedString::from(format!("{}-values", self.id)))
                .top(px(-offset))
                .opacity(alpha)
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.press_outside(Surface::Values, event.position, cx)
                }))
                .child(probe(&geometry, |geometry, bounds| {
                    geometry.values = Some(bounds)
                })),
            &theme,
        );
        Some(
            deferred(
                anchored()
                    .position(point(pill.left(), pill.bottom() + px(GUTTER)))
                    .anchor(Corner::TopLeft)
                    .snap_to_window_with_margin(px(WINDOW_MARGIN))
                    .child(panel),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }

    fn operator_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.operator.visible() {
            return None;
        }
        let id = self.operator_clause.clone()?;
        let clause = self.filters.clause(&id)?.clone();
        let field = self.field_index(&clause.field)?;
        let segment = self.geometry.borrow().operator_segments.get(&id).copied()?;
        let theme = *Theme::global(cx);
        let entity = cx.entity();
        let spec = &self.fields[field].spec;
        let choices = operators(spec, clause.values.len());
        let selected = choices
            .iter()
            .position(|operator| operator.id == clause.operator);
        let pitch = MENU_ROW_H + MENU_ROW_GAP;
        let mut list = div().relative().flex().flex_col().gap(px(MENU_ROW_GAP));
        if let Some(fill) = self
            .operator_hover
            .fill(MENU_ROW_H, theme.color_surface_hover, &theme)
        {
            list = list.child(fill);
        }
        if let Some(index) = selected {
            list = list.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .top(px(index as f32 * pitch))
                    .h(px(MENU_ROW_H))
                    .rounded(px(theme.radius_item))
                    .bg(theme.color_surface_selected),
            );
        }
        for (index, operator) in choices.iter().enumerate() {
            let row_id = SharedString::from(format!("{}-operator-{index}", self.id));
            let pointer =
                use_pointer_timed(row_id.clone(), PointerTiming::item(&theme), window, cx);
            let hover_color = pointer.read(cx).hover_color();
            let ink = if Some(index) == selected {
                theme.color_text_primary
            } else {
                mix(
                    theme.color_text_secondary,
                    theme.color_text_primary,
                    hover_color,
                )
            };
            let hover_entity = entity.clone();
            let pick_entity = entity.clone();
            let clause_id = id.clone();
            let operator_id = operator.id;
            let row = div()
                .id(row_id)
                .relative()
                .h(px(MENU_ROW_H))
                .px(px(8.125))
                .flex()
                .items_center()
                .gap(px(6.5))
                .rounded(px(theme.radius_item))
                .cursor_pointer()
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(ink)
                .child(operator.label)
                .on_click(move |_, _, cx| {
                    pick_entity.update(cx, |this, cx| {
                        this.filters.set_operator(&clause_id, operator_id);
                        this.close_operator();
                        this.changed(cx);
                    });
                });
            list = list.child(track_with_hover(
                row,
                &pointer,
                true,
                Some(Rc::new(move |hovered, _, cx| {
                    hover_entity.update(cx, |this, cx| {
                        if hovered {
                            this.operator_hover.to(Some(index), pitch);
                        } else {
                            this.operator_hover.leave(index);
                        }
                        cx.notify();
                    });
                })),
            ));
        }
        let alpha = self.operator.alpha.value().clamp(0.0, 1.0);
        let offset = self.operator.offset();
        let geometry = self.geometry.clone();
        let panel = surface_panel(
            div()
                .id(SharedString::from(format!("{}-operator", self.id)))
                .relative()
                .top(px(-offset))
                .min_w(px(OPERATOR_MIN_W))
                .p(px(LIST_PAD))
                .occlude()
                .opacity(alpha)
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.press_outside(Surface::Operator, event.position, cx)
                }))
                .child(list)
                .child(probe(&geometry, |geometry, bounds| {
                    geometry.operator = Some(bounds)
                })),
            &theme,
        );
        Some(
            deferred(
                anchored()
                    .position(point(segment.left(), segment.bottom() + px(MENU_GUTTER)))
                    .anchor(Corner::TopLeft)
                    .snap_to_window_with_margin(px(WINDOW_MARGIN))
                    .child(panel),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }
}

impl Render for FilterPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_focus(window, cx);
        if !self.root.visible() {
            self.sub_field = None;
        }
        let entity = cx.entity();
        let trigger = Button::new(
            SharedString::from(format!("{}-trigger", self.id)),
            ButtonKind::Secondary,
        )
        .size(ButtonSize::Icon)
        .icon(Icon::ListFilter)
        .tooltip(self.label.clone())
        .selected(!self.filters.is_empty())
        .on_click(move |_, cx| {
            entity.update(cx, |this, cx| this.toggle_root(Anchor::Trigger, cx));
        });
        let geometry = self.geometry.clone();
        // The open submenu is what the pointer may be on its way to.
        let target = self.sub.open.then(|| geometry.borrow().sub).flatten();
        self.aim.borrow_mut().set_target(target);
        let tracker = self.root.open.then(|| {
            let aim = self.aim.clone();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let aim = aim.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, _| {
                        if phase == DispatchPhase::Capture {
                            aim.borrow_mut().moved(event.position);
                        }
                    });
                },
            )
            .absolute()
            .size_0()
        });
        let root = self.root_panel(window, cx);
        let sub = self.sub_panel(window, cx);
        let values = self.values_panel(window, cx);
        let operator = self.operator_panel(window, cx);
        if self.animating() {
            window.request_animation_frame();
        }
        let shown = self.trigger;
        div()
            .relative()
            .flex_none()
            .when(shown, |this| {
                this.child(trigger)
                    .child(probe(&geometry, |geometry, bounds| {
                        geometry.trigger = Some(bounds)
                    }))
            })
            .children(tracker)
            .children(root)
            .children(sub)
            .children(values)
            .children(operator)
            .children(
                self.display
                    .as_ref()
                    .filter(|_| self.root.visible())
                    .map(|display| display.read(cx).overlay()),
            )
    }
}

/// A flat round control of the bar (`variant="ghost"`): the hover fill and secondary text that
/// turns primary.
fn ghost(
    id: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> (
    gpui::Stateful<gpui::Div>,
    Entity<super::pointer::PointerState>,
    gpui::Rgba,
) {
    let theme = *Theme::global(cx);
    let pointer = use_pointer_timed(id.clone(), PointerTiming::control(&theme), window, cx);
    let (hover, hover_color, press) = {
        let state = pointer.read(cx);
        (state.hover(), state.hover_color(), state.press())
    };
    let fill = mix(theme.color_surface_hover, theme.color_surface_active, press);
    let ink = mix(
        theme.color_text_secondary,
        theme.color_text_primary,
        hover_color,
    );
    let element = div()
        .id(id)
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .child(
            div()
                .absolute()
                .inset(px(press))
                .rounded_full()
                .bg(fade(fill, hover.max(press))),
        );
    (element, pointer, ink)
}

impl FilterPopover {
    /// The clauses as bare pills, with no track, operator, remove, `+`, or Clear: for fields that
    /// always hold one value, where a pill reads like a select (the Solid `Select` trigger's
    /// neutral face, `rounded-full`, the field muted before its value and a chevron) and a press
    /// opens the value's menu, as gpui-kit's `Select` does. Draw the control itself too (often
    /// `without_trigger`), which holds the menu.
    pub fn pills(entity: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let theme = *Theme::global(cx);
        let this = entity.read(cx);
        let clauses: Vec<_> = this
            .filters
            .clauses
            .iter()
            .filter_map(|clause| {
                this.field_index(&clause.field)
                    .map(|field| (clause.clone(), field))
            })
            .collect();
        if clauses.is_empty() {
            return None;
        }
        let id = this.id.clone();
        let geometry = this.geometry.clone();
        let values_open = this
            .values
            .open
            .then(|| this.values_clause.clone())
            .flatten();
        let fields = this.fields.clone();
        let mut row = div().flex().min_w(px(0.0)).items_center().gap(px(6.0));
        for (clause, field) in clauses {
            let spec = &fields[field].spec;
            let pill_id = SharedString::from(format!("{id}-pill-{}", clause.id));
            let pointer =
                use_pointer_timed(pill_id.clone(), PointerTiming::control(&theme), window, cx);
            let open = values_open.as_deref() == Some(clause.id.as_str());
            let (hover, ink) = {
                let state = pointer.read(cx);
                if open {
                    (1.0, 1.0)
                } else {
                    (state.hover(), state.hover_color())
                }
            };
            let target = entity.clone();
            let clause_id = clause.id.clone();
            let probe_id = clause.id.clone();
            row = row.child(track(
                div()
                    .id(pill_id)
                    .relative()
                    .flex()
                    .min_w(px(0.0))
                    .items_center()
                    .gap(px(5.0))
                    .h(px(26.0))
                    .pl(px(10.0))
                    .pr(px(8.0))
                    .rounded(px(PILL_RADIUS))
                    .bg(face(theme.face_neutral.top, theme.face_neutral.bottom))
                    .shadow(material::control_drop(&theme))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .line_height(px(14.4))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(PILL_RADIUS))
                            .bg(fade(theme.color_surface_hover, hover)),
                    )
                    .children(
                        fields[field]
                            .icon
                            .map(|name| icon_colored(name, 13.0, theme.color_text_muted)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .text_color(theme.color_text_muted)
                            .child(SharedString::from(spec.label.clone())),
                    )
                    .child(
                        div()
                            .relative()
                            .min_w(px(0.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.color_text_primary)
                            .child(ellipsis(SharedString::from(value_summary(spec, &clause)))),
                    )
                    .child(icon_colored(
                        Icon::ChevronDown,
                        12.0,
                        mix(theme.color_text_muted, theme.color_text_primary, ink),
                    ))
                    .child(probe(&geometry, move |geometry, bounds| {
                        geometry.pills.insert(probe_id.clone(), bounds);
                        geometry.value_segments.insert(probe_id.clone(), bounds);
                    }))
                    .child(material::edge(Edge::Strong, PILL_RADIUS, &theme))
                    .on_click(move |_, _, cx| {
                        target.update(cx, |this, cx| this.toggle_values(&clause_id, cx));
                    }),
                &pointer,
                true,
            ));
        }
        Some(row.into_any_element())
    }

    /// `ActiveFilterBar`: the pills, `+`, and Clear, or nothing while no clause filters.
    pub fn bar(entity: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let theme = *Theme::global(cx);
        let this = entity.read(cx);
        let clauses: Vec<_> = this
            .filters
            .clauses
            .iter()
            .filter_map(|clause| {
                this.field_index(&clause.field)
                    .map(|field| (clause.clone(), field))
            })
            .collect();
        if clauses.is_empty() {
            return None;
        }
        let id = this.id.clone();
        let geometry = this.geometry.clone();
        let values_open = this
            .values
            .open
            .then(|| this.values_clause.clone())
            .flatten();
        let operator_open = this
            .operator
            .open
            .then(|| this.operator_clause.clone())
            .flatten();
        let add_open = this.root.open && this.anchor == Anchor::Add;
        let fields = this.fields.clone();

        let mut pills = div()
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .flex_wrap()
            .items_center()
            .gap(px(4.0));
        for (clause, field) in clauses {
            let spec = &fields[field].spec;
            let segment_id =
                |part: &str| SharedString::from(format!("{id}-pill-{}-{part}", clause.id));
            let hovered_fill =
                |pointer: &Entity<super::pointer::PointerState>, open: bool, cx: &App| {
                    if open { 1.0 } else { pointer.read(cx).hover() }
                };

            // [icon Field]
            let field_segment = div()
                .flex()
                .min_w(px(0.0))
                .items_center()
                .gap(px(5.0))
                .pl(px(10.0))
                .pr(px(8.0))
                .py(px(4.0))
                .children(
                    fields[field]
                        .icon
                        .map(|name| icon_colored(name, 13.0, theme.color_text_muted)),
                )
                .child(
                    div()
                        .min_w(px(0.0))
                        .child(ellipsis(SharedString::from(spec.label.clone()))),
                );

            // [operator]
            let label = operator_label(spec, &clause);
            let negatable = operators(spec, clause.values.len()).len() > 1;
            let operator_segment = if negatable {
                let pointer = use_pointer_timed(
                    segment_id("operator"),
                    PointerTiming::item(&theme),
                    window,
                    cx,
                );
                let open = operator_open.as_deref() == Some(clause.id.as_str());
                let fill = hovered_fill(&pointer, open, cx);
                let hover_color = if open {
                    1.0
                } else {
                    pointer.read(cx).hover_color()
                };
                let target = entity.clone();
                let clause_id = clause.id.clone();
                let probe_id = clause.id.clone();
                track(
                    div()
                        .id(segment_id("operator"))
                        .relative()
                        .flex()
                        .items_center()
                        .px(px(8.0))
                        .py(px(4.0))
                        .border_l_1()
                        .border_color(theme.color_border_subtle)
                        .bg(fade(theme.color_surface_hover, fill))
                        .cursor_pointer()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(mix(
                            theme.color_text_muted,
                            theme.color_text_primary,
                            hover_color,
                        ))
                        .child(label)
                        .child(probe(&geometry, move |geometry, bounds| {
                            geometry.operator_segments.insert(probe_id.clone(), bounds);
                        }))
                        .on_click(move |_, _, cx| {
                            target.update(cx, |this, cx| this.toggle_operator(&clause_id, cx));
                        }),
                    &pointer,
                    true,
                )
                .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .px(px(8.0))
                    .py(px(4.0))
                    .border_l_1()
                    .border_color(theme.color_border_subtle)
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.color_text_muted)
                    .child(label)
                    .into_any_element()
            };

            // [value]
            let value_pointer =
                use_pointer_timed(segment_id("value"), PointerTiming::item(&theme), window, cx);
            let value_open = values_open.as_deref() == Some(clause.id.as_str());
            let value_fill = hovered_fill(&value_pointer, value_open, cx);
            let value_target = entity.clone();
            let value_clause = clause.id.clone();
            let value_probe = clause.id.clone();
            let value_segment = track(
                div()
                    .id(segment_id("value"))
                    .relative()
                    .flex()
                    .min_w(px(0.0))
                    .items_center()
                    .gap(px(5.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .border_l_1()
                    .border_color(theme.color_border_subtle)
                    .bg(fade(theme.color_surface_hover, value_fill))
                    .cursor_pointer()
                    .child(
                        div()
                            .min_w(px(0.0))
                            .child(ellipsis(SharedString::from(value_summary(spec, &clause)))),
                    )
                    .child(probe(&geometry, move |geometry, bounds| {
                        geometry.value_segments.insert(value_probe.clone(), bounds);
                    }))
                    .on_click(move |_, _, cx| {
                        value_target.update(cx, |this, cx| this.toggle_values(&value_clause, cx));
                    }),
                &value_pointer,
                true,
            );

            // [×]
            let remove_pointer = use_pointer_timed(
                segment_id("remove"),
                PointerTiming::item(&theme),
                window,
                cx,
            );
            let (remove_fill, remove_ink) = {
                let state = remove_pointer.read(cx);
                (state.hover(), state.hover_color())
            };
            let remove_target = entity.clone();
            let remove_clause = clause.id.clone();
            let remove_segment = track(
                div()
                    .id(segment_id("remove"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(6.0))
                    .border_l_1()
                    .border_color(theme.color_border_subtle)
                    .rounded_r(px(PILL_RADIUS - 2.0))
                    .bg(fade(theme.color_surface_hover, remove_fill))
                    .cursor_pointer()
                    .tooltip(tooltip(format!("Remove {} filter", spec.label)))
                    .child(icon_colored(
                        Icon::Close,
                        12.0,
                        mix(theme.color_text_muted, theme.color_text_primary, remove_ink),
                    ))
                    .on_click(move |_, _, cx| {
                        remove_target.update(cx, |this, cx| this.remove(&remove_clause, cx));
                    }),
                &remove_pointer,
                true,
            );

            let pill_probe = clause.id.clone();
            pills = pills.child(
                div()
                    .relative()
                    .flex()
                    .max_w_full()
                    .p(px(2.0))
                    .rounded(px(PILL_RADIUS))
                    .bg(face(theme.face_neutral.top, theme.face_neutral.bottom))
                    .shadow(material::control_drop(&theme))
                    .text_size(px(12.0))
                    .line_height(px(14.4))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.color_text_primary)
                    .child(field_segment)
                    .child(operator_segment)
                    .child(value_segment)
                    .child(remove_segment)
                    .child(probe(&geometry, move |geometry, bounds| {
                        geometry.pills.insert(pill_probe.clone(), bounds);
                    }))
                    .child(material::edge(Edge::Strong, PILL_RADIUS, &theme)),
            );
        }

        // `+`: 24px, the root menu at `bottom-start`.
        let (add, add_pointer, add_ink) =
            ghost(SharedString::from(format!("{id}-add")), window, cx);
        let add_target = entity.clone();
        let add = track(
            add.size(px(24.0))
                .when(add_open, |add| add.bg(theme.color_surface_hover))
                .tooltip(tooltip("Add filter"))
                .child(icon_colored(Icon::Plus, 14.0, add_ink))
                .child(probe(&geometry, |geometry, bounds| {
                    geometry.add = Some(bounds)
                }))
                .on_click(move |_, _, cx| {
                    add_target.update(cx, |this, cx| this.toggle_root(Anchor::Add, cx));
                }),
            &add_pointer,
            true,
        );
        pills = pills.child(add);

        // Clear: a ghost pill, `px-2.5 py-1`, 11px.
        let (clear, clear_pointer, clear_ink) =
            ghost(SharedString::from(format!("{id}-clear")), window, cx);
        let clear_target = entity.clone();
        let clear_id = format!("{id}-clear");
        let clear = track(
            clear
                .debug_selector(move || clear_id)
                .px(px(8.125))
                .py(px(3.25))
                .text_size(px(11.0))
                .line_height(px(16.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(clear_ink)
                .child(div().relative().child("Clear"))
                .on_click(move |_, _, cx| {
                    clear_target.update(cx, |this, cx| this.clear(cx));
                }),
            &clear_pointer,
            true,
        );

        Some(
            // The row takes the width its page gives it, whatever the parent lays out (a page
            // row, a toolbar row, or a column): a shrink-to-fit width would stack the pill, the
            // `+`, and Clear in a box as narrow as the pill. The old 8px margin is padding on
            // this box, so `w_full` measures the whole row instead of overflowing it.
            div()
                .debug_selector(move || format!("{id}-bar"))
                .w_full()
                .p(px(8.0))
                .child(
                    div()
                        .relative()
                        .p(px(2.0))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(2.0))
                        .rounded(px(TRACK_RADIUS))
                        .bg(face(theme.field_fill_top, theme.field_fill_bottom))
                        .shadow(material::control_drop(&theme))
                        .child(pills)
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .mr(px(2.0))
                                .child(clear),
                        )
                        .child(material::edge(Edge::Strong, TRACK_RADIUS, &theme))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, div, point, prelude::*, px, size};

    use super::{
        AIM_DELAY, Anchor, CLOSE_DELAY, FIELD_ROW_H, FilterField, FilterPopover, HEADER_H,
        LIST_PAD, OPEN_DELAY, SECTION_GAP,
    };
    use crate::filter::{FilterOption, FilterSpec};
    use crate::test_support::{draw, open, settle};

    #[gpui::test]
    fn display_filter_rows_pick_radios_without_adding_clauses(cx: &mut TestAppContext) {
        use super::{DisplayPick, DisplayRow};
        use crate::Icon;
        use std::{cell::RefCell, rc::Rc};

        let (filter, mut visual) = opened(cx);
        let changes = Rc::new(RefCell::new(Vec::new()));
        let heard = changes.clone();
        visual.update(|_, cx| {
            cx.subscribe(&filter, move |_, pick: &DisplayPick, _| {
                heard.borrow_mut().push(pick.clone());
            })
            .detach();
        });
        filter.update(&mut visual, |filter, cx| {
            filter.set_display_rows(
                vec![
                    DisplayRow::new("group", "Group by", Icon::Layers).group(
                        vec![
                            FilterOption::new("status", "Status"),
                            FilterOption::new("repository", "Repository"),
                        ],
                        "status",
                    ),
                    DisplayRow::new("sort", "Sort by", Icon::ListOrdered)
                        .group(
                            vec![
                                FilterOption::new("updated", "Last updated"),
                                FilterOption::new("created", "Date created"),
                            ],
                            "updated",
                        )
                        .group(
                            vec![
                                FilterOption::new("desc", "Descending"),
                                FilterOption::new("asc", "Ascending"),
                            ],
                            "desc",
                        ),
                ],
                cx,
            );
            // Refreshing the page's fields must keep the display rows separate.
            filter.set_fields(vec![field("status", "Status")]);
            assert_eq!(filter.fields().len(), 1);
            assert_eq!(filter.fields.len(), 3);
        });
        settle(&mut visual);
        let field_row = visual.debug_bounds("f-field-0").unwrap();
        let group_row = visual.debug_bounds("f-display-group").unwrap();
        assert_eq!(field_row.size.height, group_row.size.height);
        assert_eq!(field_row.size.height, px(FIELD_ROW_H));
        // The hairline is `LIST_PAD * 2 + 1` (10.75). A 2x window snaps that to a device pixel.
        let gap = f32::from(group_row.top() - field_row.bottom());
        assert!(
            (gap - SECTION_GAP).abs() <= 0.5,
            "display rows sit {gap}px under the fields, not the {SECTION_GAP}px section hairline"
        );
        visual.simulate_mouse_move(group_row.center(), None, Modifiers::none());
        wait(&mut visual, OPEN_DELAY);
        assert_eq!(shown(&filter, &mut visual), Some(1));
        settle(&mut visual);
        let repository = visual
            .debug_bounds("f-Sub-display:group-repository-body")
            .unwrap();
        visual.simulate_click(repository.center(), Modifiers::none());
        settle(&mut visual);
        assert_eq!(
            *changes.borrow(),
            vec![DisplayPick::Value {
                row: "group".into(),
                value: "repository".into()
            }]
        );
        filter.read_with(&visual, |filter, _| {
            assert_eq!(filter.display_rows()[0].values, ["repository"]);
            assert_eq!(
                filter.display_rows()[0].summary().as_deref(),
                Some("Repository")
            );
            assert!(filter.filters().clauses.is_empty());
            assert!(filter.root.open && filter.sub.open);
        });
        let sort_row = visual.debug_bounds("f-display-sort").unwrap();
        visual.simulate_click(sort_row.center(), Modifiers::none());
        settle(&mut visual);
        for id in [
            "f-Sub-display:sort-created-body",
            "f-Sub-display:sort-asc-body",
        ] {
            let bounds = visual.debug_bounds(id).unwrap();
            visual.simulate_click(bounds.center(), Modifiers::none());
            settle(&mut visual);
        }
        filter.read_with(&visual, |filter, _| {
            assert_eq!(filter.display_rows()[1].values, ["created", "asc"]);
            assert!(filter.filters().clauses.is_empty());
            assert!(filter.root.open && filter.sub.open);
        });
        assert_eq!(changes.borrow().len(), 3);
        let reset = visual.debug_bounds("f-display-reset").unwrap();
        visual.simulate_click(reset.center(), Modifiers::none());
        settle(&mut visual);
        assert_eq!(changes.borrow().last(), Some(&DisplayPick::Reset));
        filter.read_with(&visual, |filter, _| {
            assert!(filter.filters().clauses.is_empty());
            assert!(filter.root.open && !filter.sub.open);
        });
    }

    #[gpui::test]
    fn display_widens_the_filter_and_selecting_keeps_it_open(cx: &mut TestAppContext) {
        use crate::display_options::{DisplayChoice, DisplayOptions, DisplaySettings};
        let (filter, mut visual) = opened(cx);
        let display = visual.new(DisplayOptions::new);
        display.update(&mut visual, |display, cx| {
            display.set_choices(
                vec![
                    DisplayChoice::new("none", "No grouping"),
                    DisplayChoice::new("stage", "Stage"),
                    DisplayChoice::new("milestone", "Milestone"),
                ],
                vec![],
                vec![],
            );
            display.set_settings(
                DisplaySettings {
                    grouping: "stage".into(),
                    ..Default::default()
                },
                cx,
            );
        });
        filter.update(&mut visual, |filter, cx| {
            filter.set_display(Some(display.clone()), cx);
            cx.notify();
        });
        settle(&mut visual);
        filter.read_with(&visual, |filter, _| {
            assert_eq!(filter.geometry.borrow().root.unwrap().size.width, px(320.0))
        });
        let trigger = visual.debug_bounds("display-select-0").unwrap();
        visual.simulate_click(trigger.center(), Modifiers::none());
        settle(&mut visual);
        visual.simulate_keystrokes("down");
        visual.simulate_keystrokes("down");
        visual.simulate_keystrokes("down");
        visual.simulate_keystrokes("enter");
        display.read_with(&visual, |display, _| {
            assert_eq!(display.settings().grouping, "milestone")
        });
        filter.read_with(&visual, |filter, _| assert!(filter.root.open));
        let height_before = filter.read_with(&visual, |filter, _| {
            filter.geometry.borrow().root.unwrap().size.height
        });
        filter.update(&mut visual, |filter, cx| {
            filter
                .root_search
                .update(cx, |search, cx| search.set_text("agent", cx))
        });
        settle(&mut visual);
        filter.read_with(&visual, |filter, cx| {
            assert_eq!(filter.query(super::Surface::Root, cx), "agent");
            assert!(filter.geometry.borrow().root.unwrap().size.height < height_before);
        });
    }

    #[gpui::test]
    fn the_bar_fills_the_width_its_page_gives_it(cx: &mut TestAppContext) {
        let popover = cx.new(|cx| {
            let mut popover = FilterPopover::new("f", "Filters", false, cx);
            popover.set_fields(vec![field("status", "Status")]);
            popover.add_filter("status", &["one".to_string()], cx);
            popover
        });
        let host = popover.clone();
        // A page toolbar: one row, the bar at its start, as the page draws it.
        let mut visual = open(cx, size(900.0, 600.0), move |window, cx| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .h(px(40.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .child(FilterPopover::bar(&host, window, cx).expect("the bar draws")),
                )
                .into_any_element()
        });
        draw(&mut visual);
        let bar = visual.debug_bounds("f-bar").expect("the bar draws");
        assert_eq!(
            bar.size.width,
            px(884.0),
            "the bar takes the row's width, not its pill's"
        );
        // `+` follows the last pill and Clear ends the row, so both stay on one line.
        let clear = visual.debug_bounds("f-clear").expect("Clear draws");
        let (add, pill) = popover.read_with(&visual, |popover, _| {
            let geometry = popover.geometry.borrow();
            (
                geometry.add.expect("the add draws"),
                geometry
                    .pills
                    .values()
                    .copied()
                    .next()
                    .expect("the pill draws"),
            )
        });
        assert!(add.left() >= pill.right(), "the add sits after the pill");
        assert!(
            (f32::from(add.top()) - f32::from(pill.top())).abs() < 4.0,
            "the add shares the pill's line"
        );
        assert!(clear.right() > bar.right() - px(24.0), "Clear ends the row");
        assert!(
            (f32::from(clear.top()) - f32::from(pill.top())).abs() < 4.0,
            "Clear shares the pill's line"
        );
    }

    fn field(id: &str, label: &str) -> FilterField {
        let options = ["One", "Two", "Three", "Four"]
            .into_iter()
            .map(|name| FilterOption::new(name.to_lowercase(), name))
            .collect();
        FilterField::new(FilterSpec::multi(id, label, options).single(), None)
    }

    /// The popover's root open over a 900 by 600 window, its trigger at (300, 40), with
    /// three fields; answers the y of each field row's middle and a point inside the rows.
    fn opened(cx: &mut TestAppContext) -> (gpui::Entity<FilterPopover>, gpui::VisualTestContext) {
        opened_with(
            cx,
            vec![
                field("provider", "Provider"),
                field("window", "Window"),
                field("agent", "Agent"),
            ],
        )
    }

    fn opened_with(
        cx: &mut TestAppContext,
        fields: Vec<FilterField>,
    ) -> (gpui::Entity<FilterPopover>, gpui::VisualTestContext) {
        let popover = cx.new(|cx| {
            let mut popover = FilterPopover::new("f", "Filters", false, cx);
            popover.set_fields(fields);
            popover
        });
        let host = popover.clone();
        let mut cx = open(cx, size(900.0, 600.0), move |_, _| {
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .left(px(300.0))
                        .top(px(40.0))
                        .child(host.clone()),
                )
                .into_any_element()
        });
        settle(&mut cx);
        cx.update(|_, cx| {
            popover.update(cx, |popover, cx| popover.toggle_root(Anchor::Trigger, cx))
        });
        settle(&mut cx);
        (popover, cx)
    }

    fn row_y(
        popover: &gpui::Entity<FilterPopover>,
        row: usize,
        cx: &mut gpui::VisualTestContext,
    ) -> (f32, f32, f32) {
        let root = cx
            .update(|_, cx| popover.read(cx).geometry.borrow().root)
            .expect("the root was drawn");
        let y = f32::from(root.top()) + HEADER_H + LIST_PAD + (row as f32 + 0.5) * FIELD_ROW_H;
        (f32::from(root.left()), f32::from(root.right()), y)
    }

    fn shown(
        popover: &gpui::Entity<FilterPopover>,
        cx: &mut gpui::VisualTestContext,
    ) -> Option<usize> {
        cx.update(|_, cx| popover.read(cx).shown_field())
    }

    fn wait(cx: &mut gpui::VisualTestContext, delay: std::time::Duration) {
        cx.executor()
            .advance_clock(delay + std::time::Duration::from_millis(10));
        cx.run_until_parked();
        draw(cx);
    }

    #[gpui::test]
    fn a_new_section_starts_under_a_hairline(cx: &mut TestAppContext) {
        let (popover, mut cx) = opened_with(
            cx,
            vec![
                field("domain", "Domain").section("scope"),
                field("component", "Component").section("scope"),
                field("agent", "Agent"),
            ],
        );
        let (y1, y2) = cx.update(|_, cx| {
            let popover = popover.read(cx);
            (popover.root_row_y(1, cx), popover.root_row_y(2, cx))
        });
        assert_eq!(y1, FIELD_ROW_H);
        assert_eq!(y2, 2.0 * FIELD_ROW_H + SECTION_GAP);
        // The row after the break is drawn a gap lower, so the pointer opens it there.
        let (left, _, third) = row_y(&popover, 2, &mut cx);
        cx.simulate_mouse_move(
            point(px(left + 40.0), px(third + SECTION_GAP)),
            None,
            Modifiers::none(),
        );
        wait(&mut cx, OPEN_DELAY);
        assert_eq!(shown(&popover, &mut cx), Some(2));
    }

    #[gpui::test]
    fn a_field_crossed_on_the_way_to_the_submenu_waits_for_the_pointer_to_rest(
        cx: &mut TestAppContext,
    ) {
        let (popover, mut cx) = opened(cx);
        let (left, right, first) = row_y(&popover, 0, &mut cx);
        cx.simulate_mouse_move(point(px(left + 40.0), px(first)), None, Modifiers::none());
        wait(&mut cx, OPEN_DELAY);
        assert_eq!(shown(&popover, &mut cx), Some(0));
        let sub = cx
            .update(|_, cx| popover.read(cx).geometry.borrow().sub)
            .expect("the submenu was drawn");
        assert!(
            f32::from(sub.left()) >= right - 8.0,
            "the submenu opens to the right"
        );
        // Down and right toward the submenu's lower rows, over Window.
        cx.simulate_mouse_move(
            point(px(left + 46.0), px(first + 1.0)),
            None,
            Modifiers::none(),
        );
        cx.simulate_mouse_move(
            point(px(right - 20.0), px(first + FIELD_ROW_H)),
            None,
            Modifiers::none(),
        );
        draw(&mut cx);
        wait(&mut cx, OPEN_DELAY);
        assert_eq!(
            shown(&popover, &mut cx),
            Some(0),
            "crossing Window keeps Provider open"
        );
        // Resting on Window, it takes over once the wait is out.
        wait(&mut cx, AIM_DELAY);
        assert_eq!(shown(&popover, &mut cx), Some(1));
    }

    #[gpui::test]
    fn the_submenu_waits_while_the_pointer_crosses_the_gap_to_it(cx: &mut TestAppContext) {
        let (popover, mut cx) = opened(cx);
        let (left, right, last) = row_y(&popover, 2, &mut cx);
        cx.simulate_mouse_move(point(px(left + 40.0), px(last)), None, Modifiers::none());
        wait(&mut cx, OPEN_DELAY);
        settle(&mut cx);
        assert_eq!(shown(&popover, &mut cx), Some(2));
        let sub = cx
            .update(|_, cx| popover.read(cx).geometry.borrow().sub)
            .expect("the submenu was drawn");
        let edge = f32::from(sub.left());
        // Out under the root, past its corner, toward the submenu: over no panel at all.
        let below = last + FIELD_ROW_H;
        cx.simulate_mouse_move(
            point(px(right - 30.0), px(last + 4.0)),
            None,
            Modifiers::none(),
        );
        cx.simulate_mouse_move(point(px(edge - 16.0), px(below)), None, Modifiers::none());
        draw(&mut cx);
        // Still moving toward it when the close would have come.
        cx.executor().advance_clock(CLOSE_DELAY / 2);
        cx.simulate_mouse_move(
            point(px(edge - 6.0), px(below + 4.0)),
            None,
            Modifiers::none(),
        );
        wait(&mut cx, CLOSE_DELAY / 2);
        assert_eq!(
            shown(&popover, &mut cx),
            Some(2),
            "on its way, the submenu stays"
        );
        // Stopped short of it, the submenu closes.
        wait(&mut cx, AIM_DELAY);
        assert_eq!(shown(&popover, &mut cx), None);
    }
}

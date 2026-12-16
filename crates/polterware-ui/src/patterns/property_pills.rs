//! Property pills: the row of choices under a Composer's title, each a pill that opens a
//! picker.
//!
//! They look like the Solid design system's `PropertyPills` and `PropertyPicker`. A pill is
//! a small texture button (`size="sm" variant="texture"`, 6px apart, wrapping) showing the
//! picked option, or the property's name while nothing is picked. A property that holds
//! several values (`TokenPicker`) is one group on a field-face track, as `ActiveFilterBar`
//! holds its pills: its icon and name, each value as a pill that removes it (or the empty
//! label while none is picked), then a `+`, so two lists of the same options read apart; its
//! picker's rows are checkboxes that toggle and keep it open. A [`Property::loose`] tokens
//! property is the `TokenPicker` itself: each value is a filter pill of its own (its mark and
//! label, then × on a rule), then a texture `+` (the empty label while none is picked)
//! that opens a picker of the values not picked yet,
//! gone once every option is. A loose token shows its option's hint muted after the label; an
//! [`Property::editable`] token's value is a button that asks to edit it (`onEdit`), an option
//! that [`PropertyOption::opens`] somewhere outside adds an ↗ before the × (`opener`), and an
//! [`Property::adds`] `+` asks the host for a new token (`onAdd`) instead of picking one. The picker is a 240px floating panel: a bare search field
//! (`Set lowest tier…`, `10px 12px` in, a subtle rule under it), then the options (`6px` in,
//! 2px apart, at most 260px tall). An option row is 32px (40 with a hint) and `0 10px` in:
//! a 14px radio mark, the 20px option tile (its icon, or the label's initial), the 13px label
//! with its hint in 11px muted under it, and the option's digit at the end while the search
//! is empty. Options with a [`PropertyOption::group`] sit under an 11px medium muted heading
//! (`8px 10px 2px` in), each group's together in the order they first appear; a
//! [`Property::creatable`] picker ends with `Create “…”` (an empty radio slot and a 12px muted
//! `+`) while the search matches no option's label, which picks the typed text.
//!
//! The picker behaves like gpui-kit's `Select` with search on: it opens on the picked option,
//! typing filters by label and hint, ↑/↓ move the highlight (wrapping) and the pointer lights
//! the row under it, Enter or a click picks and closes, and Escape or a click outside closes
//! without a change and clears the search for the next time. As in the Solid picker, a digit
//! typed into the empty search picks that option.
//!
//! A row with actions (a repository's Reveal or Remove) carries them in a menu: its ⋯ at the
//! lit row's end, or a right click anywhere on the row. The menu hangs from the ⋯ under it,
//! from the pointer of a right click, and stays inside the window; the row's path tooltip
//! stays away while it is open.
//!
//! The pills can sit inside a scrolling body, which clips. So the open picker is not drawn
//! with them: the host draws [`PropertyPills::overlay`] outside that body (the Composer card
//! has a slot for it), and the picker hangs from its pill in window coordinates.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, Pixels, Point, Render, SharedString,
    Window, actions, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::menu::{Menu, MenuEntry, MenuItem};

use super::shell::{AnchorSlot, window_layer};
use crate::button::{Button, ButtonKind, ButtonSize};
use crate::checkbox::checkbox_mark;
use crate::hang::{SLIDE, hang};
use crate::icon_tile::IconTile;
use crate::icons::{Icon, icon_colored};
use crate::material::{self, Edge, face, floating_panel};
use crate::motion::{Animator, SpringTier, SpringValue};
use crate::pointer::{PointerTiming, track, use_pointer_timed};
use crate::radio_group::radio_mark;
use crate::text_input::{self, TextInput};
use crate::theme::{Theme, fade, mix};
use crate::tooltip::tooltip;

/// The picker's width (`width ?? 240`).
pub const PICKER_WIDTH: f32 = 240.0;
/// The tallest the options grow before they scroll.
const OPTIONS_MAX_H: f32 = 260.0;
/// Between two pills.
const PILL_GAP: f32 = 6.0;
/// A token group's track: its 28px pills and 2px around them.
const GROUP_RADIUS: f32 = 16.0;
/// A loose token's pill (`.pw-filter-pill`).
const TOKEN_RADIUS: f32 = 13.2;
/// The fade before a lit row's ⋯ button, over the text it may cover.
const MORE_FADE: f32 = 24.0;
/// A click on the pill whose picker a press outside just closed toggles it shut, not open
/// again: the press closes it first, then the click lands.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

actions!(property_picker, [SelectPrev, SelectNext, Confirm, Cancel]);

/// ↑, ↓, Enter, and Escape inside the picker. [`crate::init`] installs them.
pub fn register_key_bindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, Some("PropertyPicker")),
        KeyBinding::new("down", SelectNext, Some("PropertyPicker")),
        KeyBinding::new("enter", Confirm, Some("PropertyPicker")),
        KeyBinding::new("escape", Cancel, Some("PropertyPicker")),
    ]);
}

/// Draws the app's own mark at the size it is given (20px in the picker, 14px on a pill).
type MarkBuilder = Rc<dyn Fn(f32, &mut Window, &mut App) -> AnyElement>;

/// One value a property can take.
#[derive(Clone)]
pub struct PropertyOption {
    value: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    mark: Option<MarkBuilder>,
    hint: Option<SharedString>,
    group: Option<SharedString>,
    opens: Option<SharedString>,
    disabled: Option<SharedString>,
    action: bool,
    menu: Vec<RowAction>,
    tip: Option<SharedString>,
    rule_next: bool,
}

/// An entry of an option's context menu: what [`PropertyPickerEvent::Action`] names, its
/// label, and whether it reads as danger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowAction {
    pub id: SharedString,
    pub label: SharedString,
    pub danger: bool,
    /// A rule sits above it in the menu, setting it apart from the entries before.
    pub rule_before: bool,
}

impl PropertyOption {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: None,
            mark: None,
            hint: None,
            group: None,
            opens: None,
            disabled: None,
            action: false,
            menu: Vec::new(),
            tip: None,
            rule_next: false,
        }
    }

    /// A rule in the row's menu before the next [`Self::row_action`], such as the one that
    /// sets a destructive entry apart.
    pub fn row_rule(mut self) -> Self {
        self.rule_next = !self.menu.is_empty();
        self
    }

    /// A tooltip on the row, such as the full path behind a short name.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tip = Some(text.into());
        self
    }

    /// An entry of the menu a right click on the row, or its ⋯ button on hover, opens, such as
    /// "Remove repository"; picking it reports [`PropertyPickerEvent::Action`] with the
    /// option's value.
    pub fn row_action(
        mut self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        danger: bool,
    ) -> Self {
        self.menu.push(RowAction {
            id: id.into(),
            label: label.into(),
            danger,
            rule_before: std::mem::take(&mut self.rule_next),
        });
        self
    }

    /// A command rather than a value, such as "Add repository": a plain row of its icon and
    /// label, with no radio, tile, hint, or digit. Picking it reports its value as usual.
    pub fn action(mut self) -> Self {
        self.action = true;
        self
    }

    /// Shown but not pickable: the row is faded, says `reason` in a tooltip, and the arrows
    /// pass over it.
    pub fn disabled(mut self, reason: impl Into<SharedString>) -> Self {
        self.disabled = Some(reason.into());
        self
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled.is_some()
    }

    /// The icon in the option's tile and on its pill.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The app's own mark in place of the tile, such as an agent's avatar, drawn at the
    /// size the builder is given: 20px in the picker, 14px on a pill.
    pub fn mark(
        mut self,
        build: impl Fn(f32, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.mark = Some(Rc::new(build));
        self
    }

    /// A muted second line, which the search matches too.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The heading the option sits under in the picker (`group`); the groups keep the order
    /// they first appear in.
    pub fn group(mut self, group: impl Into<SharedString>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// A token that leads somewhere outside, such as a deploy's page on its platform
    /// (`opener`): an ↗ between its value and its ×, named `label`, which asks the host with
    /// [`PropertyTokenEvent::Open`].
    pub fn opens(mut self, label: impl Into<SharedString>) -> Self {
        self.opens = Some(label.into());
        self
    }

    pub fn value(&self) -> &SharedString {
        &self.value
    }

    pub fn label(&self) -> &SharedString {
        &self.label
    }

    fn matches(&self, needle: &str) -> bool {
        needle.is_empty()
            || [Some(&self.label), self.hint.as_ref(), self.group.as_ref()]
                .into_iter()
                .flatten()
                .any(|text| text.to_lowercase().contains(needle))
    }
}

#[derive(Clone)]
enum Kind {
    Single(SharedString),
    Tokens {
        values: Vec<SharedString>,
        empty: SharedString,
        loose: bool,
    },
}

/// One property: a single choice, or a set of values edited as tokens.
#[derive(Clone)]
pub struct Property {
    id: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    options: Vec<PropertyOption>,
    kind: Kind,
    width: f32,
    creatable: bool,
    editable: bool,
    adds: bool,
}

impl Property {
    /// One choice among `options`, `value` picked. The pill shows the picked option's label,
    /// or `label` when `value` is none of them.
    pub fn single(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: Vec<PropertyOption>,
        value: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            options,
            kind: Kind::Single(value.into()),
            width: PICKER_WIDTH,
            creatable: false,
            editable: false,
            adds: false,
        }
    }

    /// Any number of `options`, `values` picked in order; `empty` says what none means,
    /// such as "No preference".
    pub fn tokens(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: Vec<PropertyOption>,
        values: Vec<SharedString>,
        empty: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            options,
            kind: Kind::Tokens {
                values,
                empty: empty.into(),
                loose: false,
            },
            width: PICKER_WIDTH,
            creatable: false,
            editable: false,
            adds: false,
        }
    }

    /// Draws a tokens property as `TokenPicker` does: each value its own pill, without the
    /// group's track and name, and a `+` that adds one of the values not picked yet.
    pub fn loose(mut self) -> Self {
        if let Kind::Tokens { loose, .. } = &mut self.kind {
            *loose = true;
        }
        self
    }

    /// Typed text that matches no option's label becomes a value of its own (`onCreate`,
    /// `creatable`): the picker ends with a `Create “…”` row while it does.
    pub fn creatable(mut self) -> Self {
        self.creatable = true;
        self
    }

    /// Each loose token's value is a button that asks the host to edit it (`onEdit`), with
    /// [`PropertyTokenEvent::Edit`], such as opening a deploy in its Composer.
    pub fn editable(mut self) -> Self {
        self.editable = true;
        self
    }

    /// The loose tokens' `+` asks the host for a new one (`onAdd`), with
    /// [`PropertyTokenEvent::Add`], in place of the picker.
    pub fn adds(mut self) -> Self {
        self.adds = true;
        self
    }

    /// The options not picked yet.
    fn remaining(&self) -> Vec<PropertyOption> {
        let picked = self.values();
        self.options
            .iter()
            .filter(|option| !picked.contains(&option.value))
            .cloned()
            .collect()
    }

    /// The icon on the pill while its option has none.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The picker's width, for options with a second line.
    pub fn picker_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn id(&self) -> &SharedString {
        &self.id
    }

    /// The picked values: one for a single choice.
    pub fn values(&self) -> Vec<SharedString> {
        match &self.kind {
            Kind::Single(value) => vec![value.clone()],
            Kind::Tokens { values, .. } => values.clone(),
        }
    }

    fn option(&self, value: &str) -> Option<&PropertyOption> {
        self.options
            .iter()
            .find(|option| option.value.as_ref() == value)
    }
}

/// What the picker tells its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyPickerEvent {
    /// The option with this value was picked; the picker closes after it.
    Pick(SharedString),
    /// A checkbox of a picker of several values: this value is now checked or not. The
    /// picker stays open for the next one.
    Toggle(SharedString, bool),
    /// The picker closed.
    Close,
    /// An entry of an option's context menu ([`PropertyOption::row_action`]): the option's
    /// value, then the entry's id. The picker stays open.
    Action(SharedString, SharedString),
}

/// The picker: its search, its options, what matches, and the highlight.
pub struct PropertyPicker {
    focus: FocusHandle,
    input: Entity<TextInput>,
    label: SharedString,
    options: Vec<PropertyOption>,
    value: Option<SharedString>,
    /// The checked values while it picks several (checkboxes that keep it open), else none.
    checked: Option<Vec<SharedString>>,
    width: f32,
    trigger_height: f32,
    align_end: bool,
    trigger_width: f32,
    /// Typed text that matches no option can be picked as a value of its own.
    creatable: bool,
    /// Indices into `options` that match the search, each group's together in the order the
    /// groups first appear.
    matched: Vec<usize>,
    active: Option<usize>,
    applied_query: String,
    open: bool,
    progress: SpringValue,
    animator: Animator,
    /// A row's context menu, and where in the window it hangs from: the ⋯ that opened it, or
    /// the pointer of the right click.
    row_menu: Entity<Menu>,
    row_menu_at: Option<Point<Pixels>>,
    /// Where the lit row's ⋯ sat in the window last frame, which its menu hangs from.
    more_anchor: AnchorSlot,
    /// Where the panel sat in the window last frame. The row menu is drawn inside it (the
    /// picker is in a deferred layer already, which gpui cannot nest), placed from it.
    panel_origin: Rc<Cell<Point<Pixels>>>,
}

impl EventEmitter<PropertyPickerEvent> for PropertyPicker {}

impl PropertyPicker {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let weak = cx.entity().downgrade();
        let input = cx.new(|cx| {
            TextInput::new(cx).bare().on_submit(move |_, _, cx| {
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| this.confirm(cx));
                }
            })
        });
        cx.observe(&input, |this, _, cx| this.on_query_changed(cx))
            .detach();
        Self {
            focus: cx.focus_handle(),
            input,
            label: SharedString::default(),
            options: Vec::new(),
            value: None,
            checked: None,
            width: PICKER_WIDTH,
            trigger_height: 28.0,
            align_end: false,
            trigger_width: 28.0,
            creatable: false,
            matched: Vec::new(),
            active: None,
            applied_query: String::new(),
            row_menu: cx.new(Menu::new),
            row_menu_at: None,
            more_anchor: AnchorSlot::default(),
            panel_origin: Rc::new(Cell::new(Point::default())),
            open: false,
            progress: SpringValue::new(0.0, SpringTier::Fast),
            animator: Animator::new(),
        }
    }

    /// What it picks: `label` names the search (`Set {label}…`), `value` is the picked
    /// option (none for tokens), and the panel is `width` wide.
    pub fn set_options(
        &mut self,
        label: impl Into<SharedString>,
        options: Vec<PropertyOption>,
        value: Option<SharedString>,
        width: f32,
        cx: &mut Context<Self>,
    ) {
        self.label = label.into();
        self.options = options;
        self.value = value;
        self.checked = None;
        self.creatable = false;
        self.width = width;
        let placeholder = format!("Set {}…", self.label.to_lowercase());
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder);
            cx.notify();
        });
        self.update_matches();
        cx.notify();
    }

    /// Picks several values, `checked` checked: each row is a checkbox, and a click or Enter
    /// toggles it and leaves the picker open, as gpui-kit's multiple `Select` does. A press
    /// outside or on its trigger closes it. Call after [`Self::set_options`].
    pub fn set_checked(&mut self, checked: Vec<SharedString>, cx: &mut Context<Self>) {
        self.checked = Some(checked);
        cx.notify();
    }

    /// Ends the options with a `Create “…”` row while the search matches no option's label,
    /// which picks the typed text. Call after [`Self::set_options`].
    pub fn set_creatable(&mut self, creatable: bool, cx: &mut Context<Self>) {
        self.creatable = creatable;
        cx.notify();
    }

    /// The text a `Create “…”` row would pick, while it shows.
    fn created(&self) -> Option<SharedString> {
        let text = self.applied_query.trim();
        let taken = self
            .options
            .iter()
            .any(|option| option.label.to_lowercase() == text.to_lowercase());
        (self.creatable && !text.is_empty() && !taken).then(|| SharedString::from(text.to_string()))
    }

    /// The matching options, then the create row while it shows.
    fn row_count(&self) -> usize {
        self.matched.len() + usize::from(self.created().is_some())
    }

    /// Electron PropertyPicker `align="end"`, using gpui-kit Popover placement semantics.
    pub fn set_align_end(&mut self, end: bool) {
        self.align_end = end;
    }

    /// The measured control width for right-aligned placement.
    pub fn set_trigger_width(&mut self, width: f32) {
        self.trigger_width = width;
    }

    /// The height of the control it hangs from.
    pub fn set_trigger_height(&mut self, height: f32) {
        self.trigger_height = height;
    }

    /// Opens with an empty search and the picked option lit, the search focused.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.clear_query(cx);
        self.active = self
            .value
            .as_ref()
            .and_then(|value| {
                self.matched
                    .iter()
                    .position(|index| self.options[*index].value == *value)
            })
            .or((!self.matched.is_empty()).then_some(0));
        self.progress.set_target(1.0);
        self.input.read(cx).focus_handle(cx).focus(window);
        cx.notify();
    }

    /// Closes without a change; the next open starts from an empty search.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.progress.set_target(0.0);
        self.clear_query(cx);
        self.close_row_menu(cx);
        cx.emit(PropertyPickerEvent::Close);
        cx.notify();
    }

    /// Opens the context menu of the option at `row`, hung from `at` in window coordinates:
    /// the ⋯ button that opened it, or the pointer of a right click.
    fn open_row_menu(&mut self, row: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(option) = self
            .matched
            .get(row)
            .map(|index| self.options[*index].clone())
        else {
            return;
        };
        if option.menu.is_empty() {
            return;
        }
        let weak = cx.entity().downgrade();
        let mut items = Vec::with_capacity(option.menu.len() + 1);
        for action in &option.menu {
            if action.rule_before {
                items.push(MenuItem::Separator);
            }
            let weak = weak.clone();
            let value = option.value.clone();
            let id = action.id.clone();
            items.push(MenuItem::Action(MenuEntry {
                label: action.label.clone(),
                icon: None,
                danger: action.danger,
                on_select: Rc::new(move |_, cx| {
                    let (value, id) = (value.clone(), id.clone());
                    let _ = weak.update(cx, |this, cx| {
                        this.close_row_menu(cx);
                        cx.emit(PropertyPickerEvent::Action(value, id));
                    });
                }),
            }));
        }
        self.active = Some(row);
        self.row_menu_at = Some(at);
        self.row_menu.update(cx, |menu, cx| {
            menu.set_menu(items);
            menu.set_width(0.0);
            menu.set_open(true);
            cx.notify();
        });
        cx.notify();
    }

    fn close_row_menu(&mut self, cx: &mut Context<Self>) {
        if self.row_menu.read(cx).is_open() {
            self.row_menu.update(cx, |menu, cx| {
                menu.set_open(false);
                cx.notify();
            });
        }
        self.row_menu_at = None;
    }

    /// Whether a row's context menu is up, which a press outside the picker closes alone.
    pub fn row_menu_open(&self, cx: &App) -> bool {
        self.row_menu_at.is_some() && self.row_menu.read(cx).is_open()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether it must stay drawn: open, or still playing out.
    pub fn is_presented(&self) -> bool {
        self.open || !self.progress.settled() || self.progress.value() > 0.001
    }

    pub fn query(&self, cx: &App) -> String {
        self.input.read(cx).text().to_string()
    }

    pub fn set_query(&mut self, query: impl Into<String>, cx: &mut Context<Self>) {
        let query = query.into();
        self.input.update(cx, |input, cx| input.set_text(query, cx));
        self.on_query_changed(cx);
    }

    /// The lit option's value.
    pub fn active_value(&self) -> Option<&SharedString> {
        self.active
            .and_then(|row| self.matched.get(row))
            .map(|index| &self.options[*index].value)
    }

    fn clear_query(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.applied_query.clear();
        self.update_matches();
    }

    fn on_query_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query == self.applied_query {
            return;
        }
        // A digit typed into the empty search picks that option.
        if self.applied_query.is_empty()
            && let Some(digit) = single_digit(&query)
            && digit <= self.matched.len()
        {
            self.choose(digit - 1, cx);
            return;
        }
        self.applied_query = query;
        self.update_matches();
        self.active = (self.row_count() > 0).then_some(0);
        cx.notify();
    }

    fn update_matches(&mut self) {
        let needle = self.applied_query.trim().to_lowercase();
        let found: Vec<usize> = (0..self.options.len())
            .filter(|index| self.options[*index].matches(&needle))
            .collect();
        // Rows of one group stay together, in the order the groups first appear.
        let mut groups: Vec<Option<SharedString>> = Vec::new();
        for index in &found {
            let group = &self.options[*index].group;
            if !groups.contains(group) {
                groups.push(group.clone());
            }
        }
        self.matched = groups
            .iter()
            .flat_map(|group| {
                found
                    .iter()
                    .copied()
                    .filter(|index| self.options[*index].group == *group)
                    .collect::<Vec<_>>()
            })
            .collect();
        let rows = self.row_count();
        if self.active.is_some_and(|row| row >= rows) {
            self.active = (rows > 0).then_some(0);
        }
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let len = self.row_count();
        if len == 0 {
            return;
        }
        let mut row = self.active.unwrap_or(if step >= 0 { len - 1 } else { 0 });
        // Pass over disabled rows; stay put when every row is.
        for _ in 0..len {
            row = (row as isize + step).rem_euclid(len as isize) as usize;
            if !self.row_disabled(row) {
                self.active = Some(row);
                break;
            }
        }
        cx.notify();
    }

    fn row_disabled(&self, row: usize) -> bool {
        self.matched
            .get(row)
            .is_some_and(|index| self.options[*index].is_disabled())
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.active {
            self.choose(row, cx);
        }
    }

    fn choose(&mut self, row: usize, cx: &mut Context<Self>) {
        let value = match self.matched.get(row) {
            Some(index) if self.options[*index].is_disabled() => return,
            Some(index) => self.options[*index].value.clone(),
            None if row == self.matched.len() => match self.created() {
                Some(text) => text,
                None => return,
            },
            None => return,
        };
        if let Some(checked) = self.checked.as_mut() {
            let on = !checked.contains(&value);
            if on {
                checked.push(value.clone());
            } else {
                checked.retain(|picked| picked != &value);
            }
            // A digit's shortcut leaves the digit in the search; the next one starts clean.
            if self.applied_query.is_empty() && single_digit(&self.query(cx)).is_some() {
                self.clear_query(cx);
            }
            cx.emit(PropertyPickerEvent::Toggle(value, on));
            cx.notify();
            return;
        }
        self.value = Some(value.clone());
        cx.emit(PropertyPickerEvent::Pick(value));
        self.close(cx);
    }

    fn row(
        &self,
        row: usize,
        option: &PropertyOption,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = option.disabled.clone();
        let lit = self.active == Some(row) && disabled.is_none();
        if option.action {
            return self.action_row(row, option, lit, theme, cx);
        }
        let mark = match &self.checked {
            Some(checked) => checkbox_mark(checked.contains(&option.value), 14.0, theme),
            None => radio_mark(self.value.as_ref() == Some(&option.value), 14.0, theme),
        };
        let tile = match &option.mark {
            Some(build) => div()
                .flex_none()
                .child(build(20.0, window, cx))
                .into_any_element(),
            None => IconTile::option(option.icon, &option.label).into_any_element(),
        };
        let mut text = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .child(div().truncate().child(option.label.clone()));
        if let Some(hint) = &option.hint {
            text = text.child(
                div()
                    .truncate()
                    .text_size(px(11.0))
                    .line_height(px(16.5))
                    .text_color(theme.color_text_muted)
                    .child(hint.clone()),
            );
        }
        div()
            .id(("property-option", row))
            .debug_selector(move || format!("property-option-{row}"))
            .w_full()
            .min_h(px(if option.hint.is_some() { 40.0 } else { 32.0 }))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(theme.radius_item))
            .text_color(if lit {
                theme.color_text_primary
            } else {
                theme.color_text_secondary
            })
            .when(lit, |row| row.bg(theme.color_surface_hover))
            .map(|line| match disabled {
                Some(reason) => line.opacity(0.5).tooltip(tooltip(reason)),
                None => line
                    // A row's menu is the row's: its path tooltip would open beside it.
                    .when(self.row_menu_at.is_none(), |line| {
                        line.when_some(option.tip.clone(), |line, tip| line.tooltip(tooltip(tip)))
                    })
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.active != Some(row) {
                            this.active = Some(row);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(row, cx))),
            })
            .when(!option.menu.is_empty(), |line| {
                line.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_row_menu(row, event.position, cx);
                    }),
                )
            })
            .child(mark)
            .child(tile)
            .child(text)
            .when(self.applied_query.is_empty() && row < 9, |line| {
                line.child(
                    div()
                        .flex_none()
                        .text_size(px(11.0))
                        .text_color(theme.color_text_muted)
                        .child((row + 1).to_string()),
                )
            })
            .when(lit && !option.menu.is_empty(), |line| {
                line.relative().child(self.more_button(row, theme, cx))
            })
            .into_any_element()
    }

    /// The ⋯ a lit row with a menu shows at its end: a fade from clear to the row's hover
    /// fill, so text running under it fades out instead of being cut, then a 24px ghost
    /// button on that fill that opens the row's menu under it.
    fn more_button(&self, row: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let fill = theme.color_surface_hover;
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .flex()
            .items_center()
            .rounded_r(px(theme.radius_item))
            .child(div().w(px(MORE_FADE)).h_full().bg(linear_gradient(
                90.0,
                linear_color_stop(fade(fill, 0.0), 0.0),
                linear_color_stop(fill, 1.0),
            )))
            .child(
                div()
                    .h_full()
                    .pr(px(4.0))
                    .flex()
                    .items_center()
                    .bg(fill)
                    .child(
                        div()
                            .id(("property-option-more", row))
                            .debug_selector(move || format!("property-option-more-{row}"))
                            .size(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.color_surface_active))
                            .child(icon_colored(
                                Icon::MoreHorizontal,
                                14.0,
                                theme.color_text_secondary,
                            ))
                            .child(self.more_anchor.probe())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                // The menu hangs from the button, not from the pointer in it.
                                let at = this
                                    .more_anchor
                                    .get()
                                    .map(|bounds| bounds.origin)
                                    .unwrap_or_else(|| event.position());
                                this.open_row_menu(row, at, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl PropertyPicker {
    /// A [`PropertyOption::action`] row: its 14px icon and label, 32px tall.
    fn action_row(
        &self,
        row: usize,
        option: &PropertyOption,
        lit: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = if lit {
            theme.color_text_primary
        } else {
            theme.color_text_secondary
        };
        div()
            .id(("property-action", row))
            .debug_selector(move || format!("property-action-{row}"))
            .w_full()
            .min_h(px(32.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(theme.radius_item))
            .cursor_pointer()
            .text_color(color)
            .when(lit, |row| row.bg(theme.color_surface_hover))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.active != Some(row) {
                    this.active = Some(row);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(row, cx)))
            .children(option.icon.map(|name| icon_colored(name, 14.0, color)))
            .child(div().truncate().child(option.label.clone()))
            .into_any_element()
    }

    /// The `Create “…”` row: the radio's slot left empty, a 12px muted `+` in a 14px slot,
    /// then the label.
    fn create_row(
        &self,
        row: usize,
        text: SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lit = self.active == Some(row);
        div()
            .id(("property-create", row))
            .w_full()
            .min_h(px(32.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(theme.radius_item))
            .cursor_pointer()
            .text_color(if lit {
                theme.color_text_primary
            } else {
                theme.color_text_secondary
            })
            .when(lit, |row| row.bg(theme.color_surface_hover))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.active != Some(row) {
                    this.active = Some(row);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(row, cx)))
            .child(div().flex_none().size(px(14.0)))
            .child(
                div()
                    .flex_none()
                    .min_w(px(14.0))
                    .flex()
                    .justify_center()
                    .child(icon_colored(Icon::Plus, 12.0, theme.color_text_muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(format!("Create “{text}”")),
            )
            .into_any_element()
    }
}

fn single_digit(text: &str) -> Option<usize> {
    let mut chars = text.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    first
        .to_digit(10)
        .filter(|digit| (1..=9).contains(digit))
        .map(|digit| digit as usize)
}

impl Focusable for PropertyPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PropertyPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dt = self
            .animator
            .dt(window, self.is_presented() && !self.progress.settled());
        if dt > 0.0 {
            self.progress.step(dt);
        }
        if !self.is_presented() {
            return div().into_any_element();
        }
        let theme = *Theme::global(cx);
        let t = self.progress.value().clamp(0.0, 1.0);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut group: Option<SharedString> = None;
        for (row, index) in self.matched.clone().into_iter().enumerate() {
            let option = self.options[index].clone();
            if option.group.is_some() && option.group != group {
                rows.push(
                    div()
                        .px(px(10.0))
                        .pt(px(8.0))
                        .pb(px(2.0))
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.color_text_muted)
                        .children(option.group.clone())
                        .into_any_element(),
                );
            }
            group = option.group.clone();
            rows.push(self.row(row, &option, &theme, window, cx));
        }
        if let Some(text) = self.created() {
            rows.push(self.create_row(self.matched.len(), text, &theme, cx));
        }
        let empty = rows.is_empty();
        let options_handle = window
            .use_keyed_state("property-options-scroll", cx, |_, _| {
                gpui::ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let list = crate::patterns::scroll_fade::fade_scroll(
            "property-options",
            &options_handle,
            theme.color_surface_subtle,
        )
        .column(|c| {
            c.max_h(px(OPTIONS_MAX_H))
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
        })
        .children(rows)
        .when(empty, |list| {
            list.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.color_text_muted)
                    .child("No match."),
            )
        });
        let body = div()
            .relative()
            .w(px(self.width))
            .bg(theme.color_surface_subtle)
            .flex()
            .flex_col()
            .text_size(px(13.0))
            .line_height(px(19.5))
            .child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme.color_border_subtle)
                    .child(self.input.clone()),
            )
            .child(list);
        let panel = div()
            .debug_selector(|| "property-picker-panel".into())
            .occlude()
            .key_context("PropertyPicker")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.confirm(cx)))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &text_input::Cancel, _, cx| this.close(cx)))
            // A press on a row's context menu, which floats outside the panel, keeps it open;
            // the menu closes itself on a press outside it.
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.row_menu_open(cx) {
                    return;
                }
                this.close(cx);
            }))
            .opacity(t)
            .child(floating_panel(body, theme.radius_menu, &theme))
            .relative()
            .child({
                let origin = self.panel_origin.clone();
                canvas(
                    move |bounds, _, _| origin.set(bounds.origin),
                    |_, _, _, _| {},
                )
                .absolute()
                // A size_full probe with no inset would sit at its static position in the
                // column, after the search and the list: the panel's bottom edge.
                .top_0()
                .left_0()
                .size_full()
            })
            .children(self.row_menu_at.map(|at| {
                let origin = self.panel_origin.get();
                div()
                    .absolute()
                    .left(at.x - origin.x)
                    .top(at.y - origin.y)
                    .child(self.row_menu.clone())
            }));
        let panel = hang(self.trigger_height + 4.0, (1.0 - t) * SLIDE, panel);
        if self.align_end {
            panel.align_end(self.trigger_width).into_any_element()
        } else {
            panel.into_any_element()
        }
    }
}

/// What the pills tell their host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyPillsEvent {
    /// The property with this id now holds these values (one for a single choice).
    Changed {
        id: SharedString,
        values: Vec<SharedString>,
    },
}

/// What a loose token asks of its host, apart from the values it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyTokenEvent {
    /// An [`Property::editable`] token's value was pressed.
    Edit {
        id: SharedString,
        value: SharedString,
    },
    /// The `+` of an [`Property::adds`] property was pressed.
    Add { id: SharedString },
    /// The ↗ of a token whose option [`PropertyOption::opens`] was pressed.
    Open {
        id: SharedString,
        value: SharedString,
    },
}

/// The row of pills and the one picker they share.
pub struct PropertyPills {
    properties: Vec<Property>,
    picker: Entity<PropertyPicker>,
    /// The property whose picker is open, or was last.
    opened: Option<usize>,
    /// Each property's pill (its add pill for tokens), as the last frame laid it out.
    anchors: Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>,
    closed_at: Option<(usize, Instant)>,
}

impl EventEmitter<PropertyPillsEvent> for PropertyPills {}
impl EventEmitter<PropertyTokenEvent> for PropertyPills {}

impl PropertyPills {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let picker = cx.new(PropertyPicker::new);
        cx.subscribe(&picker, |this, _, event, cx| match event {
            PropertyPickerEvent::Pick(value) => this.picked(value.clone(), cx),
            PropertyPickerEvent::Toggle(value, on) => this.toggled(value.clone(), *on, cx),
            PropertyPickerEvent::Close => {
                if let Some(index) = this.opened {
                    this.closed_at = Some((index, Instant::now()));
                }
                cx.notify();
            }
            // Pills give their options no context menu.
            PropertyPickerEvent::Action(..) => {}
        })
        .detach();
        Self {
            properties: Vec::new(),
            picker,
            opened: None,
            anchors: Rc::default(),
            closed_at: None,
        }
    }

    /// The properties, in order. An open picker closes if its property is gone.
    pub fn set_properties(&mut self, properties: Vec<Property>, cx: &mut Context<Self>) {
        self.properties = properties;
        self.anchors
            .borrow_mut()
            .resize(self.properties.len(), None);
        // An open checkbox picker shows what its property holds now, which its host may
        // have changed in answer to the last toggle.
        if let Some(Kind::Tokens {
            values,
            loose: false,
            ..
        }) = self
            .opened
            .and_then(|index| self.properties.get(index))
            .map(|property| &property.kind)
            && self.picker.read(cx).is_open()
        {
            let values = values.clone();
            self.picker
                .update(cx, |picker, cx| picker.set_checked(values, cx));
        }
        if let Some(index) = self.opened
            && index >= self.properties.len()
        {
            self.picker.update(cx, |picker, cx| picker.close(cx));
            self.opened = None;
        }
        cx.notify();
    }

    pub fn properties(&self) -> &[Property] {
        &self.properties
    }

    /// Whether a picker is open.
    pub fn is_picking(&self, cx: &App) -> bool {
        self.picker.read(cx).is_open()
    }

    /// The open picker, hung from its pill. Draw it outside any scrolling body that holds
    /// the pills; it is none while no picker shows.
    pub fn overlay(&self, cx: &App) -> Option<AnyElement> {
        if !self.picker.read(cx).is_presented() {
            return None;
        }
        let anchor = (*self.anchors.borrow().get(self.opened?)?)?;
        Some(window_layer(
            div().size_full().child(
                div()
                    .absolute()
                    .left(anchor.origin.x)
                    .top(anchor.origin.y)
                    .w(anchor.size.width)
                    .h(anchor.size.height)
                    .child(self.picker.clone()),
            ),
        ))
    }

    /// Opens the picker of property `index`, or closes it when it is the open one.
    pub fn toggle(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.picker.read(cx).is_open();
        if open && self.opened == Some(index) {
            self.picker.update(cx, |picker, cx| picker.close(cx));
            return;
        }
        if !open
            && let Some((closed, at)) = self.closed_at
            && closed == index
            && at.elapsed() < REOPEN_GUARD
        {
            return;
        }
        let Some(property) = self.properties.get(index) else {
            return;
        };
        let (value, checked) = match &property.kind {
            Kind::Single(value) => (Some(value.clone()), None),
            Kind::Tokens { loose: true, .. } => (None, None),
            Kind::Tokens { values, .. } => (None, Some(values.clone())),
        };
        let options = match &property.kind {
            Kind::Tokens { loose: true, .. } => property.remaining(),
            _ => property.options.clone(),
        };
        let (label, width, creatable) =
            (property.label.clone(), property.width, property.creatable);
        let height = self
            .anchors
            .borrow()
            .get(index)
            .copied()
            .flatten()
            .map_or(28.0, |bounds| f32::from(bounds.size.height));
        self.opened = Some(index);
        self.picker.update(cx, |picker, cx| {
            picker.set_options(label, options, value, width, cx);
            picker.set_creatable(creatable, cx);
            if let Some(checked) = checked {
                picker.set_checked(checked, cx);
            }
            picker.set_trigger_height(height);
            picker.open(window, cx);
        });
        cx.notify();
    }

    fn picked(&mut self, value: SharedString, cx: &mut Context<Self>) {
        let Some(property) = self.opened.and_then(|index| self.properties.get_mut(index)) else {
            return;
        };
        match &mut property.kind {
            Kind::Single(current) => *current = value,
            Kind::Tokens { values, .. } => {
                if !values.contains(&value) {
                    values.push(value);
                }
            }
        }
        let event = PropertyPillsEvent::Changed {
            id: property.id.clone(),
            values: property.values(),
        };
        cx.emit(event);
        cx.notify();
    }

    fn toggled(&mut self, value: SharedString, on: bool, cx: &mut Context<Self>) {
        let Some(property) = self.opened.and_then(|index| self.properties.get_mut(index)) else {
            return;
        };
        if let Kind::Tokens { values, .. } = &mut property.kind {
            values.retain(|picked| picked != &value);
            if on {
                values.push(value);
            }
        }
        let event = PropertyPillsEvent::Changed {
            id: property.id.clone(),
            values: property.values(),
        };
        cx.emit(event);
        cx.notify();
    }

    fn remove(&mut self, index: usize, value: &SharedString, cx: &mut Context<Self>) {
        let Some(property) = self.properties.get_mut(index) else {
            return;
        };
        if let Kind::Tokens { values, .. } = &mut property.kind {
            values.retain(|picked| picked != value);
        }
        let event = PropertyPillsEvent::Changed {
            id: property.id.clone(),
            values: property.values(),
        };
        cx.emit(event);
        cx.notify();
    }

    /// `pill` with the box it laid out in recorded as property `index`'s anchor.
    fn anchored(&self, index: usize, pill: impl IntoElement) -> AnyElement {
        let anchors = self.anchors.clone();
        div()
            .relative()
            .flex_none()
            .whitespace_nowrap()
            .child(pill)
            .child(
                canvas(
                    move |bounds, _, _| {
                        if let Some(slot) = anchors.borrow_mut().get_mut(index) {
                            *slot = Some(bounds);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element()
    }
}

/// A pill's 14px mark: the option's own, else its icon.
fn pill_mark(
    option: Option<&PropertyOption>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let option = option?;
    option.mark.as_ref().map(|build| {
        div()
            .flex_none()
            .child(build(14.0, window, cx))
            .into_any_element()
    })
}

/// What a loose token shows and does besides its value and remove.
struct TokenParts {
    mark: Option<AnyElement>,
    label: SharedString,
    /// Muted after the label, such as a deploy's state.
    hint: Option<SharedString>,
    /// The value is a button.
    edit: Option<crate::Handler>,
    /// The ↗ segment: its name and what it does.
    open: Option<(SharedString, crate::Handler)>,
}

/// A segment of a token that lights on hover (`.pw-filter-pill__remove`, and the value while
/// it is a button): `fill` and `ink` from its pointer.
fn token_segment(
    id: gpui::ElementId,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<crate::pointer::PointerState>, f32, f32) {
    let pointer = use_pointer_timed(id, PointerTiming::item(theme), window, cx);
    let (fill, ink) = {
        let state = pointer.read(cx);
        (state.hover(), state.hover_color())
    };
    (pointer, fill, ink)
}

/// One `TokenPicker` token (`.pw-filter-pill`): the texture pill of the filter bar, 2px of
/// frame and face around its segments, the value (its 13px mark, the 12px medium label, and
/// its hint muted, `4px 8px` in, 10px at the start; a button that edits the token where the
/// property is editable), an ↗ that opens it outside where its option leads there, and
/// remove (a 12px ×, `0 6px` in, on a subtle rule), each lighting on hover.
fn token_pill(
    id: impl Into<gpui::ElementId>,
    parts: TokenParts,
    remove: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = *Theme::global(cx);
    let id: gpui::ElementId = id.into();
    let TokenParts {
        mark,
        label,
        hint,
        edit,
        open,
    } = parts;
    let (pointer, fill, ink) = token_segment(id.clone(), &theme, window, cx);
    let content = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .pl(px(10.0))
        .pr(px(8.0))
        .py(px(4.0))
        .rounded_l(px(TOKEN_RADIUS - 1.0))
        .children(mark.map(|mark| div().flex_none().child(mark)))
        .child(label.clone())
        .children(hint.map(|hint| {
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.color_text_muted)
                .child(hint)
        }));
    let value = match edit {
        Some(edit) => {
            let selector = format!("{id}-edit");
            let value_id = gpui::ElementId::Name(selector.clone().into());
            let (value_pointer, value_fill, _) =
                token_segment(value_id.clone(), &theme, window, cx);
            track(
                content
                    .id(value_id)
                    .debug_selector(move || selector.clone())
                    .cursor_pointer()
                    .bg(fade(theme.color_surface_hover, value_fill))
                    .tooltip(tooltip(format!("Edit {label}")))
                    .on_click(move |_, window, cx| edit(window, cx)),
                &value_pointer,
                true,
            )
            .into_any_element()
        }
        None => content.into_any_element(),
    };
    let opener = open.map(|(name, open)| {
        let selector = format!("{id}-open");
        let open_id = gpui::ElementId::Name(selector.clone().into());
        let (open_pointer, open_fill, open_ink) =
            token_segment(open_id.clone(), &theme, window, cx);
        track(
            div()
                .id(open_id)
                .debug_selector(move || selector.clone())
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .px(px(6.0))
                .border_l_1()
                .border_color(theme.color_border_subtle)
                .bg(fade(theme.color_surface_hover, open_fill))
                .cursor_pointer()
                .tooltip(tooltip(name))
                .child(icon_colored(
                    Icon::ArrowUpRight01Icon,
                    12.0,
                    mix(theme.color_text_muted, theme.color_text_primary, open_ink),
                ))
                .on_click(move |_, window, cx| open(window, cx)),
            &open_pointer,
            true,
        )
    });
    div()
        .relative()
        .flex_none()
        .flex()
        .p(px(2.0))
        .rounded(px(TOKEN_RADIUS))
        .bg(face(theme.face_neutral.top, theme.face_neutral.bottom))
        .shadow(material::control_drop(&theme))
        .text_size(px(12.0))
        .line_height(px(14.4))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.color_text_primary)
        .whitespace_nowrap()
        .child(value)
        .children(opener)
        .child(track(
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .px(px(6.0))
                .border_l_1()
                .border_color(theme.color_border_subtle)
                .rounded_r(px(TOKEN_RADIUS - 1.0))
                .bg(fade(theme.color_surface_hover, fill))
                .cursor_pointer()
                .tooltip(tooltip(format!("Remove {label}")))
                .child(icon_colored(
                    Icon::X,
                    12.0,
                    mix(theme.color_text_muted, theme.color_text_primary, ink),
                ))
                .on_click(move |_, window, cx| remove(window, cx)),
            &pointer,
            true,
        ))
        .child(material::edge(Edge::Strong, TOKEN_RADIUS, &theme))
        .into_any_element()
}

impl Render for PropertyPills {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::global(cx);
        let view = cx.entity().downgrade();
        let mut row = div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(PILL_GAP));
        for (index, property) in self.properties.clone().into_iter().enumerate() {
            let toggle = {
                let view = view.clone();
                move |window: &mut Window, cx: &mut App| {
                    if let Some(view) = view.upgrade() {
                        view.update(cx, |this, cx| this.toggle(index, window, cx));
                    }
                }
            };
            match &property.kind {
                Kind::Single(value) => {
                    let option = property.option(value);
                    let label =
                        option.map_or(property.label.clone(), |option| option.label.clone());
                    let mut pill = Button::new(("property-pill", index), ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .label(label)
                        .on_click(toggle);
                    if let Some(mark) = pill_mark(option, window, cx) {
                        pill = pill.leading(mark);
                    } else if let Some(name) =
                        option.and_then(|option| option.icon).or(property.icon)
                    {
                        pill = pill.icon(name);
                    }
                    row = row.child(self.anchored(index, pill));
                }
                Kind::Tokens {
                    values,
                    empty,
                    loose: true,
                } => {
                    for (slot, value) in values.iter().enumerate() {
                        let option = property.option(value);
                        let label = option.map_or(value.clone(), |option| option.label.clone());
                        let remove = {
                            let view = view.clone();
                            let value = value.clone();
                            move |_: &mut Window, cx: &mut App| {
                                if let Some(view) = view.upgrade() {
                                    view.update(cx, |this, cx| this.remove(index, &value, cx));
                                }
                            }
                        };
                        let mark = pill_mark(option, window, cx).or_else(|| {
                            option.and_then(|option| option.icon).map(|name| {
                                icon_colored(name, 13.0, theme.color_text_muted).into_any_element()
                            })
                        });
                        let ask = |event: PropertyTokenEvent| -> crate::Handler {
                            let view = view.clone();
                            Rc::new(move |_, cx| {
                                if let Some(view) = view.upgrade() {
                                    view.update(cx, |_, cx| cx.emit(event.clone()));
                                }
                            })
                        };
                        let parts = TokenParts {
                            mark,
                            label,
                            hint: option.and_then(|option| option.hint.clone()),
                            edit: property.editable.then(|| {
                                ask(PropertyTokenEvent::Edit {
                                    id: property.id.clone(),
                                    value: value.clone(),
                                })
                            }),
                            open: option.and_then(|option| option.opens.clone()).map(|name| {
                                let open = ask(PropertyTokenEvent::Open {
                                    id: property.id.clone(),
                                    value: value.clone(),
                                });
                                (name, open)
                            }),
                        };
                        row = row.child(token_pill(
                            ("property-token", index * 1000 + slot),
                            parts,
                            remove,
                            window,
                            cx,
                        ));
                    }
                    let remaining =
                        !property.remaining().is_empty() || property.creatable || property.adds;
                    if values.is_empty() || remaining {
                        let toggle: crate::Handler = if property.adds {
                            let view = view.clone();
                            let id = property.id.clone();
                            Rc::new(move |_, cx| {
                                if let Some(view) = view.upgrade() {
                                    let id = id.clone();
                                    view.update(cx, |_, cx| {
                                        cx.emit(PropertyTokenEvent::Add { id })
                                    });
                                }
                            })
                        } else {
                            Rc::new(toggle)
                        };
                        let mut add = Button::new(("property-add", index), ButtonKind::Secondary)
                            .on_click(move |window, cx| toggle(window, cx));
                        add = if values.is_empty() {
                            let add = add.size(ButtonSize::Sm).label(empty.clone());
                            match property.icon {
                                Some(name) => add.icon(name),
                                None => add,
                            }
                        } else {
                            add.size(ButtonSize::Icon)
                                .icon(Icon::Plus)
                                .tooltip(format!("Add {}", property.label.to_lowercase()))
                        };
                        row = row.child(self.anchored(index, add.disabled(!remaining)));
                    }
                }
                Kind::Tokens { values, empty, .. } => {
                    // One group per property, as `ActiveFilterBar`'s track holds its pills:
                    // the property's icon and name, its values as pills that remove them, then
                    // `+`, so two lists of the same options read apart.
                    let mut group =
                        div()
                            .relative()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(2.0))
                            .rounded(px(GROUP_RADIUS))
                            .bg(face(theme.field_fill_top, theme.field_fill_bottom))
                            .shadow(material::control_drop(&theme))
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .pl(px(10.0))
                                    .pr(px(6.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.color_text_muted)
                                    .whitespace_nowrap()
                                    .children(property.icon.map(|name| {
                                        icon_colored(name, 13.0, theme.color_text_muted)
                                    }))
                                    .child(property.label.clone()),
                            );
                    if values.is_empty() {
                        group = group.child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .text_size(px(12.0))
                                .text_color(theme.color_text_secondary)
                                .whitespace_nowrap()
                                .child(empty.clone()),
                        );
                    }
                    for (slot, value) in values.iter().enumerate() {
                        let option = property.option(value);
                        let label = option.map_or(value.clone(), |option| option.label.clone());
                        let remove = {
                            let view = view.clone();
                            let value = value.clone();
                            move |_: &mut Window, cx: &mut App| {
                                if let Some(view) = view.upgrade() {
                                    view.update(cx, |this, cx| this.remove(index, &value, cx));
                                }
                            }
                        };
                        let mut token = Button::new(
                            ("property-token", index * 1000 + slot),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Sm)
                        .label(label.clone())
                        .tooltip(format!("Remove {label}"))
                        .trailing(icon_colored(Icon::X, 12.0, theme.color_text_muted))
                        .on_click(remove);
                        if let Some(mark) = pill_mark(option, window, cx) {
                            token = token.leading(mark);
                        } else if let Some(name) = option.and_then(|option| option.icon) {
                            token = token.icon(name);
                        }
                        group = group.child(div().flex_none().whitespace_nowrap().child(token));
                    }
                    let remaining = !property.options.is_empty();
                    let add = Button::new(("property-add", index), ButtonKind::Ghost)
                        .size(ButtonSize::Icon)
                        .icon(Icon::Plus)
                        .tooltip(format!("Add to {}", property.label.to_lowercase()))
                        .disabled(!remaining)
                        .on_click(toggle);
                    group = group.child(self.anchored(index, add)).child(material::edge(
                        Edge::Strong,
                        GROUP_RADIUS,
                        &theme,
                    ));
                    row = row.child(group);
                }
            }
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, SharedString, TestAppContext, VisualTestContext, px};

    use super::{
        Property, PropertyOption, PropertyPicker, PropertyPickerEvent, PropertyPills,
        PropertyPillsEvent, PropertyTokenEvent,
    };

    fn tiers() -> Vec<PropertyOption> {
        vec![
            PropertyOption::new("", "Any tier"),
            PropertyOption::new("easy", "Easy"),
            PropertyOption::new("normal", "Normal").hint("most tasks"),
            PropertyOption::new("hard", "Hard"),
        ]
    }

    fn picker(cx: &mut TestAppContext) -> (Entity<PropertyPicker>, &mut VisualTestContext) {
        cx.update(crate::init);
        let (view, cx) = cx.add_window_view(|_, cx| PropertyPicker::new(cx));
        view.update_in(cx, |this, window, cx| {
            this.set_options("Lowest tier", tiers(), Some("normal".into()), 240.0, cx);
            this.open(window, cx);
        });
        (view, cx)
    }

    fn events(
        view: &Entity<PropertyPicker>,
        cx: &mut VisualTestContext,
    ) -> Rc<RefCell<Vec<PropertyPickerEvent>>> {
        let seen: Rc<RefCell<Vec<PropertyPickerEvent>>> = Rc::default();
        let sink = seen.clone();
        cx.update(|_, cx| {
            cx.subscribe(view, move |_, event: &PropertyPickerEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });
        seen
    }

    #[gpui::test]
    fn a_link_picker_aligns_to_its_triggers_right_edge(cx: &mut TestAppContext) {
        use gpui::{AppContext as _, IntoElement, div, prelude::*, size};
        let view = cx.update(|cx| cx.new(PropertyPicker::new));
        let picker = view.clone();
        let mut visual = crate::test_support::open(cx, size(900.0, 600.0), move |_, _| {
            div()
                .absolute()
                .left(px(400.0))
                .top(px(40.0))
                .w(px(28.0))
                .h(px(28.0))
                .child(picker.clone())
                .into_any_element()
        });
        visual.update(|window, cx| {
            view.update(cx, |picker, cx| {
                picker.set_options("Link doc", tiers(), None, 240.0, cx);
                picker.set_trigger_width(28.0);
                picker.set_align_end(true);
                picker.open(window, cx);
            })
        });
        crate::test_support::draw(&mut visual);
        assert_eq!(
            view.read_with(&visual, |picker, _| picker.panel_origin.get().x),
            px(188.0)
        );
        view.update(&mut visual, |picker, cx| {
            picker.set_align_end(false);
            cx.notify();
        });
        crate::test_support::draw(&mut visual);
        assert_eq!(
            view.read_with(&visual, |picker, _| picker.panel_origin.get().x),
            px(400.0)
        );
    }

    #[gpui::test]
    fn it_opens_on_the_picked_option_and_wraps(cx: &mut TestAppContext) {
        let (view, cx) = picker(cx);
        view.update(cx, |this, cx| {
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some("normal"));
            this.step(1, cx);
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some("hard"));
            this.step(1, cx);
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some(""));
            this.step(-1, cx);
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some("hard"));
        });
    }

    #[gpui::test]
    fn a_disabled_option_is_passed_over_and_cannot_be_picked(cx: &mut TestAppContext) {
        let (view, cx) = picker(cx);
        let seen = events(&view, cx);
        view.update(cx, |this, cx| {
            let mut options = tiers();
            options[3] = PropertyOption::new("hard", "Hard").disabled("Needs a classifier");
            this.set_options("Lowest tier", options, Some("normal".into()), 240.0, cx);
            this.active = Some(2);
            this.step(1, cx);
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some(""));
            this.step(-1, cx);
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some("normal"));
            this.choose(3, cx);
        });
        assert!(seen.borrow().is_empty(), "a disabled row picks nothing");
    }

    #[gpui::test]
    fn a_row_action_opens_on_a_right_click_and_reports_its_option(cx: &mut TestAppContext) {
        let (view, cx) = picker(cx);
        let seen = events(&view, cx);
        view.update(cx, |this, cx| {
            let mut options = tiers();
            options[1] = PropertyOption::new("easy", "Easy").row_action("remove", "Remove", true);
            this.set_options("Lowest tier", options, Some("normal".into()), 240.0, cx);
            this.open_row_menu(0, gpui::point(px(10.0), px(10.0)), cx);
            assert!(
                !this.row_menu_open(cx),
                "a row with no actions opens no menu"
            );
            this.open_row_menu(1, gpui::point(px(10.0), px(10.0)), cx);
            assert!(this.row_menu_open(cx));
        });
        // The menu's entry reports the option and the action, and the picker stays open.
        let entry = view.update(cx, |this, cx| {
            let menu = this.row_menu.read(cx);
            menu.entries().first().cloned().expect("an entry")
        });
        cx.update(|window, cx| (entry.on_select)(window, cx));
        assert_eq!(
            seen.borrow().as_slice(),
            [PropertyPickerEvent::Action("easy".into(), "remove".into())]
        );
        view.update(cx, |this, cx| {
            assert!(this.is_open());
            assert!(!this.row_menu_open(cx));
        });
    }

    /// The row menu hangs from the ⋯ it came from, and stays in the window: it flips up at
    /// the bottom edge and back inside at the right one.
    #[gpui::test]
    fn a_rows_menu_hangs_from_its_more_button_inside_the_window(cx: &mut TestAppContext) {
        use gpui::{AppContext as _, IntoElement, Modifiers, div, prelude::*, size};

        let view = cx.update(|cx| cx.new(PropertyPicker::new));
        let picker = view.clone();
        let mut visual = crate::test_support::open(cx, size(600.0, 500.0), move |_, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(60.0))
                .w(px(240.0))
                .h(px(28.0))
                .child(picker.clone())
                .into_any_element()
        });
        visual.update(|window, cx| {
            view.update(cx, |picker, cx| {
                let options = vec![
                    PropertyOption::new("repo", "repo")
                        .tooltip("/tmp/repo")
                        .row_action("reveal", "Reveal in Finder", false)
                        .row_rule()
                        .row_action("remove", "Remove repository", true),
                    PropertyOption::new("add", "Add repository").action(),
                ];
                picker.set_options("Repository", options, None, 320.0, cx);
                picker.open(window, cx);
            })
        });
        crate::test_support::draw(&mut visual);

        // The row's ⋯ shows on hover; its menu hangs from its own lower left corner.
        let row = visual.debug_bounds("property-option-0").expect("the row");
        visual.simulate_mouse_move(row.center(), None, Modifiers::none());
        crate::test_support::draw(&mut visual);
        let more = visual
            .debug_bounds("property-option-more-0")
            .expect("the row's ⋯");
        view.update(&mut visual, |picker, cx| {
            let at = picker.more_anchor.get().expect("the ⋯'s bounds").origin;
            picker.open_row_menu(0, at, cx);
        });
        crate::test_support::draw(&mut visual);
        let menu = visual.debug_bounds("menu-panel").expect("the row's menu");
        assert_eq!(menu.left(), more.left(), "the menu left its ⋯");
        assert!(
            menu.top() >= more.bottom(),
            "the menu covers the ⋯ it came from: {menu:?} under {more:?}"
        );
        assert!(menu.right() <= px(600.0), "the menu runs past the window");
        assert!(menu.bottom() <= px(500.0), "the menu runs past the window");

        // No room below: the menu opens above the point and stays inside the window.
        view.update(&mut visual, |picker, cx| {
            picker.open_row_menu(0, gpui::point(px(300.0), px(470.0)), cx);
        });
        crate::test_support::draw(&mut visual);
        let menu = visual.debug_bounds("menu-panel").expect("the row's menu");
        assert!(
            menu.bottom() <= px(470.0),
            "the menu did not flip up at the window's end: {menu:?}"
        );
        assert!(menu.top() >= px(0.0), "the menu runs past the window");

        // Past the right edge: it comes back inside, still under the point.
        view.update(&mut visual, |picker, cx| {
            picker.open_row_menu(0, gpui::point(px(590.0), px(100.0)), cx);
        });
        crate::test_support::draw(&mut visual);
        let menu = visual.debug_bounds("menu-panel").expect("the row's menu");
        assert!(
            menu.right() <= px(600.0),
            "the menu hangs off the window's right edge: {menu:?}"
        );
    }

    #[test]
    fn a_rule_sets_the_next_row_action_apart() {
        let option = PropertyOption::new("repo", "repo")
            .row_rule()
            .row_action("reveal", "Reveal", false)
            .row_rule()
            .row_action("remove", "Remove", true)
            .tooltip("/tmp/repo");
        let rules: Vec<bool> = option.menu.iter().map(|a| a.rule_before).collect();
        assert_eq!(rules, [false, true], "no rule leads the menu");
        assert_eq!(option.tip.as_ref().map(|t| t.as_ref()), Some("/tmp/repo"));
    }

    #[gpui::test]
    fn search_matches_labels_and_hints(cx: &mut TestAppContext) {
        let (view, cx) = picker(cx);
        view.update(cx, |this, cx| {
            this.set_query("most", cx);
            assert_eq!(this.matched.len(), 1);
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some("normal"));
            this.set_query("zzz", cx);
            assert!(this.matched.is_empty());
            assert_eq!(this.active_value(), None);
        });
    }

    #[gpui::test]
    fn a_digit_picks_and_escape_closes_without_a_change(cx: &mut TestAppContext) {
        let (view, cx) = picker(cx);
        let seen = events(&view, cx);
        view.update(cx, |this, cx| this.set_query("2", cx));
        assert_eq!(
            seen.borrow().as_slice(),
            [
                PropertyPickerEvent::Pick("easy".into()),
                PropertyPickerEvent::Close
            ]
        );
        view.update_in(cx, |this, window, cx| {
            assert!(!this.is_open());
            assert_eq!(this.query(cx), "");
            this.open(window, cx);
            this.set_query("ha", cx);
            this.close(cx);
            this.open(window, cx);
            assert_eq!(this.query(cx), "", "a closed search starts empty again");
            assert_eq!(this.active_value().map(|v| v.as_ref()), Some("easy"));
        });
        assert_eq!(seen.borrow().len(), 3);
    }

    #[gpui::test]
    fn pills_report_a_pick_and_a_removed_token(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let (view, cx) = cx.add_window_view(|_, cx| PropertyPills::new(cx));
        let seen: Rc<RefCell<Vec<PropertyPillsEvent>>> = Rc::default();
        let sink = seen.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &PropertyPillsEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });
        let agents = vec![
            PropertyOption::new("codex", "codex"),
            PropertyOption::new("claude", "claude"),
        ];
        // Events reach their subscribers once each update ends, as each click does.
        view.update_in(cx, |this, window, cx| {
            this.set_properties(
                vec![
                    Property::single("tier", "Lowest tier", tiers(), ""),
                    Property::tokens("prefer", "Prefer", agents, vec![], "No preference"),
                ],
                cx,
            );
            this.toggle(0, window, cx);
            assert!(this.is_picking(cx));
            this.picker
                .update(cx, |picker, cx| picker.set_query("4", cx));
        });
        view.update_in(cx, |this, window, cx| {
            assert!(!this.is_picking(cx));
            assert_eq!(
                this.properties[0].values(),
                vec![SharedString::from("hard")]
            );
            this.closed_at = None;
            this.toggle(1, window, cx);
            this.picker.update(cx, |picker, cx| {
                assert_eq!(picker.matched.len(), 2);
                picker.confirm(cx);
            });
            // A checkbox picker stays open for the next value.
            assert!(this.is_picking(cx));
        });
        view.update(cx, |this, cx| {
            assert_eq!(
                this.properties[1].values(),
                vec![SharedString::from("codex")]
            );
            this.remove(1, &"codex".into(), cx);
        });
        assert_eq!(
            seen.borrow().as_slice(),
            [
                PropertyPillsEvent::Changed {
                    id: "tier".into(),
                    values: vec!["hard".into()]
                },
                PropertyPillsEvent::Changed {
                    id: "prefer".into(),
                    values: vec!["codex".into()]
                },
                PropertyPillsEvent::Changed {
                    id: "prefer".into(),
                    values: vec![]
                },
            ]
        );
    }

    #[gpui::test]
    fn groups_keep_together_and_a_new_name_can_be_created(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let (view, cx) = cx.add_window_view(|_, cx| PropertyPicker::new(cx));
        let seen = events(&view, cx);
        view.update_in(cx, |this, window, cx| {
            let options = vec![
                PropertyOption::new("none", "None"),
                PropertyOption::new("web", "web").group("Account"),
                PropertyOption::new("api", "api").group("In this repository"),
                PropertyOption::new("docs", "docs").group("Account"),
            ];
            this.set_options("Target", options, None, 320.0, cx);
            this.set_creatable(true, cx);
            this.open(window, cx);
            let order: Vec<&str> = this
                .matched
                .iter()
                .map(|index| this.options[*index].value.as_ref())
                .collect();
            assert_eq!(order, ["none", "web", "docs", "api"]);
            assert_eq!(
                this.row_count(),
                4,
                "no create row while the search is empty"
            );
            // An option's label, whatever its case, is not created again.
            this.set_query("API", cx);
            assert_eq!(this.row_count(), 1);
            this.set_query("worker", cx);
            assert_eq!(this.matched.len(), 0);
            assert_eq!(this.row_count(), 1);
            this.confirm(cx);
        });
        assert_eq!(
            seen.borrow().as_slice(),
            [
                PropertyPickerEvent::Pick("worker".into()),
                PropertyPickerEvent::Close
            ]
        );
    }

    #[gpui::test]
    fn tokens_ask_to_edit_add_and_open(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let (view, cx) = cx.add_window_view(|_, cx| PropertyPills::new(cx));
        let seen: Rc<RefCell<Vec<PropertyTokenEvent>>> = Rc::default();
        let sink = seen.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &PropertyTokenEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });
        view.update(cx, |this, cx| {
            let deploys =
                vec![PropertyOption::new("0", "Vercel · Production").opens("Open in Vercel")];
            this.set_properties(
                vec![
                    Property::tokens(
                        "deploys",
                        "Deploys",
                        deploys,
                        vec!["0".into()],
                        "Where it runs",
                    )
                    .loose()
                    .editable()
                    .adds(),
                ],
                cx,
            );
        });
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, selector: &'static str| {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        };
        click(cx, "property-token-0-edit");
        click(cx, "property-token-0-open");
        click(cx, "property-add-0");
        assert_eq!(
            seen.borrow().as_slice(),
            [
                PropertyTokenEvent::Edit {
                    id: "deploys".into(),
                    value: "0".into()
                },
                PropertyTokenEvent::Open {
                    id: "deploys".into(),
                    value: "0".into()
                },
                PropertyTokenEvent::Add {
                    id: "deploys".into()
                },
            ]
        );
    }
}

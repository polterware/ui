//! The Composer whole (`composer.tsx`'s `Composer`): the one dialog a record is created or
//! edited in, on a [`modal_layer`](super::modal_layer).
//!
//! It looks like the Solid `Composer` on the [`composer_card`]: the title (18px semibold,
//! wrapping), then the description (13.5px secondary, at least `rows={3}`'s 60px, its own
//! lines kept), the labelled fields ([`ComposerSpec::field`], such as a target date), the
//! [`PropertyPills`] 4px lower, and the Why field, every field a `.pw-composer__field` on the
//! dialog's own surface, 10px apart. The footer (`.pw-dialog-footer`) holds Create more
//! (a small [`Switch`] and its 12.5px secondary label, 8px apart) and a quiet action, 12px
//! apart, then the submit, together at its end. Every text button wears the texture face, as
//! the app's `TextureFaceProvider` sets it: the submit the primary tone (the info blue) and the
//! action the neutral one. It fades in and out with the scrim on [`DialogPresence`]'s
//! motion.
//!
//! It behaves like gpui-kit's `Dialog` holding a form: Enter in the title moves into the
//! description (or submits a Composer without one), Cmd+Enter submits from anywhere in it, and
//! Escape, Close, or a press on the scrim closes it unless a write is under way. Submit asks
//! the host with [`ComposerEvent::Submit`] and waits for [`Composer::finish`]: a write that
//! failed keeps the draft, and one that went through closes the Composer, or clears it for
//! the next record while Create more is on. The host owns every write and the properties,
//! which it hears of through [`ComposerEvent::Property`] and sets back.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Focusable, IntoElement,
    KeyDownEvent, Render, SharedString, Window, div, prelude::*, px,
};

use super::composer::{composer_card, dialog_footer, solid_composer_field};
use super::create_more::create_more;
use super::dialog::DialogPresence;
use super::discard_prompt::{DISCARD_QUESTION, discard_prompt};
use super::property_pills::{Property, PropertyPills, PropertyPillsEvent};
use super::shell::modal_layer;
use crate::Dismiss;
use crate::button::{Button, ButtonKind, ButtonSize};
use crate::switch::Switch;
use crate::text_input::{self, TextInput};
use crate::theme::Theme;

/// The description's greatest height before it scrolls (`max-h-[280px]`).
const DESCRIPTION_MAX_H: f32 = 280.0;
/// The description's least height (`min-height: 60px`, `rows={3}`).
const DESCRIPTION_MIN_H: f32 = 60.0;

/// What a person typed; the host adds the properties it owns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerDraft {
    pub title: String,
    pub description: String,
    pub why: String,
    /// The labelled fields, in the spec's order.
    pub fields: Vec<String>,
}

/// What a Composer opens as: its words, which parts it shows, and the values it starts from
/// (`ComposerProps`).
#[derive(Clone, Debug)]
pub struct ComposerSpec {
    crumbs: Vec<SharedString>,
    title_placeholder: SharedString,
    description_placeholder: Option<SharedString>,
    why_placeholder: Option<SharedString>,
    submit_label: SharedString,
    create_more: bool,
    can_submit: bool,
    action: Option<SharedString>,
    initial: ComposerDraft,
    /// Each labelled field's label and placeholder (`ComposerField`).
    fields: Vec<(SharedString, SharedString)>,
    date_fields: Vec<usize>,
}

impl ComposerSpec {
    /// A Composer with only its title, `submit_label` on its submit, and Create more.
    pub fn new(
        title_placeholder: impl Into<SharedString>,
        submit_label: impl Into<SharedString>,
    ) -> Self {
        Self {
            crumbs: Vec::new(),
            title_placeholder: title_placeholder.into(),
            description_placeholder: None,
            why_placeholder: None,
            submit_label: submit_label.into(),
            create_more: true,
            can_submit: true,
            action: None,
            initial: ComposerDraft::default(),
            fields: Vec::new(),
            date_fields: Vec::new(),
        }
    }

    /// Electron `ComposerProps.canSubmit`: additionally gates button and keyboard submission.
    pub fn can_submit(mut self, allowed: bool) -> Self {
        self.can_submit = allowed;
        self
    }

    /// Where the record goes (`ComposerProps.crumbs`). Electron currently uses only the
    /// final crumb as its accessible heading; GPUI also shows the supplied path above Title.
    pub fn crumbs(mut self, crumbs: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.crumbs = crumbs.into_iter().map(Into::into).collect();
        self
    }

    /// A labelled text field under the description (`ComposerField`), such as a target date;
    /// its value starts from the initial draft's `fields` and comes back in the draft's.
    pub fn field(
        mut self,
        label: impl Into<SharedString>,
        placeholder: impl Into<SharedString>,
    ) -> Self {
        self.fields.push((label.into(), placeholder.into()));
        self
    }

    /// A date field using the shared calendar, returned as ISO in `ComposerDraft.fields`.
    pub fn date_field(mut self, label: impl Into<SharedString>) -> Self {
        self.date_fields.push(self.fields.len());
        self.fields.push((label.into(), "Choose date".into()));
        self
    }

    /// Shows the description, with this placeholder.
    pub fn description(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.description_placeholder = Some(placeholder.into());
        self
    }

    /// Shows the Why field, with this placeholder.
    pub fn why(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.why_placeholder = Some(placeholder.into());
        self
    }

    /// An edit: no Create more.
    pub fn edit(mut self) -> Self {
        self.create_more = false;
        self
    }

    /// A quiet action at the start of the footer, such as Remove rule: see
    /// [`ComposerEvent::Action`].
    pub fn action(mut self, label: impl Into<SharedString>) -> Self {
        self.action = Some(label.into());
        self
    }

    /// The values the fields start from, such as a record being edited.
    pub fn initial(mut self, initial: ComposerDraft) -> Self {
        self.initial = initial;
        self
    }
}

/// What the Composer tells its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerEvent {
    /// Write this draft, then answer with [`Composer::finish`]; the Composer waits, busy.
    Submit(ComposerDraft),
    /// The property with this id now holds these values; set them back with
    /// [`Composer::set_properties`].
    Property {
        id: SharedString,
        values: Vec<SharedString>,
    },
    /// The footer's action was clicked.
    Action,
    /// It closed: Close, Escape, the scrim, or a write that went through.
    Closed,
}

pub struct Composer {
    spec: ComposerSpec,
    title: Entity<TextInput>,
    description: Entity<TextInput>,
    why: Entity<TextInput>,
    /// The spec's labelled fields, made as it opens.
    fields: Vec<Entity<TextInput>>,
    dates: Vec<(usize, Entity<crate::date_picker::DatePicker>)>,
    pills: Entity<PropertyPills>,
    more: Entity<Switch>,
    presence: DialogPresence,
    /// The description's own scroll once it passes its 280px cap.
    description_scroll: gpui::ScrollHandle,
    busy: bool,
    on_expand: Option<crate::Handler>,
    /// Draws the card where it is declared, open and still, instead of on a modal layer.
    inline: bool,
    /// The title takes the focus on the next frame: the next record after Create more.
    refocus: bool,
    body: Option<ComposerBody>,
    /// Host content above the title, such as the Card and Run tabs.
    header: Option<ComposerBody>,
    /// A close was asked for while the draft still holds something: it asks first.
    confirm_discard: bool,
}

/// `ComposerProps.body`: host content below the properties, such as a template grid.
pub type ComposerBody = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let view = cx.entity().downgrade();
        let title = cx.new(|cx| {
            TextInput::new(cx)
                .bare()
                .title()
                .wrap()
                .on_submit(move |_, window, cx| {
                    let view = view.clone();
                    // After the field's own update, which is still running.
                    window.defer(cx, move |window, cx| {
                        let _ = view.update(cx, |this, cx| this.title_entered(window, cx));
                    });
                })
        });
        let description = cx.new(|cx| TextInput::new(cx).description().multiline());
        let why = cx.new(|cx| TextInput::new(cx).inline());
        for field in [&title, &description, &why] {
            cx.observe(field, |_, _, cx| cx.notify()).detach();
        }
        let pills = cx.new(PropertyPills::new);
        cx.observe(&pills, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&pills, |_, _, event: &PropertyPillsEvent, cx| {
            let PropertyPillsEvent::Changed { id, values } = event;
            cx.emit(ComposerEvent::Property {
                id: id.clone(),
                values: values.clone(),
            });
        })
        .detach();
        let more = cx.new(|cx| Switch::new(false, cx).small());
        cx.observe(&more, |_, _, cx| cx.notify()).detach();
        Self {
            spec: ComposerSpec::new("", ""),
            title,
            description,
            why,
            fields: Vec::new(),
            dates: Vec::new(),
            pills,
            more,
            presence: DialogPresence::new(),
            description_scroll: gpui::ScrollHandle::new(),
            busy: false,
            on_expand: None,
            inline: false,
            refocus: false,
            body: None,
            header: None,
            confirm_discard: false,
        }
    }

    /// Draws it where it is declared, open and at rest, rather than over the window: a
    /// capture's Composer.
    pub fn inline(mut self) -> Self {
        self.inline = true;
        self.presence = DialogPresence::shown();
        self
    }

    /// Sets the optional body slot, as in Electron's Composer. Apps own its data and actions.
    pub fn set_body(&mut self, body: Option<ComposerBody>) {
        self.body = body;
    }

    /// Sets the slot above the title, such as the Card and Run tabs a create dialog switches
    /// between. Apps own its data and actions.
    pub fn set_header(&mut self, header: Option<ComposerBody>) {
        self.header = header;
    }

    /// Changes what the submit button says, as a dialog's tabs change what it creates.
    pub fn set_submit_label(&mut self, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.spec.submit_label = label.into();
        cx.notify();
    }

    /// Shows or hides Create more, as a dialog whose tabs do not both create records needs.
    pub fn set_create_more(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.spec.create_more != enabled {
            self.spec.create_more = enabled;
            cx.notify();
        }
    }

    /// Changes the description's placeholder, as a dialog's tabs change the field's meaning.
    pub fn set_description_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.spec.description_placeholder = Some(placeholder.into());
        cx.notify();
    }

    /// Opens it as `spec` says, with `properties`, the fields set to its initial values and
    /// the title focused.
    pub fn open(
        &mut self,
        spec: ComposerSpec,
        properties: Vec<Property>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = spec.initial.clone();
        let fields = [
            (&self.title, spec.title_placeholder.clone(), initial.title),
            (
                &self.description,
                spec.description_placeholder.clone().unwrap_or_default(),
                initial.description,
            ),
            (
                &self.why,
                spec.why_placeholder.clone().unwrap_or_default(),
                initial.why,
            ),
        ];
        for (field, placeholder, text) in fields {
            field.update(cx, |field, cx| {
                field.set_placeholder(placeholder);
                field.set_text(text, cx);
            });
        }
        self.fields = spec
            .fields
            .iter()
            .enumerate()
            .map(|(index, (_, placeholder))| {
                let text = initial_field(&spec.initial, index);
                let placeholder = placeholder.clone();
                let field = cx.new(|cx| {
                    let mut field = TextInput::new(cx).inline();
                    field.set_placeholder(placeholder);
                    field.set_text(text, cx);
                    field
                });
                cx.observe(&field, |_, _, cx| cx.notify()).detach();
                field
            })
            .collect();
        self.dates = spec
            .date_fields
            .iter()
            .map(|index| {
                let index = *index;
                let value =
                    crate::date_picker::DatePicker::parse(&initial_field(&spec.initial, index));
                let picker = cx.new(|cx| {
                    let mut picker = crate::date_picker::DatePicker::new(cx);
                    picker.set_value(value, cx);
                    picker
                });
                cx.observe(&picker, |_, _, cx| cx.notify()).detach();
                (index, picker)
            })
            .collect();
        self.spec = spec;
        self.busy = false;
        self.set_properties(properties, cx);
        self.presence.set_open(true);
        self.title.focus_handle(cx).focus(window);
        cx.notify();
    }

    /// Optional expand action for an existing record, as Electron `Composer.onExpand`.
    pub fn set_on_expand(&mut self, handler: Option<crate::Handler>) {
        self.on_expand = handler;
    }

    /// The property pills, as the host holds them now.
    pub fn set_properties(&mut self, properties: Vec<Property>, cx: &mut Context<Self>) {
        self.pills
            .update(cx, |pills, cx| pills.set_properties(properties, cx));
    }

    /// Keeps the description's caret in its scrolled box while it is typed in.
    fn reveal_description_caret(&self, window: &Window, cx: &App) {
        let input = self.description.read(cx);
        if !input.focus_handle(cx).is_focused(window) {
            return;
        }
        let end = input.selection().end;
        let (Some(caret), view) = (
            input.range_bounds(end..end),
            self.description_scroll.bounds(),
        ) else {
            return;
        };
        if view.size.height <= px(0.0) {
            return;
        }
        let offset = self.description_scroll.offset();
        let line = px(20.0);
        if caret.bottom() + px(4.0) > view.bottom() {
            let y = offset.y - (caret.bottom() + px(4.0) - view.bottom());
            self.description_scroll.set_offset(gpui::point(offset.x, y));
        } else if caret.top() < view.top() && caret.bottom() - line < view.top() {
            let y = (offset.y + (view.top() - caret.top())).min(px(0.0));
            self.description_scroll.set_offset(gpui::point(offset.x, y));
        }
    }

    pub fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Whether a submit waits for its write.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// Closes it, whatever is under way, and says so with [`ComposerEvent::Closed`].
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.presence.set_open(false) {
            self.busy = false;
            self.confirm_discard = false;
            cx.emit(ComposerEvent::Closed);
            cx.notify();
        }
    }

    /// Whether the fields hold anything a close would throw away.
    pub fn is_dirty(&self, cx: &App) -> bool {
        let text = |field: &Entity<TextInput>| !field.read(cx).text().trim().is_empty();
        text(&self.title)
            || self
                .spec
                .description_placeholder
                .as_ref()
                .is_some_and(|_| text(&self.description))
            || self
                .spec
                .why_placeholder
                .as_ref()
                .is_some_and(|_| text(&self.why))
            || self.fields.iter().any(text)
            || self
                .dates
                .iter()
                .any(|(_, picker)| picker.read(cx).value().is_some())
    }

    /// Whether it is asking before it throws a draft away.
    pub fn is_confirming_discard(&self) -> bool {
        self.confirm_discard
    }

    /// Keeps the draft: the answer to the discard question.
    pub fn keep_editing(&mut self, cx: &mut Context<Self>) {
        if self.confirm_discard {
            self.confirm_discard = false;
            cx.notify();
        }
    }

    /// Throws the draft away: the answer to the discard question.
    pub fn discard(&mut self, cx: &mut Context<Self>) {
        self.confirm_discard = false;
        self.close(cx);
    }

    /// Answers a [`ComposerEvent::Submit`]: `written` false keeps the draft to try again;
    /// true closes it, or clears the fields for the next record while Create more is on.
    pub fn finish(&mut self, written: bool, cx: &mut Context<Self>) {
        self.busy = false;
        self.confirm_discard = false;
        if written {
            if self.spec.create_more && self.more.read(cx).is_on() {
                for field in [&self.title, &self.description, &self.why]
                    .into_iter()
                    .chain(&self.fields)
                {
                    field.update(cx, |field, cx| field.set_text("", cx));
                }
                for (_, picker) in &self.dates {
                    picker.update(cx, |picker, cx| picker.set_value(None, cx));
                }
                self.refocus = true;
            } else {
                self.close(cx);
            }
        }
        cx.notify();
    }

    /// The draft as typed, trimmed.
    pub fn draft(&self, cx: &App) -> ComposerDraft {
        let text = |field: &Entity<TextInput>| field.read(cx).text().trim().to_string();
        ComposerDraft {
            title: text(&self.title),
            description: if self.spec.description_placeholder.is_some() {
                text(&self.description)
            } else {
                String::new()
            },
            why: if self.spec.why_placeholder.is_some() {
                text(&self.why)
            } else {
                String::new()
            },
            fields: self
                .fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    self.dates.iter().find(|(i, _)| *i == index).map_or_else(
                        || text(field),
                        |(_, picker)| {
                            picker
                                .read(cx)
                                .value()
                                .map(|d| d.to_string())
                                .unwrap_or_default()
                        },
                    )
                })
                .collect(),
        }
    }

    /// Updates Electron's `canSubmit` as required properties change.
    pub fn set_can_submit(&mut self, allowed: bool, cx: &mut Context<Self>) {
        if self.spec.can_submit != allowed {
            self.spec.can_submit = allowed;
            cx.notify();
        }
    }

    fn can_submit(&self, cx: &App) -> bool {
        self.spec.can_submit && !self.busy && !self.title.read(cx).text().trim().is_empty()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.can_submit(cx) {
            return;
        }
        self.busy = true;
        cx.emit(ComposerEvent::Submit(self.draft(cx)));
        cx.notify();
    }

    /// Close, Escape, or the scrim: nothing while a write is under way, and a draft it still
    /// holds asks before it goes.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.confirm_discard {
            self.keep_editing(cx);
            return;
        }
        if self.is_dirty(cx) {
            self.confirm_discard = true;
            cx.notify();
            return;
        }
        self.close(cx);
    }

    fn title_entered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.spec.description_placeholder.is_some() {
            self.description.focus_handle(cx).focus(window);
        } else {
            self.submit(cx);
        }
    }

    fn create_more(&self, cx: &mut Context<Self>) -> AnyElement {
        create_more("composer-create-more", self.more.clone(), cx)
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.presence.is_present() {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.refocus) {
            self.title.focus_handle(cx).focus(window);
        }
        let pose = self.presence.frame(window);
        let theme = *Theme::global(cx);
        let view = cx.entity().downgrade();
        let mut start = Vec::new();
        if self.spec.create_more {
            start.push(self.create_more(cx));
        }
        if let Some(label) = self.spec.action.clone() {
            let view = view.clone();
            start.push(
                Button::new("composer-action", ButtonKind::Secondary)
                    .size(ButtonSize::Sm)
                    .label(label)
                    .disabled(self.busy)
                    .on_click(move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.emit(ComposerEvent::Action));
                    })
                    .into_any_element(),
            );
        }
        let submit = Button::new("composer-submit", ButtonKind::Primary)
            .size(ButtonSize::Sm)
            .label(self.spec.submit_label.clone())
            .disabled(!self.can_submit(cx))
            .on_click({
                let view = view.clone();
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.submit(cx));
                }
            })
            .into_any_element();
        let close: crate::Handler = {
            let view = view.clone();
            std::rc::Rc::new(move |_, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.dismiss(cx));
            })
        };
        let mut card = composer_card(self.spec.submit_label.clone(), pose.opacity, 0.0, &theme)
            .scale(pose.scale)
            .root_scaled()
            .on_close(close.clone())
            .on_expand(self.on_expand.clone());
        if let Some(header) = &self.header {
            card = card.child(header(window, cx));
        }
        if self.confirm_discard {
            let keep: crate::Handler = {
                let view = view.clone();
                std::rc::Rc::new(move |_, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.keep_editing(cx));
                })
            };
            let discard: crate::Handler = {
                let view = view.clone();
                std::rc::Rc::new(move |_, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.discard(cx));
                })
            };
            card = card.child(discard_prompt(
                "composer-discard",
                DISCARD_QUESTION,
                keep,
                discard,
                &theme,
            ));
        }
        if !self.spec.crumbs.is_empty() {
            card = card.child(
                div()
                    .id("composer-crumbs")
                    .debug_selector(|| "composer-crumbs".into())
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pr(px(32.0))
                    .text_size(px(12.0))
                    .text_color(theme.color_text_muted)
                    .children(self.spec.crumbs.iter().enumerate().map(|(index, crumb)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(index > 0, |part| {
                                part.child(crate::icons::icon(
                                    crate::icons::Icon::ChevronRight,
                                    12.0,
                                    cx,
                                ))
                            })
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(crumb.clone()),
                            )
                    })),
            );
        }
        card = card.child(
            div()
                .when(self.on_expand.is_some(), |title| title.pr(px(72.0)))
                .child(self.title.clone()),
        );
        if self.spec.description_placeholder.is_some() {
            let description = self.description.clone();
            self.reveal_description_caret(window, cx);
            card = card.child(
                div()
                    .id("composer-description")
                    .min_h(px(DESCRIPTION_MIN_H))
                    // `max-h-[280px] overflow-y-auto`: a long description scrolls in place.
                    .max_h(px(DESCRIPTION_MAX_H))
                    .overflow_y_scroll()
                    .track_scroll(&self.description_scroll)
                    .cursor_text()
                    // A press under the lines still lands in the field, as a textarea's does.
                    .on_click(move |_, window, cx| {
                        description.focus_handle(cx).focus(window);
                    })
                    .child(self.description.clone()),
            );
        }
        for (index, ((label, _), field)) in self.spec.fields.iter().zip(&self.fields).enumerate() {
            let control = self.dates.iter().find(|(i, _)| *i == index).map_or_else(
                || field.clone().into_any_element(),
                |(_, picker)| picker.clone().into_any_element(),
            );
            card = card.child(solid_composer_field(label.clone(), control, &theme));
        }
        if !self.pills.read(cx).properties().is_empty() {
            card = card.child(div().pt(px(4.0)).child(self.pills.clone()));
        }
        if let Some(body) = &self.body {
            card = card.child(body(window, cx));
        }
        if self.spec.why_placeholder.is_some() {
            card = card.child(solid_composer_field("Why", self.why.clone(), &theme));
        }
        for (_, picker) in &self.dates {
            picker.update(cx, |picker, _| picker.set_disabled(self.busy));
        }
        let date_overlays = self
            .dates
            .iter()
            .filter_map(|(_, picker)| crate::date_picker::DatePicker::overlay(picker, window, cx))
            .collect::<Vec<_>>();
        let card = card
            .footer(dialog_footer(start, [submit], &theme))
            .overlay(Some(
                div()
                    .children(date_overlays)
                    .children(self.pills.read(cx).overlay(cx))
                    .into_any_element(),
            ));
        let body = div()
            .key_context("Composer")
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.dismiss(cx)))
            // Escape in a field that has nothing of its own to cancel.
            .on_action(cx.listener(|this, _: &text_input::Cancel, _, cx| this.dismiss(cx)))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let keys = &event.keystroke;
                if keys.key == "enter" && (keys.modifiers.platform || keys.modifiers.control) {
                    cx.stop_propagation();
                    this.submit(cx);
                }
            }))
            .child(card);
        if self.inline {
            return body.into_any_element();
        }
        modal_layer(pose.opacity, self.presence.is_open(), close, body, &theme)
    }
}

/// The initial text of labelled field `index`.
fn initial_field(initial: &ComposerDraft, index: usize) -> String {
    initial.fields.get(index).cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::{Composer, ComposerDraft, ComposerEvent, ComposerSpec};
    use crate::test_support::draw;

    #[gpui::test]
    fn crumbs_are_preserved_when_the_composer_opens(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("Milestone name", "Save").crumbs([
            "Milestones",
            "Beta",
            "Rename milestone",
        ]);
        let (view, _, cx) = composer(cx, spec);
        draw(cx);
        assert!(
            cx.debug_bounds("composer-crumbs").is_some(),
            "the path is visible above Title"
        );
        view.read_with(cx, |composer, _| {
            assert_eq!(
                composer.spec.crumbs,
                vec!["Milestones", "Beta", "Rename milestone"]
            );
        });
    }

    #[gpui::test]
    fn date_field_preserves_iso_and_escape_closes_only_its_calendar(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("Milestone name", "Create milestone")
            .date_field("Target date")
            .initial(ComposerDraft {
                title: "Beta".into(),
                fields: vec!["2026-12-01".into()],
                ..Default::default()
            });
        let (view, events, cx) = composer(cx, spec);
        let picker = view.read_with(cx, |composer, _| composer.dates[0].1.clone());
        cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
        crate::test_support::settle(cx);
        assert!(cx.debug_bounds("date-picker-panel").is_some());
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |composer, cx| {
            assert!(composer.is_open());
            assert!(!picker.read(cx).is_open());
            assert_eq!(composer.draft(cx).fields, vec!["2026-12-01"]);
        });
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(submits(&events)[0].fields, vec!["2026-12-01"]);
    }

    #[gpui::test]
    fn required_properties_gate_button_and_keyboard_submission(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("Resource name", "Add deploy").can_submit(false);
        let (view, events, cx) = composer(cx, spec);
        cx.simulate_input("api");
        cx.simulate_keystrokes("enter cmd-enter");
        assert!(submits(&events).is_empty());
        cx.update(|_, cx| view.update(cx, |c, cx| c.set_can_submit(true, cx)));
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(submits(&events).len(), 1);
    }

    type Events = Rc<RefCell<Vec<ComposerEvent>>>;

    /// A Composer opened as `spec` says, and the events it sent.
    fn composer(
        cx: &mut TestAppContext,
        spec: ComposerSpec,
    ) -> (Entity<Composer>, Events, &mut VisualTestContext) {
        cx.update(crate::init);
        let (composer, cx) = cx.add_window_view(|_, cx| Composer::new(cx));
        let events: Events = Rc::default();
        let sink = events.clone();
        cx.update(|window, cx| {
            cx.subscribe(&composer, move |_, event: &ComposerEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
            composer.update(cx, |composer, cx| {
                composer.open(spec, Vec::new(), window, cx)
            });
        });
        draw(cx);
        (composer, events, cx)
    }

    fn submits(events: &Events) -> Vec<ComposerDraft> {
        events
            .borrow()
            .iter()
            .filter_map(|event| match event {
                ComposerEvent::Submit(draft) => Some(draft.clone()),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn enter_moves_into_the_description_and_cmd_enter_submits_the_draft(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("Doc title", "Create doc")
            .description("Write in Markdown…")
            .why("Optional");
        let (composer, events, cx) = composer(cx, spec);
        cx.simulate_input(" Runbook ");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("one");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("two");
        assert!(submits(&events).is_empty(), "Enter submits nothing");
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(
            submits(&events),
            [ComposerDraft {
                title: "Runbook".into(),
                description: "one\ntwo".into(),
                why: String::new(),
                fields: Vec::new(),
            }]
        );
        // Busy, it neither submits again nor closes.
        cx.simulate_keystrokes("cmd-enter escape");
        assert_eq!(submits(&events).len(), 1);
        assert!(cx.update(|_, cx| composer.read(cx).is_open()));
        // A failed write keeps the draft; one that went through closes it.
        cx.update(|_, cx| composer.update(cx, |c, cx| c.finish(false, cx)));
        assert_eq!(
            cx.update(|_, cx| composer.read(cx).draft(cx).title),
            "Runbook"
        );
        cx.update(|_, cx| composer.update(cx, |c, cx| c.finish(true, cx)));
        assert!(!cx.update(|_, cx| composer.read(cx).is_open()));
        assert_eq!(events.borrow().last(), Some(&ComposerEvent::Closed));
    }

    #[gpui::test]
    fn a_labelled_field_starts_from_the_draft_and_comes_back_in_it(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("Milestone name", "Create milestone")
            .field("Target date", "YYYY-MM-DD")
            .initial(ComposerDraft {
                fields: vec!["2026-12-01".into()],
                ..ComposerDraft::default()
            });
        let (_, events, cx) = composer(cx, spec);
        cx.simulate_input("Beta");
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(submits(&events)[0].fields, ["2026-12-01".to_string()]);
    }

    #[gpui::test]
    fn a_composer_with_only_a_title_submits_on_enter_and_escape_closes_it(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("The API returns only declared fields", "Save rule")
            .edit()
            .initial(ComposerDraft {
                title: "Keep one writer".into(),
                ..ComposerDraft::default()
            });
        let (composer, events, cx) = composer(cx, spec);
        cx.simulate_keystrokes("enter");
        assert_eq!(submits(&events)[0].title, "Keep one writer");
        cx.update(|_, cx| composer.update(cx, |c, cx| c.finish(false, cx)));
        // A failed write keeps the draft; Escape asks before it throws the draft away.
        cx.simulate_keystrokes("escape");
        assert!(cx.update(|_, cx| composer.read(cx).is_confirming_discard()));
        cx.update(|_, cx| composer.update(cx, |c, cx| c.discard(cx)));
        assert!(!cx.update(|_, cx| composer.read(cx).is_open()));
        assert_eq!(events.borrow().last(), Some(&ComposerEvent::Closed));
    }

    #[gpui::test]
    fn escape_on_a_half_filled_composer_asks_before_discarding(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("Doc title", "Create doc").description("Write in Markdown…");
        let (composer, events, cx) = composer(cx, spec);
        // Empty, Escape closes without asking.
        cx.simulate_keystrokes("escape");
        assert!(!cx.update(|_, cx| composer.read(cx).is_open()));
        assert_eq!(events.borrow().last(), Some(&ComposerEvent::Closed));

        // Half-filled, Escape asks; Keep editing keeps the draft.
        cx.update(|window, cx| {
            composer.update(cx, |composer, cx| {
                composer.open(
                    ComposerSpec::new("Doc title", "Create doc").description("Write in Markdown…"),
                    Vec::new(),
                    window,
                    cx,
                )
            });
        });
        crate::test_support::draw(cx);
        cx.simulate_input("Draft");
        cx.simulate_keystrokes("escape");
        assert!(cx.update(|_, cx| composer.read(cx).is_open()));
        assert!(cx.update(|_, cx| composer.read(cx).is_confirming_discard()));
        assert_eq!(
            cx.update(|_, cx| composer.read(cx).draft(cx).title),
            "Draft"
        );
        cx.simulate_keystrokes("escape");
        assert!(cx.update(|_, cx| {
            let composer = composer.read(cx);
            composer.is_open() && !composer.is_confirming_discard()
        }));
        // Discard closes without saving.
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| composer.update(cx, |composer, cx| composer.discard(cx)));
        assert!(!cx.update(|_, cx| composer.read(cx).is_open()));
        assert_eq!(events.borrow().last(), Some(&ComposerEvent::Closed));
        assert!(
            !events
                .borrow()
                .iter()
                .any(|event| matches!(event, ComposerEvent::Submit(_))),
            "discarding writes nothing"
        );
    }

    #[gpui::test]
    fn create_more_clears_the_fields_for_the_next_record(cx: &mut TestAppContext) {
        let spec = ComposerSpec::new("Decision title", "Create decision");
        let (composer, events, cx) = composer(cx, spec);
        cx.update(|window, cx| {
            let more = composer.read(cx).more.clone();
            more.update(cx, |more, cx| more.toggle(window, cx));
        });
        cx.simulate_input("First");
        cx.simulate_keystrokes("enter");
        assert_eq!(submits(&events).len(), 1);
        cx.update(|_, cx| composer.update(cx, |c, cx| c.finish(true, cx)));
        assert!(cx.update(|_, cx| composer.read(cx).is_open()));
        assert_eq!(cx.update(|_, cx| composer.read(cx).draft(cx).title), "");
        // An empty title submits nothing.
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(submits(&events).len(), 1);
    }
}

//! `IconRail` (`.pw-icon-rail`): the app's first column, a 48px strip of icon-only buttons
//! that is always visible. Each row is a 30px square in a 48px column; the open rail item wears
//! `--color-surface-selected` and primary ink, the others stay muted and light up on hover.
//! A row's label is its tooltip. [`icon_rail`] stacks the rows at the top, pins the ones it is
//! given as `footer` to the bottom, and lets the empty space between them drag the window.
//!
//! The rail draws no background of its own: it sits on the window's glass, as the sidebar does,
//! so the vibrancy shows through both columns.

use std::rc::Rc;

use gpui::{AnyElement, App, ElementId, IntoElement, SharedString, Window, div, prelude::*, px};

use crate::Handler;
use crate::icons::{Icon, icon_colored};
use crate::pointer::{PointerTiming, track_with_hover, use_pointer_timed};
use crate::theme::{Theme, fade, mix};
use crate::window_drag::WindowDragRegion;

/// The rail's width, and the button a row draws.
pub const ICON_RAIL_WIDTH: f32 = 48.0;
const ROW: f32 = 30.0;
const ICON: f32 = 16.0;

/// One icon button of the rail: an icon, its label for the tooltip, and whether it is the
/// open surface.
#[derive(IntoElement)]
pub struct IconRailItem {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    active: bool,
    on_click: Option<Handler>,
}

impl IconRailItem {
    pub fn new(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            active: false,
            on_click: None,
        }
    }

    /// The open surface (`aria-current="page"`).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for IconRailItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *Theme::global(cx);
        let pointer = use_pointer_timed(self.id.clone(), PointerTiming::item(&theme), window, cx);
        let (hover, press) = {
            let state = pointer.read(cx);
            (state.hover(), state.press())
        };
        let rest = if self.active {
            theme.color_surface_selected
        } else {
            fade(theme.color_surface_hover, 0.0)
        };
        let fill = mix(
            mix(rest, theme.color_surface_hover, hover),
            theme.color_surface_active,
            press,
        );
        let engaged = if self.active { 1.0 } else { hover.max(press) };
        let ink = mix(theme.color_text_muted, theme.color_text_primary, engaged);

        let row = div()
            .id(self.id.clone())
            .window_drag_control()
            .size(px(ROW))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(theme.radius_item))
            .bg(fill)
            .text_color(ink)
            .cursor_pointer()
            .tooltip(crate::tooltip::tooltip(self.label.clone()))
            .child(icon_colored(self.icon, ICON, ink));
        let row = track_with_hover(row, &pointer, true, None);
        match self.on_click {
            Some(handler) => row.on_click(move |event, window, cx| {
                if event.standard_click() {
                    handler(window, cx);
                }
            }),
            None => row,
        }
    }
}

/// The rail: `top` rows under the traffic lights, a stretch of draggable glass, then `footer`
/// rows pinned to the bottom.
pub fn icon_rail(
    id: impl Into<ElementId>,
    top: Vec<AnyElement>,
    footer: Vec<AnyElement>,
) -> impl IntoElement {
    div()
        .id(id.into())
        .w(px(ICON_RAIL_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .pt(px(8.0))
        .pb(px(8.0))
        .gap(px(4.0))
        .children(top)
        .child(div().flex_1().w_full().min_h(px(8.0)).window_drag_region())
        .children(footer)
}

/// A hairline between the rail's groups, 20px of room on each side.
pub fn rail_divider(theme: &Theme) -> AnyElement {
    div()
        .flex_none()
        .my(px(6.0))
        .w(px(20.0))
        .h(px(1.0))
        .bg(theme.color_border)
        .into_any_element()
}

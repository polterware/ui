//! Bots on the CPU and on the GPU side by side, in their states, expressions, and looks,
//! beside each glyph state the shaders port at three moments.
//!
//! Each pair is the same avatar at the same time: the left one is the CPU card-stack blit
//! painted as an image, the right one goes through `paint_bot_gpu`'s custom shaders. Without
//! the `gpu-bots` feature the right one falls back to the same CPU image, so the page still
//! builds and shows the reference twice.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Corners, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, RenderImage, SharedString, Style, Window, div, prelude::*, px,
};
use polterware_ui::bots::{
    Avatar, BotAvatarState, BotAvatarType, Expression, Look, MascotMood, avatar_canvas_bounds,
    render_image_from_rgba_premultiplied,
};
use polterware_ui::bots_gpu::{BotPaintCache, paint_bot_gpu_cached};

use super::super::Example;

/// The moment every card-stack preview is drawn at: settled, before the first blink.
const PREVIEW_SECONDS: f64 = 0.6;
const SIZE_PX: f32 = 40.0;
/// The glyph rows are smaller so every state and kind fits beside the face rows.
const GLYPH_SIZE_PX: f32 = 26.0;

/// One avatar, painted by the CPU path or handed to the GPU path.
struct Preview {
    id: ElementId,
    kind: BotAvatarType,
    state: BotAvatarState,
    expression: Option<Expression>,
    look: Option<Look>,
    mascot: Option<MascotMood>,
    gpu: bool,
    size_px: f32,
    seconds: f64,
}

/// The avatar and the image last built from it.
struct Held {
    avatar: Avatar,
    image: Option<Arc<RenderImage>>,
    scale_bits: u32,
    /// The packed GPU passes; every preview is a fixed moment, so they are built once.
    gpu: BotPaintCache,
}

impl Held {
    fn new(
        kind: BotAvatarType,
        state: BotAvatarState,
        expression: Option<Expression>,
        look: Option<Look>,
        mascot: Option<MascotMood>,
        size_px: f32,
        scale: f32,
    ) -> Self {
        let raster = size_px.round().max(1.0) as u32;
        let mut avatar = match mascot {
            Some(mood) => Avatar::mascot(mood, raster, scale),
            None => Avatar::new(kind, state, raster, scale),
        };
        if let Some(expression) = expression {
            avatar.set_expression(Some(expression), false);
        }
        if let Some(look) = look {
            avatar.look(look);
        }
        Self {
            avatar,
            image: None,
            scale_bits: scale.to_bits(),
            gpu: BotPaintCache::default(),
        }
    }
}

impl IntoElement for Preview {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Preview {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = px(self.size_px).into();
        style.size.height = px(self.size_px).into();
        style.flex_grow = 0.0;
        style.flex_shrink = 0.0;
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let Some(id) = id else {
            return;
        };
        let scale = window.scale_factor();
        let gpu = self.gpu;
        let size_px = self.size_px;
        let kind = self.kind;
        let state = self.state;
        let expression = self.expression;
        let look = self.look;
        let mascot = self.mascot;
        let seconds = self.seconds;
        window.with_element_state(id, |slot: Option<Held>, window| {
            let mut held = match slot {
                Some(held) if held.scale_bits == scale.to_bits() => held,
                _ => Held::new(kind, state, expression, look, mascot, size_px, scale),
            };
            if gpu {
                if held.gpu.needs_prepare(0) {
                    held.avatar.prepare(seconds);
                }
                if paint_bot_gpu_cached(window, bounds, &held.avatar, &mut held.gpu, 0) {
                    return ((), held);
                }
            }
            if held.image.is_none() {
                let pixmap = held.avatar.render(seconds);
                held.image = render_image_from_rgba_premultiplied(
                    pixmap.width(),
                    pixmap.height(),
                    pixmap.data().to_vec(),
                );
            }
            if let Some(image) = held.image.clone() {
                let picture = avatar_canvas_bounds(bounds, size_px);
                let _ = window.paint_image(picture, Corners::all(px(0.0)), image, 0, false);
            }
            ((), held)
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn preview(
    kind: BotAvatarType,
    state: BotAvatarState,
    expression: Option<Expression>,
    look: Option<Look>,
    mascot: Option<MascotMood>,
    gpu: bool,
    row: usize,
) -> Preview {
    Preview {
        id: ElementId::from(SharedString::from(format!(
            "bots-gpu-{}-{}-{}-{}-{}-{}-{row}",
            kind.as_str(),
            state.as_str(),
            expression.map_or("state", Expression::as_str),
            look.map_or("center", |look| match look {
                Look::Center => "center",
                Look::Left => "left",
                Look::Right => "right",
                Look::Up => "up",
                Look::Down => "down",
            }),
            mascot.map_or("avatar", |mood| match mood {
                MascotMood::Sleeping => "mascot-sleeping",
                MascotMood::Sad => "mascot-sad",
                MascotMood::Lost => "mascot-lost",
                MascotMood::Awake => "mascot-awake",
            }),
            if gpu { "gpu" } else { "cpu" }
        ))),
        kind,
        state,
        expression,
        look,
        mascot,
        gpu,
        size_px: SIZE_PX,
        seconds: PREVIEW_SECONDS,
    }
}

#[allow(clippy::too_many_arguments)]
fn pair(
    kind: BotAvatarType,
    state: BotAvatarState,
    expression: Option<Expression>,
    look: Option<Look>,
    mascot: Option<MascotMood>,
    row: usize,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(preview(kind, state, expression, look, mascot, false, row))
        .child(preview(kind, state, expression, look, mascot, true, row))
        .into_any_element()
}

/// One glyph state at one moment, smaller than the face rows.
fn glyph_preview(
    kind: BotAvatarType,
    state: BotAvatarState,
    gpu: bool,
    row: usize,
    seconds: f64,
) -> Preview {
    Preview {
        id: ElementId::from(SharedString::from(format!(
            "bots-gpu-glyph-{}-{}-{}-{row}-{seconds}",
            kind.as_str(),
            state.as_str(),
            if gpu { "gpu" } else { "cpu" }
        ))),
        kind,
        state,
        expression: None,
        look: None,
        mascot: None,
        gpu,
        size_px: GLYPH_SIZE_PX,
        seconds,
    }
}

/// The moments a glyph state's row shows: the growing/settled/returning beats.
fn glyph_times(state: BotAvatarState) -> [f64; 3] {
    match state {
        BotAvatarState::Progress => [1.2, 1.8, 2.4],
        BotAvatarState::Spawning => [0.9, 1.4, 1.9],
        _ => [1.0, 1.7, 2.4],
    }
}

/// One row per glyph state: two classic kinds, three moments, CPU then GPU.
fn glyph_rows() -> Vec<AnyElement> {
    let kinds = [BotAvatarType::CLASSIC[0], BotAvatarType::CLASSIC[1]];
    let states = [
        BotAvatarState::Thinking,
        BotAvatarState::Searching,
        BotAvatarState::Progress,
        BotAvatarState::Spawning,
        BotAvatarState::Waiting,
        BotAvatarState::Uploading,
    ];
    states
        .iter()
        .enumerate()
        .map(|(state_index, state)| {
            let groups = kinds.iter().enumerate().map(|(kind_index, kind)| {
                let row = 100 + state_index * kinds.len() + kind_index;
                let previews = glyph_times(*state)
                    .into_iter()
                    .flat_map(|seconds| {
                        [
                            glyph_preview(*kind, *state, false, row, seconds),
                            glyph_preview(*kind, *state, true, row, seconds),
                        ]
                    })
                    .collect::<Vec<_>>();
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .children(previews)
                    .into_any_element()
            });
            div()
                .flex()
                .items_center()
                .gap(px(16.0))
                .children(groups)
                .into_any_element()
        })
        .collect()
}

fn page(_window: &mut Window, _cx: &mut App) -> Vec<AnyElement> {
    let states = [
        BotAvatarState::Working,
        BotAvatarState::Default,
        BotAvatarState::Sleeping,
    ];
    let state_rows = BotAvatarType::CLASSIC[..4]
        .iter()
        .enumerate()
        .map(|(row, kind)| {
            let pairs = states
                .iter()
                .map(|state| pair(*kind, *state, None, None, None, row));
            div()
                .flex()
                .items_center()
                .gap(px(20.0))
                .children(pairs)
                .into_any_element()
        });
    let expressions = [
        Expression::Wink,
        Expression::Happy,
        Expression::Sad,
        Expression::Dizzy,
    ];
    let expression_row = div()
        .flex()
        .items_center()
        .gap(px(20.0))
        .children(expressions.iter().map(|expression| {
            pair(
                BotAvatarType::Clover,
                BotAvatarState::Happy,
                Some(*expression),
                None,
                None,
                100,
            )
        }))
        .into_any_element();
    let looks = [Look::Left, Look::Up, Look::Right, Look::Down];
    let look_row = div()
        .flex()
        .items_center()
        .gap(px(20.0))
        .children(looks.iter().map(|look| {
            pair(
                BotAvatarType::Clover,
                BotAvatarState::Default,
                None,
                Some(*look),
                None,
                200,
            )
        }))
        .into_any_element();
    let mouth_row = div()
        .flex()
        .items_center()
        .gap(px(20.0))
        .children(
            [MascotMood::Sad, MascotMood::Awake]
                .into_iter()
                .map(|mood| {
                    pair(
                        BotAvatarType::Ghost,
                        BotAvatarState::Default,
                        None,
                        None,
                        Some(mood),
                        300,
                    )
                }),
        )
        .into_any_element();
    vec![
        div()
            .flex()
            .items_start()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(state_rows)
                    .child(expression_row)
                    .child(look_row)
                    .child(mouth_row),
            )
            .child(div().flex().flex_col().gap(px(10.0)).children(glyph_rows()))
            .into_any_element(),
    ]
}

pub fn examples() -> Vec<Example> {
    vec![Example {
        slug: "bots-gpu",
        title: "CPU and GPU card stacks, faces, expressions, looks, and glyphs",
        height: 392.0,
        render: page,
    }]
}

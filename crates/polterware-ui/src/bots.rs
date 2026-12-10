//! Agent bots and the mascot, drawn by `bot-avatar` (feature `bots`).
//!
//! A bot is still by default: [`agent_avatar`], [`agent_avatar_keyed`], and [`mascot`] draw
//! one idle frame per (agent, state, size, scale), rendered once and shared by every bot that
//! shows it, so a list of bots costs nothing after its first paint. Only
//! [`agent_avatar_live`] moves, and calmly: its body stays in its state's rest pose. While the
//! pointer is over it, only its eyes move, following the pointer (`Calm::Gaze`), and they
//! settle back for `SETTLE_SECONDS` once it leaves. While its run works, its face and body
//! play varied beats (glances, happy closed eyes, a double blink, a small tilt, frequent small
//! hops with the odd double one, bounces, nods, wiggles, shakes, a rare spin) while it
//! breathes and blinks (`Calm::Busy`). Otherwise it
//! is still and asks for no frame and no timer. A live bot keeps its `bot_avatar::Avatar` in
//! GPUI element state; working bots share a cache that renders each (agent, state, size,
//! scale) once per 30fps frame, and a bot that follows the pointer renders frames of its own.
//!
//! The raster seam ([`premultiplied_rgba_to_bgra`], [`render_image_from_rgba_premultiplied`],
//! [`paint_rgba_premultiplied`]) turns a premultiplied RGBA pixmap into GPUI's BGRA image.
//!
//! With `gpu-bots` and a window that supports custom shaders, a live bot on the card path is
//! advanced with [`Avatar::prepare`] at most once per 30fps slot and drawn by
//! [`crate::bots_gpu::paint_bot_gpu_cached`], so the CPU records its card stacks and passes
//! without rasterizing the frame, and the packed instances are reused by every paint of the
//! slot.

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub use bot_avatar::types::{BotAvatarState, BotAvatarType};
pub use bot_avatar::{Avatar, Expression, Look, MascotMood};
use bot_avatar::{Calm, Poke, kind_for_agent, spin_time_at, state_for_status};
use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, App, Bounds, Corners, ElementId, EntityId, GlobalElementId, Hitbox,
    HitboxBehavior, ImageSource, Img, InspectorElementId, LayoutId, MouseMoveEvent, Pixels,
    RenderImage, SharedString, Style, Window, div, img, point, px, size,
};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

/// Pixmap samples per second for one avatar. The sim itself steps at 120Hz.
const FRAME_SECONDS: f64 = 1.0 / 30.0;
/// The moment a still bot is drawn at: settled from its start and before its first blink,
/// which comes a second in at the earliest.
const STILL_SECONDS: f64 = 0.6;
/// How long a live bot's eyes take to come back once the pointer leaves it.
const SETTLE_SECONDS: f64 = 0.5;

/// Whether a bot can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    /// One idle frame, shared.
    Still,
    /// Its eyes follow the pointer on hover, and it plays work beats while its run works.
    Live,
    /// It plays its state's whole motion all the time, as a chat's typing indicator does.
    Playing,
}

/// The agent's bot, as `DispatchAgentAvatar` draws it: the bot alone, with no status mark
/// (the row's status dot says it). It is still: one idle frame in its state's pose.
pub fn agent_avatar(agent: &str, status: &str, size_px: f32) -> impl IntoElement {
    let size_px = finite_px(size_px);
    agent_avatar_keyed(derived_key(agent, status, size_px), agent, status, size_px)
}

/// [`agent_avatar`] that moves calmly with its body in its state's rest pose between beats:
/// while the pointer is over it, only its eyes move, following the pointer; while `status` is
/// a working one, its face and body play varied beats (glances, happy closed eyes, a double
/// blink, a small tilt, frequent small hops with the odd double one, bounces, nods, wiggles,
/// shakes, a rare spin) while it breathes. It is still otherwise, and asks
/// for no frame or timer while it is.
pub fn agent_avatar_live(agent: &str, status: &str, size_px: f32) -> impl IntoElement {
    let size_px = finite_px(size_px);
    avatar_element(
        derived_key(agent, status, size_px),
        agent,
        status,
        size_px,
        Motion::Live,
    )
}

/// How many turns the bot spins when it changes into another.
const SWAP_TURNS: u32 = 2;
/// How far the old bot turns before the new one takes over: a turn and a quarter, its edge
/// to the viewer.
const SWAP_DEGREES: f64 = 450.0;

/// Who a [`route_avatar`] shows: an agent, or the Polterware ghost awake while none is
/// picked yet (Auto).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Who {
    agent: Option<String>,
}

impl Who {
    fn key(&self) -> String {
        match &self.agent {
            Some(agent) => agent.clone(),
            None => "\u{0}auto".to_string(),
        }
    }

    fn mood(&self) -> Option<MascotMood> {
        self.agent.is_none().then_some(MascotMood::Awake)
    }
}

/// What a [`route_avatar`] last showed, and the spin into it while one plays.
struct RouteSeen {
    who: Who,
    /// The bot it spins away from, and `animation_now` when the spin began.
    swap: Option<(Who, f64)>,
}

/// The bot of a route that may not have an agent yet: the Polterware ghost while `agent` is
/// none (Auto), the agent's live bot once it is. When the agent changes, the old bot spins
/// (two turns, as the gallery's spin) and hands over to the new one, spinning the same way,
/// while both face sideways, so the one turns into the other. `id` keys what it last showed.
pub fn route_avatar(
    id: impl Into<ElementId>,
    agent: Option<&str>,
    status: &str,
    size_px: f32,
) -> RouteAvatar {
    RouteAvatar {
        id: id.into(),
        who: Who {
            agent: agent
                .map(str::trim)
                .filter(|agent| !agent.is_empty())
                .map(str::to_string),
        },
        status: status.to_string(),
        size_px: finite_px(size_px),
    }
}

#[derive(IntoElement)]
pub struct RouteAvatar {
    id: ElementId,
    who: Who,
    status: String,
    size_px: f32,
}

impl RenderOnce for RouteAvatar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let seen = window.use_keyed_state(self.id.clone(), cx, |_, _| RouteSeen {
            who: self.who.clone(),
            swap: None,
        });
        let now = animation_now();
        let duration = Poke::Spin.duration(SWAP_TURNS);
        let swap = seen.update(cx, |seen, _| {
            if seen.who != self.who {
                let from = std::mem::replace(&mut seen.who, self.who.clone());
                seen.swap = Some((from, now));
            }
            if seen
                .swap
                .as_ref()
                .is_some_and(|(_, at)| now - at >= duration)
            {
                seen.swap = None;
            }
            seen.swap.clone()
        });
        let element = match (swap, &self.who.agent) {
            (Some((from, at)), _) => div()
                .relative()
                .size(px(self.size_px))
                .flex_none()
                .child(SwapAvatarElement {
                    id: ElementId::from((self.id.clone(), SharedString::from(self.who.key()))),
                    from,
                    to: self.who.clone(),
                    started: at,
                    size_px: self.size_px,
                })
                .into_any_element(),
            (None, Some(agent)) => {
                agent_avatar_live(agent, &self.status, self.size_px).into_any_element()
            }
            (None, None) => mascot(MascotMood::Awake, self.size_px).into_any_element(),
        };
        div().id(self.id).flex_none().child(element)
    }
}

/// The two bots of a spin from one into the other, and the frame last painted.
struct SwapHeld {
    from: Avatar,
    to: Avatar,
    image: Option<Arc<RenderImage>>,
    /// The image before `image`, dropped one frame later, once the frame that showed it is up.
    retired: Option<Arc<RenderImage>>,
    /// The GPU passes of the last spin paint. The spin advances every paint, so the cache is
    /// rebuilt for each one; it only keeps the packing seam in one place.
    gpu: crate::bots_gpu::BotPaintCache,
}

struct SwapAvatarElement {
    id: ElementId,
    from: Who,
    to: Who,
    started: f64,
    size_px: f32,
}

impl IntoElement for SwapAvatarElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

fn spinning(who: &Who, size_px: u32, scale: f32) -> Avatar {
    let mut avatar = build_avatar(
        who.agent.as_deref().unwrap_or(""),
        who.mood(),
        BotAvatarState::Default,
        size_px,
        scale,
    );
    // The rest pose, so the turn is the spin alone.
    avatar.set_calm(Calm::Gaze);
    avatar.poke(Poke::Spin, SWAP_TURNS);
    avatar
}

impl Element for SwapAvatarElement {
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
        cx: &mut App,
    ) {
        let Some(id) = id else {
            return;
        };
        let raster = raster_px(self.size_px);
        let scale = finite_scale(window.scale_factor());
        let picture = avatar_canvas_bounds(bounds, self.size_px);
        let now = animation_now();
        let t = (now - self.started).max(0.0);
        let hand_over = spin_time_at(SWAP_DEGREES, SWAP_TURNS);
        let (from, to) = (&self.from, &self.to);
        window.with_element_state(id, |slot: Option<SwapHeld>, window| {
            let mut held = slot.unwrap_or_else(|| SwapHeld {
                from: spinning(from, raster, scale),
                to: spinning(to, raster, scale),
                image: None,
                retired: None,
                gpu: Default::default(),
            });
            let avatar = if t < hand_over {
                &mut held.from
            } else {
                &mut held.to
            };
            // The spin moves every paint, so its slot is the time itself: the cache is
            // rebuilt per paint instead of being shared at 30fps.
            if !paint_live_gpu(window, bounds, avatar, t, t.to_bits(), &mut held.gpu) {
                let pixmap = avatar.render(t);
                if let Some(image) = render_image_from_rgba_premultiplied(
                    pixmap.width(),
                    pixmap.height(),
                    pixmap.data().to_vec(),
                ) {
                    if let Some(old) = held.retired.take() {
                        let _ = window.drop_image(old);
                    }
                    held.retired = held.image.replace(image);
                }
                if let Some(image) = held.image.clone() {
                    let _ = window.paint_image(picture, Corners::all(px(0.0)), image, 0, false);
                }
            }
            ((), held)
        });
        // The spin keeps the real sample time `t`; only its wake joins the shared 30fps grid.
        if window.is_window_active() {
            request_grid_wake(window, cx, now);
        }
    }
}

/// The agent's bot playing `state`'s whole motion while it is painted: [`BotAvatarState::Thinking`]
/// folds its body into three bouncing dots, the way a chat shows its agent is thinking. Its
/// frames are shared by every bot of the same agent, state, and size, and it asks for frames
/// only while it is on screen.
pub fn agent_avatar_playing(agent: &str, state: BotAvatarState, size_px: f32) -> impl IntoElement {
    let size_px = finite_px(size_px);
    let id = ElementId::from((
        ElementId::from(SharedString::from(format!(
            "{}\u{1}playing",
            derived_key(agent, state.as_str(), size_px)
        ))),
        SharedString::from(agent.to_string()),
    ));
    div()
        .relative()
        .size(px(size_px))
        .flex_none()
        .child(AgentAvatarElement {
            id,
            agent: agent.to_string(),
            status: String::new(),
            mood: None,
            state: Some(state),
            size_px,
            motion: Motion::Playing,
        })
}

/// Same avatar as [`agent_avatar`], with a caller key so the `Avatar` survives
/// status changes. The element id is the key plus the agent.
pub fn agent_avatar_keyed(
    key: impl Into<SharedString>,
    agent: &str,
    status: &str,
    size_px: f32,
) -> impl IntoElement {
    avatar_element(key, agent, status, finite_px(size_px), Motion::Still)
}

fn avatar_element(
    key: impl Into<SharedString>,
    agent: &str,
    status: &str,
    size_px: f32,
    motion: Motion,
) -> impl IntoElement {
    let id = ElementId::from((
        ElementId::from(key.into()),
        SharedString::from(agent.to_string()),
    ));
    div()
        .relative()
        .size(px(size_px))
        .flex_none()
        .child(AgentAvatarElement {
            id,
            agent: agent.to_string(),
            status: status.to_string(),
            mood: None,
            state: None,
            size_px,
            motion,
        })
}

/// `EmptyBot`: the Polterware mascot (`PolterMascot`, the ghost) in `mood`, as `PageEmpty`
/// leads with it. It is still.
pub fn mascot(mood: MascotMood, size_px: f32) -> impl IntoElement {
    let size_px = finite_px(size_px);
    div()
        .relative()
        .size(px(size_px))
        .flex_none()
        .child(AgentAvatarElement {
            id: ElementId::from(SharedString::from("polter-mascot")),
            agent: format!("\u{0}mascot-{mood:?}"),
            status: String::new(),
            mood: Some(mood),
            state: None,
            size_px,
            motion: Motion::Still,
        })
}

/// `EmptyBot` sleeps when asleep and is awake otherwise.
fn mascot_state(mood: MascotMood) -> BotAvatarState {
    match mood {
        MascotMood::Sleeping => BotAvatarState::Sleeping,
        MascotMood::Sad | MascotMood::Lost | MascotMood::Awake => BotAvatarState::Default,
    }
}

/// The agent's bot, or the mascot when a mood is set.
fn build_avatar(
    agent: &str,
    mood: Option<MascotMood>,
    state: BotAvatarState,
    size_px: u32,
    scale: f32,
) -> Avatar {
    match mood {
        Some(mood) => Avatar::mascot(mood, size_px, scale),
        None => Avatar::for_agent(agent, state.as_str(), size_px, scale),
    }
}

fn derived_key(agent: &str, status: &str, size_px: f32) -> String {
    format!("{agent}\u{1}{status}\u{1}{size_px}")
}

struct AgentAvatarElement {
    id: ElementId,
    agent: String,
    status: String,
    /// The mascot's mood; `agent` and `status` then only key its frames.
    mood: Option<MascotMood>,
    /// The state to play instead of the one `status` reads as.
    state: Option<BotAvatarState>,
    size_px: f32,
    motion: Motion,
}

impl IntoElement for AgentAvatarElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// How a live bot moves now: `None` when it is still. The pointer (over it, or just gone and
/// its eyes settling back) takes over from work.
fn live_calm(motion: Motion, working: bool, hovered: bool, settling: bool) -> Option<Calm> {
    if motion == Motion::Playing {
        Some(Calm::Full)
    } else if hovered || settling {
        Some(Calm::Gaze)
    } else if working {
        Some(Calm::Busy)
    } else {
        None
    }
}

struct HeldAvatar {
    avatar: Avatar,
    mood: Option<MascotMood>,
    kind: BotAvatarType,
    state: BotAvatarState,
    size_px: u32,
    scale_bits: u32,
    /// The global 30fps bucket this avatar last painted. It only ever asks for a wake at the
    /// next boundary, never for a bucket it has already painted.
    painted_bucket: Option<u64>,
    /// Whether the pointer was over the bot at the last paint.
    hovered: bool,
    /// Until when the eyes settle back after the pointer left.
    settle_until: f64,
    /// Whether the last paint saw the pointer over the bot, for the mouse-move listener.
    hover_seen: Rc<Cell<bool>>,
    /// The GPU passes packed for the current 30fps slot, reused by every paint of it.
    gpu: crate::bots_gpu::BotPaintCache,
}

#[derive(PartialEq, Eq)]
enum AvatarSync {
    Unchanged,
    State,
    Rebuilt,
}

impl HeldAvatar {
    fn new(
        agent: &str,
        mood: Option<MascotMood>,
        kind: BotAvatarType,
        state: BotAvatarState,
        size_px: u32,
        scale: f32,
    ) -> Self {
        Self {
            avatar: build_avatar(agent, mood, state, size_px, scale),
            mood,
            kind,
            state,
            size_px,
            scale_bits: scale.to_bits(),
            painted_bucket: None,
            hovered: false,
            settle_until: 0.0,
            hover_seen: Rc::new(Cell::new(false)),
            gpu: Default::default(),
        }
    }
}

/// Status changes call `set_state`. Size, scale, kind, or mood allocate a new `Avatar`.
fn sync_avatar(
    held: &mut HeldAvatar,
    agent: &str,
    mood: Option<MascotMood>,
    kind: BotAvatarType,
    state: BotAvatarState,
    size_px: u32,
    scale: f32,
) -> AvatarSync {
    let scale_bits = scale.to_bits();
    if held.kind != kind
        || held.mood != mood
        || held.size_px != size_px
        || held.scale_bits != scale_bits
    {
        held.avatar = build_avatar(agent, mood, state, size_px, scale);
        held.mood = mood;
        held.kind = kind;
        held.state = state;
        held.size_px = size_px;
        held.scale_bits = scale_bits;
        AvatarSync::Rebuilt
    } else if held.state != state {
        held.avatar.set_state(state);
        held.state = state;
        AvatarSync::State
    } else {
        AvatarSync::Unchanged
    }
}

impl Element for AgentAvatarElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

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
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        // Only a live bot reacts to the pointer.
        (self.motion != Motion::Still).then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Parent lists omit off-screen rows, and a clip skips `paint`. Ticking
        // only here stops the avatar when it is not painted.
        let Some(id) = id else {
            return;
        };
        let (kind, state) = match self.mood {
            Some(mood) => (BotAvatarType::Ghost, mascot_state(mood)),
            None => (
                kind_for_agent(&self.agent),
                self.state.unwrap_or_else(|| state_for_status(&self.status)),
            ),
        };
        let mood = self.mood;
        let raster = raster_px(self.size_px);
        let scale = finite_scale(window.scale_factor());
        let picture = avatar_canvas_bounds(bounds, self.size_px);
        let on_screen = bounds_are_visible(picture, window.content_mask().bounds);
        let Some(hitbox) = prepaint.as_ref() else {
            // A still bot keeps no avatar of its own and asks for no frames.
            if on_screen && let Some(image) = still_frame(&self.agent, mood, state, raster, scale) {
                let _ = window.paint_image(picture, Corners::all(px(0.0)), image, 0, false);
            }
            return;
        };
        let active = window.is_window_active();
        let now = animation_now();
        let bucket = sample_bucket(now);
        let sample = sample_seconds(bucket);
        // A playing bot plays on under the pointer: its frames stay shared.
        let hovered = self.motion == Motion::Live && on_screen && hitbox.is_hovered(window);
        let working = state == BotAvatarState::Working;
        // While the pointer is over it, the bot looks at it: from its centre to its edge.
        let pointer = hovered.then(|| {
            let at = window.mouse_position();
            let centre = bounds.center();
            let half = (f32::from(bounds.size.width) / 2.0).max(1.0);
            (
                f64::from(f32::from(at.x - centre.x) / half),
                f64::from(f32::from(at.y - centre.y) / half),
            )
        });
        // A bot that follows the pointer draws frames of its own; working bots share theirs.
        let own_key = frame_key(&format!("{}#{id:?}", self.agent), state, raster, scale);
        let shared_key = frame_key(&self.agent, state, raster, scale);
        let mut wake = false;
        let mut hover_seen = None;
        let mut idle = false;

        window.with_element_state(id, |slot, window| {
            let mut held = slot
                .unwrap_or_else(|| HeldAvatar::new(&self.agent, mood, kind, state, raster, scale));
            hover_seen = Some(held.hover_seen.clone());
            held.hover_seen.set(hovered);
            if held.hovered && !hovered {
                held.settle_until = now + SETTLE_SECONDS;
            }
            held.hovered = hovered;
            let settling = !hovered && now < held.settle_until;
            if !hovered && !settling {
                for image in forget_frame(&own_key) {
                    let _ = window.drop_image(image);
                }
            }
            let Some(calm) = live_calm(self.motion, working, hovered, settling) else {
                // Nothing is happening: no frame and no timer until an event.
                held.painted_bucket = None;
                idle = true;
                return ((), held);
            };
            let key = if calm == Calm::Gaze {
                &own_key
            } else {
                &shared_key
            };
            let sync = sync_avatar(&mut held, &self.agent, mood, kind, state, raster, scale);
            if sync != AvatarSync::Unchanged {
                // The avatar changed outside the slot cadence; its packed GPU frame is stale.
                held.gpu.invalidate();
            }
            held.avatar.set_calm(calm);
            match pointer {
                Some((x, y)) => held.avatar.set_pointer(x, y, 1.0),
                None => held.avatar.set_pointer(0.0, 0.0, 0.0),
            }
            // The bucket's frame is rendered only once. An event inside the same bucket (a
            // pointer move, say) repaints the window at once but reuses the frame, while an
            // idle window stays still until the shared grid wakes it.
            let refresh = sync != AvatarSync::Unchanged
                || (active && !painted_this_bucket(held.painted_bucket, now));
            if on_screen
                && !paint_live_gpu(
                    window,
                    bounds,
                    &mut held.avatar,
                    sample,
                    bucket,
                    &mut held.gpu,
                )
                && let Some(frame) = load_frame(&mut held.avatar, key, bucket, sample, refresh)
            {
                if let Some(retired) = frame.retired {
                    let _ = window.drop_image(retired);
                }
                let _ = window.paint_image(picture, Corners::all(px(0.0)), frame.image, 0, false);
            }

            if on_screen {
                // Only a frame actually drawn for this bucket counts as painted; an inactive
                // window repaints from the cache on activation, then joins the grid.
                if active || sync != AvatarSync::Unchanged {
                    held.painted_bucket = Some(bucket);
                }
                // The window's shared timer owns the wake; a bot never requests its own
                // animation frame, so one slot can never produce two frames.
                wake = active;
            }
            ((), held)
        });

        if idle
            && on_screen
            && let Some(image) = still_frame(&self.agent, mood, state, raster, scale)
        {
            let _ = window.paint_image(picture, Corners::all(px(0.0)), image, 0, false);
        }
        // The pointer entering or leaving is the event that wakes a still bot.
        if let Some(seen) = hover_seen {
            let hitbox = hitbox.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                if phase.bubble() && hitbox.is_hovered(window) != seen.get() {
                    window.refresh();
                }
            });
        }

        if wake {
            request_grid_wake(window, cx, now);
        }
    }
}

/// Layout box stays `size_px`. The pixmap is `OVERSCAN` larger and the body
/// sits `RISE` below the canvas centre, matching `BotAvatar`'s negative margins.
pub fn avatar_canvas_bounds(slot: Bounds<Pixels>, size_px: f32) -> Bounds<Pixels> {
    let overscan = bot_avatar::draw::OVERSCAN as f32;
    let rise = bot_avatar::draw::RISE as f32;
    let side = (overscan - 1.0) * 0.5;
    Bounds {
        origin: point(
            slot.origin.x - px(size_px * side),
            slot.origin.y - px(size_px * (side + rise)),
        ),
        size: size(px(size_px * overscan), px(size_px * overscan)),
    }
}

fn bounds_are_visible(bounds: Bounds<Pixels>, mask: Bounds<Pixels>) -> bool {
    bounds.size.width > px(0.0) && bounds.size.height > px(0.0) && bounds.intersects(&mask)
}

fn animation_now() -> f64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn sample_bucket(now_seconds: f64) -> u64 {
    if !now_seconds.is_finite() || now_seconds <= 0.0 {
        0
    } else {
        (now_seconds / FRAME_SECONDS).floor() as u64
    }
}

fn sample_seconds(bucket: u64) -> f64 {
    bucket as f64 * FRAME_SECONDS
}

/// The bucket a sample at `now` belongs to.
fn bucket_at(now: f64) -> u64 {
    sample_bucket(now)
}

/// The boundary a bot that painted `now`'s bucket waits for: the start of the next one.
fn next_boundary_bucket(now: f64) -> u64 {
    sample_bucket(now).saturating_add(1)
}

/// Whether a bot whose last painted bucket is `painted` has already painted `now`'s bucket.
fn painted_this_bucket(painted: Option<u64>, now: f64) -> bool {
    painted == Some(bucket_at(now))
}

/// Seconds from `now` to the start of `bucket`; `0` once the boundary has arrived.
fn seconds_until_boundary(bucket: u64, now: f64) -> f64 {
    (sample_seconds(bucket) - now).max(0.0)
}

/// One window's pending wake: the boundary bucket and every view to notify when it arrives.
/// A later bot joins the same boundary; an earlier one moves the window's one timer to it,
/// and the timer task already waiting sees the bucket changed and does nothing.
#[derive(Debug, Default)]
struct GridQueue<V> {
    bucket: Option<u64>,
    views: Vec<V>,
}

impl<V: PartialEq> GridQueue<V> {
    /// Adds `view` to the wake for `bucket`, returning the bucket when a timer must be armed.
    fn join(&mut self, view: V, bucket: u64) -> Option<u64> {
        let arm = match self.bucket {
            None => true,
            Some(pending) => bucket < pending,
        };
        if arm {
            self.bucket = Some(bucket);
        }
        if !self.views.contains(&view) {
            self.views.push(view);
        }
        arm.then_some(bucket)
    }

    /// Takes the views of `bucket` when it is the pending boundary.
    fn take(&mut self, bucket: u64) -> Option<Vec<V>> {
        if self.bucket == Some(bucket) {
            self.bucket = None;
            Some(std::mem::take(&mut self.views))
        } else {
            None
        }
    }
}

/// The per-window shared wakes, keyed by window handle.
fn grid_wakes() -> &'static Mutex<HashMap<AnyWindowHandle, GridQueue<EntityId>>> {
    static WAKES: OnceLock<Mutex<HashMap<AnyWindowHandle, GridQueue<EntityId>>>> = OnceLock::new();
    WAKES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Joins the window's shared wake for the boundary after `now`, returning the wait when this
/// call must arm the window's one timer.
fn join_grid_wake(window: &Window, view: EntityId, now: f64) -> Option<(u64, Duration)> {
    let handle = window.window_handle();
    let bucket = next_boundary_bucket(now);
    let mut guard = grid_wakes().lock().unwrap_or_else(|err| err.into_inner());
    let queue = guard.entry(handle).or_default();
    let bucket = queue.join(view, bucket)?;
    Some((
        bucket,
        Duration::from_secs_f64(seconds_until_boundary(bucket, now)),
    ))
}

fn fire_grid_wake(handle: AnyWindowHandle, bucket: u64) -> Option<Vec<EntityId>> {
    let mut guard = grid_wakes().lock().unwrap_or_else(|err| err.into_inner());
    guard.get_mut(&handle)?.take(bucket)
}

/// Asks the window's shared 30fps timer to notify `view` at the next boundary. Every bot in
/// the window coalesces onto the same timer, so N bots cost the redraw rate of one.
fn request_grid_wake(window: &mut Window, cx: &mut App, now: f64) {
    let view = window.current_view();
    let Some((bucket, wait)) = join_grid_wake(window, view, now) else {
        return;
    };
    let handle = window.window_handle();
    window
        .spawn(cx, async move |cx| {
            let mut wait = wait;
            loop {
                cx.background_executor().timer(wait).await;
                // A timer can wake a hair early; never notify in the bucket that just painted.
                let remaining = seconds_until_boundary(bucket, animation_now());
                if remaining > 1e-6 {
                    wait = Duration::from_secs_f64(remaining);
                    continue;
                }
                let Some(views) = fire_grid_wake(handle, bucket) else {
                    return;
                };
                let _ = cx.update(|_, app| {
                    for view in views {
                        app.notify(view);
                    }
                });
                return;
            }
        })
        .detach();
}

fn finite_px(size_px: f32) -> f32 {
    if size_px.is_finite() && size_px > 0.0 {
        size_px
    } else {
        1.0
    }
}

fn raster_px(size_px: f32) -> u32 {
    let n = finite_px(size_px).round();
    if n <= u32::MAX as f32 {
        n as u32
    } else {
        u32::MAX
    }
}

fn finite_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn cache_agent(agent: &str) -> String {
    let trimmed = agent.trim();
    if trimmed.is_empty() {
        "agent".to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Clone, Eq, PartialEq, Hash)]
struct FrameKey {
    agent: String,
    state: BotAvatarState,
    size_px: u32,
    scale_bits: u32,
}

fn frame_key(agent: &str, state: BotAvatarState, size_px: u32, scale: f32) -> FrameKey {
    FrameKey {
        agent: cache_agent(agent),
        state,
        size_px,
        scale_bits: scale.to_bits(),
    }
}

struct CacheEntry {
    bucket: u64,
    image: Arc<RenderImage>,
    /// Previous frame's image. Dropped one replacement later so the frame
    /// that just painted it is already presented.
    previous: Option<Arc<RenderImage>>,
}

struct SharedFrame {
    image: Arc<RenderImage>,
    retired: Option<Arc<RenderImage>>,
}

/// Still frames, one per key, kept for the app's life: a few kinds, states, and sizes.
fn still_cache() -> &'static Mutex<HashMap<FrameKey, Arc<RenderImage>>> {
    static CACHE: OnceLock<Mutex<HashMap<FrameKey, Arc<RenderImage>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Paints a live avatar's frame through the GPU shaders instead of uploading a CPU raster,
/// when `gpu-bots` is on, the window has custom shaders, and the avatar is on the card path.
///
/// The avatar advances with [`Avatar::prepare`] at most once per 30fps `slot` (the CPU
/// path's own sample cadence), and `cache` keeps the packed passes for the rest of that
/// slot, so a second paint of the same frame neither advances the simulation nor rebuilds
/// the instance bytes. `seconds` is the slot's sample time.
fn paint_live_gpu(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    avatar: &mut Avatar,
    seconds: f64,
    slot: u64,
    cache: &mut crate::bots_gpu::BotPaintCache,
) -> bool {
    #[cfg(not(feature = "gpu-bots"))]
    {
        let _ = (window, bounds, avatar, seconds, slot, cache);
        false
    }
    #[cfg(feature = "gpu-bots")]
    {
        if !crate::bots_path::cpu_path_forced()
            && window.supports_custom_shaders()
            && avatar.is_card_path()
        {
            if cache.needs_prepare(slot) {
                avatar.prepare(seconds);
            }
            return crate::bots_gpu::paint_bot_gpu_cached(window, bounds, avatar, cache, slot);
        }
        false
    }
}

/// The idle frame for this bot, rendered on its first paint and shared after.
fn still_frame(
    agent: &str,
    mood: Option<MascotMood>,
    state: BotAvatarState,
    size_px: u32,
    scale: f32,
) -> Option<Arc<RenderImage>> {
    let key = frame_key(agent, state, size_px, scale);
    let mut guard = still_cache().lock().unwrap_or_else(|err| err.into_inner());
    if let Some(image) = guard.get(&key) {
        return Some(image.clone());
    }
    let mut avatar = build_avatar(agent, mood, state, size_px, scale);
    if mood.is_none() {
        // The rest pose, which a live bot's calm frames start from.
        avatar.set_calm(Calm::Gaze);
    }
    let pixmap = avatar.render(STILL_SECONDS);
    let image = render_image_from_rgba_premultiplied(
        pixmap.width(),
        pixmap.height(),
        pixmap.data().to_vec(),
    )?;
    guard.insert(key, image.clone());
    Some(image)
}

fn frame_cache() -> &'static Mutex<HashMap<FrameKey, CacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<FrameKey, CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One render per key per bucket. `refresh` false reuses the last image.
fn load_frame(
    avatar: &mut Avatar,
    key: &FrameKey,
    bucket: u64,
    sample_seconds: f64,
    refresh: bool,
) -> Option<SharedFrame> {
    let mut guard = frame_cache().lock().unwrap_or_else(|err| err.into_inner());
    if let Some(entry) = guard.get(key)
        && (entry.bucket == bucket || !refresh)
    {
        return Some(SharedFrame {
            image: entry.image.clone(),
            retired: None,
        });
    }

    let pixmap = avatar.render(sample_seconds);
    let image = render_image_from_rgba_premultiplied(
        pixmap.width(),
        pixmap.height(),
        pixmap.data().to_vec(),
    )?;
    let old = guard.remove(key);
    let retired = old.as_ref().and_then(|entry| entry.previous.clone());
    let previous = old.map(|entry| entry.image);
    guard.insert(
        key.clone(),
        CacheEntry {
            bucket,
            image: image.clone(),
            previous,
        },
    );
    Some(SharedFrame { image, retired })
}

/// Removes a key's frames from the cache, returning their images for the window to drop.
fn forget_frame(key: &FrameKey) -> Vec<Arc<RenderImage>> {
    let mut guard = frame_cache().lock().unwrap_or_else(|err| err.into_inner());
    guard
        .remove(key)
        .map(|entry| std::iter::once(entry.image).chain(entry.previous).collect())
        .unwrap_or_default()
}

/// Converts a premultiplied RGBA8 buffer in place to straight BGRA8, matching `gpui::RenderImage`.
pub fn premultiplied_rgba_to_bgra(buf: &mut [u8]) {
    for px in buf.chunks_exact_mut(4) {
        let r_p = px[0];
        let g_p = px[1];
        let b_p = px[2];
        let a = px[3];

        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a == 255 {
            px[0] = b_p;
            px[1] = g_p;
            px[2] = r_p;
        } else {
            let inv_a = 255.0 / (a as f32);
            px[0] = ((b_p as f32) * inv_a).round().min(255.0) as u8;
            px[1] = ((g_p as f32) * inv_a).round().min(255.0) as u8;
            px[2] = ((r_p as f32) * inv_a).round().min(255.0) as u8;
        }
    }
}

/// Builds a GPUI [`RenderImage`] from a premultiplied RGBA8 frame buffer `(width, height, Vec<u8>)`.
pub fn render_image_from_rgba_premultiplied(
    width: u32,
    height: u32,
    mut rgba_premul: Vec<u8>,
) -> Option<Arc<RenderImage>> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba_premul.len() != expected {
        return None;
    }

    premultiplied_rgba_to_bgra(&mut rgba_premul);
    let image_buffer = RgbaImage::from_raw(width, height, rgba_premul)?;
    let frames = SmallVec::from_buf([Frame::new(image_buffer)]);
    Some(Arc::new(RenderImage::new(frames)))
}

/// Seam function: accepts a premultiplied RGBA8 frame buffer `(width, height, Vec<u8>)`
/// (such as output from a `tiny-skia` pixmap) and returns a GPUI [`Img`] element.
#[allow(dead_code)]
pub fn paint_rgba_premultiplied(width: u32, height: u32, rgba_premul: Vec<u8>) -> Img {
    let render_image = render_image_from_rgba_premultiplied(width, height, rgba_premul)
        .unwrap_or_else(empty_fallback_image);
    img(ImageSource::Render(render_image))
}

fn empty_fallback_image() -> Arc<RenderImage> {
    static EMPTY: OnceLock<Arc<RenderImage>> = OnceLock::new();
    EMPTY
        .get_or_init(|| {
            let buffer = RgbaImage::from_raw(1, 1, vec![0, 0, 0, 0]).expect("1x1 buffer");
            Arc::new(RenderImage::new(SmallVec::from_buf([Frame::new(buffer)])))
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::{
        AvatarSync, GridQueue, HeldAvatar, Motion, bounds_are_visible, bucket_at, live_calm,
        load_frame, next_boundary_bucket, painted_this_bucket, premultiplied_rgba_to_bgra,
        raster_px, sample_bucket, sample_seconds, seconds_until_boundary, still_frame, sync_avatar,
    };
    use crate::bots::{FRAME_SECONDS, frame_key};
    use bot_avatar::{Calm, kind_for_agent, state_for_status};
    use gpui::{Bounds, point, px, size};
    use std::sync::Arc;

    #[test]
    fn premultiplied_rgba_unpremultiplies_to_straight_bgra() {
        // 50% alpha pixel of RGB (200, 100, 50) -> premultiplied (100, 50, 25, 128).
        let mut buf = vec![100, 50, 25, 128, 0, 0, 0, 0];
        premultiplied_rgba_to_bgra(&mut buf);

        assert!((buf[0] as i32 - 50).abs() <= 1); // B
        assert!((buf[1] as i32 - 100).abs() <= 1); // G
        assert!((buf[2] as i32 - 199).abs() <= 2); // R
        assert_eq!(buf[3], 128);
        assert_eq!(&buf[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn a_live_bot_is_still_unless_working_or_pointed_at() {
        assert_eq!(live_calm(Motion::Live, false, false, false), None);
        assert_eq!(
            live_calm(Motion::Live, true, false, false),
            Some(Calm::Busy)
        );
    }

    /// `SWAP_FILM=<file.png> cargo test -p polterware-ui --features bots swap_film -- --ignored`
    /// draws the Auto ghost spinning into Codex, frame by frame, side by side.
    #[test]
    #[ignore]
    fn swap_film() {
        use super::{SWAP_DEGREES, SWAP_TURNS, Who, spinning};
        use bot_avatar::{Poke, spin_time_at};
        let Some(path) = std::env::var_os("SWAP_FILM") else {
            return;
        };
        let size = 96u32;
        let auto = Who { agent: None };
        let codex = Who {
            agent: Some("codex".to_string()),
        };
        let mut from = spinning(&auto, size, 1.0);
        let mut to = spinning(&codex, size, 1.0);
        let hand_over = spin_time_at(SWAP_DEGREES, SWAP_TURNS);
        let duration = Poke::Spin.duration(SWAP_TURNS);
        let frames = 14;
        let mut strip: Option<image::RgbaImage> = None;
        for frame in 0..frames {
            let t = duration * f64::from(frame) / f64::from(frames - 1);
            let avatar = if t < hand_over { &mut from } else { &mut to };
            let pixmap = avatar.render(t);
            let (w, h) = (pixmap.width(), pixmap.height());
            let strip = strip.get_or_insert_with(|| {
                image::RgbaImage::from_pixel(w * frames, h, image::Rgba([36, 36, 36, 255]))
            });
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    let p = &pixmap.data()[i..i + 4];
                    let a = f32::from(p[3]) / 255.0;
                    let bg = 36.0 * (1.0 - a);
                    let px = image::Rgba([
                        (f32::from(p[0]) + bg) as u8,
                        (f32::from(p[1]) + bg) as u8,
                        (f32::from(p[2]) + bg) as u8,
                        255,
                    ]);
                    strip.put_pixel(frame * w + x, y, px);
                }
            }
        }
        strip.expect("frames").save(path).expect("save the film");
    }

    #[test]
    fn a_playing_bot_plays_its_whole_motion_always() {
        for (working, hovered, settling) in [(false, false, false), (true, true, true)] {
            assert_eq!(
                live_calm(Motion::Playing, working, hovered, settling),
                Some(Calm::Full)
            );
        }
    }

    #[test]
    fn the_pointer_takes_over_from_work() {
        // Hovered or settling back, only the eyes move, working or not.
        for working in [false, true] {
            assert_eq!(
                live_calm(Motion::Live, working, true, false),
                Some(Calm::Gaze)
            );
            assert_eq!(
                live_calm(Motion::Live, working, false, true),
                Some(Calm::Gaze)
            );
        }
    }

    #[test]
    fn a_still_frame_is_rendered_once_and_shared() {
        let first = still_frame("codex", None, state_for_status("idle"), 20, 2.0).unwrap();
        let again = still_frame("codex", None, state_for_status("idle"), 20, 2.0).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
    }

    #[test]
    fn frame_slot_is_thirty_hertz() {
        assert_eq!(sample_bucket(0.0), 0);
        assert_eq!(sample_bucket(FRAME_SECONDS - 0.000_1), 0);
        assert_eq!(sample_bucket(FRAME_SECONDS), 1);
        assert!((sample_seconds(2) - 2.0 * FRAME_SECONDS).abs() < 1e-9);
    }

    #[test]
    fn grid_boundaries_are_the_shared_thirty_hertz_slots() {
        assert_eq!(bucket_at(0.0), 0);
        assert_eq!(next_boundary_bucket(0.0), 1);
        assert!((seconds_until_boundary(1, 0.0) - FRAME_SECONDS).abs() < 1e-9);
        // Just before a boundary still waits for it; exactly on it waits for the next.
        let just_before = sample_seconds(3) - 1e-6;
        assert_eq!(next_boundary_bucket(just_before), 3);
        assert!(seconds_until_boundary(3, just_before) > 0.0);
        assert!(seconds_until_boundary(3, just_before) < 1e-5);
        assert_eq!(next_boundary_bucket(sample_seconds(3)), 4);
        assert_eq!(seconds_until_boundary(3, sample_seconds(4)), 0.0);
    }

    #[test]
    fn a_bot_that_painted_a_bucket_does_not_paint_it_again() {
        let now = sample_seconds(5) + FRAME_SECONDS * 0.5;
        assert!(painted_this_bucket(Some(5), now));
        assert!(!painted_this_bucket(Some(4), now));
        assert!(!painted_this_bucket(None, now));
    }

    #[test]
    fn two_bots_on_one_boundary_share_a_single_timer() {
        let mut queue = GridQueue::default();
        // The first bot arms the window's one timer for the boundary.
        assert_eq!(queue.join(1u64, 7), Some(7));
        // The second bot on the same boundary joins it without a second timer.
        assert_eq!(queue.join(2u64, 7), None);
        // The timer only fires for its own boundary, notifying both bots once.
        assert_eq!(queue.take(6), None);
        assert_eq!(queue.take(7), Some(vec![1, 2]));
        assert_eq!(queue.take(7), None);
    }

    #[test]
    fn an_earlier_boundary_moves_the_shared_timer() {
        let mut queue = GridQueue::default();
        assert_eq!(queue.join(1u64, 8), Some(8));
        // A bot waking earlier moves the timer; the stale one finds no matching bucket.
        assert_eq!(queue.join(2u64, 7), Some(7));
        assert_eq!(queue.take(8), None);
        assert_eq!(queue.take(7), Some(vec![1, 2]));
    }

    #[test]
    fn off_screen_bounds_are_not_visible() {
        let mask = Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(100.0)));
        let on = Bounds::new(point(px(10.0), px(10.0)), size(px(18.0), px(18.0)));
        let off = Bounds::new(point(px(200.0), px(0.0)), size(px(18.0), px(18.0)));
        let empty = Bounds::new(point(px(10.0), px(10.0)), size(px(0.0), px(18.0)));
        assert!(bounds_are_visible(on, mask));
        assert!(!bounds_are_visible(off, mask));
        assert!(!bounds_are_visible(empty, mask));
    }

    #[test]
    fn status_change_keeps_the_avatar_and_size_change_rebuilds() {
        let kind = kind_for_agent("claude");
        let running = state_for_status("running");
        let failed = state_for_status("failed");
        let mut held = HeldAvatar::new("claude", None, kind, running, 32, 2.0);
        assert!(matches!(
            sync_avatar(&mut held, "claude", None, kind, failed, 32, 2.0),
            AvatarSync::State
        ));
        assert_eq!(held.state, failed);
        assert!(matches!(
            sync_avatar(&mut held, "claude", None, kind, failed, 32, 2.0),
            AvatarSync::Unchanged
        ));
        assert!(matches!(
            sync_avatar(&mut held, "claude", None, kind, failed, 48, 2.0),
            AvatarSync::Rebuilt
        ));
        assert_eq!(held.size_px, 48);
        assert_eq!(raster_px(18.0), 18);
    }

    #[test]
    fn one_bucket_renders_once_and_reuses_the_image() {
        let kind = kind_for_agent("claude");
        let state = state_for_status("running");
        let mut first = bot_avatar::Avatar::new(kind, state, 32, 1.0);
        let mut second = bot_avatar::Avatar::new(kind, state, 32, 1.0);
        let key = frame_key("claude", state, 32, 1.0);
        let bucket = 4;
        let sample = sample_seconds(bucket);
        let a = load_frame(&mut first, &key, bucket, sample, true).expect("first frame");
        let b = load_frame(&mut second, &key, bucket, sample, true).expect("shared frame");
        assert!(Arc::ptr_eq(&a.image, &b.image));
        assert_eq!(a.image.size(0).width.0, 48);
        assert_eq!(a.image.frame_count(), 1);
        let stale = load_frame(
            &mut second,
            &key,
            bucket + 1,
            sample_seconds(bucket + 1),
            false,
        )
        .expect("frozen frame");
        assert!(Arc::ptr_eq(&a.image, &stale.image));
    }
}

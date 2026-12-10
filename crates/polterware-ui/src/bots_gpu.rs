//! A bot's body and parts on the GPU (feature `gpu-bots`).
//!
//! The card path is the one bot-avatar exposes as frame data: [`Avatar::card_stacks`] gives
//! the baked front card and its depth slices, and [`Avatar::card_image`] gives the texture each
//! stack samples. [`paint_bot_gpu`] packs those stacks into custom-shader instances and draws
//! them with one MSL program (`bots_gpu.metal`), which ports bot-avatar's `blit_card_stack`
//! pixel loop: bilinear card sampling with the same edge rules, the side shade, the rim
//! shadow, and the front-to-back accumulation with the same integer source-over.
//!
//! Look: the same card stacks the CPU path draws, so the picture does not change; only the
//! rasterizer does. Behavior: gpui's custom-shader primitive (`ShaderDesc`, `paint_shader`),
//! whose fragment is scissored to the content mask. The face pass goes through
//! `bots_gpu_face`, and the glyph through `bots_gpu_glyph`.
//!
//! Without `gpu-bots` the module still exists for callers: [`paint_bot_gpu`] returns false, so
//! they take the CPU path.

use gpui::{App, Bounds, Pixels, Window};

use crate::bots::Avatar;

#[path = "bots_gpu_face.rs"]
mod bots_gpu_face;

/// The hidden test seam the offscreen GPU-vs-CPU parity check draws through. It hands the
/// exact instance bytes and textures the paint path gives the custom shaders; it is not app
/// API.
#[cfg(feature = "gpu-bots")]
#[doc(hidden)]
#[path = "bots_gpu_parity.rs"]
pub mod parity;

/// The registered shader, once [`init`] has run.
#[cfg(feature = "gpu-bots")]
static SHADER: std::sync::OnceLock<gpui::ShaderId> = std::sync::OnceLock::new();

/// Register the shader once per process, before the first paint (called by
/// [`crate::init`]).
#[cfg(feature = "gpu-bots")]
pub fn init(cx: &mut App) {
    use gpui::ShaderDesc;

    SHADER.get_or_init(|| {
        cx.register_shader(ShaderDesc {
            name: "polterware-bot-cards".into(),
            source: include_str!("bots_gpu.metal").into(),
            vertex_function: "bot_vertex".into(),
            fragment_function: "bot_fragment".into(),
            instance_size: INSTANCE_SIZE,
        })
    });
    bots_gpu_face::init(cx);
    crate::bots_gpu_glyph::init(cx);
}

/// Nothing to register without the feature.
#[cfg(not(feature = "gpu-bots"))]
pub fn init(_cx: &mut App) {}

/// The GPU preparation kept between a bot's paints.
///
/// [`paint_bot_gpu_cached`] packs the body instances, the face, and the glyph once per
/// 30fps slot (and whenever the bot's box or scale changes), then reuses them for every
/// paint of that slot. The caller advances the avatar with [`Avatar::prepare`] when
/// [`BotPaintCache::needs_prepare`] says the slot is new, so the passes match the cache.
/// Keeping the cache in the element state is what makes the GPU path cheaper than packing
/// and uploading the same frame again on the second paint of a slot.
#[derive(Default)]
pub struct BotPaintCache {
    #[cfg(feature = "gpu-bots")]
    frame: Option<PreparedFrame>,
}

impl BotPaintCache {
    /// Whether the avatar has yet to be prepared for `slot`. True on the first paint of a
    /// slot and after [`BotPaintCache::invalidate`]; false for every later paint of the same
    /// slot, which reuses the packed frame.
    pub fn needs_prepare(&self, slot: u64) -> bool {
        #[cfg(feature = "gpu-bots")]
        {
            self.frame.as_ref().is_none_or(|frame| frame.slot != slot)
        }
        #[cfg(not(feature = "gpu-bots"))]
        {
            let _ = slot;
            true
        }
    }

    /// Drops the packed frame so the next paint repacks it. Call it when the avatar changed
    /// outside the slot cadence: a new state, size, scale, or kind.
    pub fn invalidate(&mut self) {
        #[cfg(feature = "gpu-bots")]
        {
            self.frame = None;
        }
    }
}

/// Paint an avatar's body and parts from its last prepared or rendered frame's card stacks,
/// then its face pass over them.
///
/// `bounds` is the avatar's layout box (as [`crate::bots::avatar_canvas_bounds`] expects).
/// Returns false when the window has no custom shaders, when `gpu-bots` is off, or when the
/// avatar is not on the card path (above the card size limit, before its first prepare or
/// render, or with no prepared card pass). The caller then paints the CPU image.
///
/// This convenience form packs a fresh frame every call; a caller that paints repeatedly
/// (a live bot) should keep a [`BotPaintCache`] and call [`paint_bot_gpu_cached`].
#[cfg(feature = "gpu-bots")]
pub fn paint_bot_gpu(window: &mut Window, bounds: Bounds<Pixels>, avatar: &Avatar) -> bool {
    let mut cache = BotPaintCache::default();
    paint_bot_gpu_cached(window, bounds, avatar, &mut cache, 0)
}

/// [`paint_bot_gpu`] that reuses the packed body, face, and glyph in `cache` while `slot`
/// and the bot's geometry stay the same. Textures are still resolved through the per-window
/// cache, so a reused frame only re-binds what `(image id, generation)` already uploaded.
#[cfg(feature = "gpu-bots")]
pub fn paint_bot_gpu_cached(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    avatar: &Avatar,
    cache: &mut BotPaintCache,
    slot: u64,
) -> bool {
    use std::time::Instant;

    use gpui::{point, px, size};
    use smallvec::SmallVec;

    if !window.supports_custom_shaders() {
        return false;
    }
    let Some(shader) = shader_id() else {
        return false;
    };

    // The pixmap is device pixels; paint its square at the same place the CPU image goes.
    let size_px = f32::from(bounds.size.width);
    let picture = crate::bots::avatar_canvas_bounds(bounds, size_px);
    let scale = window.scale_factor().max(1e-6);
    let geometry = Geometry::new(picture, scale);

    if cache
        .frame
        .as_ref()
        .is_none_or(|frame| frame.slot != slot || frame.geometry != geometry)
    {
        match PreparedFrame::build(slot, geometry, avatar, picture, scale) {
            Some(frame) => cache.frame = Some(frame),
            None => {
                cache.frame = None;
                return false;
            }
        }
    }
    let Some(frame) = cache.frame.as_ref() else {
        return false;
    };
    if frame.side == 0 || frame.body.is_empty() {
        return false;
    }

    // Rounding the device origin keeps the shader's integer pixel coordinates exact.
    let origin = point(
        px((f32::from(picture.origin.x) * scale).round() / scale),
        px((f32::from(picture.origin.y) * scale).round() / scale),
    );
    let side = frame.side;
    let quad = Bounds::new(
        origin,
        size(px(side as f32 / scale), px(side as f32 / scale)),
    );
    // gpui batches consecutive custom primitives with one content mask and binds the first
    // primitive's textures to the whole chunk. A transparent quad between stacks gives each
    // stack a batch of its own, so every stack samples its own card.
    let splitter = Bounds::new(
        point(
            origin.x + px(side as f32 / scale * 0.5),
            origin.y + px(side as f32 / scale * 0.5),
        ),
        size(px(1.0), px(1.0)),
    );

    let window_key = window.window_handle().window_id().as_u64();
    let now = Instant::now();
    let mut painted = false;
    for instance in &frame.body {
        let card_key = TextureKey {
            image_id: instance.image_id,
            generation: instance.generation,
            kind: TextureKind::Card,
        };
        let card_texture: Option<gpui::CustomTextureId> = WINDOW_TEXTURES.with(|caches| {
            let mut caches = caches.borrow_mut();
            let cache = caches.entry(window_key).or_default();
            if let Some(id) = cache.touch(&card_key, now) {
                return Some(id);
            }
            let card = avatar.card_image(instance.image_id)?;
            Some(cache.acquire(
                card_key,
                instance.card_width,
                instance.card_height,
                card.data(),
                now,
                |width, height, pixels| window.create_texture(width, height, pixels),
            ))
        });
        let Some(card_texture) = card_texture else {
            continue;
        };
        let slice_texture: Option<gpui::CustomTextureId> =
            instance.overflow.as_ref().and_then(|bytes| {
                let key = TextureKey {
                    image_id: instance.image_id,
                    generation: instance.slice_generation,
                    kind: TextureKind::Slices,
                };
                WINDOW_TEXTURES.with(|caches| {
                    let mut caches = caches.borrow_mut();
                    let cache = caches.entry(window_key).or_default();
                    if let Some(id) = cache.touch(&key, now) {
                        return Some(id);
                    }
                    Some(cache.acquire(
                        key,
                        instance.overflow_width,
                        1,
                        bytes,
                        now,
                        |width, height, pixels| window.create_texture(width, height, pixels),
                    ))
                })
            });

        let mut textures: SmallVec<[gpui::CustomTextureId; 2]> = SmallVec::new();
        textures.push(card_texture);
        if let Some(slices) = slice_texture {
            textures.push(slices);
        }
        window.paint_quad(gpui::fill(splitter, gpui::transparent_black()));
        window.paint_shader(quad, shader, &instance.bytes, &textures);
        painted = true;
    }

    // The body is drawn; the face pass goes through its own shader over it, and the glyph
    // follows in the pass' own order. A face that does not fit is dropped, as before; a
    // glyph that does not fit makes the caller paint the CPU frame instead.
    if painted {
        bots_gpu_face::paint_face_prepared(window, quad, &frame.face);
    }
    let glyph = painted
        && crate::bots_gpu_glyph::paint_glyph_prepared(window, avatar, picture, &frame.glyph);

    WINDOW_TEXTURES.with(|caches| {
        let mut caches = caches.borrow_mut();
        if let Some(cache) = caches.get_mut(&window_key) {
            cache.sweep_periodic(now, TEXTURE_TTL, |id| window.drop_texture(id));
        }
    });
    painted && glyph
}

/// Without the feature the caller keeps the CPU path.
#[cfg(not(feature = "gpu-bots"))]
pub fn paint_bot_gpu(_window: &mut Window, _bounds: Bounds<Pixels>, _avatar: &Avatar) -> bool {
    false
}

/// Without the feature there is nothing to cache.
#[cfg(not(feature = "gpu-bots"))]
pub fn paint_bot_gpu_cached(
    _window: &mut Window,
    _bounds: Bounds<Pixels>,
    _avatar: &Avatar,
    _cache: &mut BotPaintCache,
    _slot: u64,
) -> bool {
    false
}

#[cfg(feature = "gpu-bots")]
fn shader_id() -> Option<gpui::ShaderId> {
    SHADER.get().copied()
}

// ---------------------------------------------------------------------------------------
// Packed frame
// ---------------------------------------------------------------------------------------

/// Where the avatar canvas sits and how large it is, in logical pixels. The body and face
/// bytes do not depend on it; the glyph does, because its instance bounds are device boxes.
#[cfg(feature = "gpu-bots")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Geometry {
    scale_bits: u32,
    origin_bits: [u32; 2],
    size_bits: [u32; 2],
}

#[cfg(feature = "gpu-bots")]
impl Geometry {
    fn new(picture: Bounds<Pixels>, scale: f32) -> Self {
        Self {
            scale_bits: scale.to_bits(),
            origin_bits: [
                f32::from(picture.origin.x).to_bits(),
                f32::from(picture.origin.y).to_bits(),
            ],
            size_bits: [
                f32::from(picture.size.width).to_bits(),
                f32::from(picture.size.height).to_bits(),
            ],
        }
    }
}

/// One slot's packed body, face, and glyph, ready to paint again without touching the
/// avatar's passes or rebuilding any instance bytes.
#[cfg(feature = "gpu-bots")]
struct PreparedFrame {
    slot: u64,
    geometry: Geometry,
    /// The card stacks' destination side, in device pixels.
    side: u32,
    body: Vec<PackedInstance>,
    face: bots_gpu_face::FacePrep,
    glyph: crate::bots_gpu_glyph::GlyphPrep,
}

#[cfg(feature = "gpu-bots")]
impl PreparedFrame {
    /// Pack the avatar's current passes, or `None` when it has no card stack to draw.
    fn build(
        slot: u64,
        geometry: Geometry,
        avatar: &Avatar,
        picture: Bounds<Pixels>,
        scale: f32,
    ) -> Option<Self> {
        let mut side = 0;
        let mut body = Vec::new();
        for stack in avatar.card_stacks()? {
            if side == 0
                && let Some(pass) = stack.pass.as_ref()
            {
                side = pass.destination_size[0];
            }
            if let Some(instance) = pack(stack) {
                body.push(instance);
            }
        }
        if side == 0 || body.is_empty() {
            return None;
        }
        Some(Self {
            slot,
            geometry,
            side,
            body,
            face: bots_gpu_face::prepare_face(avatar),
            glyph: crate::bots_gpu_glyph::prepare_glyph(avatar, picture, f64::from(scale)),
        })
    }
}

// ---------------------------------------------------------------------------------------
// Instance layout
// ---------------------------------------------------------------------------------------

/// Depth slices carried inline in one instance. bot-avatar caps a card stack at
/// `CARD_LAYERS_MAX = 24`, so this leaves headroom; anything longer goes to the overflow
/// texture described on [`PackedInstance`].
#[cfg(feature = "gpu-bots")]
const MAX_INLINE_SLICES: usize = 32;
/// Floats per inline slice: the six inverse-affine numbers, gain, and texture weight.
#[cfg(feature = "gpu-bots")]
const SLICE_FLOATS: usize = 8;
/// Floats before the slices: front map, counts, rim, card size, side colour, bounds.
#[cfg(feature = "gpu-bots")]
const HEADER_FLOATS: usize = 20;
/// One instance, in floats.
#[cfg(feature = "gpu-bots")]
const INSTANCE_FLOATS: usize = HEADER_FLOATS + MAX_INLINE_SLICES * SLICE_FLOATS;
/// One instance, in bytes (native-endian `f32`s, as gpui copies them).
#[cfg(feature = "gpu-bots")]
const INSTANCE_SIZE: usize = INSTANCE_FLOATS * 4;

/// A card stack ready for the shader.
///
/// Instance layout (floats, native-endian):
///
/// | index | value |
/// |---|---|
/// | 0..5 | front inverse map: `fx_dx, fx_dy, fy_dx, fy_dy, fx0, fy0` |
/// | 6 | slice count |
/// | 7, 8 | rim sample offset (`rim_dx`, `rim_dy`) |
/// | 9 | rim gain, 0..255 |
/// | 10, 11 | card width and height |
/// | 12..14 | side colour `r, g, b`, 0..255 |
/// | 15 | 1 when slices live in the overflow texture |
/// | 16..19 | pass bounds `x0, y0, x1, y1` in destination pixels |
/// | 20 + 8i .. | slice i: `fx_dx, fx_dy, fy_dx, fy_dy, fx0, fy0, gain, texture` |
///
/// Everything is exactly what bot-avatar's prepared [`bot_avatar::plastic_cap::CardStackPass`]
/// holds, so the shader does not re-derive spans or inverse maps. The front's visible and
/// solid row spans are dropped: sampling outside them reads a clear texel, and the solid
/// shortcut produces the same bytes as the general sample for an opaque texel.
///
/// When a stack has more than [`MAX_INLINE_SLICES`], its slice table goes to a second
/// texture: one row, `8 * slices` RGBA8 texels, each float stored as four bytes bitcast from
/// its `f32` (a byte `b` reads back as `round(b / 255 * 255) == b`, so the affine and weights
/// round-trip exactly). The shader then reads slices from `texture(1)`; the inline table stays
/// zeroed. With the current `CARD_LAYERS_MAX` this path is not reached.
#[cfg(feature = "gpu-bots")]
#[derive(Clone, Debug)]
struct PackedInstance {
    pub bytes: Vec<u8>,
    pub image_id: u64,
    pub generation: u64,
    pub card_width: u32,
    pub card_height: u32,
    /// Bitcast `f32`s, `overflow_width * 4` bytes, when the stack exceeds the inline table.
    pub overflow: Option<Vec<u8>>,
    pub overflow_width: u32,
    /// Identity of the overflow contents; changes whenever a slice map changes.
    pub slice_generation: u64,
}

/// Pack one prepared card stack, or `None` when it has no pass (singular or fully clipped).
#[cfg(feature = "gpu-bots")]
fn pack(stack: &bot_avatar::plastic_cap::CardStack) -> Option<PackedInstance> {
    let pass = stack.pass.as_ref()?;
    let [card_width, card_height] = pass.card_size;
    let [dest_width, dest_height] = pass.destination_size;
    if card_width == 0 || card_height == 0 || dest_width == 0 || dest_height == 0 {
        return None;
    }
    let count = pass.slices.len();
    let mut floats = Vec::with_capacity(INSTANCE_FLOATS);
    let front = pass.front_map;
    push_map(&mut floats, front);
    push_f32(&mut floats, count as f32);
    push_f32(&mut floats, pass.rim_offset[0]);
    push_f32(&mut floats, pass.rim_offset[1]);
    push_f32(&mut floats, pass.rim_gain as f32);
    push_f32(&mut floats, card_width as f32);
    push_f32(&mut floats, card_height as f32);
    push_f32(&mut floats, stack.side[0] as f32);
    push_f32(&mut floats, stack.side[1] as f32);
    push_f32(&mut floats, stack.side[2] as f32);
    push_f32(
        &mut floats,
        if count > MAX_INLINE_SLICES { 1.0 } else { 0.0 },
    );
    let [x0, y0, x1, y1] = pass.bounds;
    push_f32(&mut floats, x0 as f32);
    push_f32(&mut floats, y0 as f32);
    push_f32(&mut floats, x1 as f32);
    push_f32(&mut floats, y1 as f32);
    for index in 0..MAX_INLINE_SLICES {
        match pass.slices.get(index) {
            Some(slice) => {
                push_map(&mut floats, slice.map);
                push_f32(&mut floats, slice.gain as f32);
                push_f32(&mut floats, slice.texture as f32);
            }
            None => floats.extend_from_slice(&[0.0; SLICE_FLOATS]),
        }
    }
    debug_assert_eq!(floats.len(), INSTANCE_FLOATS);
    let bytes = floats
        .iter()
        .flat_map(|value| value.to_ne_bytes())
        .collect();

    let (overflow, overflow_width, slice_generation) = if count > MAX_INLINE_SLICES {
        let mut raw = Vec::with_capacity(count * SLICE_FLOATS * 4);
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for slice in &pass.slices {
            for value in [
                slice.map.fx_dx,
                slice.map.fx_dy,
                slice.map.fy_dx,
                slice.map.fy_dy,
                slice.map.fx0,
                slice.map.fy0,
                slice.gain as f32,
                slice.texture as f32,
            ] {
                hash = (hash ^ u64::from(value.to_bits())).wrapping_mul(0x100_0000_01b3);
                raw.extend_from_slice(&value.to_ne_bytes());
            }
        }
        (Some(raw), (count * SLICE_FLOATS) as u32, hash)
    } else {
        (None, 0, 0)
    };

    Some(PackedInstance {
        bytes,
        image_id: stack.image_id,
        generation: stack.generation,
        card_width,
        card_height,
        overflow,
        overflow_width,
        slice_generation,
    })
}

#[cfg(feature = "gpu-bots")]
fn push_f32(out: &mut Vec<f32>, value: f32) {
    out.push(value);
}

#[cfg(feature = "gpu-bots")]
fn push_map(out: &mut Vec<f32>, map: bot_avatar::plastic_cap::CardMap) {
    out.push(map.fx_dx);
    out.push(map.fx_dy);
    out.push(map.fy_dx);
    out.push(map.fy_dy);
    out.push(map.fx0);
    out.push(map.fy0);
}

// ---------------------------------------------------------------------------------------
// Per-window texture cache
// ---------------------------------------------------------------------------------------

/// How long a card texture stays after its last use.
#[cfg(feature = "gpu-bots")]
const TEXTURE_TTL: std::time::Duration = std::time::Duration::from_secs(3);

#[cfg(feature = "gpu-bots")]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum TextureKind {
    Card,
    Slices,
}

#[cfg(feature = "gpu-bots")]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct TextureKey {
    image_id: u64,
    generation: u64,
    kind: TextureKind,
}

#[cfg(feature = "gpu-bots")]
struct TextureEntry<Id> {
    id: Id,
    width: u32,
    height: u32,
    last_used: std::time::Instant,
}

/// Renderer-owned card textures for one window, keyed by (image id, generation).
#[cfg(feature = "gpu-bots")]
struct TextureCache<Id> {
    entries: std::collections::HashMap<TextureKey, TextureEntry<Id>>,
    /// When the entries were last swept, so a paint does not walk the map every time.
    last_sweep: Option<std::time::Instant>,
}

#[cfg(feature = "gpu-bots")]
impl<Id> Default for TextureCache<Id> {
    fn default() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
            last_sweep: None,
        }
    }
}

#[cfg(feature = "gpu-bots")]
impl<Id: Copy> TextureCache<Id> {
    /// The texture for `key` when it was already uploaded for this `(image id, generation)`,
    /// refreshing its eviction clock. This is the no-upload, no-pixel-lookup path a reused
    /// frame takes for every stack.
    fn touch(&mut self, key: &TextureKey, now: std::time::Instant) -> Option<Id> {
        let entry = self.entries.get_mut(key)?;
        entry.last_used = now;
        Some(entry.id)
    }

    /// The texture for `key`, uploading it when this is the first use or when a different
    /// generation was requested. A hit refreshes the eviction clock.
    fn acquire(
        &mut self,
        key: TextureKey,
        width: u32,
        height: u32,
        pixels: &[u8],
        now: std::time::Instant,
        upload: impl FnOnce(u32, u32, &[u8]) -> Id,
    ) -> Id {
        if let Some(entry) = self.entries.get_mut(&key) {
            debug_assert_eq!((entry.width, entry.height), (width, height));
            entry.last_used = now;
            return entry.id;
        }
        let id = upload(width, height, pixels);
        self.entries.insert(
            key,
            TextureEntry {
                id,
                width,
                height,
                last_used: now,
            },
        );
        id
    }

    /// Release the textures no paint has used for `ttl`, at most once a second: eviction
    /// does not need to run on every paint of a slot.
    fn sweep_periodic(
        &mut self,
        now: std::time::Instant,
        ttl: std::time::Duration,
        drop: impl FnMut(Id),
    ) {
        let due = self.last_sweep.is_none_or(|last| {
            now.saturating_duration_since(last) >= std::time::Duration::from_secs(1)
        });
        if !due {
            return;
        }
        self.last_sweep = Some(now);
        self.sweep(now, ttl, drop);
    }

    /// Release the textures no paint has used for `ttl`.
    fn sweep(
        &mut self,
        now: std::time::Instant,
        ttl: std::time::Duration,
        mut drop: impl FnMut(Id),
    ) {
        self.entries.retain(|_, entry| {
            if now.saturating_duration_since(entry.last_used) >= ttl {
                drop(entry.id);
                false
            } else {
                true
            }
        });
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(feature = "gpu-bots")]
thread_local! {
    /// One cache per window id. The paint thread owns it; textures belong to the window's
    /// renderer and are dropped through that window.
    static WINDOW_TEXTURES: std::cell::RefCell<
        std::collections::HashMap<u64, TextureCache<gpui::CustomTextureId>>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

#[cfg(all(test, feature = "gpu-bots"))]
mod tests {
    use super::*;
    use bot_avatar::plastic_cap::{CardMap, CardSlice, CardSlicePass, CardStack, CardStackPass};
    use std::time::{Duration, Instant};

    fn map() -> CardMap {
        CardMap {
            fx_dx: 1.0,
            fx_dy: 0.0,
            fy_dx: 0.0,
            fy_dy: 1.0,
            fx0: 0.5,
            fy0: 0.25,
            inv_fx_dx: 1.0,
            inv_fy_dx: 1.0,
        }
    }

    fn stack(slices: usize) -> CardStack {
        let pass_slices = (0..slices)
            .map(|index| CardSlicePass {
                map: map(),
                gain: 200 + index as u32,
                texture: 100 + index as u32,
                rows: vec![((0, 9), (0, 9)); 10],
            })
            .collect();
        CardStack {
            image_id: 7,
            generation: 3,
            front: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            slices: vec![
                CardSlice {
                    m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    gain: 0.8,
                    texture: 0.4,
                };
                slices
            ],
            side: [10, 20, 30],
            rim: 0.45,
            rim_width: 0.04,
            bbox: [0, 0, 10, 10],
            rows: vec![(0, 9); 10],
            solid: vec![(0, 9); 10],
            pass: Some(CardStackPass {
                destination_size: [10, 10],
                card_size: [10, 10],
                bounds: [1, 2, 9, 10],
                front_map: map(),
                front_row_origin: [0.0, 0.0],
                front_rows: vec![((1, 8), (1, 8)); 8],
                slices: pass_slices,
                rim_offset: [1.5, -2.0],
                rim_gain: 128,
            }),
        }
    }

    fn floats(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(4)
            .map(|word| f32::from_ne_bytes([word[0], word[1], word[2], word[3]]))
            .collect()
    }

    #[gpui::test]
    fn an_instance_carries_the_prepared_stack(cx: &mut gpui::TestAppContext) {
        let _ = cx;
        let packed = pack(&stack(2)).expect("packed");
        assert_eq!(packed.bytes.len(), INSTANCE_SIZE);
        let values = floats(&packed.bytes);
        assert_eq!(&values[0..6], &[1.0, 0.0, 0.0, 1.0, 0.5, 0.25]);
        assert_eq!(values[6], 2.0);
        assert_eq!(values[7..9], [1.5, -2.0]);
        assert_eq!(values[9], 128.0);
        assert_eq!(values[10..12], [10.0, 10.0]);
        assert_eq!(values[12..15], [10.0, 20.0, 30.0]);
        assert_eq!(values[15], 0.0);
        assert_eq!(values[16..20], [1.0, 2.0, 9.0, 10.0]);
        // Slice 1 is the second table entry, not the first: order is nearest first.
        assert_eq!(values[HEADER_FLOATS + SLICE_FLOATS + 6], 201.0);
        assert_eq!(values[HEADER_FLOATS + SLICE_FLOATS + 7], 101.0);
        assert!(packed.overflow.is_none());
        // A stack without a prepared pass draws nothing.
        let mut empty = stack(0);
        empty.pass = None;
        assert!(pack(&empty).is_none());
    }

    #[gpui::test]
    fn slices_beyond_the_inline_table_go_to_the_overflow_texture(cx: &mut gpui::TestAppContext) {
        let _ = cx;
        let packed = pack(&stack(MAX_INLINE_SLICES + 3)).expect("packed");
        let values = floats(&packed.bytes);
        assert_eq!(values[6], (MAX_INLINE_SLICES + 3) as f32);
        assert_eq!(values[15], 1.0);
        let overflow = packed.overflow.as_ref().expect("overflow texture");
        assert_eq!(
            packed.overflow_width,
            ((MAX_INLINE_SLICES + 3) * SLICE_FLOATS) as u32
        );
        assert_eq!(overflow.len(), packed.overflow_width as usize * 4);
        // Each float round-trips through four bytes read as an RGBA8 texel.
        let encoded = floats(overflow);
        assert_eq!(encoded[0], 1.0);
        assert_eq!(encoded[4], 0.5);
        assert_eq!(encoded[5], 0.25);
        let last = (MAX_INLINE_SLICES + 2) * SLICE_FLOATS;
        assert_eq!(
            encoded[last + 6],
            (200 + MAX_INLINE_SLICES as u32 + 2) as f32
        );
    }

    #[test]
    fn a_slot_is_prepared_once_and_repacked_only_when_it_changes() {
        use gpui::{Bounds, point, px, size};

        let picture = Bounds::new(point(px(0.0), px(0.0)), size(px(120.0), px(120.0)));
        let geometry = Geometry::new(picture, 2.0);
        let mut cache = BotPaintCache::default();
        assert!(cache.needs_prepare(3));
        cache.frame = Some(PreparedFrame {
            slot: 3,
            geometry,
            side: 80,
            body: Vec::new(),
            face: bots_gpu_face::FacePrep::Hidden,
            glyph: crate::bots_gpu_glyph::GlyphPrep::Hidden,
        });
        // Every later paint of the slot reuses the packed frame and does not prepare again.
        assert!(!cache.needs_prepare(3));
        assert!(cache.needs_prepare(4));
        // A state or size change drops the frame, so the next paint repacks it.
        cache.invalidate();
        assert!(cache.needs_prepare(3));
    }

    fn key(image_id: u64, generation: u64) -> TextureKey {
        TextureKey {
            image_id,
            generation,
            kind: TextureKind::Card,
        }
    }

    #[gpui::test]
    fn a_card_texture_is_uploaded_once_per_generation(cx: &mut gpui::TestAppContext) {
        let _ = cx;
        let mut cache: TextureCache<u64> = TextureCache::default();
        let now = Instant::now();
        let next = std::cell::Cell::new(0);
        let upload = |_: u32, _: u32, _: &[u8]| {
            next.set(next.get() + 1);
            next.get()
        };
        let first = cache.acquire(key(1, 10), 2, 2, &[0; 16], now, upload);
        let again = cache.acquire(key(1, 10), 2, 2, &[0; 16], now, upload);
        assert_eq!(first, again);
        assert_eq!(next.get(), 1);
        // A new generation of the same image is a different texture.
        let rebuilt = cache.acquire(key(1, 11), 2, 2, &[0; 16], now, upload);
        assert_ne!(first, rebuilt);
        assert_eq!(next.get(), 2);
        assert_eq!(cache.len(), 2);
    }

    #[gpui::test]
    fn unused_textures_are_dropped_after_the_ttl(cx: &mut gpui::TestAppContext) {
        let _ = cx;
        let mut cache: TextureCache<u64> = TextureCache::default();
        let start = Instant::now();
        let next = std::cell::Cell::new(0);
        let upload = |_: u32, _: u32, _: &[u8]| {
            next.set(next.get() + 1);
            next.get()
        };
        let kept = cache.acquire(key(1, 1), 1, 1, &[0; 4], start, upload);
        let stale = cache.acquire(key(2, 1), 1, 1, &[0; 4], start, upload);
        let later = start + Duration::from_secs(2);
        assert_eq!(cache.acquire(key(1, 1), 1, 1, &[0; 4], later, upload), kept);
        let mut dropped = Vec::new();
        cache.sweep(start + Duration::from_secs(4), TEXTURE_TTL, |id| {
            dropped.push(id)
        });
        assert_eq!(dropped, vec![stale]);
        assert_eq!(cache.len(), 1);
    }
}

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
//! whose fragment is scissored to the content mask. The glyph follows on the GPU
//! ([`crate::bots_gpu_glyph`]); the face pass is still replayed into a transparent pixmap.
//!
//! Without `gpu-bots` the module still exists for callers: [`paint_bot_gpu`] returns false, so
//! they take the CPU path.

use gpui::{App, Bounds, Pixels, Window};

use crate::bots::Avatar;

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
    crate::bots_gpu_glyph::init(cx);
}

/// Nothing to register without the feature.
#[cfg(not(feature = "gpu-bots"))]
pub fn init(_cx: &mut App) {}

/// Paint an avatar's body and parts from its last rendered frame's card stacks, then its
/// face pass over them.
///
/// `bounds` is the avatar's layout box (as [`crate::bots::avatar_canvas_bounds`] expects).
/// Returns false when the window has no custom shaders, when `gpu-bots` is off, or when the
/// avatar is not on the card path (above the card size limit, before its first render, or
/// with no prepared card pass). The caller then paints the CPU image.
#[cfg(feature = "gpu-bots")]
pub fn paint_bot_gpu(window: &mut Window, bounds: Bounds<Pixels>, avatar: &Avatar) -> bool {
    use std::time::Instant;

    use bot_avatar::canvas::Canvas2D;
    use bot_avatar::draw_face_pass;
    use bot_avatar::plastic_cap::CardStack;
    use gpui::{Corners, point, px, size};

    if !window.supports_custom_shaders() {
        return false;
    }
    let Some(shader) = shader_id() else {
        return false;
    };
    let Some(stacks) = avatar.card_stacks() else {
        return false;
    };
    let stacks: Vec<&CardStack> = stacks.collect();
    if stacks.is_empty() {
        return false;
    }
    let Some([side, _]) = stacks
        .iter()
        .find_map(|stack| stack.pass.as_ref().map(|pass| pass.destination_size))
    else {
        return false;
    };
    if side == 0 {
        return false;
    }

    // The pixmap is device pixels; paint its square at the same place the CPU image goes.
    // Rounding the device origin keeps the shader's integer pixel coordinates exact.
    let size_px = f32::from(bounds.size.width);
    let picture = crate::bots::avatar_canvas_bounds(bounds, size_px);
    let scale = window.scale_factor().max(1e-6);
    let origin = point(
        px((f32::from(picture.origin.x) * scale).round() / scale),
        px((f32::from(picture.origin.y) * scale).round() / scale),
    );
    let quad = Bounds::new(
        origin,
        size(px(side as f32 / scale), px(side as f32 / scale)),
    );

    let packed: Vec<PackedInstance> = stacks.iter().filter_map(|stack| pack(stack)).collect();
    if packed.is_empty() {
        return false;
    }

    let window_key = window.window_handle().window_id().as_u64();
    let now = Instant::now();
    let mut painted = false;
    for instance in &packed {
        let Some(card) = avatar.card_image(instance.image_id) else {
            continue;
        };
        let (card_texture, slice_texture) = WINDOW_TEXTURES.with(|caches| {
            let mut caches = caches.borrow_mut();
            let cache = caches.entry(window_key).or_default();
            let card_key = TextureKey {
                image_id: instance.image_id,
                generation: instance.generation,
                kind: TextureKind::Card,
            };
            let card = cache.acquire(
                card_key,
                instance.card_width,
                instance.card_height,
                card.data(),
                now,
                |width, height, pixels| window.create_texture(width, height, pixels),
            );
            let slices = instance.overflow.as_ref().map(|bytes| {
                cache.acquire(
                    TextureKey {
                        image_id: instance.image_id,
                        generation: instance.slice_generation,
                        kind: TextureKind::Slices,
                    },
                    instance.overflow_width,
                    1,
                    bytes,
                    now,
                    |width, height, pixels| window.create_texture(width, height, pixels),
                )
            });
            (card, slices)
        });
        let mut textures = vec![card_texture];
        if let Some(slices) = slice_texture {
            textures.push(slices);
        }

        // gpui batches consecutive custom primitives with one content mask and binds the
        // first primitive's textures to the whole chunk. A transparent quad between stacks
        // gives each stack a batch of its own, so every stack samples its own card.
        let splitter = Bounds::new(
            point(
                origin.x + px(side as f32 / scale * 0.5),
                origin.y + px(side as f32 / scale * 0.5),
            ),
            size(px(1.0), px(1.0)),
        );
        window.paint_quad(gpui::fill(splitter, gpui::transparent_black()));
        window.paint_shader(quad, shader, &instance.bytes, &textures);
        painted = true;
    }

    // The body is drawn; the face is still a CPU pass replayed over it. The glyph is drawn
    // after both, in the pass' own order, by `bots_gpu_glyph`.
    if painted && let Some(pass) = avatar.face_pass() {
        let mut canvas = Canvas2D::new(side, side);
        draw_face_pass(pass, &mut canvas);
        if let Some(image) = crate::bots::render_image_from_rgba_premultiplied(
            side,
            side,
            canvas.pixmap.data().to_vec(),
        ) {
            let _ = window.paint_image(quad, Corners::all(px(0.0)), image, 0, false);
        }
    }

    if painted && !crate::bots_gpu_glyph::paint_glyph_gpu(window, quad, avatar) {
        painted = false;
    }

    WINDOW_TEXTURES.with(|caches| {
        let mut caches = caches.borrow_mut();
        if let Some(cache) = caches.get_mut(&window_key) {
            cache.sweep(now, TEXTURE_TTL, |id| window.drop_texture(id));
        }
    });
    painted
}

/// Without the feature the caller keeps the CPU path.
#[cfg(not(feature = "gpu-bots"))]
pub fn paint_bot_gpu(_window: &mut Window, _bounds: Bounds<Pixels>, _avatar: &Avatar) -> bool {
    false
}

#[cfg(feature = "gpu-bots")]
fn shader_id() -> Option<gpui::ShaderId> {
    SHADER.get().copied()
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
}

#[cfg(feature = "gpu-bots")]
impl<Id> Default for TextureCache<Id> {
    fn default() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
        }
    }
}

#[cfg(feature = "gpu-bots")]
impl<Id: Copy> TextureCache<Id> {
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

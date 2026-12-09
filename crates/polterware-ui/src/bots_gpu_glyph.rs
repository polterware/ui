//! A bot's glyph on the GPU (feature `gpu-bots`).
//!
//! bot-avatar draws a glyph as an ordered list of plain operations: baked piece images, and
//! strokes and fills of flattened paths, each with its transform, alpha, ink and clips
//! ([`bot_avatar::GlyphPass`]). This module paints that list with two custom Metal programs
//! (`bots_gpu_glyph.metal`), in the pass' own paint order, over the body and face:
//!
//! - **Pieces** (`bots_gpu_glyph_image`): a textured quad per image op. The piece pixels are
//!   uploaded through the same per-window cache idea as the card stacks, keyed by
//!   `(image id, generation)` and swept after three idle seconds. The fragment inverts the
//!   op transform to the glyph-local rect, samples with the op's filter (nearest or bilinear;
//!   bicubic falls back to bilinear), and applies the op alpha. The progress wedge is a clip
//!   path in the pass; the shader tests it analytically (radius plus angle from the clip
//!   transform's inverse) instead of rasterizing a mask.
//! - **Paths** (`bots_gpu_glyph_vector`): an SDF over the flattened path. Every path command is
//!   flattened on the CPU (quads and cubics subdivided) and the fragment takes the winding
//!   test plus the distance to the nearest segment for the fill edge. Strokes are first
//!   rasterized into an alpha coverage mask with tiny-skia itself (`draw_glyph_pass`), and the
//!   fragment samples that mask; the stroker, miter/round joins, caps and sub-pixel hairline
//!   AA then match the CPU pixel for pixel. Solid, linear-gradient and radial-gradient inks
//!   are evaluated in glyph-local space, matching the coordinates the CPU canvas paints them
//!   at.
//!
//! Look: the same pass bot-avatar's CPU rasterizer draws, so the picture does not change; only
//! the rasterizer does. Behavior: gpui's custom-shader primitive (`ShaderDesc`, `paint_shader`),
//! scissored to the content mask, with a transparent quad between ops because gpui binds the
//! first primitive's textures to a whole custom batch.
//!
//! A glyph the shaders cannot express — a clip other than a single pie wedge, a path over
//! [`MAX_SEGMENTS`] segments, or more than [`MAX_STOPS`] gradient stops — returns false, and
//! [`crate::bots_gpu::paint_bot_gpu`] falls back to the CPU frame so the caller paints the
//! whole avatar as one image. The six glyph states this page shows (thinking, searching,
//! progress, spawning, waiting, uploading) never take that path.

#[cfg(feature = "gpu-bots")]
pub(crate) use imp::{Shader, init, paint_glyph_gpu, prepare};

#[cfg(feature = "gpu-bots")]
mod imp {
    use std::{
        cell::RefCell,
        collections::HashMap,
        sync::OnceLock,
        time::{Duration, Instant},
    };

    use bot_avatar::canvas::{Canvas2D, RgbaColor};
    use bot_avatar::glyph::{GlyphPaint, draw_glyph_pass};
    use bot_avatar::{
        GlyphCap, GlyphClip, GlyphInk, GlyphJoin, GlyphOp, GlyphPass, GlyphPathCommand,
        GlyphSampling,
    };
    use gpui::{
        App, Bounds, CustomTextureId, Pixels, ShaderDesc, ShaderId, Window, point, px, size,
    };

    use crate::bots::Avatar;

    /// The piece-quad program.
    static IMAGE_SHADER: OnceLock<ShaderId> = OnceLock::new();
    /// The path-SDF program.
    static VECTOR_SHADER: OnceLock<ShaderId> = OnceLock::new();

    /// Register both glyph programs once per process (called by [`crate::bots_gpu::init`]).
    pub(crate) fn init(cx: &mut App) {
        IMAGE_SHADER.get_or_init(|| {
            cx.register_shader(ShaderDesc {
                name: "polterware-bot-glyph-image".into(),
                source: include_str!("bots_gpu_glyph.metal").into(),
                vertex_function: "glyph_vertex".into(),
                fragment_function: "glyph_image_fragment".into(),
                instance_size: IMAGE_SIZE,
            })
        });
        VECTOR_SHADER.get_or_init(|| {
            cx.register_shader(ShaderDesc {
                name: "polterware-bot-glyph-vector".into(),
                source: include_str!("bots_gpu_glyph.metal").into(),
                vertex_function: "glyph_vertex".into(),
                fragment_function: "glyph_vector_fragment".into(),
                instance_size: VECTOR_SIZE,
            })
        });
    }

    /// Paint the avatar's glyph after its body and face.
    ///
    /// `picture` is the avatar's canvas box, as [`crate::bots::avatar_canvas_bounds`] returns
    /// it. Returns false when the pass is visible but cannot be ported, so the caller paints
    /// the CPU frame instead; true otherwise (including when there is no glyph).
    pub(crate) fn paint_glyph_gpu(
        window: &mut Window,
        picture: Bounds<Pixels>,
        avatar: &Avatar,
    ) -> bool {
        if !window.supports_custom_shaders() {
            return false;
        }
        let Some(pass) = avatar.glyph_pass() else {
            return true;
        };
        let (Some(image_shader), Some(vector_shader)) =
            (IMAGE_SHADER.get().copied(), VECTOR_SHADER.get().copied())
        else {
            return false;
        };

        let scale = f64::from(window.scale_factor().max(1e-6));
        let origin = [
            f64::from(picture.origin.x) * scale,
            f64::from(picture.origin.y) * scale,
        ];
        let picture_device = [
            origin[0],
            origin[1],
            origin[0] + f64::from(picture.size.width) * scale,
            origin[1] + f64::from(picture.size.height) * scale,
        ];

        let Some(prepared) = prepare(pass, avatar, origin, picture_device, scale) else {
            return false;
        };

        let window_key = window.window_handle().window_id().as_u64();
        let now = Instant::now();
        let splitter = Bounds::new(
            point(
                picture.origin.x + picture.size.width * 0.5,
                picture.origin.y + picture.size.height * 0.5,
            ),
            size(px(1.0), px(1.0)),
        );
        for op in &prepared {
            let textures = if let Some((image_id, generation)) = op.texture {
                let Some(pixmap) = avatar.glyph_image(image_id) else {
                    return false;
                };
                let texture = WINDOW_TEXTURES.with(|caches| {
                    let mut caches = caches.borrow_mut();
                    let cache = caches.entry(window_key).or_default();
                    cache.acquire(
                        TextureKey {
                            image_id,
                            generation,
                            kind: TextureKind::Piece,
                        },
                        pixmap.width(),
                        pixmap.height(),
                        pixmap.data(),
                        now,
                        |width, height, pixels| window.create_texture(width, height, pixels),
                    )
                });
                vec![texture]
            } else if let Some(mask) = &op.mask {
                let texture = WINDOW_TEXTURES.with(|caches| {
                    let mut caches = caches.borrow_mut();
                    let cache = caches.entry(window_key).or_default();
                    cache.acquire(
                        TextureKey {
                            image_id: 0,
                            generation: mask.generation,
                            kind: TextureKind::Mask,
                        },
                        mask.width,
                        mask.height,
                        &mask.data,
                        now,
                        |width, height, pixels| window.create_texture(width, height, pixels),
                    )
                });
                vec![texture]
            } else {
                Vec::new()
            };
            // A transparent quad keeps each op in a custom batch of its own: gpui binds the
            // first primitive's textures to the whole batch.
            window.paint_quad(gpui::fill(splitter, gpui::transparent_black()));
            let shader = match op.shader {
                Shader::Image => image_shader,
                Shader::Vector => vector_shader,
            };
            window.paint_shader(op.bounds, shader, &op.bytes, &textures);
        }

        WINDOW_TEXTURES.with(|caches| {
            let mut caches = caches.borrow_mut();
            if let Some(cache) = caches.get_mut(&window_key) {
                cache.sweep(now, TEXTURE_TTL, |id| window.drop_texture(id));
            }
        });
        true
    }

    // -----------------------------------------------------------------------------------
    // Instance layout
    // -----------------------------------------------------------------------------------

    /// Floats in one image instance: inverse map, rect, alpha, sampling, size, scale, clip.
    const IMAGE_FLOATS: usize = 25;
    /// Bytes in one image instance.
    const IMAGE_SIZE: usize = IMAGE_FLOATS * 4;

    /// Floats before a vector instance's segment table.
    const VECTOR_HEADER_FLOATS: usize = 56;
    /// Path segments carried inline in one vector instance.
    const MAX_SEGMENTS: usize = 96;
    /// Floats per inline segment: the two endpoints.
    const SEGMENT_FLOATS: usize = 4;
    /// Floats in one vector instance.
    const VECTOR_FLOATS: usize = VECTOR_HEADER_FLOATS + MAX_SEGMENTS * SEGMENT_FLOATS;
    /// Bytes in one vector instance.
    const VECTOR_SIZE: usize = VECTOR_FLOATS * 4;
    /// Gradient stops carried inline.
    const MAX_STOPS: usize = 4;
    /// Floats per stop: `t` and straight `r, g, b, a`.
    const STOP_FLOATS: usize = 5;

    /// Which program draws a prepared op.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum Shader {
        Image,
        Vector,
    }

    /// A CPU-rasterized coverage mask for a stroke. tiny-skia's stroker and its AA are
    /// reproduced pixel for pixel instead of approximated by an SDF.
    pub(crate) struct Mask {
        pub(crate) width: u32,
        pub(crate) height: u32,
        pub(crate) data: Vec<u8>,
        /// Content hash, so the paint cache reuses an unchanged mask.
        pub(crate) generation: u64,
    }

    /// One op packed for its program, with the device box clipped to the avatar canvas.
    pub(crate) struct Prepared {
        pub(crate) bounds: Bounds<Pixels>,
        pub(crate) bytes: Vec<u8>,
        /// Piece image to bind, by `(id, generation)`, for image ops.
        pub(crate) texture: Option<(u64, u64)>,
        /// Coverage mask to bind at texture 0, for stroke ops.
        pub(crate) mask: Option<Mask>,
        pub(crate) shader: Shader,
    }

    /// Pack the whole pass, or `None` when any op needs a CPU fallback. Nothing is painted
    /// before the whole pass is known to fit, so a fallback never leaves half a glyph behind.
    pub(crate) fn prepare(
        pass: &GlyphPass,
        avatar: &Avatar,
        origin: [f64; 2],
        picture: [f64; 4],
        scale: f64,
    ) -> Option<Vec<Prepared>> {
        let generations: HashMap<u64, u64> = pass
            .pieces
            .iter()
            .map(|piece| (piece.image_id, piece.generation))
            .collect();
        let mut prepared = Vec::with_capacity(pass.ops.len());
        for op in &pass.ops {
            let packed = match op {
                GlyphOp::Image {
                    image_id,
                    rect,
                    transform,
                    alpha,
                    sampling,
                    clip,
                } => pack_image(
                    avatar,
                    &generations,
                    *image_id,
                    *rect,
                    *transform,
                    *alpha,
                    *sampling,
                    clip,
                    origin,
                    picture,
                    scale,
                )?,
                GlyphOp::Fill {
                    path,
                    transform,
                    ink,
                    alpha,
                    clip,
                } => pack_vector(
                    path,
                    *transform,
                    None,
                    GlyphCap::Butt,
                    GlyphJoin::Miter,
                    ink,
                    *alpha,
                    clip,
                    origin,
                    picture,
                    scale,
                )?,
                GlyphOp::Stroke {
                    path,
                    transform,
                    width,
                    cap,
                    join,
                    ink,
                    alpha,
                    clip,
                } => pack_vector(
                    path,
                    *transform,
                    Some(*width),
                    *cap,
                    *join,
                    ink,
                    *alpha,
                    clip,
                    origin,
                    picture,
                    scale,
                )?,
            };
            prepared.push(packed);
        }
        Some(prepared)
    }

    /// Pack one piece image.
    #[allow(clippy::too_many_arguments)]
    fn pack_image(
        avatar: &Avatar,
        generations: &HashMap<u64, u64>,
        image_id: u64,
        rect: [f64; 4],
        transform: [f64; 6],
        alpha: f64,
        sampling: GlyphSampling,
        clip: &[GlyphClip],
        origin: [f64; 2],
        picture: [f64; 4],
        scale: f64,
    ) -> Option<Prepared> {
        let pixmap = avatar.glyph_image(image_id)?;
        let generation = *generations.get(&image_id)?;
        let [x, y, width, height] = rect;
        if width <= 0.0 || height <= 0.0 {
            return None;
        }

        let device = [
            transform[0],
            transform[1],
            transform[2],
            transform[3],
            transform[4] + origin[0],
            transform[5] + origin[1],
        ];
        let inverse = inverse(device)?;
        let clip = pack_clip(clip, origin)?;

        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for (lx, ly) in [
            (x, y),
            (x + width, y),
            (x, y + height),
            (x + width, y + height),
        ] {
            let px = device[0] * lx + device[2] * ly + device[4];
            let py = device[1] * lx + device[3] * ly + device[5];
            min = [min[0].min(px), min[1].min(py)];
            max = [max[0].max(px), max[1].max(py)];
        }
        let bounds = clipped_bounds(min, max, 1.0, picture)?;

        let mut floats = Vec::with_capacity(IMAGE_FLOATS);
        push_affine(&mut floats, inverse);
        push_f32(&mut floats, x);
        push_f32(&mut floats, y);
        push_f32(&mut floats, width);
        push_f32(&mut floats, height);
        push_f32(&mut floats, alpha);
        let nearest =
            nearest_image_sampling(inverse, rect, [pixmap.width(), pixmap.height()], sampling);
        push_f32(&mut floats, if nearest { 0.0 } else { 1.0 });
        push_f32(&mut floats, f64::from(pixmap.width()));
        push_f32(&mut floats, f64::from(pixmap.height()));
        push_f32(&mut floats, scale_of(device));
        clip.push(&mut floats);
        debug_assert_eq!(floats.len(), IMAGE_FLOATS);

        Some(Prepared {
            bounds: logical(bounds, scale)?,
            bytes: to_bytes(&floats),
            texture: Some((image_id, generation)),
            mask: None,
            shader: Shader::Image,
        })
    }

    /// Whether a piece must sample nearest, with the rule tiny-skia uses for `drawImage`.
    ///
    /// tiny-skia forces nearest when the pattern's net transform is a translate (no scale and
    /// no skew): the piece is drawn one-to-one. The net destination-to-texture linear part is
    /// `diag(texture size / rect size) * inverse(device)`; near an identity there, blending
    /// texels would differ from the CPU's snapped sample. At any other scale or skew the pass'
    /// own filter stands.
    fn nearest_image_sampling(
        inverse: [f64; 6],
        rect: [f64; 4],
        size: [u32; 2],
        sampling: GlyphSampling,
    ) -> bool {
        if sampling == GlyphSampling::Nearest {
            return true;
        }
        let (width, height) = (rect[2], rect[3]);
        if width <= 0.0 || height <= 0.0 {
            return false;
        }
        let sx = f64::from(size[0]) / width;
        let sy = f64::from(size[1]) / height;
        let near = |value: f64, target: f64| (value - target).abs() <= 1e-4;
        near(sx * inverse[0], 1.0)
            && near(sy * inverse[3], 1.0)
            && near(sx * inverse[2], 0.0)
            && near(sy * inverse[1], 0.0)
    }

    /// A CPU-rasterized stroke coverage mask and its device-pixel box.
    struct StrokeMask {
        mask: Mask,
        bounds: [f64; 4],
    }

    /// Rasterize a stroke into a coverage mask with tiny-skia itself.
    ///
    /// The SDF approximates diagonal and hairline stroke coverage; tiny-skia's stroker and
    /// scanline AA do not. Drawing the same op through `draw_glyph_pass` into a white
    /// coverage pixmap gives the exact geometry (miter/round joins, caps, sub-pixel
    /// hairlines) and AA. The shader then samples the mask and still evaluates the ink.
    #[allow(clippy::too_many_arguments)]
    fn stroke_mask(
        path: &[GlyphPathCommand],
        device: [f64; 6],
        width: f64,
        cap: GlyphCap,
        join: GlyphJoin,
        min: [f64; 2],
        max: [f64; 2],
        picture: [f64; 4],
    ) -> Option<StrokeMask> {
        let x0 = min[0].floor().max(picture[0].floor()).max(0.0);
        let y0 = min[1].floor().max(picture[1].floor()).max(0.0);
        let x1 = max[0].ceil().min(picture[2].ceil());
        let y1 = max[1].ceil().min(picture[3].ceil());
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mask_width = (x1 - x0) as u32;
        let mask_height = (y1 - y0) as u32;
        if mask_width == 0 || mask_height == 0 {
            return None;
        }

        let transform = [
            device[0],
            device[1],
            device[2],
            device[3],
            device[4] - x0,
            device[5] - y0,
        ];
        let op = GlyphOp::Stroke {
            path: path.to_vec(),
            transform,
            width,
            cap,
            join,
            ink: GlyphInk::Solid(RgbaColor::WHITE),
            alpha: 1.0,
            clip: Vec::new(),
        };
        let pass = GlyphPass {
            pieces: Vec::new(),
            ops: vec![op],
        };
        // A vector op needs no piece image, so any paint works.
        let paint = GlyphPaint::new("#ffffff", "#ffffff");
        let mut canvas = Canvas2D::new(mask_width, mask_height);
        draw_glyph_pass(&pass, &paint, &mut canvas);
        let data = canvas.pixmap.data().to_vec();
        if data.len() != (mask_width as usize) * (mask_height as usize) * 4 {
            return None;
        }
        let generation = mask_hash(mask_width, mask_height, &data);
        Some(StrokeMask {
            mask: Mask {
                width: mask_width,
                height: mask_height,
                data,
                generation,
            },
            bounds: [x0, y0, x1, y1],
        })
    }

    /// FNV-1a over the mask's dimensions and pixels.
    fn mask_hash(width: u32, height: u32, data: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in width
            .to_le_bytes()
            .iter()
            .chain(height.to_le_bytes().iter())
            .chain(data)
        {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
        hash
    }

    /// Pack one stroke (`width = Some`) or fill (`width = None`).
    #[allow(clippy::too_many_arguments)]
    fn pack_vector(
        path: &[GlyphPathCommand],
        transform: [f64; 6],
        width: Option<f64>,
        cap: GlyphCap,
        join: GlyphJoin,
        ink: &GlyphInk,
        alpha: f64,
        clip: &[GlyphClip],
        origin: [f64; 2],
        picture: [f64; 4],
        scale: f64,
    ) -> Option<Prepared> {
        let segments = flatten(path)?;
        if segments.len() > MAX_SEGMENTS {
            return None;
        }
        let device = [
            transform[0],
            transform[1],
            transform[2],
            transform[3],
            transform[4] + origin[0],
            transform[5] + origin[1],
        ];
        let inverse = inverse(device)?;
        let clip = pack_clip(clip, origin)?;
        let ink = pack_ink(ink)?;

        let device_scale = scale_of(device);
        let half_width = width.map_or(0.0, |width| width * 0.5);
        let pad = half_width * device_scale + 2.0;
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for (a, b) in &segments {
            for point in [a, b] {
                let (x, y) = (f64::from(point[0]), f64::from(point[1]));
                let px = device[0] * x + device[2] * y + device[4];
                let py = device[1] * x + device[3] * y + device[5];
                min = [min[0].min(px - pad), min[1].min(py - pad)];
                max = [max[0].max(px + pad), max[1].max(py + pad)];
            }
        }

        let stroke =
            width.and_then(|width| stroke_mask(path, device, width, cap, join, min, max, picture));
        let (bounds, masked) = match &stroke {
            Some(stroke) => (stroke.bounds, 1.0),
            None => (clipped_bounds(min, max, 1.0, picture)?, 0.0),
        };

        let mut floats = Vec::with_capacity(VECTOR_FLOATS);
        push_f32(&mut floats, if width.is_some() { 2.0 } else { 0.0 });
        push_f32(&mut floats, alpha);
        push_affine(&mut floats, inverse);
        push_f32(&mut floats, device_scale);
        push_f32(&mut floats, half_width);
        clip.push(&mut floats);
        ink.push(&mut floats);
        // The segment count sits at index 52, after room for every stop.
        floats.resize(52, 0.0);
        push_f32(&mut floats, segments.len() as f32);
        floats.resize(VECTOR_HEADER_FLOATS, 0.0);
        floats[54] = masked;
        for (a, b) in &segments {
            push_f32(&mut floats, a[0]);
            push_f32(&mut floats, a[1]);
            push_f32(&mut floats, b[0]);
            push_f32(&mut floats, b[1]);
        }
        floats.resize(VECTOR_FLOATS, 0.0);
        debug_assert_eq!(floats.len(), VECTOR_FLOATS);

        Some(Prepared {
            bounds: logical(bounds, scale)?,
            bytes: to_bytes(&floats),
            texture: None,
            mask: stroke.map(|stroke| stroke.mask),
            shader: Shader::Vector,
        })
    }

    /// A single pie-wedge clip, resolved to its angle and radius in clip-local space.
    struct Wedge {
        a0: f64,
        sweep: f64,
        radius: f64,
    }

    /// One packed clip: no clip, or a wedge plus the inverse of its device transform.
    struct PackedClip {
        active: bool,
        wedge: Wedge,
        inverse: [f32; 6],
    }

    impl PackedClip {
        fn push(&self, out: &mut Vec<f32>) {
            push_f32(out, if self.active { 1.0 } else { 0.0 });
            push_f32(out, self.wedge.a0);
            push_f32(out, self.wedge.sweep);
            push_f32(out, self.wedge.radius);
            for value in self.inverse {
                out.push(value);
            }
        }
    }

    fn pack_clip(clip: &[GlyphClip], origin: [f64; 2]) -> Option<PackedClip> {
        let none = PackedClip {
            active: false,
            wedge: Wedge {
                a0: 0.0,
                sweep: 0.0,
                radius: 0.0,
            },
            inverse: [0.0; 6],
        };
        let [clip] = clip else {
            return if clip.is_empty() { Some(none) } else { None };
        };
        // Both fill rules classify a simple pie slice the same way.
        let _ = clip.rule;
        let wedge = read_wedge(clip)?;
        let transform = clip.transform;
        let device = [
            transform[0],
            transform[1],
            transform[2],
            transform[3],
            transform[4] + origin[0],
            transform[5] + origin[1],
        ];
        let inverse = inverse(device)?;
        Some(PackedClip {
            active: true,
            wedge,
            inverse: inverse.map(|value| value as f32),
        })
    }

    /// Read the progress clip: a triangle fan from the origin over an arc of one radius,
    /// closed. Returns the start angle, swept angle and radius.
    fn read_wedge(clip: &GlyphClip) -> Option<Wedge> {
        let path = &clip.path;
        let GlyphPathCommand::Move(start) = *path.first()? else {
            return None;
        };
        if start[0].abs() > 1e-4 || start[1].abs() > 1e-4 {
            return None;
        }
        if !matches!(path.last(), Some(GlyphPathCommand::Close)) {
            return None;
        }
        let mut first: Option<[f32; 2]> = None;
        let mut last = [0.0f32; 2];
        let mut radius = 0.0f32;
        for command in &path[1..path.len() - 1] {
            let GlyphPathCommand::Line(point) = *command else {
                return None;
            };
            let r = point[0].hypot(point[1]);
            match first {
                None => {
                    first = Some(point);
                    radius = r;
                }
                Some(_) => {
                    if (r - radius).abs() > 1e-3 {
                        return None;
                    }
                }
            }
            last = point;
        }
        let first = first?;
        if radius <= 1e-3 {
            return None;
        }
        let a0 = f64::from(first[1]).atan2(f64::from(first[0]));
        let a1 = f64::from(last[1]).atan2(f64::from(last[0]));
        let sweep = (a1 - a0).rem_euclid(std::f64::consts::TAU);
        Some(Wedge {
            a0,
            sweep,
            radius: f64::from(radius),
        })
    }

    /// Flatten every path command into straight segments in glyph-local space.
    fn flatten(path: &[GlyphPathCommand]) -> Option<Vec<([f32; 2], [f32; 2])>> {
        const QUAD_STEPS: usize = 8;
        const CUBIC_STEPS: usize = 12;
        let mut segments = Vec::new();
        let mut current: Option<[f32; 2]> = None;
        let mut start = [0.0f32; 2];
        for command in path {
            match *command {
                GlyphPathCommand::Move(point) => {
                    current = Some(point);
                    start = point;
                }
                GlyphPathCommand::Line(point) => {
                    let from = current?;
                    segments.push((from, point));
                    current = Some(point);
                }
                GlyphPathCommand::Quad(control, end) => {
                    let from = current?;
                    let mut last = from;
                    for step in 1..=QUAD_STEPS {
                        let t = step as f32 / QUAD_STEPS as f32;
                        let point = quadratic(from, control, end, t);
                        segments.push((last, point));
                        last = point;
                    }
                    current = Some(end);
                }
                GlyphPathCommand::Cubic(a, b, end) => {
                    let from = current?;
                    let mut last = from;
                    for step in 1..=CUBIC_STEPS {
                        let t = step as f32 / CUBIC_STEPS as f32;
                        let point = cubic(from, a, b, end, t);
                        segments.push((last, point));
                        last = point;
                    }
                    current = Some(end);
                }
                GlyphPathCommand::Close => {
                    let from = current?;
                    if from != start {
                        segments.push((from, start));
                    }
                    current = Some(start);
                }
            }
            if segments.len() > MAX_SEGMENTS {
                return None;
            }
        }
        (!segments.is_empty()).then_some(segments)
    }

    fn quadratic(from: [f32; 2], control: [f32; 2], end: [f32; 2], t: f32) -> [f32; 2] {
        let u = 1.0 - t;
        [
            u * u * from[0] + 2.0 * u * t * control[0] + t * t * end[0],
            u * u * from[1] + 2.0 * u * t * control[1] + t * t * end[1],
        ]
    }

    fn cubic(from: [f32; 2], a: [f32; 2], b: [f32; 2], end: [f32; 2], t: f32) -> [f32; 2] {
        let u = 1.0 - t;
        let (u2, t2) = (u * u, t * t);
        [
            u2 * u * from[0] + 3.0 * u2 * t * a[0] + 3.0 * u * t2 * b[0] + t2 * t * end[0],
            u2 * u * from[1] + 3.0 * u2 * t * a[1] + 3.0 * u * t2 * b[1] + t2 * t * end[1],
        ]
    }

    /// One packed ink: solid, or a gradient with up to [`MAX_STOPS`] stops.
    struct PackedInk {
        kind: f32,
        solid: [f32; 4],
        params: [f32; 6],
        stops: Vec<(f32, [f32; 4])>,
    }

    impl PackedInk {
        fn push(&self, out: &mut Vec<f32>) {
            push_f32(out, self.kind);
            for value in self.solid {
                out.push(value);
            }
            for value in self.params {
                out.push(value);
            }
            push_f32(out, self.stops.len() as f32);
            for (t, color) in &self.stops {
                push_f32(out, f64::from(*t));
                for channel in color {
                    out.push(*channel);
                }
            }
        }
    }

    fn pack_ink(ink: &GlyphInk) -> Option<PackedInk> {
        let mut packed = PackedInk {
            kind: 0.0,
            solid: [0.0; 4],
            params: [0.0; 6],
            stops: Vec::new(),
        };
        match ink {
            GlyphInk::Solid(color) => {
                packed.solid = [color.r, color.g, color.b, color.a];
            }
            GlyphInk::LinearGradient {
                x0,
                y0,
                x1,
                y1,
                stops,
            } => {
                packed.kind = 1.0;
                packed.params = [*x0 as f32, *y0 as f32, 0.0, *x1 as f32, *y1 as f32, 0.0];
                packed.stops = pack_stops(stops)?;
            }
            GlyphInk::RadialGradient {
                x0,
                y0,
                r0,
                x1,
                y1,
                r1,
                stops,
            } => {
                packed.kind = 2.0;
                packed.params = [
                    *x0 as f32, *y0 as f32, *r0 as f32, *x1 as f32, *y1 as f32, *r1 as f32,
                ];
                packed.stops = pack_stops(stops)?;
            }
        }
        Some(packed)
    }

    fn pack_stops(stops: &[(f32, bot_avatar::canvas::RgbaColor)]) -> Option<Vec<(f32, [f32; 4])>> {
        if stops.is_empty() || stops.len() > MAX_STOPS {
            return None;
        }
        Some(
            stops
                .iter()
                .map(|(t, color)| (*t, [color.r, color.g, color.b, color.a]))
                .collect(),
        )
    }

    // -----------------------------------------------------------------------------------
    // Affine and bounds helpers
    // -----------------------------------------------------------------------------------

    /// The inverse of `[a, b, c, d, e, f]`, or `None` when it is singular.
    fn inverse(m: [f64; 6]) -> Option<[f64; 6]> {
        let det = m[0] * m[3] - m[1] * m[2];
        if det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        Some([
            m[3] * inv,
            -m[1] * inv,
            -m[2] * inv,
            m[0] * inv,
            (m[2] * m[5] - m[3] * m[4]) * inv,
            (m[1] * m[4] - m[0] * m[5]) * inv,
        ])
    }

    /// Device pixels per glyph unit, for a uniform-scale transform.
    fn scale_of(m: [f64; 6]) -> f64 {
        (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
    }

    /// An AABB expanded by `pad` and clipped to the avatar canvas, or `None` when empty.
    fn clipped_bounds(
        min: [f64; 2],
        max: [f64; 2],
        pad: f64,
        picture: [f64; 4],
    ) -> Option<[f64; 4]> {
        let x0 = (min[0] - pad).max(picture[0]);
        let y0 = (min[1] - pad).max(picture[1]);
        let x1 = (max[0] + pad).min(picture[2]);
        let y1 = (max[1] + pad).min(picture[3]);
        (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
    }

    /// A device-pixel AABB as a logical painting box.
    fn logical(device: [f64; 4], scale: f64) -> Option<Bounds<Pixels>> {
        let [x0, y0, x1, y1] = device;
        (x1 > x0 && y1 > y0).then(|| {
            Bounds::new(
                point(px((x0 / scale) as f32), px((y0 / scale) as f32)),
                size(
                    px(((x1 - x0) / scale) as f32),
                    px(((y1 - y0) / scale) as f32),
                ),
            )
        })
    }

    fn push_f32(out: &mut Vec<f32>, value: impl Into<f64>) {
        out.push(value.into() as f32);
    }

    fn push_affine(out: &mut Vec<f32>, m: [f64; 6]) {
        for value in m {
            out.push(value as f32);
        }
    }

    fn to_bytes(floats: &[f32]) -> Vec<u8> {
        floats
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect()
    }

    // -----------------------------------------------------------------------------------
    // Per-window piece textures
    // -----------------------------------------------------------------------------------

    /// How long a piece texture stays after its last use.
    const TEXTURE_TTL: Duration = Duration::from_secs(3);

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    enum TextureKind {
        Piece,
        Mask,
    }

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    struct TextureKey {
        image_id: u64,
        generation: u64,
        kind: TextureKind,
    }

    struct TextureEntry<Id> {
        id: Id,
        last_used: Instant,
    }

    /// Renderer-owned piece textures for one window, keyed by `(image id, generation)`. Same
    /// lifetime as the card stacks' cache in [`crate::bots_gpu`].
    struct TextureCache<Id> {
        entries: HashMap<TextureKey, TextureEntry<Id>>,
    }

    impl<Id> Default for TextureCache<Id> {
        fn default() -> Self {
            Self {
                entries: HashMap::new(),
            }
        }
    }

    impl<Id: Copy> TextureCache<Id> {
        fn acquire(
            &mut self,
            key: TextureKey,
            width: u32,
            height: u32,
            pixels: &[u8],
            now: Instant,
            upload: impl FnOnce(u32, u32, &[u8]) -> Id,
        ) -> Id {
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.last_used = now;
                return entry.id;
            }
            let id = upload(width, height, pixels);
            self.entries
                .insert(key, TextureEntry { id, last_used: now });
            id
        }

        fn sweep(&mut self, now: Instant, ttl: Duration, mut drop: impl FnMut(Id)) {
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

    thread_local! {
        /// One cache per window id, on the paint thread that owns its renderer.
        static WINDOW_TEXTURES: RefCell<HashMap<u64, TextureCache<CustomTextureId>>> =
            RefCell::new(HashMap::new());
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use bot_avatar::types::{BotAvatarState, BotAvatarType};

        fn floats(bytes: &[u8]) -> Vec<f32> {
            bytes
                .chunks_exact(4)
                .map(|word| f32::from_ne_bytes([word[0], word[1], word[2], word[3]]))
                .collect()
        }

        #[test]
        fn affine_inverse_round_trips() {
            let m = [2.0, 0.5, -0.25, 1.5, 12.0, -7.0];
            let inv = inverse(m).expect("invertible");
            let p = [3.0, -4.0];
            let forward = [
                m[0] * p[0] + m[2] * p[1] + m[4],
                m[1] * p[0] + m[3] * p[1] + m[5],
            ];
            let back = [
                inv[0] * forward[0] + inv[2] * forward[1] + inv[4],
                inv[1] * forward[0] + inv[3] * forward[1] + inv[5],
            ];
            assert!((back[0] - p[0]).abs() < 1e-9);
            assert!((back[1] - p[1]).abs() < 1e-9);
            assert!(inverse([1.0, 2.0, 2.0, 4.0, 0.0, 0.0]).is_none());
        }

        #[test]
        fn the_progress_wedge_is_read_from_its_fan() {
            let a0 = -std::f64::consts::FRAC_PI_2;
            let mut path = vec![GlyphPathCommand::Move([0.0, 0.0])];
            let steps = 12;
            let sweep = std::f64::consts::TAU * 0.4;
            for step in 0..=steps {
                let angle = a0 + sweep * f64::from(step) / f64::from(steps);
                path.push(GlyphPathCommand::Line([
                    (40.0 * angle.cos()) as f32,
                    (40.0 * angle.sin()) as f32,
                ]));
            }
            path.push(GlyphPathCommand::Close);
            let clip = GlyphClip {
                path,
                transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                rule: bot_avatar::GlyphFillRule::Winding,
            };
            let wedge = read_wedge(&clip).expect("wedge");
            assert!((wedge.a0 - a0).abs() < 1e-9);
            assert!((wedge.sweep - sweep).abs() < 1e-4);
            assert!((wedge.radius - 40.0).abs() < 1e-4);
            // A path that is not a constant-radius fan is not a wedge.
            let mut open = clip.clone();
            open.path[2] = GlyphPathCommand::Line([10.0, 10.0]);
            assert!(read_wedge(&open).is_none());
        }

        fn progress_avatar() -> Avatar {
            let mut avatar =
                Avatar::new(BotAvatarType::CLASSIC[0], BotAvatarState::Progress, 40, 2.0);
            avatar.render(1.4);
            avatar
        }

        #[test]
        fn the_progress_glyph_prepares_for_both_programs() {
            let avatar = progress_avatar();
            let pass = avatar.glyph_pass().expect("glyph");
            let picture = [0.0, 0.0, 120.0, 120.0];
            let prepared = prepare(pass, &avatar, [0.0, 0.0], picture, 2.0).expect("prepared");
            assert_eq!(prepared.len(), pass.ops.len());
            assert!(prepared.iter().any(|op| op.shader == Shader::Vector));
            let image = prepared
                .iter()
                .find(|op| op.shader == Shader::Image)
                .expect("image op");
            assert!(image.texture.is_some());
            let values = floats(&image.bytes);
            assert_eq!(values.len(), IMAGE_FLOATS);
            // The ring's rect is in glyph units; its clip is active.
            assert_eq!(values[6..10], [-30.0, -31.25, 60.0, 62.5]);
            assert_eq!(values[15], 1.0);
            assert!((values[16] + std::f32::consts::FRAC_PI_2).abs() < 1e-4);
            assert!((values[18] - 40.0).abs() < 1e-4);
        }

        #[test]
        fn a_one_to_one_piece_samples_nearest() {
            // 26 texture pixels over a 46.43-unit rect at inverse scale 1.7857 is exactly
            // one device pixel per texel: tiny-skia snaps this piece instead of blending it.
            let inverse = [
                1.7857142857142856,
                0.0,
                0.0,
                1.7857142857142856,
                -75.0,
                -59.0,
            ];
            let rect = [
                -23.21428571428571,
                -6.428571428571431,
                46.42857142857142,
                14.285714285714285,
            ];
            assert!(nearest_image_sampling(
                inverse,
                rect,
                [26, 8],
                GlyphSampling::Bilinear
            ));
            // A different scale keeps the pass' bilinear filter.
            assert!(!nearest_image_sampling(
                inverse,
                [-10.0, -10.0, 20.0, 20.0],
                [26, 8],
                GlyphSampling::Bilinear
            ));
            // A skew is not a translate either.
            assert!(!nearest_image_sampling(
                [1.0, 0.0, 0.25, 1.0, 0.0, 0.0],
                [-10.0, -10.0, 20.0, 20.0],
                [20, 20],
                GlyphSampling::Bilinear
            ));
        }

        #[test]
        fn a_stroke_instance_carries_its_segments() {
            let mut avatar = Avatar::new(
                BotAvatarType::CLASSIC[0],
                BotAvatarState::Searching,
                40,
                2.0,
            );
            avatar.render(1.4);
            let pass = avatar.glyph_pass().expect("glyph");
            let picture = [0.0, 0.0, 120.0, 120.0];
            let prepared = prepare(pass, &avatar, [0.0, 0.0], picture, 2.0).expect("prepared");
            let vector = prepared
                .iter()
                .find(|op| op.shader == Shader::Vector)
                .expect("stroke");
            let values = floats(&vector.bytes);
            assert_eq!(values.len(), VECTOR_FLOATS);
            assert_eq!(values[0], 2.0);
            let count = values[52] as usize;
            assert_eq!(count, 48);
            assert_eq!(values[20], 0.0, "solid ink");
            assert!(values[9] > 0.0, "half width");
            assert_eq!(values[VECTOR_HEADER_FLOATS + count * SEGMENT_FLOATS], 0.0);
            assert_eq!(values[54], 1.0, "coverage mask");
            let mask = vector.mask.as_ref().expect("stroke mask");
            assert!(mask.width > 0 && mask.height > 0);
            assert_eq!(
                mask.data.len(),
                mask.width as usize * mask.height as usize * 4
            );
            assert!(
                mask.data.chunks_exact(4).any(|pixel| pixel[3] > 0),
                "the mask covers the stroke"
            );
        }

        #[test]
        fn pieces_are_uploaded_once_per_generation() {
            let mut cache: TextureCache<u64> = TextureCache::default();
            let now = Instant::now();
            let next = std::cell::Cell::new(0);
            let upload = |_: u32, _: u32, _: &[u8]| {
                next.set(next.get() + 1);
                next.get()
            };
            let key = TextureKey {
                image_id: 9,
                generation: 4,
                kind: TextureKind::Piece,
            };
            let first = cache.acquire(key, 2, 2, &[0; 16], now, upload);
            let again = cache.acquire(key, 2, 2, &[0; 16], now, upload);
            assert_eq!(first, again);
            assert_eq!(next.get(), 1);
            let rebuilt = cache.acquire(
                TextureKey {
                    image_id: 9,
                    generation: 5,
                    kind: TextureKind::Piece,
                },
                2,
                2,
                &[0; 16],
                now,
                upload,
            );
            assert_ne!(first, rebuilt);
            assert_eq!(cache.len(), 2);
            cache.sweep(now + TEXTURE_TTL, TEXTURE_TTL, |_| {});
            assert_eq!(cache.len(), 0);
        }
    }
}

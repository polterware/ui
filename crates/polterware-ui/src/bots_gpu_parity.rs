//! The hidden seam the offscreen GPU-vs-CPU parity check draws through (feature `gpu-bots`).
//!
//! [`crate::bots_gpu::paint_bot_gpu`] packs a frame's card stacks, face pass and glyph pass
//! into the instance bytes the custom shaders consume, and uploads their images into the
//! window's shared atlas. This module hands those exact bytes, atlas pages and device-pixel
//! boxes to `tests/bots_gpu_parity.rs`, which compiles the same MSL sources with the `metal`
//! crate and draws them into an offscreen texture. Nothing here is app API: it exists so the
//! check exercises the production packing and atlas packing instead of a copy.

use std::time::Instant;

use crate::bots::Avatar;
use crate::bots_gpu_atlas::{
    Atlas, AtlasKey, DATA_PAGE_SIDE, IMAGE_PAGE_SIDE, ImageKind, MemorySink,
};

/// One atlas page, packed by the production packer.
pub struct Page {
    pub side: u32,
    /// RGBA8 texels, `side * side * 4` bytes.
    pub pixels: Vec<u8>,
}

/// One card stack packed exactly as [`super::paint_bot_gpu`] packs it.
pub struct BodyDraw {
    /// The shader instance, with its card and slice origins already patched.
    pub bytes: Vec<u8>,
    /// The image atlas page the card lives in.
    pub page: usize,
    /// The data atlas page the overflow row lives in, when the stack needs one.
    pub slice_page: Option<usize>,
}

/// Which glyph program draws an op.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GlyphShader {
    Image,
    Vector,
}

/// One glyph op packed for its program.
pub struct GlyphDraw {
    /// The shader instance, with its atlas origin already patched for image ops.
    pub bytes: Vec<u8>,
    /// The op's device-pixel quad: `x, y, width, height`.
    pub bounds: [f32; 4],
    /// The image atlas page a piece samples, for image ops.
    pub page: Option<usize>,
    pub shader: GlyphShader,
}

/// A whole avatar frame, with its atlas pages, in paint order.
pub struct Frame {
    pub image_pages: Vec<Page>,
    pub data_pages: Vec<Page>,
    pub body: Vec<BodyDraw>,
    /// The face pass' shader instance, or `None` when the face is hidden.
    pub face: Option<Vec<u8>>,
    pub glyph: Vec<GlyphDraw>,
}

fn pages(sink: MemorySink) -> Vec<Page> {
    sink.pages
        .into_iter()
        .map(|page| Page {
            side: page.side,
            pixels: page.pixels,
        })
        .collect()
}

/// Pack the avatar's body, face and glyph with the production instance packing and the
/// production atlas packer.
///
/// `side` is the device-pixel side of the offscreen picture; `scale` is the display scale the
/// avatar was built with. An avatar that is not on the card path, a visible glyph the shaders
/// cannot express, or an image larger than an atlas page is an error: the window would paint
/// the whole avatar as the CPU frame instead.
pub fn frame(avatar: &Avatar, side: u32, scale: f32) -> Result<Frame, String> {
    let Some(stacks) = avatar.card_stacks() else {
        return Err("avatar is not on the card path".into());
    };
    let mut images = Atlas::new(IMAGE_PAGE_SIDE);
    let mut data = Atlas::new(DATA_PAGE_SIDE);
    let mut image_sink = MemorySink::default();
    let mut data_sink = MemorySink::default();
    let now = Instant::now();
    let frame = 0;

    let mut body = Vec::new();
    for stack in stacks {
        let Some(packed) = super::pack(stack) else {
            continue;
        };
        let card = avatar
            .card_image(packed.image_id)
            .ok_or("card image is missing from the frame")?;
        let card_key = AtlasKey {
            image_id: packed.image_id,
            generation: packed.generation,
            kind: ImageKind::Card,
        };
        let (page, origin) = images
            .image(
                &mut image_sink,
                card_key,
                [packed.card_width, packed.card_height],
                card.data(),
                now,
                frame,
            )
            .ok_or("card image is larger than an atlas page")?;
        let slice = match packed.overflow.as_ref() {
            Some(bytes) => {
                let key = AtlasKey {
                    image_id: packed.image_id,
                    generation: packed.slice_generation,
                    kind: ImageKind::SliceRow,
                };
                Some(
                    data.image(
                        &mut data_sink,
                        key,
                        [packed.overflow_width, 1],
                        bytes,
                        now,
                        frame,
                    )
                    .ok_or("slice row is larger than the data atlas")?,
                )
            }
            None => None,
        };
        let mut packed = packed;
        packed.set_origins(origin, slice.map_or(0, |(_, origin)| origin[0]));
        body.push(BodyDraw {
            bytes: packed.bytes,
            page,
            slice_page: slice.map(|(page, _)| page),
        });
    }

    let face = match avatar.face_pass() {
        Some(pass) => Some(
            super::bots_gpu_face::pack(pass).ok_or("face pass does not fit one shader instance")?,
        ),
        None => None,
    };

    let mut glyph = Vec::new();
    if let Some(pass) = avatar.glyph_pass() {
        let prepared = crate::bots_gpu_glyph::prepare_ops(
            pass,
            avatar,
            [0.0, 0.0],
            [0.0, 0.0, f64::from(side), f64::from(side)],
            f64::from(scale),
        )
        .ok_or("glyph pass does not fit the custom shaders")?;
        for mut op in prepared {
            let page = match op.texture {
                Some((image_id, generation)) => {
                    let pixmap = avatar
                        .glyph_image(image_id)
                        .ok_or("glyph piece image is missing from the frame")?;
                    let key = AtlasKey {
                        image_id,
                        generation,
                        kind: ImageKind::GlyphPiece,
                    };
                    let (page, origin) = images
                        .image(
                            &mut image_sink,
                            key,
                            [pixmap.width(), pixmap.height()],
                            pixmap.data(),
                            now,
                            frame,
                        )
                        .ok_or("glyph piece is larger than an atlas page")?;
                    op.set_origin(origin);
                    Some(page)
                }
                None => None,
            };
            // The window stores device-pixel boxes; `Bounds::scale` does exactly this
            // multiplication (`item.bounds.scale(window.scale_factor())`).
            let bounds = op.bounds;
            glyph.push(GlyphDraw {
                bytes: op.bytes,
                bounds: [
                    f32::from(bounds.origin.x) * scale,
                    f32::from(bounds.origin.y) * scale,
                    f32::from(bounds.size.width) * scale,
                    f32::from(bounds.size.height) * scale,
                ],
                page,
                shader: match op.shader {
                    crate::bots_gpu_glyph::Shader::Image => GlyphShader::Image,
                    crate::bots_gpu_glyph::Shader::Vector => GlyphShader::Vector,
                },
            });
        }
    }

    Ok(Frame {
        image_pages: pages(image_sink),
        data_pages: pages(data_sink),
        body,
        face,
        glyph,
    })
}

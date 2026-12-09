//! The hidden seam the offscreen GPU-vs-CPU parity check draws through (feature `gpu-bots`).
//!
//! [`crate::bots_gpu::paint_bot_gpu`] packs a frame's card stacks, face pass and glyph pass
//! into the instance bytes the custom shaders consume. This module hands those exact bytes,
//! textures and device-pixel boxes to `tests/bots_gpu_parity.rs`, which compiles the same MSL
//! sources with the `metal` crate and draws them into an offscreen texture. Nothing here is
//! app API: it exists so the check exercises the production packing instead of a copy.

use crate::bots::Avatar;

/// One card stack packed exactly as [`super::paint_bot_gpu`] packs it.
pub struct BodyDraw {
    /// The shader instance.
    pub bytes: Vec<u8>,
    /// The card image to upload and bind at texture 0.
    pub image_id: u64,
    /// Card texture size.
    pub card_size: [u32; 2],
    /// Bitcast `f32` slices, when the stack exceeds the inline table.
    pub overflow: Option<Vec<u8>>,
    /// The overflow texture's width in RGBA texels.
    pub overflow_width: u32,
}

/// The body card stacks of the avatar's last frame, in paint order.
///
/// A stack without a prepared pass is skipped, as the paint path skips it. An avatar that is
/// not on the card path (above the size limit or before its first render) is an error: the
/// window would take the CPU frame for the whole avatar.
pub fn body_draws(avatar: &Avatar) -> Result<Vec<BodyDraw>, String> {
    let Some(stacks) = avatar.card_stacks() else {
        return Err("avatar is not on the card path".into());
    };
    Ok(stacks
        .filter_map(super::pack)
        .map(|packed| BodyDraw {
            bytes: packed.bytes,
            image_id: packed.image_id,
            card_size: [packed.card_width, packed.card_height],
            overflow: packed.overflow,
            overflow_width: packed.overflow_width,
        })
        .collect())
}

/// The face pass' shader instance, or `None` when the face is hidden.
pub fn face_instance(avatar: &Avatar) -> Result<Option<Vec<u8>>, String> {
    let Some(pass) = avatar.face_pass() else {
        return Ok(None);
    };
    super::bots_gpu_face::pack(pass)
        .map(Some)
        .ok_or_else(|| "face pass does not fit one shader instance".into())
}

/// Which glyph program draws an op.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GlyphShader {
    Image,
    Vector,
}

/// A CPU-rasterized stroke coverage mask, bound at texture 0 for vector ops.
pub struct GlyphMask {
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA; the alpha channel is the coverage.
    pub data: Vec<u8>,
}

/// One glyph op packed for its program.
pub struct GlyphDraw {
    /// The shader instance.
    pub bytes: Vec<u8>,
    /// The op's device-pixel quad: `x, y, width, height`.
    pub bounds: [f32; 4],
    /// Piece image to bind at texture 0, by `(id, generation)`, for image ops.
    pub texture: Option<(u64, u64)>,
    /// Stroke coverage to bind at texture 0 for masked vector ops.
    pub mask: Option<GlyphMask>,
    pub shader: GlyphShader,
}

/// The avatar's glyph ops packed for the shaders, in paint order.
///
/// `side` is the device-pixel side of the offscreen picture; `scale` is the display scale the
/// avatar was built with. A visible glyph the shaders cannot express is an error: the window
/// would paint the whole avatar as the CPU frame instead.
pub fn glyph_draws(avatar: &Avatar, side: u32, scale: f32) -> Result<Vec<GlyphDraw>, String> {
    let Some(pass) = avatar.glyph_pass() else {
        return Ok(Vec::new());
    };
    let prepared = crate::bots_gpu_glyph::prepare(
        pass,
        avatar,
        [0.0, 0.0],
        [0.0, 0.0, f64::from(side), f64::from(side)],
        f64::from(scale),
    )
    .ok_or_else(|| "glyph pass does not fit the custom shaders".to_string())?;
    Ok(prepared
        .into_iter()
        .map(|op| {
            // The window stores device-pixel boxes; `Bounds::scale` does exactly this
            // multiplication (`item.bounds.scale(window.scale_factor())`).
            let bounds = op.bounds;
            GlyphDraw {
                bytes: op.bytes,
                bounds: [
                    f32::from(bounds.origin.x) * scale,
                    f32::from(bounds.origin.y) * scale,
                    f32::from(bounds.size.width) * scale,
                    f32::from(bounds.size.height) * scale,
                ],
                texture: op.texture,
                mask: op.mask.map(|mask| GlyphMask {
                    width: mask.width,
                    height: mask.height,
                    data: mask.data,
                }),
                shader: match op.shader {
                    crate::bots_gpu_glyph::Shader::Image => GlyphShader::Image,
                    crate::bots_gpu_glyph::Shader::Vector => GlyphShader::Vector,
                },
            }
        })
        .collect())
}

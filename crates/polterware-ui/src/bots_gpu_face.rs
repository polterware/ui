//! A bot's face on the GPU (feature `gpu-bots`).
//!
//! [`Avatar::face_pass`] hands out the body clip and the face paints in device pixels. This
//! module flattens those paths into line segments, packs them into one custom-shader instance
//! per face ([`prepare_face`], once per 30fps slot), and [`paint_face_prepared`] draws it with
//! `bots_gpu_face.metal`. The fragment computes the clip coverage and the mouth fill from the
//! winding number and the distance to the nearest segment, and the eye stroke coverage from the
//! distance to its quadratic segments, which is the same shape bot-avatar's round-capped
//! polyline covers.
//!
//! Look: the same face pass `draw_face_pass` replays into a pixmap, over the same body
//! silhouette. Behavior: gpui's custom-shader primitive, scissored by the renderer to the
//! content mask; the shader is only responsible for the body clip and its own antialiasing.
//! The caller paints it inside the avatar's layout layer, so every bot's face shares one draw
//! order and the renderer submits them in one instanced draw.

use gpui::{Bounds, Pixels, Window};

use crate::bots::Avatar;

/// The registered shader, once [`init`] has run.
#[cfg(feature = "gpu-bots")]
static SHADER: std::sync::OnceLock<gpui::ShaderId> = std::sync::OnceLock::new();

/// Register the face shader once per process, before the first paint (called by
/// [`crate::bots_gpu::init`]).
#[cfg(feature = "gpu-bots")]
pub fn init(cx: &mut gpui::App) {
    use gpui::ShaderDesc;

    SHADER.get_or_init(|| {
        cx.register_shader(ShaderDesc {
            name: "polterware-bot-face".into(),
            source: include_str!("bots_gpu_face.metal").into(),
            vertex_function: "face_vertex".into(),
            fragment_function: "face_fragment".into(),
            instance_size: INSTANCE_SIZE,
        })
    });
}

/// Nothing to register without the feature.
#[cfg(not(feature = "gpu-bots"))]
pub fn init(_cx: &mut gpui::App) {}

/// A face pass packed for the shader, or why it paints nothing.
#[cfg(feature = "gpu-bots")]
pub(crate) enum FacePrep {
    /// The face is hidden this frame.
    Hidden,
    /// One shader instance carrying the clip, mouth, and eye paints.
    Bytes(Vec<u8>),
    /// The pass does not fit one instance; the caller paints the CPU frame instead.
    Unsupported,
}

/// Pack `avatar`'s face pass, flattening its paths. Called once per 30fps slot, so the
/// recursive flattening and instance buffer are not rebuilt on every paint.
#[cfg(feature = "gpu-bots")]
pub(crate) fn prepare_face(avatar: &Avatar) -> FacePrep {
    match avatar.face_pass() {
        None => FacePrep::Hidden,
        Some(pass) => match pack(pass) {
            Some(bytes) => FacePrep::Bytes(bytes),
            None => FacePrep::Unsupported,
        },
    }
}

/// Paint a prepared face in `quad`, the face square the body was drawn in.
///
/// Returns false when the window has no custom shaders or when the pass did not fit; a hidden
/// face is a successful no-op, as before.
#[cfg(feature = "gpu-bots")]
pub(crate) fn paint_face_prepared(
    window: &mut Window,
    quad: Bounds<Pixels>,
    prep: &FacePrep,
) -> bool {
    let FacePrep::Bytes(bytes) = prep else {
        return matches!(prep, FacePrep::Hidden);
    };
    if !window.supports_custom_shaders() {
        return false;
    }
    let Some(shader) = SHADER.get().copied() else {
        return false;
    };
    window.paint_shader(quad, shader, bytes, &[]);
    true
}

// ---------------------------------------------------------------------------------------
// Instance layout
// ---------------------------------------------------------------------------------------

/// Eye strokes per quadratic. bot-avatar's `EYE_STEPS` is 8, and its eye path is a
/// round-capped polyline with those steps; flattening the `points` quadratic the same way
/// reproduces the CPU stroke.
#[cfg(feature = "gpu-bots")]
const EYE_SEGMENTS: usize = 8;
/// Floats before the clip table: clip count, mouth count, eye count, reserved, mouth ink
/// `r, g, b, alpha`.
#[cfg(feature = "gpu-bots")]
const HEADER_FLOATS: usize = 8;
/// Clip segments carried inline. A body outline is at most a few hundred flattened steps at
/// the card-path size limit.
#[cfg(feature = "gpu-bots")]
const MAX_CLIP_SEGMENTS: usize = 1024;
/// Mouth segments carried inline. The mouth is four cubics.
#[cfg(feature = "gpu-bots")]
const MAX_MOUTH_SEGMENTS: usize = 48;
/// Eye paints carried inline. Two eyes, each with at most two strokes for a cross.
#[cfg(feature = "gpu-bots")]
const MAX_EYE_PAINTS: usize = 4;
/// Per-eye floats: transform `a, b, c, d, e, f`, width, alpha, ink `r, g, b`, padding.
#[cfg(feature = "gpu-bots")]
const EYE_HEADER_FLOATS: usize = 12;
/// One eye paint: its header and its quadratic's segments.
#[cfg(feature = "gpu-bots")]
const EYE_STRIDE: usize = EYE_HEADER_FLOATS + EYE_SEGMENTS * 4;
/// First clip segment, in floats.
#[cfg(feature = "gpu-bots")]
const CLIP_START: usize = HEADER_FLOATS;
/// First mouth segment, in floats.
#[cfg(feature = "gpu-bots")]
const MOUTH_START: usize = CLIP_START + MAX_CLIP_SEGMENTS * 4;
/// First eye paint, in floats.
#[cfg(feature = "gpu-bots")]
const EYES_START: usize = MOUTH_START + MAX_MOUTH_SEGMENTS * 4;
/// One instance, in floats.
#[cfg(feature = "gpu-bots")]
const INSTANCE_FLOATS: usize = EYES_START + MAX_EYE_PAINTS * EYE_STRIDE;
/// One instance, in bytes (native-endian `f32`s, as gpui copies them).
#[cfg(feature = "gpu-bots")]
const INSTANCE_SIZE: usize = INSTANCE_FLOATS * 4;

/// Pack a face pass into the shader's instance bytes.
///
/// Instance layout (floats, native-endian):
///
/// | index | value |
/// |---|---|
/// | 0 | clip segment count |
/// | 1 | mouth segment count |
/// | 2 | eye paint count |
/// | 3 | reserved |
/// | 4..8 | mouth ink `r, g, b, alpha` |
/// | 8 + 4i .. | clip segment `i`: `x0, y0, x1, y1`, device pixels |
/// | 4104 + 4i .. | mouth segment `i`: `x0, y0, x1, y1`, device pixels |
/// | 4296 + 44i .. | eye paint `i` |
///
/// Every eye paint is `a, b, c, d, e, f, width, alpha, r, g, b, 0` then eight local-space
/// segments. The transform takes the local segment space to device pixels, so the distance
/// test runs where the CPU stroker runs it.
#[cfg(feature = "gpu-bots")]
pub(crate) fn pack(pass: &bot_avatar::FacePass) -> Option<Vec<u8>> {
    use bot_avatar::FacePaint;

    let clip = flatten_fill(&pass.clip, None, MAX_CLIP_SEGMENTS)?;
    if clip.is_empty() {
        return None;
    }
    let mut floats = vec![0.0f32; INSTANCE_FLOATS];
    floats[0] = clip.len() as f32;
    for (index, segment) in clip.iter().enumerate() {
        let base = CLIP_START + index * 4;
        floats[base..base + 4].copy_from_slice(segment);
    }

    let mut eye_index = 0;
    for paint in &pass.paints {
        match paint {
            FacePaint::Eye {
                points,
                transform,
                width,
                ink,
                alpha,
                ..
            } => {
                if eye_index >= MAX_EYE_PAINTS {
                    continue;
                }
                let base = EYES_START + eye_index * EYE_STRIDE;
                floats[base..base + 6].copy_from_slice(&transform.map(|value| value as f32));
                floats[base + 6] = *width as f32;
                floats[base + 7] = *alpha as f32;
                floats[base + 8] = ink.r;
                floats[base + 9] = ink.g;
                floats[base + 10] = ink.b;
                let segments = eye_segments(*points);
                for (index, segment) in segments.iter().enumerate() {
                    let at = base + EYE_HEADER_FLOATS + index * 4;
                    floats[at..at + 4].copy_from_slice(segment);
                }
                eye_index += 1;
            }
            FacePaint::Mouth {
                path,
                transform,
                ink,
                alpha,
            } => {
                if floats[1] > 0.0 {
                    continue;
                }
                let mouth = flatten_fill(path, Some(*transform), MAX_MOUTH_SEGMENTS)?;
                floats[1] = mouth.len() as f32;
                floats[4] = ink.r;
                floats[5] = ink.g;
                floats[6] = ink.b;
                floats[7] = *alpha as f32;
                for (index, segment) in mouth.iter().enumerate() {
                    let base = MOUTH_START + index * 4;
                    floats[base..base + 4].copy_from_slice(segment);
                }
            }
        }
    }
    floats[2] = eye_index as f32;

    Some(
        floats
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect(),
    )
}

/// The eight uniform steps bot-avatar's `build_eye_path` takes over the eye quadratic.
#[cfg(feature = "gpu-bots")]
fn eye_segments(points: [[f32; 2]; 3]) -> [[f32; 4]; EYE_SEGMENTS] {
    let [start, control, end] = points;
    let mut out = [[0.0; 4]; EYE_SEGMENTS];
    let mut previous = start;
    for (index, segment) in out.iter_mut().enumerate() {
        let t = (index + 1) as f32 / EYE_SEGMENTS as f32;
        let mt = 1.0 - t;
        let next = [
            mt * mt * start[0] + 2.0 * mt * t * control[0] + t * t * end[0],
            mt * mt * start[1] + 2.0 * mt * t * control[1] + t * t * end[1],
        ];
        *segment = [previous[0], previous[1], next[0], next[1]];
        previous = next;
    }
    out
}

/// Flatten a fill path to line segments, coarsening until it fits `max`.
#[cfg(feature = "gpu-bots")]
fn flatten_fill(
    path: &bot_avatar::FacePath,
    transform: Option<[f64; 6]>,
    max: usize,
) -> Option<Vec<[f32; 4]>> {
    let mut tolerance = 0.18f64;
    loop {
        let segments = flatten_at(path, transform, tolerance);
        if segments.len() <= max {
            return Some(segments);
        }
        if tolerance >= 16.0 {
            return None;
        }
        tolerance *= 2.0;
    }
}

#[cfg(feature = "gpu-bots")]
fn flatten_at(
    path: &bot_avatar::FacePath,
    transform: Option<[f64; 6]>,
    tolerance: f64,
) -> Vec<[f32; 4]> {
    use bot_avatar::FacePathCommand;

    let map = |point: [f32; 2]| -> [f64; 2] {
        let [x, y] = [point[0] as f64, point[1] as f64];
        match transform {
            Some([a, b, c, d, e, f]) => [a * x + c * y + e, b * x + d * y + f],
            None => [x, y],
        }
    };
    let mut out = Vec::new();
    let mut start: Option<[f64; 2]> = None;
    let mut current: Option<[f64; 2]> = None;
    let push = |a: [f64; 2], b: [f64; 2], out: &mut Vec<[f32; 4]>| {
        if (a[0] - b[0]).abs() > 1e-6 || (a[1] - b[1]).abs() > 1e-6 {
            out.push([a[0] as f32, a[1] as f32, b[0] as f32, b[1] as f32]);
        }
    };

    for command in path {
        match *command {
            FacePathCommand::Move(point) => {
                if let (Some(from), Some(to)) = (current, start) {
                    push(from, to, &mut out);
                }
                let point = map(point);
                start = Some(point);
                current = Some(point);
            }
            FacePathCommand::Line(point) => {
                let point = map(point);
                if let Some(from) = current {
                    push(from, point, &mut out);
                }
                current = Some(point);
            }
            FacePathCommand::Quad(control, point) => {
                let point = map(point);
                if let Some(from) = current {
                    flatten_quad(from, map(control), point, tolerance, 0, &mut out);
                }
                current = Some(point);
            }
            FacePathCommand::Cubic(control_a, control_b, point) => {
                let point = map(point);
                if let Some(from) = current {
                    flatten_cubic(
                        from,
                        map(control_a),
                        map(control_b),
                        point,
                        tolerance,
                        0,
                        &mut out,
                    );
                }
                current = Some(point);
            }
            FacePathCommand::Close => {
                if let (Some(from), Some(to)) = (current, start) {
                    push(from, to, &mut out);
                }
                current = start;
            }
        }
    }
    if let (Some(from), Some(to)) = (current, start) {
        push(from, to, &mut out);
    }
    out
}

#[cfg(feature = "gpu-bots")]
fn flatten_quad(
    from: [f64; 2],
    control: [f64; 2],
    to: [f64; 2],
    tolerance: f64,
    depth: u8,
    out: &mut Vec<[f32; 4]>,
) {
    if depth >= 10 || distance_to_line(control, from, to) <= tolerance {
        if (from[0] - to[0]).abs() > 1e-6 || (from[1] - to[1]).abs() > 1e-6 {
            out.push([from[0] as f32, from[1] as f32, to[0] as f32, to[1] as f32]);
        }
        return;
    }
    let a = midpoint(from, control);
    let b = midpoint(control, to);
    let middle = midpoint(a, b);
    flatten_quad(from, a, middle, tolerance, depth + 1, out);
    flatten_quad(middle, b, to, tolerance, depth + 1, out);
}

#[cfg(feature = "gpu-bots")]
fn flatten_cubic(
    from: [f64; 2],
    control_a: [f64; 2],
    control_b: [f64; 2],
    to: [f64; 2],
    tolerance: f64,
    depth: u8,
    out: &mut Vec<[f32; 4]>,
) {
    let flat = distance_to_line(control_a, from, to).max(distance_to_line(control_b, from, to));
    if depth >= 10 || flat <= tolerance {
        if (from[0] - to[0]).abs() > 1e-6 || (from[1] - to[1]).abs() > 1e-6 {
            out.push([from[0] as f32, from[1] as f32, to[0] as f32, to[1] as f32]);
        }
        return;
    }
    let a = midpoint(from, control_a);
    let b = midpoint(control_a, control_b);
    let c = midpoint(control_b, to);
    let d = midpoint(a, b);
    let e = midpoint(b, c);
    let middle = midpoint(d, e);
    flatten_cubic(from, a, d, middle, tolerance, depth + 1, out);
    flatten_cubic(middle, e, c, to, tolerance, depth + 1, out);
}

#[cfg(feature = "gpu-bots")]
fn midpoint(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

#[cfg(feature = "gpu-bots")]
fn distance_to_line(point: [f64; 2], from: [f64; 2], to: [f64; 2]) -> f64 {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1e-9 {
        return ((point[0] - from[0]).powi(2) + (point[1] - from[1]).powi(2)).sqrt();
    }
    ((point[0] - from[0]) * dy - (point[1] - from[1]) * dx).abs() / length
}

#[cfg(all(test, feature = "gpu-bots"))]
mod tests {
    use super::*;
    use crate::bots::{BotAvatarState, BotAvatarType, Expression, Look};

    fn rendered(kind: BotAvatarType, expression: Option<Expression>, look: Option<Look>) -> Avatar {
        let mut avatar = Avatar::new(kind, BotAvatarState::Default, 40, 2.0);
        if let Some(expression) = expression {
            avatar.set_expression(Some(expression), false);
        }
        if let Some(look) = look {
            avatar.look(look);
        }
        avatar.render(0.6);
        avatar
    }

    fn floats(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(4)
            .map(|word| f32::from_ne_bytes([word[0], word[1], word[2], word[3]]))
            .collect()
    }

    #[gpui::test]
    fn a_face_instance_carries_the_clip_and_the_paints(cx: &mut gpui::TestAppContext) {
        let _ = cx;
        let avatar = rendered(BotAvatarType::Clover, None, None);
        let pass = avatar.face_pass().expect("face pass");
        let bytes = pack(pass).expect("packed");
        assert_eq!(bytes.len(), INSTANCE_SIZE);
        let values = floats(&bytes);
        let clip = values[0] as usize;
        assert!(clip > 0 && clip <= MAX_CLIP_SEGMENTS);
        assert_eq!(values[2], 2.0);
        assert!(values[1] as usize <= MAX_MOUTH_SEGMENTS);
        // The first eye's width is the open-eye stroke, and its first segment starts at the
        // left end of the quadratic.
        let eye = EYES_START;
        assert!(values[eye + 6] > 1.0);
        assert!(values[eye + 7] > 0.0);
        assert_eq!(values[eye + 11], 0.0);

        // The mascot's sad face has the mouth, which the preset bodies do not.
        let mut mascot = Avatar::mascot(bot_avatar::MascotMood::Sad, 40, 2.0);
        mascot.render(0.6);
        let pass = mascot.face_pass().expect("mascot face pass");
        let values = floats(&pack(pass).expect("packed"));
        assert!(values[1] as usize > 0 && values[1] as usize <= MAX_MOUTH_SEGMENTS);
        assert!(values[7] > 0.0);
    }

    #[gpui::test]
    fn every_expression_and_look_fits(cx: &mut gpui::TestAppContext) {
        let _ = cx;
        for expression in [
            Expression::Wink,
            Expression::Happy,
            Expression::Sad,
            Expression::Dizzy,
        ] {
            let avatar = rendered(BotAvatarType::Clover, Some(expression), None);
            let pass = avatar.face_pass().expect("face pass");
            assert!(pack(pass).is_some(), "{expression:?}");
        }
        for look in [Look::Left, Look::Right, Look::Up, Look::Down] {
            let avatar = rendered(BotAvatarType::Clover, None, Some(look));
            let pass = avatar.face_pass().expect("face pass");
            assert!(pack(pass).is_some(), "{look:?}");
        }
    }

    #[gpui::test]
    fn every_body_fits(cx: &mut gpui::TestAppContext) {
        let _ = cx;
        for kind in BotAvatarType::ALL {
            let avatar = rendered(kind, None, None);
            let Some(pass) = avatar.face_pass() else {
                continue;
            };
            assert!(pack(pass).is_some(), "{kind:?}");
        }
    }

    #[gpui::test]
    fn flattening_closes_each_subpath(cx: &mut gpui::TestAppContext) {
        use bot_avatar::FacePathCommand;
        let _ = cx;
        let path = vec![
            FacePathCommand::Move([0.0, 0.0]),
            FacePathCommand::Line([10.0, 0.0]),
            FacePathCommand::Line([10.0, 10.0]),
            FacePathCommand::Close,
        ];
        let segments = flatten_fill(&path, None, MAX_CLIP_SEGMENTS).expect("flattened");
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[2], [10.0, 10.0, 0.0, 0.0]);
    }
}

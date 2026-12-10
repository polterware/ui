//! GPU-vs-CPU parity for the bot card, face and glyph shaders.
//!
//! Each case renders one avatar frame on the CPU (`bot-avatar`'s `Avatar::render`) and then
//! draws the same frame offscreen on the GPU: the production packing is handed over by
//! `polterware_ui::bots_gpu::parity`, the MSL sources are the ones the window registers, and
//! the three passes are composited body, face, glyph with the same straight-alpha source-over
//! blend the renderer configures. The readback and the CPU pixmap are both premultiplied RGBA,
//! the representation that reaches the screen, and are compared with
//! `bot-avatar/examples/parity.rs`'s metric: the share of pixels whose largest channel differs
//! by more than 24, and the mean of that largest difference.

#![cfg(all(target_os = "macos", feature = "gpu-bots"))]

use std::{
    fs,
    path::{Path, PathBuf},
};

use metal::{
    CompileOptions, Device, MTLBlendFactor, MTLBlendOperation, MTLBlitOption, MTLClearColor,
    MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType, MTLRegion, MTLResourceOptions,
    MTLSize, MTLStorageMode, MTLStoreAction, MTLTextureType, MTLTextureUsage, RenderPassDescriptor,
    RenderPipelineDescriptor, RenderPipelineState, Texture, TextureDescriptor,
};
use polterware_ui::bots::{Avatar, BotAvatarState, BotAvatarType, Expression, Look};
use polterware_ui::bots_gpu::parity;

/// The parity metric and the default tolerances from `bot-avatar/examples/parity.rs`: share is
/// a percentage of pixels, mean is mean levels per pixel (0..255). Body and face must hold
/// these.
const MAX_SHARE: f64 = 0.5;
const MAX_MEAN: f64 = 2.0;
const DIFF_CHANNEL: u8 = 24;
/// Glyph vector ops (the SDF strokes and fills) use analytic distance AA, while tiny-skia
/// rasterizes the same geometry with its scanline coverage. The two agree in shape but differ
/// by a level or two on diagonal and joined edges; this is the smallest round tolerance that
/// covers the whole matrix. Body and face never use it.
const GLYPH_VECTOR_MAX_SHARE: f64 = 0.05;
const GLYPH_VECTOR_MAX_MEAN: f64 = 0.5;

const SCALE: f32 = 2.0;
const SIZES: [u32; 3] = [28, 40, 64];
const TIMES: [f64; 3] = [0.37, 1.5, 4.2];

/// Six bodies over the shape families the apps use.
const KINDS: [BotAvatarType; 6] = [
    BotAvatarType::Clover,
    BotAvatarType::Square,
    BotAvatarType::Droid,
    BotAvatarType::Cat,
    BotAvatarType::Gem,
    BotAvatarType::Pumpkin,
];

/// The classic rig, the motion layer and the glyph states.
const STATES: [BotAvatarState; 12] = [
    BotAvatarState::Default,
    BotAvatarState::Working,
    BotAvatarState::Sleeping,
    BotAvatarState::Thinking,
    BotAvatarState::Searching,
    BotAvatarState::Progress,
    BotAvatarState::Spawning,
    BotAvatarState::Waiting,
    BotAvatarState::Uploading,
    BotAvatarState::Alerting,
    BotAvatarState::Listening,
    BotAvatarState::Locating,
];

struct Spec {
    kind: BotAvatarType,
    state: BotAvatarState,
    label: &'static str,
    size: u32,
    time: f64,
    expression: Option<Expression>,
    look: Option<Look>,
}

impl Spec {
    fn name(&self) -> String {
        let base = format!(
            "{}/{}/size{}/t{:.2}",
            self.kind, self.state, self.size, self.time
        );
        if self.label == "frame" {
            base
        } else {
            format!("{base}/{}", self.label)
        }
    }
}

/// The expression and look cases, on every body at one size.
struct Extra {
    label: &'static str,
    expression: Option<Expression>,
    look: Option<Look>,
}

fn specs() -> Vec<Spec> {
    let mut specs = Vec::with_capacity(KINDS.len() * STATES.len() * SIZES.len() * TIMES.len() + 24);
    for kind in KINDS {
        for state in STATES {
            for size in SIZES {
                for time in TIMES {
                    specs.push(Spec {
                        kind,
                        state,
                        label: "frame",
                        size,
                        time,
                        expression: None,
                        look: None,
                    });
                }
            }
        }
    }
    let extras = [
        Extra {
            label: "wink",
            expression: Some(Expression::Wink),
            look: None,
        },
        Extra {
            label: "happy",
            expression: Some(Expression::Happy),
            look: None,
        },
        Extra {
            label: "dizzy",
            expression: Some(Expression::Dizzy),
            look: None,
        },
        Extra {
            label: "look-left",
            expression: None,
            look: Some(Look::Left),
        },
    ];
    for kind in KINDS {
        for extra in &extras {
            specs.push(Spec {
                kind,
                state: BotAvatarState::Default,
                label: extra.label,
                size: 40,
                time: 1.5,
                expression: extra.expression,
                look: extra.look,
            });
        }
    }
    specs
}

enum Case {
    Compared {
        share: f64,
        mean: f64,
        diff: Vec<u8>,
        side: u32,
        glyph_vector: bool,
    },
    Unsupported(String),
}

struct Failure {
    name: String,
    share: f64,
    mean: f64,
    glyph_vector: bool,
    note: Option<String>,
}

fn body_texture(
    programs: &Programs,
    avatar: &Avatar,
    draw: parity::BodyDraw,
) -> Option<(Vec<u8>, Texture, Option<Texture>)> {
    let card = avatar.card_image(draw.image_id)?;
    let [width, height] = draw.card_size;
    assert_eq!(
        (card.width(), card.height()),
        (width, height),
        "card pixmap size"
    );
    let card_texture = programs.upload(width, height, card.data());
    let slices = match draw.overflow {
        Some(bytes) => Some(programs.upload(draw.overflow_width, 1, &bytes)),
        None => None,
    };
    Some((draw.bytes, card_texture, slices))
}

fn run_case(programs: &Programs, spec: &Spec) -> Case {
    let mut avatar = Avatar::new(spec.kind, spec.state, spec.size, SCALE);
    if let Some(expression) = spec.expression {
        avatar.set_expression(Some(expression), false);
    }
    if let Some(look) = spec.look {
        avatar.look(look);
    }
    let (side, cpu_premultiplied) = {
        let pixmap = avatar.render(spec.time);
        (pixmap.width(), pixmap.data().to_vec())
    };

    let body = match parity::body_draws(&avatar) {
        Ok(body) => body,
        Err(error) => return Case::Unsupported(error),
    };
    let face = match parity::face_instance(&avatar) {
        Ok(face) => face,
        Err(error) => return Case::Unsupported(error),
    };
    let glyph = match parity::glyph_draws(&avatar, side, SCALE) {
        Ok(glyph) => glyph,
        Err(error) => return Case::Unsupported(error),
    };
    let glyph_vector = glyph
        .iter()
        .any(|draw| draw.shader == parity::GlyphShader::Vector);

    let mut draws = Vec::with_capacity(body.len() + glyph.len() + 1);
    for draw in body {
        let Some((bytes, card, slices)) = body_texture(programs, &avatar, draw) else {
            return Case::Unsupported("card image is missing from the frame".into());
        };
        draws.push(DrawCall::Body {
            bytes,
            card,
            slices,
        });
    }
    if let Some(bytes) = face {
        draws.push(DrawCall::Face { bytes });
    }
    for draw in glyph {
        match draw.texture {
            Some((image_id, _generation)) => {
                let Some(pixmap) = avatar.glyph_image(image_id) else {
                    return Case::Unsupported("glyph piece image is missing from the frame".into());
                };
                let texture = programs.upload(pixmap.width(), pixmap.height(), pixmap.data());
                draws.push(DrawCall::GlyphImage {
                    bytes: draw.bytes,
                    bounds: draw.bounds,
                    texture,
                });
            }
            None => draws.push(DrawCall::GlyphVector {
                bytes: draw.bytes,
                bounds: draw.bounds,
            }),
        }
    }

    let gpu_premultiplied = programs.render(side, &draws);
    let (share, mean, diff) = compare(&cpu_premultiplied, &gpu_premultiplied, side, side);
    Case::Compared {
        share,
        mean,
        diff,
        side,
        glyph_vector,
    }
}

#[test]
fn gpu_matches_cpu_across_the_bot_matrix() {
    let programs = Programs::new();
    let specs = specs();
    let temp = temp_diff_dir();
    let mut compared = 0usize;
    let mut failures = Vec::new();
    let mut worst = (0.0f64, 0.0f64, String::new());
    let mut worst_body = (0.0f64, 0.0f64, String::new());
    let mut worst_glyph = (0.0f64, 0.0f64, String::new());

    for spec in &specs {
        match run_case(&programs, spec) {
            Case::Compared {
                share,
                mean,
                diff,
                side,
                glyph_vector,
            } => {
                compared += 1;
                if share > worst.0 || (share == worst.0 && mean > worst.1) {
                    worst = (share, mean, spec.name());
                }
                let group = if glyph_vector {
                    &mut worst_glyph
                } else {
                    &mut worst_body
                };
                if share > group.0 || (share == group.0 && mean > group.1) {
                    *group = (share, mean, spec.name());
                }
                let (max_share, max_mean) = if glyph_vector {
                    (GLYPH_VECTOR_MAX_SHARE, GLYPH_VECTOR_MAX_MEAN)
                } else {
                    (MAX_SHARE, MAX_MEAN)
                };
                if share > max_share || mean > max_mean {
                    let note = write_diff(&temp, spec, side, &diff).err();
                    failures.push(Failure {
                        name: spec.name(),
                        share,
                        mean,
                        glyph_vector,
                        note,
                    });
                }
            }
            Case::Unsupported(error) => failures.push(Failure {
                name: spec.name(),
                share: 100.0,
                mean: 255.0,
                glyph_vector: false,
                note: Some(error),
            }),
        }
    }

    println!(
        "gpu parity: {compared}/{} cases compared, {} failed; worst {} share={:.3}% mean={:.3}",
        specs.len(),
        failures.len(),
        worst.2,
        worst.0,
        worst.1
    );
    println!(
        "  body/face worst {} share={:.3}% mean={:.3}; glyph vector worst {} share={:.3}% mean={:.3}",
        worst_body.2, worst_body.0, worst_body.1, worst_glyph.2, worst_glyph.0, worst_glyph.1
    );

    if failures.is_empty() {
        return;
    }

    failures.sort_by(|a, b| {
        b.share
            .partial_cmp(&a.share)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                b.mean
                    .partial_cmp(&a.mean)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });

    let mut report = format!(
        "bots GPU parity: {} of {} cases exceed their tolerance \
         (body/face share <= {MAX_SHARE}%, mean <= {MAX_MEAN} levels; \
         glyph vector share <= {GLYPH_VECTOR_MAX_SHARE}%, mean <= {GLYPH_VECTOR_MAX_MEAN} levels)\n",
        failures.len(),
        specs.len()
    );
    for failure in failures.iter().take(20) {
        report.push_str(&format!(
            "  {} [{}] share={:.3}% mean={:.3}",
            failure.name,
            if failure.glyph_vector {
                "glyph vector"
            } else {
                "body/face"
            },
            failure.share,
            failure.mean
        ));
        if let Some(note) = &failure.note {
            report.push_str(&format!(" ({note})"));
        }
        report.push('\n');
    }
    if failures.len() > 20 {
        report.push_str(&format!("  ... {} more\n", failures.len() - 20));
    }
    if temp.is_dir() {
        report.push_str(&format!("PNG diffs: {}\n", temp.display()));
    }
    panic!("{report}");
}

// ---------------------------------------------------------------------------------------
// The offscreen renderer
// ---------------------------------------------------------------------------------------

const BODY_MSL: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/bots_gpu.metal"));
const FACE_MSL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/bots_gpu_face.metal"
));
const GLYPH_MSL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/bots_gpu_glyph.metal"
));

/// One custom-shader draw, in the window's order.
enum DrawCall {
    Body {
        bytes: Vec<u8>,
        card: Texture,
        slices: Option<Texture>,
    },
    Face {
        bytes: Vec<u8>,
    },
    GlyphImage {
        bytes: Vec<u8>,
        bounds: [f32; 4],
        texture: Texture,
    },
    GlyphVector {
        bytes: Vec<u8>,
        bounds: [f32; 4],
    },
}

struct Programs {
    device: Device,
    queue: metal::CommandQueue,
    body: RenderPipelineState,
    face: RenderPipelineState,
    glyph_image: RenderPipelineState,
    glyph_vector: RenderPipelineState,
    vertices: metal::Buffer,
    dummy: Texture,
}

impl Programs {
    fn new() -> Self {
        let device = Device::system_default().expect("a Metal device");
        let body_library = device
            .new_library_with_source(BODY_MSL, &CompileOptions::new())
            .expect("body shader");
        let face_library = device
            .new_library_with_source(FACE_MSL, &CompileOptions::new())
            .expect("face shader");
        let glyph_library = device
            .new_library_with_source(GLYPH_MSL, &CompileOptions::new())
            .expect("glyph shader");

        let body = pipeline(&device, &body_library, "bot_vertex", "bot_fragment");
        let face = pipeline(&device, &face_library, "face_vertex", "face_fragment");
        let glyph_image = pipeline(
            &device,
            &glyph_library,
            "glyph_vertex",
            "glyph_image_fragment",
        );
        let glyph_vector = pipeline(
            &device,
            &glyph_library,
            "glyph_vertex",
            "glyph_vector_fragment",
        );

        let unit: [f32; 12] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0];
        let vertices = device.new_buffer_with_data(
            unit.as_ptr().cast(),
            std::mem::size_of_val(&unit) as u64,
            MTLResourceOptions::StorageModeShared,
        );
        let dummy = upload_texture(&device, 1, 1, &[0, 0, 0, 0]);
        let queue = device.new_command_queue();

        Self {
            device,
            queue,
            body,
            face,
            glyph_image,
            glyph_vector,
            vertices,
            dummy,
        }
    }

    fn upload(&self, width: u32, height: u32, data: &[u8]) -> Texture {
        upload_texture(&self.device, width, height, data)
    }

    /// Draw the calls into a transparent `side x side` texture and return the premultiplied
    /// RGBA readback, in pixel order.
    fn render(&self, side: u32, calls: &[DrawCall]) -> Vec<u8> {
        let target = {
            let descriptor = TextureDescriptor::new();
            descriptor.set_texture_type(MTLTextureType::D2);
            descriptor.set_pixel_format(MTLPixelFormat::RGBA8Unorm);
            descriptor.set_width(u64::from(side));
            descriptor.set_height(u64::from(side));
            descriptor.set_usage(MTLTextureUsage::RenderTarget);
            descriptor.set_storage_mode(MTLStorageMode::Private);
            self.device.new_texture(&descriptor)
        };
        let pass = RenderPassDescriptor::new();
        {
            let attachment = pass.color_attachments().object_at(0).expect("attachment");
            attachment.set_texture(Some(&target));
            attachment.set_load_action(MTLLoadAction::Clear);
            attachment.set_store_action(MTLStoreAction::Store);
            attachment.set_clear_color(MTLClearColor::new(0.0, 0.0, 0.0, 0.0));
        }

        let command_buffer = self.queue.new_command_buffer();
        let encoder = command_buffer.new_render_command_encoder(pass);
        encoder.set_vertex_buffer(0, Some(&self.vertices), 0);
        let viewport = [side as f32, side as f32];
        encoder.set_vertex_bytes(2, 8, viewport.as_ptr().cast());

        for call in calls {
            let (pipeline, bounds, bytes, texture0, texture1) = match call {
                DrawCall::Body {
                    bytes,
                    card,
                    slices,
                } => (
                    &self.body,
                    [0.0, 0.0, side as f32, side as f32],
                    bytes.as_slice(),
                    Some(card),
                    Some(slices.as_ref().unwrap_or(&self.dummy)),
                ),
                DrawCall::Face { bytes } => (
                    &self.face,
                    [0.0, 0.0, side as f32, side as f32],
                    bytes.as_slice(),
                    None,
                    None,
                ),
                DrawCall::GlyphImage {
                    bytes,
                    bounds,
                    texture,
                } => (
                    &self.glyph_image,
                    *bounds,
                    bytes.as_slice(),
                    Some(texture),
                    None,
                ),
                DrawCall::GlyphVector { bytes, bounds } => {
                    (&self.glyph_vector, *bounds, bytes.as_slice(), None, None)
                }
            };

            encoder.set_render_pipeline_state(pipeline);
            let bounds_buffer = self.device.new_buffer_with_data(
                bounds.as_ptr().cast(),
                std::mem::size_of_val(&bounds) as u64,
                MTLResourceOptions::StorageModeShared,
            );
            let data_buffer = if bytes.is_empty() {
                self.device
                    .new_buffer(4, MTLResourceOptions::StorageModeShared)
            } else {
                self.device.new_buffer_with_data(
                    bytes.as_ptr().cast(),
                    bytes.len() as u64,
                    MTLResourceOptions::StorageModeShared,
                )
            };
            encoder.set_vertex_buffer(1, Some(&bounds_buffer), 0);
            encoder.set_fragment_buffer(1, Some(&bounds_buffer), 0);
            encoder.set_vertex_buffer(4, Some(&data_buffer), 0);
            encoder.set_fragment_buffer(4, Some(&data_buffer), 0);
            if let Some(texture) = texture0 {
                encoder.set_fragment_texture(0, Some(texture));
            }
            if let Some(texture) = texture1 {
                encoder.set_fragment_texture(1, Some(texture));
            }
            encoder.draw_primitives_instanced(MTLPrimitiveType::Triangle, 0, 6, 1);
        }
        encoder.end_encoding();

        let byte_len = usize::try_from(side)
            .expect("side fits usize")
            .checked_mul(usize::try_from(side).expect("side fits usize"))
            .and_then(|pixels| pixels.checked_mul(4))
            .expect("readback fits memory");
        let readback = self
            .device
            .new_buffer(byte_len as u64, MTLResourceOptions::StorageModeShared);
        {
            let blit = command_buffer.new_blit_command_encoder();
            blit.copy_from_texture_to_buffer(
                &target,
                0,
                0,
                MTLOrigin { x: 0, y: 0, z: 0 },
                MTLSize {
                    width: u64::from(side),
                    height: u64::from(side),
                    depth: 1,
                },
                &readback,
                0,
                u64::from(side) * 4,
                byte_len as u64,
                MTLBlitOption::None,
            );
            blit.end_encoding();
        }

        command_buffer.commit();
        command_buffer.wait_until_completed();
        assert_eq!(
            command_buffer.status(),
            metal::MTLCommandBufferStatus::Completed,
            "the parity render command buffer did not complete"
        );
        // SAFETY: the buffer is shared, the command buffer completed, and `byte_len` is the
        // exact size the blit wrote.
        unsafe { std::slice::from_raw_parts(readback.contents().cast::<u8>(), byte_len).to_vec() }
    }
}

fn pipeline(
    device: &Device,
    library: &metal::LibraryRef,
    vertex: &str,
    fragment: &str,
) -> RenderPipelineState {
    let vertex = library
        .get_function(vertex, None)
        .unwrap_or_else(|error| panic!("{vertex}: {error}"));
    let fragment = library
        .get_function(fragment, None)
        .unwrap_or_else(|error| panic!("{fragment}: {error}"));
    let descriptor = RenderPipelineDescriptor::new();
    descriptor.set_vertex_function(Some(&vertex));
    descriptor.set_fragment_function(Some(&fragment));
    let attachment = descriptor
        .color_attachments()
        .object_at(0)
        .expect("color attachment");
    attachment.set_pixel_format(MTLPixelFormat::RGBA8Unorm);
    attachment.set_blending_enabled(true);
    attachment.set_rgb_blend_operation(MTLBlendOperation::Add);
    attachment.set_alpha_blend_operation(MTLBlendOperation::Add);
    attachment.set_source_rgb_blend_factor(MTLBlendFactor::SourceAlpha);
    attachment.set_source_alpha_blend_factor(MTLBlendFactor::One);
    attachment.set_destination_rgb_blend_factor(MTLBlendFactor::OneMinusSourceAlpha);
    attachment.set_destination_alpha_blend_factor(MTLBlendFactor::OneMinusSourceAlpha);
    device
        .new_render_pipeline_state(&descriptor)
        .unwrap_or_else(|error| panic!("pipeline: {error}"))
}

fn upload_texture(device: &Device, width: u32, height: u32, data: &[u8]) -> Texture {
    assert_eq!(
        data.len(),
        usize::try_from(width)
            .expect("width")
            .saturating_mul(usize::try_from(height).expect("height"))
            * 4,
        "RGBA upload size"
    );
    let descriptor = TextureDescriptor::new();
    descriptor.set_texture_type(MTLTextureType::D2);
    descriptor.set_pixel_format(MTLPixelFormat::RGBA8Unorm);
    descriptor.set_width(u64::from(width));
    descriptor.set_height(u64::from(height));
    descriptor.set_usage(MTLTextureUsage::ShaderRead);
    descriptor.set_storage_mode(MTLStorageMode::Shared);
    let texture = device.new_texture(&descriptor);
    texture.replace_region(
        MTLRegion::new_2d(0, 0, u64::from(width), u64::from(height)),
        0,
        data.as_ptr().cast(),
        u64::from(width) * 4,
    );
    texture
}

// ---------------------------------------------------------------------------------------
// The metric
// ---------------------------------------------------------------------------------------

/// The `bot-avatar/examples/parity.rs` metric over premultiplied RGBA8: share of pixels whose
/// largest channel differs by more than 24 (percent) and the mean of those largest differences
/// (levels). Premultiplied is the representation the compositor blends and the screen shows, so
/// a near-transparent edge with a one-level coverage difference stays a one-level difference
/// instead of being amplified by demultiplication.
fn compare(cpu: &[u8], gpu: &[u8], width: u32, height: u32) -> (f64, f64, Vec<u8>) {
    assert_eq!(cpu.len(), gpu.len(), "frame sizes");
    let mut count = 0u64;
    let mut sum = 0u64;
    let mut diff = vec![0u8; cpu.len()];
    for ((a, b), out) in cpu
        .chunks_exact(4)
        .zip(gpu.chunks_exact(4))
        .zip(diff.chunks_exact_mut(4))
    {
        let mut largest = 0u8;
        for (index, (left, right)) in a.iter().zip(b).enumerate() {
            let delta = left.abs_diff(*right);
            out[index] = delta;
            largest = largest.max(delta);
        }
        out[3] = 255;
        count += u64::from(largest > DIFF_CHANNEL);
        sum += u64::from(largest);
    }
    let pixels = f64::from(width) * f64::from(height);
    (count as f64 * 100.0 / pixels, sum as f64 / pixels, diff)
}

fn temp_diff_dir() -> PathBuf {
    std::env::temp_dir().join(format!("polterware-bots-gpu-parity-{}", std::process::id()))
}

fn write_diff(dir: &Path, spec: &Spec, side: u32, diff: &[u8]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let name = format!(
        "{}__{}.png",
        spec.name().replace('/', "_"),
        std::process::id()
    );
    let file = fs::File::create(dir.join(name)).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer
        .write_image_data(diff)
        .map_err(|error| error.to_string())
}

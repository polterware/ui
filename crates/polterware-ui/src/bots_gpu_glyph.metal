// A bot's glyph, ported from bot-avatar's `draw_glyph_pass` (`glyph.rs`).
//
// Two fragment programs share one vertex entry. `glyph_image_fragment` draws a baked piece
// over its transformed rect: it inverts the op transform, samples the piece (nearest or
// bilinear, clamped), and applies the op alpha and the analytic progress wedge.
// `glyph_vector_fragment` draws a flattened path: distance to the nearest segment gives the
// stroke's round outline or, with a winding test, a fill's edge; the ink is a solid or a
// linear/radial gradient evaluated in glyph-local space.
//
// Instance data is native-endian f32 (gpui copies the bytes through).

#include <metal_stdlib>
using namespace metal;

constant int kImageFloats = 25;
constant int kVectorHeader = 56;
constant int kMaxSegments = 96;
constant int kSegmentFloats = 4;
constant int kVectorFloats = kVectorHeader + kMaxSegments * kSegmentFloats;
constant int kMaxStops = 4;
constant float kTau = 6.283185307179586;

struct GlyphVertex {
    float4 position [[position]];
    uint index [[flat]];
};

vertex GlyphVertex glyph_vertex(uint vid [[vertex_id]],
                                uint iid [[instance_id]],
                                constant float2 *vertices [[buffer(0)]],
                                constant float4 *bounds [[buffer(1)]],
                                constant float2 &viewport [[buffer(2)]]) {
    float2 xy = bounds[iid].xy + vertices[vid] * bounds[iid].zw;
    GlyphVertex out;
    out.position = float4(xy.x / viewport.x * 2.0 - 1.0,
                          1.0 - xy.y / viewport.y * 2.0,
                          0.0,
                          1.0);
    out.index = iid;
    return out;
}

inline float4 piece_texel(texture2d<float> piece, int2 p, int2 size) {
    p = clamp(p, int2(0), size - 1);
    return piece.read(uint2(p));
}

// Bilinear sampling in unbounded texel coordinates, clamped to the piece's edge.
inline float4 piece_sample(texture2d<float> piece, float2 uv, int2 size, bool bilinear) {
    if (!bilinear) {
        int2 p = int2(floor(uv));
        return piece_texel(piece, p, size);
    }
    float2 t = uv - 0.5;
    int2 base = int2(floor(t));
    float2 f = t - float2(base);
    float4 c00 = piece_texel(piece, base, size);
    float4 c10 = piece_texel(piece, base + int2(1, 0), size);
    float4 c01 = piece_texel(piece, base + int2(0, 1), size);
    float4 c11 = piece_texel(piece, base + int2(1, 1), size);
    float4 top = mix(c00, c10, f.x);
    float4 bottom = mix(c01, c11, f.x);
    return mix(top, bottom, f.y);
}

// The progress clip is a pie slice: a radius limit and the swept angle around the origin of
// the clip transform. Returns coverage with a one-pixel soft edge.
inline float wedge_coverage(constant float *d, float2 p, int base) {
    if (d[base] < 0.5) {
        return 1.0;
    }
    float2 q;
    q.x = d[base + 4] * p.x + d[base + 6] * p.y + d[base + 8];
    q.y = d[base + 5] * p.x + d[base + 7] * p.y + d[base + 9];
    float radius = d[base + 3];
    float r = length(q);
    float radial = radius - r;
    float sweep = d[base + 2];
    float angular = radial;
    if (sweep < kTau - 1e-4) {
        float a0 = d[base + 1];
        float angle = atan2(q.y, q.x);
        float delta = fmod(angle - a0 + kTau, kTau);
        angular = min(delta, sweep - delta) * max(r, 1e-4);
    }
    float scale = sqrt(abs(d[base + 4] * d[base + 7] - d[base + 5] * d[base + 6]));
    return clamp(0.5 + min(radial, angular) * scale, 0.0, 1.0);
}

fragment float4 glyph_image_fragment(GlyphVertex in [[stage_in]],
                                     constant float4 *bounds [[buffer(1)]],
                                     constant float *data [[buffer(4)]],
                                     texture2d<float> piece [[texture(0)]]) {
    (void)bounds;
    constant float *d = data + in.index * kImageFloats;
    float2 p = in.position.xy;

    // Window device pixels back to the piece's glyph-local rect.
    float2 q;
    q.x = d[0] * p.x + d[2] * p.y + d[4];
    q.y = d[1] * p.x + d[3] * p.y + d[5];
    float2 uv = float2((q.x - d[6]) / d[8], (q.y - d[7]) / d[9]);

    // One-pixel soft edge on the rect, in device pixels.
    float edge = min(min(uv.x, 1.0 - uv.x) * d[8],
                     min(uv.y, 1.0 - uv.y) * d[9]) * d[14];
    float coverage = clamp(0.5 + edge, 0.0, 1.0);
    if (coverage <= 0.0) {
        discard_fragment();
    }

    int2 size = int2(d[12], d[13]);
    float4 texel = piece_sample(piece, uv * float2(size), size, d[11] > 0.5);
    float alpha = texel.a;
    if (alpha <= 0.0) {
        discard_fragment();
    }
    coverage *= wedge_coverage(d, p, 15);
    if (coverage <= 0.0) {
        discard_fragment();
    }
    // The piece is premultiplied; gpui blends straight alpha.
    return float4(texel.rgb / alpha, alpha * d[10] * coverage);
}

inline float segment_distance(float2 q, float2 a, float2 b) {
    float2 ab = b - a;
    float length_squared = dot(ab, ab);
    float h = length_squared > 1e-8 ? clamp(dot(q - a, ab) / length_squared, 0.0, 1.0) : 0.0;
    return length(q - (a + ab * h));
}

// A + t * (B - A) for the two-point conical gradient the CPU canvas paints.
inline float radial_t(constant float *d, float2 q) {
    float2 c0 = float2(d[25], d[26]);
    float r0 = d[27];
    float2 c1 = float2(d[28], d[29]);
    float r1 = d[30];
    float2 dc = c1 - c0;
    float dr = r1 - r0;
    float2 pc = q - c0;
    float a = dot(dc, dc) - dr * dr;
    float b = -2.0 * (dot(pc, dc) + r0 * dr);
    float c = dot(pc, pc) - r0 * r0;
    if (abs(a) < 1e-6) {
        return abs(b) < 1e-6 ? 0.0 : clamp(-c / b, 0.0, 1.0);
    }
    float discriminant = b * b - 4.0 * a * c;
    if (discriminant < 0.0) {
        return 0.0;
    }
    float root = sqrt(discriminant);
    float t0 = (-b - root) / (2.0 * a);
    float t1 = (-b + root) / (2.0 * a);
    float t = t0 >= 0.0 ? t0 : t1;
    return clamp(t, 0.0, 1.0);
}

inline float4 gradient_color(constant float *d, float t) {
    int count = int(d[31]);
    if (count == 0) {
        return float4(0.0);
    }
    float4 color = float4(d[33], d[34], d[35], d[36]);
    for (int i = 1; i < count; i += 1) {
        int base = 32 + i * 5;
        float stop = d[base];
        float4 next = float4(d[base + 1], d[base + 2], d[base + 3], d[base + 4]);
        if (t <= stop) {
            int previous = base - 5;
            float span = max(stop - d[previous], 1e-6);
            float k = clamp((t - d[previous]) / span, 0.0, 1.0);
            return mix(color, next, k);
        }
        color = next;
    }
    return color;
}

inline float4 glyph_ink(constant float *d, float2 q) {
    int kind = int(d[20]);
    if (kind == 0) {
        return float4(d[21], d[22], d[23], d[24]);
    }
    float t;
    if (kind == 1) {
        float2 a = float2(d[25], d[26]);
        float2 b = float2(d[28], d[29]);
        float2 ab = b - a;
        float length_squared = dot(ab, ab);
        t = length_squared > 1e-8 ? dot(q - a, ab) / length_squared : 0.0;
    } else {
        t = radial_t(d, q);
    }
    return gradient_color(d, clamp(t, 0.0, 1.0));
}

fragment float4 glyph_vector_fragment(GlyphVertex in [[stage_in]],
                                      constant float4 *bounds [[buffer(1)]],
                                      constant float *data [[buffer(4)]],
                                      texture2d<float> mask [[texture(0)]]) {
    constant float *d = data + in.index * kVectorFloats;
    float2 p = in.position.xy;
    float2 q;
    q.x = d[2] * p.x + d[4] * p.y + d[6];
    q.y = d[3] * p.x + d[5] * p.y + d[7];

    int kind = int(d[0]);
    float coverage;
    if (kind == 2 && d[54] > 0.5) {
        // A stroke whose coverage tiny-skia rasterized for us, so its stroker, joins, caps
        // and sub-pixel hairline AA are reproduced exactly.
        uint2 at = uint2(p - bounds[in.index].xy);
        coverage = mask.read(at).a;
    } else {
        int count = int(d[52]);
        float nearest = 1e9;
        int winding = 0;
        for (int i = 0; i < count; i += 1) {
            int base = kVectorHeader + i * kSegmentFloats;
            float2 a = float2(d[base], d[base + 1]);
            float2 b = float2(d[base + 2], d[base + 3]);
            nearest = min(nearest, segment_distance(q, a, b));
            // Nonzero winding over every contour of the path.
            float2 ab = b - a;
            float2 aq = q - a;
            float cross = ab.x * aq.y - ab.y * aq.x;
            if (a.y <= q.y) {
                if (b.y > q.y && cross > 0.0) {
                    winding += 1;
                }
            } else if (b.y <= q.y && cross < 0.0) {
                winding -= 1;
            }
        }

        if (kind == 2) {
            coverage = clamp(0.5 + (d[9] - nearest) * d[8], 0.0, 1.0);
        } else {
            bool inside = kind == 1 ? ((winding & 1) != 0) : (winding != 0);
            coverage = clamp(0.5 + (inside ? 1.0 : -1.0) * nearest * d[8], 0.0, 1.0);
        }
    }
    if (coverage <= 0.0) {
        discard_fragment();
    }
    coverage *= wedge_coverage(d, p, 10);
    if (coverage <= 0.0) {
        discard_fragment();
    }
    float4 ink = glyph_ink(d, q);
    float alpha = ink.a * d[1] * coverage;
    if (alpha <= 0.0) {
        discard_fragment();
    }
    return float4(ink.rgb, alpha);
}

// A bot's card stack, ported from bot-avatar's `blit_card_stack` (`plastic_cap.rs`).
//
// One instance is one card stack: the front's inverse map, its depth slices (nearest first),
// the side colour, the rim parameters and the destination bounds. The fragment walks the
// stack per pixel, front to back, with the same bilinear sampling, rim shadow and integer
// accumulation as the CPU loop, then writes straight alpha for gpui's source-over blend.

#include <metal_stdlib>
using namespace metal;

constant int kMaxInlineSlices = 32;
constant int kSliceFloats = 8;
constant int kHeaderFloats = 24;
constant int kInstanceFloats = kHeaderFloats + kMaxInlineSlices * kSliceFloats;

struct BotVertex {
    float4 position [[position]];
    uint index [[flat]];
};

vertex BotVertex bot_vertex(uint vid [[vertex_id]],
                            uint iid [[instance_id]],
                            constant float2 *vertices [[buffer(0)]],
                            constant float4 *bounds [[buffer(1)]],
                            constant float2 &viewport [[buffer(2)]]) {
    float2 xy = bounds[iid].xy + vertices[vid] * bounds[iid].zw;
    BotVertex out;
    out.position = float4(xy.x / viewport.x * 2.0 - 1.0,
                          1.0 - xy.y / viewport.y * 2.0,
                          0.0,
                          1.0);
    out.index = iid;
    return out;
}

// One texel as 0..255 channels; outside the card's rectangle in the shared atlas it is clear.
inline uint4 bot_texel(texture2d<float> card, int2 p, int2 origin, int2 size) {
    if (p.x < 0 || p.y < 0 || p.x >= size.x || p.y >= size.y) {
        return uint4(0);
    }
    float4 value = card.read(uint2(origin + p));
    return uint4(round(value * 255.0));
}

// `sample_card`: bilinear over the four texels around (fx, fy), each channel rounded half
// away from zero near the edge, and clear when every blended texel is clear. `origin` is the
// card's top-left in its atlas page.
inline uint4 bot_sample(texture2d<float> card, int2 origin, int2 size, float fx, float fy) {
    if (fx < -1.0 || fy < -1.0 || fx >= float(size.x) || fy >= float(size.y)) {
        return uint4(0);
    }
    int sx = int(floor(fx));
    int sy = int(floor(fy));
    float tx = fx - float(sx);
    float ty = fy - float(sy);
    uint4 c00 = bot_texel(card, int2(sx, sy), origin, size);
    uint4 c10 = bot_texel(card, int2(sx + 1, sy), origin, size);
    uint4 c01 = bot_texel(card, int2(sx, sy + 1), origin, size);
    uint4 c11 = bot_texel(card, int2(sx + 1, sy + 1), origin, size);
    uint nonzero = c00.x | c00.y | c00.z | c00.w |
                   c10.x | c10.y | c10.z | c10.w |
                   c01.x | c01.y | c01.z | c01.w |
                   c11.x | c11.y | c11.z | c11.w;
    if (nonzero == 0) {
        return uint4(0);
    }
    float4 a = float4(c00);
    float4 b = float4(c10);
    float4 c = float4(c01);
    float4 d = float4(c11);
    float4 top = a + (b - a) * tx;
    float4 bottom = c + (d - c) * tx;
    return uint4(round(top + (bottom - top) * ty));
}

// A float bitcast into four RGBA8 bytes, read back through the shared overflow row.
inline uint bot_byte(texture2d<float> slices, uint origin, uint x) {
    return uint(round(slices.read(uint2(origin + x, 0)).r * 255.0));
}

inline float bot_raw_float(texture2d<float> slices, uint origin, uint base) {
    uint bits = bot_byte(slices, origin, base)
        | (bot_byte(slices, origin, base + 1) << 8)
        | (bot_byte(slices, origin, base + 2) << 16)
        | (bot_byte(slices, origin, base + 3) << 24);
    return as_type<float>(bits);
}

// The card texel (or the side colour at its alpha, or a mix) at one slice's gain.
inline uint bot_shade(uint texel, uint side, uint alpha, uint gain, uint texture) {
    uint flat = side * alpha / 255;
    uint mixed = (texel * texture + flat * (255 - texture)) / 255;
    return mixed * gain / 255;
}

fragment float4 bot_fragment(BotVertex in [[stage_in]],
                             constant float4 *bounds [[buffer(1)]],
                             constant float *data [[buffer(4)]],
                             texture2d<float> card [[texture(0)]],
                             texture2d<float> slice_texture [[texture(1)]]) {
    constant float *d = data + in.index * kInstanceFloats;
    float2 origin = bounds[in.index].xy;
    int x = int(floor(in.position.x - origin.x));
    int y = int(floor(in.position.y - origin.y));

    // The prepared pass' destination bounds; outside them the CPU loop writes nothing.
    if (float(x) < d[16] || float(x) >= d[18] ||
        float(y) < d[17] || float(y) >= d[19]) {
        discard_fragment();
    }

    int2 size = int2(int(d[10]), int(d[11]));
    int2 atlas_origin = int2(int(d[20]), int(d[21]));
    float fx = d[4] + d[1] * float(y) + d[0] * float(x);
    float fy = d[5] + d[3] * float(y) + d[2] * float(x);
    uint4 acc = bot_sample(card, atlas_origin, size, fx, fy);

    uint rim_gain = uint(d[9]);
    if (rim_gain > 0 && acc.w > 0) {
        uint4 beyond = bot_sample(card, atlas_origin, size, fx + d[7], fy + d[8]);
        uint dark = rim_gain * (255 - min(beyond.w, 255u)) / 255;
        acc.r = acc.r * (255 - dark) / 255;
        acc.g = acc.g * (255 - dark) / 255;
        acc.b = acc.b * (255 - dark) / 255;
    }

    uint count = uint(d[6]);
    bool overflow = d[15] > 0.5;
    uint slice_origin = uint(d[22]);
    uint3 side = uint3(uint(d[12]), uint(d[13]), uint(d[14]));

    for (uint i = 0; i < count; i += 1) {
        if (acc.w >= 255) {
            break;
        }
        float s0, s1, s2, s3, s4, s5, gain_value, texture_value;
        if (overflow) {
            uint base = i * uint(kSliceFloats);
            s0 = bot_raw_float(slice_texture, slice_origin, base + 0);
            s1 = bot_raw_float(slice_texture, slice_origin, base + 1);
            s2 = bot_raw_float(slice_texture, slice_origin, base + 2);
            s3 = bot_raw_float(slice_texture, slice_origin, base + 3);
            s4 = bot_raw_float(slice_texture, slice_origin, base + 4);
            s5 = bot_raw_float(slice_texture, slice_origin, base + 5);
            gain_value = bot_raw_float(slice_texture, slice_origin, base + 6);
            texture_value = bot_raw_float(slice_texture, slice_origin, base + 7);
        } else {
            constant float *s = d + kHeaderFloats + i * uint(kSliceFloats);
            s0 = s[0];
            s1 = s[1];
            s2 = s[2];
            s3 = s[3];
            s4 = s[4];
            s5 = s[5];
            gain_value = s[6];
            texture_value = s[7];
        }

        float lx = s4 + s1 * float(y) + s0 * float(x);
        float ly = s5 + s3 * float(y) + s2 * float(x);
        uint4 under = bot_sample(card, atlas_origin, size, lx, ly);
        if (under.w == 0) {
            continue;
        }
        uint alpha = min(under.w, 255u);
        uint left = 255 - acc.w;
        uint gain = uint(gain_value);
        uint texture = uint(texture_value);
        acc.r += (bot_shade(under.r, side.x, alpha, gain, texture) * left + 127) / 255;
        acc.g += (bot_shade(under.g, side.y, alpha, gain, texture) * left + 127) / 255;
        acc.b += (bot_shade(under.b, side.z, alpha, gain, texture) * left + 127) / 255;
        acc.w += (alpha * left + 127) / 255;
    }

    if (acc.w == 0) {
        discard_fragment();
    }
    if (acc.w >= 255) {
        return float4(float3(min(acc.rgb, uint3(255))) / 255.0, 1.0);
    }
    float alpha = float(acc.w) / 255.0;
    float3 straight = min(float3(acc.rgb) / float(acc.w), float3(1.0));
    return float4(straight, alpha);
}

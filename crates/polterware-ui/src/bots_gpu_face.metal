// A bot's face pass, ported from bot-avatar's `draw_face_pass` (`draw.rs`).
//
// One instance is one face: the body silhouette as a device-space polygon, the mouth fill
// polygon, and up to four eye strokes, each with its local quadratic's eight line segments
// and the local-to-device transform. The fragment clips by the silhouette, fills the mouth
// by winding, and strokes an eye by the distance to its segments (round caps and joins),
// all with analytic one-pixel coverage.

#include <metal_stdlib>
using namespace metal;

constant int kClipMax = 1024;
constant int kMouthMax = 48;
constant int kEyeMax = 4;
constant int kEyeSegs = 8;
constant int kHeader = 8;
constant int kClipStart = kHeader;
constant int kMouthStart = kClipStart + kClipMax * 4;
constant int kEyeStart = kMouthStart + kMouthMax * 4;
constant int kEyeHeader = 12;
constant int kEyeStride = kEyeHeader + kEyeSegs * 4;
constant int kInstanceFloats = kEyeStart + kEyeMax * kEyeStride;

struct FaceVertex {
    float4 position [[position]];
    uint index [[flat]];
};

struct FaceFill {
    int winding;
    float distance;
};

vertex FaceVertex face_vertex(uint vid [[vertex_id]],
                             uint iid [[instance_id]],
                             constant float2 *vertices [[buffer(0)]],
                             constant float4 *bounds [[buffer(1)]],
                             constant float2 &viewport [[buffer(2)]]) {
    float2 xy = bounds[iid].xy + vertices[vid] * bounds[iid].zw;
    FaceVertex out;
    out.position = float4(xy.x / viewport.x * 2.0 - 1.0,
                          1.0 - xy.y / viewport.y * 2.0,
                          0.0,
                          1.0);
    out.index = iid;
    return out;
}

inline float face_segment_distance(float2 p, float2 a, float2 b) {
    float2 pa = p - a;
    float2 ba = b - a;
    float length_sq = dot(ba, ba);
    float h = length_sq > 1e-12 ? clamp(dot(pa, ba) / length_sq, 0.0, 1.0) : 0.0;
    return length(pa - ba * h);
}

// Winding number and nearest-edge distance for one fill polygon. Positive winding counts are
// inside; the distance makes the edge antialiased over one pixel.
inline FaceFill face_fill(constant float *segments, uint count, float2 p) {
    FaceFill fill;
    fill.winding = 0;
    fill.distance = 1e9;
    for (uint i = 0; i < count; i += 1) {
        uint base = i * 4;
        float2 a = float2(segments[base + 0], segments[base + 1]);
        float2 b = float2(segments[base + 2], segments[base + 3]);
        fill.distance = min(fill.distance, face_segment_distance(p, a, b));
        float cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if (a.y <= p.y && b.y > p.y && cross > 0.0) {
            fill.winding += 1;
        } else if (a.y > p.y && b.y <= p.y && cross < 0.0) {
            fill.winding -= 1;
        }
    }
    return fill;
}

inline float face_fill_coverage(int winding, float distance) {
    if (winding != 0) {
        return clamp(0.5 + distance, 0.0, 1.0);
    }
    return clamp(0.5 - distance, 0.0, 1.0);
}

// Straight-alpha source-over, matching the renderer's blend for the final output.
inline float4 face_over(float4 dst, float4 src) {
    float alpha = src.a + dst.a * (1.0 - src.a);
    float3 rgb = (src.rgb * src.a + dst.rgb * dst.a * (1.0 - src.a)) / max(alpha, 1e-6);
    return float4(rgb, alpha);
}

fragment float4 face_fragment(FaceVertex in [[stage_in]],
                             constant float4 *bounds [[buffer(1)]],
                             constant float *data [[buffer(4)]]) {
    constant float *d = data + in.index * uint(kInstanceFloats);
    float2 p = in.position.xy - bounds[in.index].xy;

    // Body silhouette: the same path and winding rule the CPU canvas clips to.
    FaceFill clip = face_fill(d + kClipStart, uint(d[0]), p);
    float clip_coverage = face_fill_coverage(clip.winding, clip.distance);
    if (clip_coverage <= 0.0) {
        discard_fragment();
    }

    float4 face = float4(0.0);

    // Eyes: each stroke is the quadratic's eight-segment polyline, evaluated in its local
    // space so the anisotropic transform matches the CPU stroker exactly.
    uint eyes = uint(d[2]);
    for (uint i = 0; i < eyes; i += 1) {
        constant float *eye = d + kEyeStart + i * uint(kEyeStride);
        float a = eye[0];
        float b = eye[1];
        float c = eye[2];
        float e0 = eye[3];
        float e1 = eye[4];
        float e2 = eye[5];
        float det = a * e0 - b * c;
        if (abs(det) < 1e-9) {
            continue;
        }
        float2 local = float2((e0 * (p.x - e1) - c * (p.y - e2)) / det,
                              (-b * (p.x - e1) + a * (p.y - e2)) / det);
        float distance = 1e9;
        for (uint j = 0; j < uint(kEyeSegs); j += 1) {
            uint base = uint(kEyeHeader) + j * 4;
            float2 s0 = float2(eye[base + 0], eye[base + 1]);
            float2 s1 = float2(eye[base + 2], eye[base + 3]);
            distance = min(distance, face_segment_distance(local, s0, s1));
        }
        float scale = sqrt(abs(det));
        float coverage = clamp(0.5 + (eye[6] * 0.5 - distance) * scale, 0.0, 1.0);
        float alpha = coverage * eye[7];
        if (alpha > 0.0) {
            face = face_over(face, float4(float3(eye[8], eye[9], eye[10]), alpha));
        }
    }

    // Mouth: the transformed fill polygon, its own winding and antialiasing.
    if (uint(d[1]) > 0) {
        FaceFill mouth = face_fill(d + kMouthStart, uint(d[1]), p);
        float coverage = face_fill_coverage(mouth.winding, mouth.distance);
        float alpha = coverage * d[7];
        if (alpha > 0.0) {
            face = face_over(face, float4(float3(d[4], d[5], d[6]), alpha));
        }
    }

    face.a *= clip_coverage;
    if (face.a <= 0.0) {
        discard_fragment();
    }
    return face;
}

#include <metal_stdlib>
using namespace metal;

enum Kind : uint {
    QUAD = 0,
    SHADOW = 1,
    MONO_GLYPH = 2,
    COLOR_GLYPH = 3,
    IMAGE = 4,
    PATH = 5,
    BACKDROP = 6,
};

struct Instance {
    float4 rect;
    float4 color;
    uint kind;
    uint tex;
    uint clip;
    float param;
};
static_assert(sizeof(Instance) == 48, "Instance must match gpu/mod.rs");

struct Extra {
    float4 a;
    float4 b;
};

struct Grad {
    float4 rect;
    float4 shape;
    float4 colors[8];
    float4 at[2];
    uint count;
    uint pad0, pad1, pad2;
};
static_assert(sizeof(Grad) == 208, "Grad must be the size of GpuGradient in gpu/mod.rs");

struct Clip {
    float4 rect;
    float4 rrect;
    float4 radii;
    float4 frect;
    float4 frect2;
    float4 fade;
    float4 fade2;
    float4 strength;
    float4 strength2;
    uint curve;
};

struct Textures {
    array<texture2d<half>, MAX_TEXTURES> t [[id(0)]];
};

struct SpanUniform {
    uint offset;
    float dy;
    uint clip;
    uint end;
};

struct VOut {
    float4 position [[position]];
    uint iid [[flat]];
    float dy [[flat]];
    uint clip [[flat]];
    bool soft_clip [[flat]];
    half4 opaque_fill [[flat]];
};

vertex VOut uber_vs(uint vid [[vertex_id]],
                    uint iid [[instance_id]],
                    const device Instance *insts [[buffer(0)]],
                    const device Clip *clips [[buffer(1)]],
                    constant float2 &viewport [[buffer(2)]],
                    const device uint *pages [[buffer(3)]],
                    const device SpanUniform *spans [[buffer(4)]],
                    const device Instance *slabs [[buffer(5)]]) {
    uint page = pages[iid >> 5];
    SpanUniform span = spans[page];
    while (span.end <= iid) span = spans[++page];
    bool retained = span.clip != 0xffffffffu;
    iid += span.offset;
    const device Instance &inst = (retained ? slabs : insts)[iid];
    float4 r = inst.rect + float4(0.0, span.dy, 0.0, span.dy);
    if ((inst.kind & 0xFFu) == SHADOW) {
        float m = ceil(3.0 * inst.param) + 1.0;
        r += float4(-m, -m, m, m);
    }
    uint clip = retained ? span.clip : inst.clip;
    const device Clip &c = clips[clip];
    r.xy = max(r.xy, max(c.rect.xy, c.rrect.xy));
    r.zw = min(r.zw, min(c.rect.zw, c.rrect.zw));
    r.zw = max(r.zw, r.xy);
    float2 p = float2((vid & 1) ? r.z : r.x, (vid & 2) ? r.w : r.y);
    VOut out;
    out.position = float4(p / viewport * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    out.iid = retained ? iid | 0x80000000u : iid;
    out.dy = span.dy;
    out.clip = clip;
    out.soft_clip = any(c.radii != 0.0) || any(c.fade != 0.0);
    out.opaque_fill = !out.soft_clip && (inst.kind & 0xFFu) == QUAD && inst.tex == 0u &&
                      inst.param == 0.0 && inst.color.a == 1.0 ? half4(inst.color) : half4(0.0h);
    return out;
}

static float4 at_opacity(float4 c, float a) {
    return float4(c.rgb * abs(a), c.a * max(a, 0.0));
}

static float4 premul(float4 c) {
    return at_opacity(float4(c.rgb, 1.0), c.a);
}

static float corner(float4 radii, float2 p, float4 r) {
    float2 c = (r.xy + r.zw) * 0.5;
    return p.y < c.y ? (p.x < c.x ? radii.x : radii.y) : (p.x < c.x ? radii.w : radii.z);
}

static bool is_continuous(const thread Instance &i) {
    return (i.kind & 0x100u) != 0u;
}

static bool is_area(const thread Instance &i) {
    return (i.kind & 0x300u) == 0x100u;
}

constant float CK[7] = {CONTINUOUS_K};
constant float CE[2] = {CONTINUOUS_EDGE};
constant int CURVE_STEPS = 10;
constant float2 full_corner[3 * CURVE_STEPS + 1] = {CONTINUOUS_POINTS};

static float2 cubic(float2 p0, float2 p1, float2 p2, float2 p3, float t) {
    float u = 1.0 - t;
    return u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
}

static float3 edge_controls(float t) {
    float u = (t - 1.0) / (CK[0] - 1.0);
    return float3(t, mix(CE[0], CK[1], u), mix(CE[1], CK[2], u));
}

static void chord(float2 p, float2 prev, float2 next, thread float &best, thread bool &inside) {
    float2 d = next - prev;
    best = min(best, length(p - prev - d * saturate(dot(p - prev, d) / dot(d, d))));
    if (p.x >= prev.x && p.x < next.x) {
        inside = p.y >= mix(prev.y, next.y, (p.x - prev.x) / (next.x - prev.x));
    }
}

static float continuous_dist(float2 ab, float r, float2 reach) {
    float2 p = ab / r;
    float2 prev = float2(0.0, reach.y);
    float best = 1e9;
    bool inside = false;
    if (all(reach == CK[0])) {
        for (int k = 1; k <= 3 * CURVE_STEPS; k++) {
            float2 next = full_corner[k];
            chord(p, prev, next, best, inside);
            prev = next;
        }
    } else {
        float3 v = edge_controls(reach.y);
        float3 h = edge_controls(reach.x);
        float2 a = float2(CK[4], CK[3]);
        float2 b = a.yx;
        for (int c = 0; c < 3; c++) {
            float2 p0 = c == 0 ? float2(0.0, v.x) : (c == 1 ? a : b);
            float2 p1 = c == 0 ? float2(0.0, v.y) : (c == 1 ? float2(CK[6], CK[5]) : float2(h.z, 0.0));
            float2 p2 = c == 0 ? float2(0.0, v.z) : (c == 1 ? float2(CK[5], CK[6]) : float2(h.y, 0.0));
            float2 p3 = c == 0 ? a : (c == 1 ? b : float2(h.x, 0.0));
            #pragma clang loop unroll(disable)
            for (int k = 1; k <= CURVE_STEPS; k++) {
                float2 next = cubic(p0, p1, p2, p3, float(k) / float(CURVE_STEPS));
                chord(p, prev, next, best, inside);
                prev = next;
            }
        }
    }
    float2 end = float2(reach.x, 0.0);
    if (p.x >= end.x) {
        inside = p.y >= end.y;
    }
    return (inside ? -best : best) * r;
}

static float rrect_dist(float2 p, float4 r, float2 rad, bool continuous) {
    float2 half_size = (r.zw - r.xy) * 0.5;
    float2 e = abs(p - (r.xy + r.zw) * 0.5) - half_size;
    if (continuous) {
        rad = float2(min(rad.x, rad.y));
    }
    float2 reach = continuous ? min(float2(CK[0]), half_size / max(rad, 1e-6)) : float2(1.0);
    float2 q = e + reach * rad;
    if (q.x > 0.0 && q.y > 0.0) {
        if (rad.x > 0.0 && rad.y > 0.0) {
            if (continuous) {
                return continuous_dist(-e, rad.x, reach);
            }
            float2 n = q / rad;
            float k0 = length(n);
            float k1 = length(n / rad);
            return k0 * (k0 - 1.0) / k1;
        }
        return length(max(e, 0.0));
    }
    return max(e.x, e.y);
}

static float area_coverage(float d, float2 n) {
    float a = max(abs(n.x), abs(n.y));
    float b = min(abs(n.x), abs(n.y));
    float w = (a + b) * 0.5;
    float t = -d;
    if (abs(t) >= w) {
        return t > 0.0 ? 1.0 : 0.0;
    }
    if (abs(t) <= (a - b) * 0.5) {
        return 0.5 + t / a;
    }
    float tip = (w - abs(t)) * (w - abs(t)) / (2.0 * a * b);
    return t > 0.0 ? 1.0 - tip : tip;
}

static float edge_coverage(float d, bool area) {
    float2 g = float2(dfdx(d), dfdy(d));
    if (!area) {
        float slope = abs(g.x) + abs(g.y);
        return saturate(0.5 - d / (slope > 1.5 ? 1.0 : max(slope, 1.0)));
    }
    return area_coverage(d, g / max(length(g), 1e-4));
}

static bool interior(const thread Instance &i, float2 p, float largest) {
    if (largest <= 0.0) {
        return true;
    }
    float2 centre = floor(p * 0.5) * 2.0 + 1.0;
    float2 e = abs(centre - (i.rect.xy + i.rect.zw) * 0.5) - (i.rect.zw - i.rect.xy) * 0.5;
    float reach = (is_continuous(i) ? CK[0] : 1.0) * largest;
    return min(e.x, e.y) + reach <= -2.0;
}

static float coverage(const thread Instance &i, float2 p, float4 radii) {
    float largest = max(max(radii.x, radii.y), max(radii.z, radii.w));
    if (interior(i, p, largest)) {
        return 1.0;
    }
    float r = corner(radii, p, i.rect);
    float alpha = edge_coverage(rrect_dist(p, i.rect, float2(r), is_continuous(i)), is_area(i));
    return r > 0.0 ? alpha : 1.0;
}

static float coverage_uniform(const thread Instance &i, float2 p) {
    if (interior(i, p, i.param)) {
        return 1.0;
    }
    return edge_coverage(rrect_dist(p, i.rect, float2(i.param), is_continuous(i)), is_area(i));
}

static float4 gradient_color(const device Grad &g, float2 p) {
    float2 size = g.rect.zw - g.rect.xy;
    float2 q = p - g.rect.xy;
    float t;
    uint kind = uint(g.shape.x);
    if (kind == 0u) {
        float a = g.shape.y;
        float len = abs(size.x * sin(a)) + abs(size.y * cos(a));
        t = len > 1e-6 ? dot(q - size * 0.5, float2(sin(a), -cos(a))) / len + 0.5 : 0.0;
    } else if (kind == 1u) {
        float2 c = g.shape.zw * size;
        float2 r = max(M_SQRT2_F * max(c, size - c), float2(1e-6));
        t = length((q - c) / r);
    } else {
        float2 c = g.shape.zw * size;
        t = fract(atan2(q.x - c.x, -(q.y - c.y)) / (2.0 * M_PI_F) - g.shape.y);
    }
    float4 color = g.colors[g.count - 1u];
    if (t < g.at[0].x) {
        color = g.colors[0];
    } else {
        for (uint k = 1u; k < g.count; k++) {
            float b = g.at[k / 4u][k % 4u];
            if (t < b) {
                float a = g.at[(k - 1u) / 4u][(k - 1u) % 4u];
                color = mix(g.colors[k - 1u], g.colors[k], (t - a) / (b - a));
                break;
            }
        }
    }
    return premul(color);
}

static bool inside_core(float2 p, float4 rect, float4 radii, bool continuous) {
    float largest = max(max(radii.x, radii.y), max(radii.z, radii.w));
    float reach = (continuous ? CK[0] : 1.0) * largest;
    float2 centre = floor(p * 0.5) * 2.0 + 1.0;
    float2 inset = min(centre - rect.xy, rect.zw - centre);
    return all(abs(rect) <= 0x1p22f) && min(inset.x, inset.y) >= 2.0 && max(inset.x, inset.y) >= reach + 2.0;
}

static float4 quad_color(const thread Instance &q, float2 p, const device Grad *grads, const device Extra *extras) {
    if (q.tex == 0u) {
        return premul(q.color) * coverage_uniform(q, p);
    }
    const device Extra &shape = extras[q.tex - 1u];
    float4 radii = shape.a;
    float2 c = (q.rect.xy + q.rect.zw) * 0.5;
    bool left = p.x < c.x;
    bool top = p.y < c.y;
    float r = top ? (left ? radii.x : radii.y) : (left ? radii.w : radii.z);
    bool continuous = is_continuous(q);
    bool area = is_area(q) || (q.kind & 0x400u) != 0u;
    float alpha = coverage(q, p, radii);
    uint gradient = as_type<uint>(shape.b.x);
    float4 bg = gradient != 0u ? gradient_color(grads[gradient - 1u], p) : premul(q.color);
    if (shape.b.y == 0.0) {
        return bg * alpha;
    }
    const device Extra &extra = extras[q.tex];
    float4 bw = extra.a;
    float4 inner = float4(q.rect.x + bw.w, q.rect.y + bw.x, q.rect.z - bw.y, q.rect.w - bw.z);
    if (inside_core(p, inner, radii, continuous)) {
        return bg * alpha;
    }
    float2 irad = max(float2(r) - float2(left ? bw.w : bw.y, top ? bw.x : bw.z), 0.0);
    float in_border = 1.0 - edge_coverage(rrect_dist(p, inner, irad, continuous), area);
    float4 border = premul(extra.b) * in_border;
    return (border + bg * (1.0 - border.a)) * alpha;
}

static float gaussian(float x, float sigma) {
    return exp(-(x * x) / (2.0 * sigma * sigma)) / (2.50662827 * sigma);
}

static float2 erf2(float2 x) {
    float2 s = sign(x);
    float2 a = abs(x);
    float2 y = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    y *= y;
    return s - s / (y * y);
}

static float blur_along_x(float x, float y, float sigma, float r, float2 half_size) {
    float delta = min(half_size.y - r - abs(y), 0.0);
    float curved = half_size.x - r + sqrt(max(0.0, r * r - delta * delta));
    float2 integral = 0.5 + 0.5 * erf2((x + float2(-curved, curved)) * (M_SQRT1_2_F / sigma));
    return integral.y - integral.x;
}

static float4 shadow_color(const thread Instance &s, float2 p, const device Extra &extra, float4 radii) {
    if (inside_core(p, extra.a, extra.b, is_continuous(s))) {
        return 0.0;
    }
    float sigma = s.param;
    float2 half_size = (s.rect.zw - s.rect.xy) * 0.5;
    float2 pt = p - (s.rect.xy + s.rect.zw) * 0.5;
    float r = corner(radii, p, s.rect);
    float alpha;
    if (sigma < 0.25) {
        alpha = edge_coverage(rrect_dist(p, s.rect, float2(r), is_continuous(s)), is_area(s));
    } else {
        float start = clamp(-3.0 * sigma, pt.y - half_size.y, pt.y + half_size.y);
        float end = clamp(3.0 * sigma, pt.y - half_size.y, pt.y + half_size.y);
        float step = (end - start) / 6.0;
        float y = start + step * 0.5;
        alpha = 0.0;
        for (int k = 0; k < 6; k++) {
            alpha += blur_along_x(pt.x, pt.y - y, sigma, r, half_size) * gaussian(y, sigma) * step;
            y += step;
        }
    }
    float hr = corner(extra.b, p, extra.a);
    alpha *= 1.0 - edge_coverage(rrect_dist(p, extra.a, float2(hr), is_continuous(s)), is_area(s));
    return premul(s.color) * alpha;
}

static uint2 glyph_texel(const thread Instance &i, float2 p) {
    return uint2(as_type<ushort2>(i.param)) + uint2(p - i.rect.xy);
}

static float3 srgb_decode(float3 v) {
    return select(pow((v + 0.055) / 1.055, 2.4), v / 12.92, v <= 0.04045);
}

static float3 srgb_encode(float3 v) {
    v = clamp(v, 0.0, 1.0);
    return select(1.055 * pow(v, 1.0 / 2.4) - 0.055, v * 12.92, v <= 0.0031308);
}

static float4 p3_to_srgb(float4 c) {
    if (c.a <= 0.0) {
        return c;
    }
    const float3x3 m = float3x3(float3(1.2249401, -0.0420569, -0.0196376), float3(-0.2249404, 1.0420571, -0.0786361), float3(0.0, 0.0, 1.0982735));
    float3 lin = m * srgb_decode(c.rgb / c.a);
    return float4(srgb_encode(lin) * c.a, c.a);
}

static float3 srgb_decode_ext(float3 v) {
    return sign(v) * srgb_decode(abs(v));
}

static float3 srgb_encode_ext(float3 v) {
    float3 a = abs(v);
    return sign(v) * select(1.055 * pow(a, 1.0 / 2.4) - 0.055, a * 12.92, a <= 0.0031308);
}

static float4 p3_to_extended_srgb(float4 c) {
    if (c.a <= 0.0) {
        return c;
    }
    const float3x3 m = float3x3(float3(1.2249401, -0.0420569, -0.0196376), float3(-0.2249404, 1.0420571, -0.0786361), float3(0.0, 0.0, 1.0982735));
    float3 lin = m * srgb_decode_ext(c.rgb / c.a);
    return float4(srgb_encode_ext(lin) * c.a, c.a);
}

static float4 image_color(const thread Instance &i, float2 p, texture2d<half> t, const device Extra &extra, float cov) {
    constexpr sampler s(filter::linear, address::clamp_to_edge);
    if (cov == 0.0) {
        return 0.0;
    }
    uint bits = (i.kind >> 10) & 63u;
    float2 f = (p - i.rect.xy) / (i.rect.zw - i.rect.xy);
    float2 uv = mix(extra.a.xy, extra.a.zw, f);
    if ((bits & ~32u) == 0u && cov == 1.0) {
        float4 c = float4(t.sample(s, uv, level(0.0)));
        return bits == 0u ? at_opacity(c, i.color.a) : float4(c.rgb + (1.0 - c.a) * i.color.rgb, 1.0);
    }
    if (bits & 4u) {
        float2 inset = 0.5 / float2(t.get_width(), t.get_height());
        uv = clamp(uv, min(extra.a.xy, extra.a.zw) + inset, max(extra.a.xy, extra.a.zw) - inset);
    }
    float4 c = float4(t.sample(s, uv, level(0.0)));
    if (bits & 16u) {
        c = p3_to_extended_srgb(c);
    } else if (bits & 8u) {
        c = p3_to_srgb(c);
    }
    if (bits & 1u) {
        c.rgb = float3(dot(c.rgb, float3(0.2126, 0.7152, 0.0722)));
    }
    if (bits & 2u) {
        c = premul(extra.b) * c.a;
    }
    if (bits & 32u) {
        return float4(cov * (c.rgb + (1.0 - cov * c.a) * i.color.rgb), cov * (1.0 + c.a * (1.0 - cov)));
    }
    return at_opacity(c, i.color.a) * cov;
}

static float edge_fade(float2 p, float4 r, float4 f, float4 k) {
    float4 d = float4(p.y - r.y, r.z - p.x, r.w - p.y, p.x - r.x);
    float4 ramp = 1.0 - k * (1.0 - smoothstep(float4(0.0), max(f, float4(1e-6f)), d));
    float4 t = select(float4(1.0), ramp, f > 0.0);
    return t.x * t.y * t.z * t.w;
}

static half4 clipped(float4 c, VOut in, const device Clip *clips) {
    if (in.soft_clip) {
        const device Clip &k = clips[in.clip];
        if (any(k.radii != 0.0)) {
            float r = corner(k.radii, in.position.xy, k.rrect);
            c *= edge_coverage(rrect_dist(in.position.xy, k.rrect, float2(r), k.curve != 0u), k.curve == 1u);
        }
        if (any(k.fade != 0.0)) {
            c *= edge_fade(in.position.xy, k.frect, k.fade, k.strength);
            if (any(k.fade2 != 0.0)) {
                c *= edge_fade(in.position.xy, k.frect2, k.fade2, k.strength2);
            }
        }
    }
    c.a = max(c.a, min(max3(c.r, c.g, c.b), 1.0 / 255.0));
    return half4(c);
}

fragment half4 uber_fs(VOut in [[stage_in]],
                       const device Instance *insts [[buffer(0)]],
                       const device Clip *clips [[buffer(1)]],
                       const device Textures &tex [[buffer(2)]],
                       const device Grad *grads [[buffer(3)]],
                       const device Extra *extras [[buffer(4)]],
                       const device Instance *slabs [[buffer(5)]],
                       constant float4 &view [[buffer(6)]]) {
    if (in.opaque_fill.a == 1.0h) return in.opaque_fill;
    in.position.xy += view.zw;
    Instance i = ((in.iid & 0x80000000u) ? slabs : insts)[in.iid & 0x7fffffffu];
    i.rect += float4(0.0, in.dy, 0.0, in.dy);
    float2 p = in.position.xy;
    if (!in.soft_clip && (i.kind & 0xFFu) == QUAD && i.tex == 0u && i.color.a >= 0.0 && interior(i, p, i.param)) {
        return half4(premul(i.color));
    }
    float4 c;
    switch (i.kind & 0xFFu) {
        case QUAD:
            c = quad_color(i, p, grads, extras);
            break;
        case SHADOW:
            c = shadow_color(i, p, extras[i.tex - 1u], extras[i.tex].a);
            break;
        case MONO_GLYPH:
            c = premul(i.color) * float(tex.t[i.tex].read(glyph_texel(i, p)).r);
            break;
        case PATH: {
            uint gradient = as_type<uint>(i.param);
            float4 paint = gradient != 0u ? gradient_color(grads[gradient - 1u], p) : premul(i.color);
            uint2 origin = uint2(i.kind, i.tex) >> 16;
            c = paint * float(tex.t[i.tex & 0xffffu].read(origin + uint2(p - i.rect.xy)).r);
            break;
        }
        case COLOR_GLYPH:
            c = at_opacity(float4(tex.t[i.tex].read(glyph_texel(i, p))), i.color.a);
            break;
        default: {
            float4 radii = (i.kind & 0x10000u) ? extras[i.tex].a : float4(i.param);
            c = image_color(i, p, tex.t[i.kind >> 17], extras[i.tex - 1u], coverage(i, p, radii));
            break;
        }
    }
    return clipped(c, in, clips);
}

fragment half4 plain_fs(VOut in [[stage_in]],
                        const device Instance *insts [[buffer(0)]],
                        const device Textures &tex [[buffer(2)]],
                        const device Extra *extras [[buffer(4)]],
                        const device Instance *slabs [[buffer(5)]],
                        constant float4 &view [[buffer(6)]]) {
    if (in.opaque_fill.a == 1.0h) return in.opaque_fill;
    in.position.xy += view.zw;
    Instance i = ((in.iid & 0x80000000u) ? slabs : insts)[in.iid & 0x7fffffffu];
    i.rect += float4(0.0, in.dy, 0.0, in.dy);
    float2 p = in.position.xy;
    uint kind = i.kind & 0xFFu;
    if (kind == QUAD) {
        if (i.param == 0.0) {
            return half4(premul(i.color));
        }
        return half4(premul(i.color) * coverage_uniform(i, p));
    }
    if (kind == IMAGE) {
        return half4(image_color(i, p, tex.t[i.kind >> 17], extras[i.tex - 1u], coverage_uniform(i, p)));
    }
    if (kind == MONO_GLYPH) {
        return half4(premul(i.color) * float(tex.t[i.tex].read(glyph_texel(i, p)).r));
    }
    return half4(float4(tex.t[i.tex].read(glyph_texel(i, p))) * i.color.a);
}

fragment half4 backdrop_fs(VOut in [[stage_in]],
                           const device Instance *insts [[buffer(0)]],
                           const device Clip *clips [[buffer(1)]],
                           const device Extra *extras [[buffer(4)]],
                           constant float4 &view [[buffer(6)]],
                           texture2d<half> blurred [[texture(0)]]) {
    constexpr sampler s(coord::pixel, filter::linear, address::clamp_to_edge);
    in.position.xy += view.zw;
    Instance i = insts[in.iid];
    const device Extra &extra = extras[i.tex - 1u];
    float2 p = in.position.xy;
    float2 t = clamp((p - extra.a.xy) * extra.a.z, float2(0.5), extra.b.xy - 0.5);
    return clipped(float4(blurred.sample(s, t)) * coverage(i, p, extras[i.tex].a), in, clips);
}

struct PathOut {
    float4 position [[position]];
};

vertex PathOut path_vs(uint vid [[vertex_id]],
                       const device float2 *verts [[buffer(0)]],
                       constant float2 &size [[buffer(1)]]) {
    PathOut out;
    out.position = float4(verts[vid] / size * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return out;
}

fragment half4 path_fs() {
    return half4(1.0);
}

struct Down {
    int2 src_origin;
    int2 src_size;
    int2 dst_size;
    int factor;
    int pad;
};

static half4 down_sample(texture2d<half, access::read> src, constant Down &u, uint2 gid) {
    int2 base = u.src_origin + int2(gid) * u.factor;
    int2 hi = u.src_size - 1;
    half4 c = src.read(uint2(clamp(base, int2(0), hi)));
    if (u.factor == 2) {
        c += src.read(uint2(clamp(base + int2(1, 0), int2(0), hi)));
        c += src.read(uint2(clamp(base + int2(0, 1), int2(0), hi)));
        c += src.read(uint2(clamp(base + int2(1, 1), int2(0), hi)));
        c *= 0.25h;
    }
    return c;
}

kernel void blur_down(texture2d<half, access::read> src [[texture(0)]],
                      texture2d<half, access::write> dst [[texture(1)]],
                      constant Down &u [[buffer(0)]],
                      uint2 gid [[thread_position_in_grid]]) {
    if (gid.x < uint(u.dst_size.x) && gid.y < uint(u.dst_size.y)) {
        dst.write(down_sample(src, u, gid), gid);
    }
}

kernel void blur_down16(texture2d<half, access::read> src [[texture(0)]],
                        texture2d<half, access::write> dst [[texture(1)]],
                        constant Down &u [[buffer(0)]],
                        uint2 gid [[thread_position_in_grid]],
                        uint2 q [[thread_position_in_threadgroup]]) {
    threadgroup half4 tile[16][16];
    tile[q.y][q.x] = down_sample(src, u, gid);
    for (uint d = 1; d < 8; d *= 2) {
        threadgroup_barrier(mem_flags::mem_threadgroup);
        if (((q.x | q.y) & (2 * d - 1)) == 0) {
            uint x = gid.x + d < uint(u.dst_size.x) ? q.x + d : q.x;
            uint y = gid.y + d < uint(u.dst_size.y) ? q.y + d : q.y;
            half4 c = tile[q.y][q.x];
            c += tile[q.y][x];
            c += tile[y][q.x];
            c += tile[y][x];
            tile[q.y][q.x] = c * 0.25h;
        }
    }
    if (((q.x | q.y) & 7) == 0) {
        dst.write(tile[q.y][q.x], gid / 8);
    }
}

struct Gauss {
    int2 size;
    int2 dir;
    float sigma;
    int radius;
    int2 pad;
};

static half4 blur_axis(texture2d<half, access::read> src, constant Gauss &u, uint2 gid, thread float &weight) {
    int2 hi = u.size - 1;
    float4 sum = 0.0;
    weight = 0.0;
    for (int k = -u.radius; k <= u.radius; k++) {
        float w = exp(-float(k * k) / (2.0 * u.sigma * u.sigma));
        sum += w * float4(src.read(uint2(clamp(int2(gid) + u.dir * k, int2(0), hi))));
        weight += w;
    }
    return half4(sum / weight);
}

kernel void blur_gauss(texture2d<half, access::read> src [[texture(0)]],
                       texture2d<half, access::write> dst [[texture(1)]],
                       constant Gauss &u [[buffer(0)]],
                       uint2 gid [[thread_position_in_grid]]) {
    float weight;
    dst.write(blur_axis(src, u, gid, weight), gid);
}

kernel void blur_strip(texture2d<half, access::read> src [[texture(0)]],
                       texture2d<half, access::write> dst [[texture(1)]],
                       constant Gauss &u [[buffer(0)]],
                       uint2 gid [[thread_position_in_grid]],
                       uint2 q [[thread_position_in_threadgroup]]) {
    threadgroup half4 tile[16][16];
    float weight;
    tile[q.y][q.x] = blur_axis(src, u, gid, weight);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    float4 sum = 0.0;
    for (int k = -u.radius; k <= u.radius; k++) {
        float w = exp(-float(k * k) / (2.0 * u.sigma * u.sigma));
        sum += w * float4(tile[clamp(int(q.y) + k, 0, u.size.y - 1)][q.x]);
    }
    dst.write(half4(sum / weight), gid);
}

struct Placement {
    float4 rect;
    float2 center;
    float2 to;
    float2 turn;
    float2 viewport;
    float2 size;
    float texel;
    float tilt_sin;
    float tilt_cos;
};
static_assert(sizeof(Placement) == 80, "Placement must be the size of Placement in gpu/mod.rs");

struct EffectOut {
    float4 position [[position]];
    float2 uv;
    float2 size [[flat]];
    uint iid [[flat]];
};

vertex EffectOut effect_vs(uint vid [[vertex_id]],
                           uint iid [[instance_id]],
                           constant float2 &viewport [[buffer(2)]],
                           constant Placement &g [[buffer(6)]]) {
    float2 p = float2((vid & 1) ? g.rect.z : g.rect.x, (vid & 2) ? g.rect.w : g.rect.y);
    float2 q = p - g.center;
    float w = 1.0 - q.y * g.tilt_sin;
    float2 t = float2(q.x, q.y * g.tilt_cos);
    float2 at = g.to * w + float2(g.turn.x * t.x - g.turn.y * t.y, g.turn.y * t.x + g.turn.x * t.y);
    EffectOut out;
    out.position = float4(at / viewport * float2(2.0, -2.0) + float2(-w, w), 0.0, w);
    out.uv = (p - g.rect.xy) * g.texel;
    out.size = g.size;
    out.iid = iid;
    return out;
}

fragment half4 effect_fs(EffectOut in [[stage_in]],
                         const device Instance *insts [[buffer(0)]],
                         const device Clip *clips [[buffer(1)]],
                         texture2d<half> picture [[texture(0)]]) {
    constexpr sampler s(coord::pixel, filter::linear, address::clamp_to_edge);
    const device Instance &i = insts[in.iid];
    VOut v;
    v.position = in.position;
    v.iid = in.iid;
    v.dy = 0.0;
    v.clip = i.clip;
    v.soft_clip = true;
    v.opaque_fill = half4(0.0h);
    float2 t = clamp(in.uv, float2(0.5), in.size - 0.5);
    return clipped(float4(picture.sample(s, t)) * i.color.a, v, clips);
}

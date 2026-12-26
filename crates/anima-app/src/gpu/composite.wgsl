// Draws layer tiles into the canvas texture. Everything is premultiplied and
// blended in gamma space. The blend functions mirror anima-core/src/blend.rs.

struct Canvas { size: vec2f }
@group(0) @binding(0) var<uniform> canvas: Canvas;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(2) @binding(0) var backdrop: texture_2d<f32>;

// Set in `mode` when the source only shows where the target has paint.
const ATOP = 256u;
// The source is moved: `back0` and `back1` lead from the canvas to it.
const MOVED = 512u;
// There is no source, only one colour: `back0` and the first of `back1`.
const SOLID = 1024u;
const ERASE = 28u;

struct Inst {
    @location(0) dst: vec2f,       // canvas pixels
    @location(1) src: vec2f,       // atlas pixels
    @location(2) size: vec2f,
    @location(3) tint: vec4f,      // colour, amount; for Erase: what it reveals
    @location(4) opacity: f32,
    @location(5) mode: u32,
    @location(6) back0: vec3f,
    @location(7) back1: vec3f,
}
struct V {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) offset: vec2f, // canvas -> atlas
    @location(1) @interpolate(flat) tint: vec4f,
    @location(2) @interpolate(flat) opacity: f32,
    @location(3) @interpolate(flat) mode: u32,
    @location(4) @interpolate(flat) back0: vec3f,
    @location(5) @interpolate(flat) back1: vec3f,
}

fn corner(i: u32) -> vec2f { return vec2f(f32(i & 1u), f32(i >> 1u)); }

fn place(p: vec2f) -> vec4f {
    return vec4f(p.x / canvas.size.x * 2.0 - 1.0, 1.0 - p.y / canvas.size.y * 2.0, 0.0, 1.0);
}

@vertex fn vs_tile(@builtin(vertex_index) i: u32, t: Inst) -> V {
    return V(place(t.dst + corner(i) * t.size), t.src - t.dst, t.tint, t.opacity, t.mode, t.back0, t.back1);
}

// Catmull-Rom, as in anima-core/src/pic.rs.
fn kernel(at: f32) -> f32 {
    let x = abs(at);
    if (x < 1.0) { return (1.5 * x - 2.5) * x * x + 1.0; }
    if (x < 2.0) { return ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0; }
    return 0.0;
}

// The average of a block of source pixels.
fn block(at: vec2i, size: vec2i) -> vec4f {
    let end = vec2i(textureDimensions(atlas));
    let start = at * size;
    let step = max(size / 8, vec2i(1));
    var sum = vec4f(0.0);
    for (var y = 0; y < size.y; y += step.y) {
        for (var x = 0; x < size.x; x += step.x) {
            let p = start + vec2i(x, y);
            if (all(p >= vec2i(0)) && all(p < end)) { sum += textureLoad(atlas, p, 0); }
        }
    }
    let n = size / step;
    return sum / f32(n.x * n.y);
}

// The moved source at a pixel of the canvas. What gets smaller is averaged:
// first in blocks, then by a wider kernel.
fn moved(v: V) -> vec4f {
    let at = vec3f(v.pos.xy, 1.0);
    let shrink = max(vec2f(length(v.back0.xy), length(v.back1.xy)), vec2f(1.0));
    let half = min(floor(log2(shrink)), vec2f(10.0));
    let size = exp2(half);
    let wide = shrink / size;
    let c = vec2f(dot(v.back0, at), dot(v.back1, at)) / size - 0.5;
    let first = vec2i(floor(c - 2.0 * wide)) + 1;
    let n = clamp(vec2i(ceil(c + 2.0 * wide)) - first, vec2i(1), vec2i(9));
    var out = vec4f(0.0);
    var sum = vec2f(0.0);
    for (var x = 0; x < n.x; x++) { sum.x += kernel((f32(first.x + x) - c.x) / wide.x); }
    for (var y = 0; y < n.y; y++) {
        let wy = kernel((f32(first.y + y) - c.y) / wide.y);
        sum.y += wy;
        for (var x = 0; x < n.x; x++) {
            let w = wy * kernel((f32(first.x + x) - c.x) / wide.x);
            if (w != 0.0) { out += block(first + vec2i(x, y), vec2i(size)) * w; }
        }
    }
    out = clamp(out / (sum.x * sum.y), vec4f(0.0), vec4f(1.0));
    return min(out, vec4f(out.a));
}

fn texel(v: V) -> vec4f {
    if ((v.mode & SOLID) != 0u) { return vec4f(v.back0, v.back1.x); }
    if ((v.mode & MOVED) != 0u) { return moved(v); }
    return textureLoad(atlas, vec2i(floor(v.pos.xy) + v.offset), 0);
}

fn source(v: V) -> vec4f {
    let c = texel(v);
    return vec4f(mix(c.rgb, v.tint.rgb * c.a, v.tint.a), c.a) * v.opacity;
}

@fragment fn fs_normal(v: V) -> @location(0) vec4f { return source(v); }

// For the cross-fade of a pass-through folder; the blend unit does the mixing.
@fragment fn fs_copy(v: V) -> @location(0) vec4f { return texel(v); }

// Paper: fills the whole target, limited by the scissor.
@vertex fn vs_fill(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(corner(i) * 2.0 - 1.0, 0.0, 1.0);
}
@group(1) @binding(0) var<uniform> paper: vec4f;
@fragment fn fs_fill() -> @location(0) vec4f { return paper; }

const HALF = 128.0 / 255.0;

fn hard_light(b: f32, s: f32) -> f32 {
    if (s <= 0.5) { return 2.0 * b * s; }
    let t = 2.0 * s - 1.0;
    return b + t - b * t;
}
fn dodge(b: f32, s: f32) -> f32 {
    if (b <= 0.0) { return 0.0; }
    if (s >= 1.0) { return 1.0; }
    return min(b / (1.0 - s), 1.0);
}
fn burn(b: f32, s: f32) -> f32 {
    if (b >= 1.0) { return 1.0; }
    if (s <= 0.0) { return 0.0; }
    return 1.0 - min((1.0 - b) / s, 1.0);
}

fn channel(mode: u32, b: f32, s: f32) -> f32 {
    switch mode {
        case 1u { return b * s; }
        case 2u { return b + s - b * s; }
        case 3u { return hard_light(s, b); }
        case 4u { return min(b, s); }
        case 5u { return max(b, s); }
        case 6u { return dodge(b, s); }
        case 7u { return burn(b, s); }
        case 8u { return hard_light(b, s); }
        case 9u {
            if (s <= 0.5) { return b - (1.0 - 2.0 * s) * b * (1.0 - b); }
            var d = sqrt(b);
            if (b <= 0.25) { d = ((16.0 * b - 12.0) * b + 4.0) * b; }
            return b + (2.0 * s - 1.0) * (d - b);
        }
        case 10u { return abs(b - s); }
        case 11u { return b + s - 2.0 * b * s; }
        case 12u { return min(b + s, 1.0); }
        case 13u { return max(b - s, 0.0); }
        case 14u { return max(b + s - 1.0, 0.0); }
        case 15u {
            if (s <= 0.5) { return burn(b, 2.0 * s); }
            return dodge(b, 2.0 * s - 1.0);
        }
        case 16u { return clamp(b + 2.0 * s - 1.0, 0.0, 1.0); }
        case 17u {
            if (s <= 0.5) { return min(b, 2.0 * s); }
            return max(b, 2.0 * s - 1.0);
        }
        case 18u { return select(0.0, 1.0, b + s > 0.9999); }
        case 19u {
            if (b <= 0.0) { return 0.0; }
            if (b >= s) { return 1.0; }
            return b / s;
        }
        case 20u { return clamp(b - s + HALF, 0.0, 1.0); }
        case 21u { return clamp(b + s - HALF, 0.0, 1.0); }
        default { return s; }
    }
}

fn lum(c: vec3f) -> f32 { return dot(c, vec3f(0.3, 0.59, 0.11)); }
fn sat(c: vec3f) -> f32 { return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b)); }
fn set_lum(c0: vec3f, l: f32) -> vec3f {
    let c = c0 + (l - lum(c0));
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    if (n < 0.0) { return l + (c - l) * l / (l - n); }
    if (x > 1.0) { return l + (c - l) * (1.0 - l) / (x - l); }
    return c;
}
fn set_sat(c: vec3f, s: f32) -> vec3f {
    let range = sat(c);
    if (range <= 0.0) { return vec3f(0.0); }
    return (c - min(c.r, min(c.g, c.b))) * s / range;
}

fn mix_mode(mode: u32, b: vec3f, s: vec3f) -> vec3f {
    switch mode {
        case 22u { return select(b, s, lum(s) < lum(b)); }
        case 23u { return select(b, s, lum(s) > lum(b)); }
        case 24u { return set_lum(set_sat(s, sat(b)), lum(b)); }
        case 25u { return set_lum(set_sat(b, sat(s)), lum(b)); }
        case 26u { return set_lum(s, lum(b)); }
        case 27u { return set_lum(b, lum(s)); }
        default { return vec3f(channel(mode, b.r, s.r), channel(mode, b.g, s.g), channel(mode, b.b, s.b)); }
    }
}

@fragment fn fs_blend(v: V) -> @location(0) vec4f {
    let d = textureLoad(backdrop, vec2i(v.pos.xy), 0);
    let mode = v.mode & 255u;
    if (mode == ERASE) {
        let a = texel(v).a * v.opacity;
        return mix(d, v.tint, a);
    }
    let s = source(v);
    let atop = (v.mode & ATOP) != 0u;
    let bare = select(1.0 - d.a, 0.0, atop);
    let alpha = select(s.a + d.a - s.a * d.a, d.a, atop);
    if (s.a <= 0.0 || d.a <= 0.0) {
        return vec4f(s.rgb * select(1.0, d.a, atop) + d.rgb * (1.0 - s.a), alpha);
    }
    let b = min(d.rgb / d.a, vec3f(1.0));
    let c = min(s.rgb / s.a, vec3f(1.0));
    return vec4f(s.rgb * bare + d.rgb * (1.0 - s.a) + s.a * d.a * mix_mode(mode, b, c), alpha);
}

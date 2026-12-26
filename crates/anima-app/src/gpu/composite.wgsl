// Draws layer tiles into the canvas texture. Everything is premultiplied and
// blended in gamma space. The blend functions mirror anima-core/src/blend.rs.

struct Canvas { size: vec2f }
@group(0) @binding(0) var<uniform> canvas: Canvas;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(2) @binding(0) var backdrop: texture_2d<f32>;

const TILE = 128.0;

struct Inst {
    @location(0) dst: vec2f,       // canvas pixels
    @location(1) src: vec2f,       // atlas pixels
    @location(2) tint: vec4f,      // colour, amount
    @location(3) opacity: f32,
    @location(4) mode: u32,
}
struct V {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) offset: vec2f, // canvas -> atlas
    @location(1) @interpolate(flat) tint: vec4f,
    @location(2) @interpolate(flat) opacity: f32,
    @location(3) @interpolate(flat) mode: u32,
}

fn corner(i: u32) -> vec2f { return vec2f(f32(i & 1u), f32(i >> 1u)); }

fn place(p: vec2f) -> vec4f {
    return vec4f(p.x / canvas.size.x * 2.0 - 1.0, 1.0 - p.y / canvas.size.y * 2.0, 0.0, 1.0);
}

@vertex fn vs_tile(@builtin(vertex_index) i: u32, t: Inst) -> V {
    return V(place(t.dst + corner(i) * TILE), t.src - t.dst, t.tint, t.opacity, t.mode);
}

fn source(v: V) -> vec4f {
    let c = textureLoad(atlas, vec2i(floor(v.pos.xy) + v.offset), 0);
    return vec4f(mix(c.rgb, v.tint.rgb * c.a, v.tint.a), c.a) * v.opacity;
}

@fragment fn fs_normal(v: V) -> @location(0) vec4f { return source(v); }

// Paper: fills the whole target, limited by the scissor.
@vertex fn vs_fill(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(corner(i) * 2.0 - 1.0, 0.0, 1.0);
}
@group(1) @binding(0) var<uniform> paper: vec4f;
@fragment fn fs_fill() -> @location(0) vec4f { return paper; }

fn hard_light(b: f32, s: f32) -> f32 {
    if (s <= 0.5) { return 2.0 * b * s; }
    let t = 2.0 * s - 1.0;
    return b + t - b * t;
}

fn channel(mode: u32, b: f32, s: f32) -> f32 {
    switch mode {
        case 1u { return b * s; }
        case 2u { return b + s - b * s; }
        case 3u { return hard_light(s, b); }
        case 4u { return min(b, s); }
        case 5u { return max(b, s); }
        case 6u {
            if (b <= 0.0) { return 0.0; }
            if (s >= 1.0) { return 1.0; }
            return min(b / (1.0 - s), 1.0);
        }
        case 7u {
            if (b >= 1.0) { return 1.0; }
            if (s <= 0.0) { return 0.0; }
            return 1.0 - min((1.0 - b) / s, 1.0);
        }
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
        default { return s; }
    }
}

@fragment fn fs_blend(v: V) -> @location(0) vec4f {
    let s = source(v);
    let d = textureLoad(backdrop, vec2i(v.pos.xy), 0);
    var rgb = s.rgb + d.rgb * (1.0 - s.a);
    if (s.a > 0.0 && d.a > 0.0) {
        let b = min(d.rgb / d.a, vec3f(1.0));
        let c = min(s.rgb / s.a, vec3f(1.0));
        let m = vec3f(channel(v.mode, b.r, c.r), channel(v.mode, b.g, c.g), channel(v.mode, b.b, c.b));
        rgb = s.rgb * (1.0 - d.a) + d.rgb * (1.0 - s.a) + s.a * d.a * m;
    }
    return vec4f(rgb, s.a + d.a - s.a * d.a);
}

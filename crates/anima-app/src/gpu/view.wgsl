// Shows the composited canvas on screen: panned, zoomed, rotated, flipped.

struct View {
    // Canvas pixels -> clip space, as two rows of an affine matrix.
    row0: vec4f,
    row1: vec4f,
    size: vec2f,
    // Screen pixels per canvas pixel.
    zoom: f32,
    // 1 when the framebuffer expects linear colour.
    linear: f32,
}
@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var canvas: texture_2d<f32>;
@group(0) @binding(2) var smooth_: sampler;

struct V { @builtin(position) pos: vec4f, @location(0) p: vec2f }

@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
    let p = vec2f(f32(i & 1u), f32(i >> 1u)) * view.size;
    let h = vec3f(p, 1.0);
    return V(vec4f(dot(view.row0.xyz, h), dot(view.row1.xyz, h), 0.0, 1.0), p);
}

fn tap(p: vec2f) -> vec4f { return textureSampleLevel(canvas, smooth_, p / view.size, 0.0); }

@fragment fn fs(v: V) -> @location(0) vec4f {
    var c = vec4f(0.0);
    if (view.zoom >= 1.0) {
        // Crisp pixels with edges anti-aliased to exactly one screen pixel.
        let t = v.p - 0.5;
        let i = floor(t);
        let f = clamp((t - i - 0.5) * view.zoom + 0.5, vec2f(0.0), vec2f(1.0));
        c = tap(i + 0.5 + f);
    } else {
        // Average the whole footprint so thin lines never shimmer or vanish.
        let foot = 1.0 / view.zoom;
        let n = i32(clamp(ceil(foot * 0.5 + 0.25), 1.0, 6.0));
        for (var y = 0; y < n; y++) {
            for (var x = 0; x < n; x++) {
                let o = (vec2f(f32(x), f32(y)) + 0.5) / f32(n) - 0.5;
                c += tap(clamp(v.p + o * foot, vec2f(0.5), view.size - 0.5));
            }
        }
        c /= f32(n * n);
    }
    let q = floor(v.pos.xy / 10.0);
    let check = select(0.42, 0.5, (i32(q.x) + i32(q.y)) % 2 == 0);
    var rgb = c.rgb + check * (1.0 - c.a);
    if (view.linear > 0.5) {
        rgb = select(pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb / 12.92, rgb <= vec3f(0.04045));
    }
    return vec4f(rgb, 1.0);
}

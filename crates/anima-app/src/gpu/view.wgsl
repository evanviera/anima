// Shows the composited canvas on screen: panned, zoomed, rotated, flipped.
// Places on the paper are in canvas pixels. All rectangles are (x0, y0, x1, y1).

struct View {
    // Paper -> clip space, as two rows of an affine matrix. The last numbers
    // are where the picture is on screen, if it is drawn somewhere else.
    row0: vec4f,
    row1: vec4f,
    // Paper -> the frame that ends up in the film, 0..1 in both directions.
    // The last number is 1 if there is no paper around the frame.
    frame0: vec4f,
    frame1: vec4f,
    // The finished picture, 0..1 in both directions -> paper.
    paper0: vec4f,
    paper1: vec4f,
    // What to draw.
    quad: vec4f,
    // The part of the paper that the canvas texture has.
    area: vec4f,
    // Colours on one side of the edge of this do not run into the other.
    inner: vec4f,
    // The part of the paper that the picture from before has.
    before: vec4f,
    // Colour of the paper where there is no texture.
    paper: vec4f,
    // Colour behind everything, and how much of it shows outside the frame.
    around: vec4f,
    // Screen pixels per paper pixel, and size of the frame in screen pixels.
    zoom: f32,
    // 1 when the framebuffer expects linear colour.
    linear: f32,
    frame_size: vec2f,
    // Of the finished picture: its size, screen pixels per pixel of it (less
    // than 0 to show them as squares), and whether to show what has changed on
    // the paper since then.
    final_size: vec2f,
    final_zoom: f32,
    changes: f32,
}
@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var canvas: texture_2d<f32>;
@group(0) @binding(2) var smooth_: sampler;
@group(1) @binding(0) var finished: texture_2d<f32>;
@group(1) @binding(1) var before: texture_2d<f32>;

// `p` is on the paper, `q` in the finished picture.
struct V { @builtin(position) pos: vec4f, @location(0) p: vec2f, @location(1) q: vec2f }

fn corner(i: u32) -> vec2f { return vec2f(f32(i & 1u), f32(i >> 1u)); }
fn place(p: vec2f) -> vec4f {
    let h = vec3f(p, 1.0);
    return vec4f(dot(view.row0.xyz, h), dot(view.row1.xyz, h), 0.0, 1.0);
}

@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
    let p = mix(view.quad.xy, view.quad.zw, corner(i));
    return V(place(p), p, vec2f(0.0));
}
@vertex fn vs_final(@builtin(vertex_index) i: u32) -> V {
    let h = vec3f(corner(i), 1.0);
    let p = vec2f(dot(view.paper0.xyz, h), dot(view.paper1.xyz, h));
    return V(place(p), p, corner(i));
}

fn within(p: vec2f, r: vec4f) -> bool { return all(p >= r.xy) && all(p < r.zw); }

// The colour of a picture at `p`, seen at `zoom`.
fn look(t: texture_2d<f32>, area: vec4f, edge: vec4f, p: vec2f, zoom: f32) -> vec4f {
    let lo = edge.xy + 0.5;
    let hi = edge.zw - 0.5;
    let size = area.zw - area.xy;
    if (zoom >= 1.0) {
        // Crisp pixels with edges anti-aliased to exactly one screen pixel.
        let q = p - 0.5;
        let i = floor(q);
        let f = clamp((q - i - 0.5) * zoom + 0.5, vec2f(0.0), vec2f(1.0));
        return textureSampleLevel(t, smooth_, (clamp(i + 0.5 + f, lo, hi) - area.xy) / size, 0.0);
    }
    // Average the whole footprint so thin lines never shimmer or vanish.
    var c = vec4f(0.0);
    let foot = 1.0 / zoom;
    let n = i32(clamp(ceil(foot * 0.5 + 0.25), 1.0, 6.0));
    for (var y = 0; y < n; y++) {
        for (var x = 0; x < n; x++) {
            let o = (vec2f(f32(x), f32(y)) + 0.5) / f32(n) - 0.5;
            c += textureSampleLevel(t, smooth_, (clamp(p + o * foot, lo, hi) - area.xy) / size, 0.0);
        }
    }
    return c / f32(n * n);
}

fn on_paper(t: texture_2d<f32>, area: vec4f, p: vec2f) -> vec4f {
    if (!within(p, area)) { return view.paper; }
    var edge = area;
    if (within(p, view.inner)) {
        edge = vec4f(max(area.xy, view.inner.xy), min(area.zw, view.inner.zw));
    }
    return look(t, area, edge, p, view.zoom);
}

fn checks(at: vec2f) -> vec3f {
    let q = floor((at + vec2f(view.row0.w, view.row1.w)) / 10.0);
    return vec3f(select(0.42, 0.5, (i32(q.x) + i32(q.y)) % 2 == 0));
}

fn shown(c: vec3f) -> vec4f {
    var rgb = c;
    if (view.linear > 0.5) {
        rgb = select(pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb / 12.92, rgb <= vec3f(0.04045));
    }
    return vec4f(rgb, 1.0);
}

// A frame that is kept, just as it was on screen.
@vertex fn vs_kept(@builtin(vertex_index) i: u32) -> V {
    let q = corner(i);
    return V(vec4f(q.x * 2.0 - 1.0, 1.0 - q.y * 2.0, 0.0, 1.0), vec2f(0.0), q);
}
@fragment fn fs_kept(v: V) -> @location(0) vec4f {
    return textureSampleLevel(finished, smooth_, v.q, 0.0);
}

@fragment fn fs(v: V) -> @location(0) vec4f {
    let c = on_paper(canvas, view.area, v.p);
    let h = vec3f(v.p, 1.0);
    let q = vec2f(dot(view.frame0.xyz, h), dot(view.frame1.xyz, h));
    let d = clamp((0.5 - abs(q - 0.5)) * view.frame_size + 0.5, vec2f(0.0), vec2f(1.0));
    let inside = d.x * d.y;
    // Without a camera in use, what is around the frame has no paper.
    var under = checks(v.pos.xy);
    if (view.frame0.w > 0.5) { under = mix(view.around.rgb, under, inside); }
    let rgb = c.rgb + under * (1.0 - c.a);
    return shown(mix(mix(rgb, view.around.rgb, view.around.a), rgb, inside));
}

@fragment fn fs_final(v: V) -> @location(0) vec4f {
    let q = v.q * view.final_size;
    let all_ = vec4f(0.0, 0.0, view.final_size);
    var c = vec4f(0.0);
    if (view.final_zoom > 1.0) {
        // Smaller than the screen: smoothly enlarged.
        c = textureSampleLevel(finished, smooth_, v.q, 0.0);
    } else {
        c = look(finished, all_, all_, q, abs(view.final_zoom));
    }
    let under = checks(v.pos.xy);
    var rgb = c.rgb + under * (1.0 - c.a);
    if (view.changes > 0.5) {
        // Paint that is newer than the finished picture lies on top of it.
        let now = on_paper(canvas, view.area, v.p);
        let old = on_paper(before, view.before, v.p);
        let d = abs(now - old);
        let k = clamp(max(max(d.r, d.g), max(d.b, d.a)) * 8.0 - 0.02, 0.0, 1.0);
        rgb = mix(rgb, now.rgb + under * (1.0 - now.a), k);
    }
    return shown(rgb);
}

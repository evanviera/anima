//! Built-in brushes. Tips and grain are generated, so there are no asset
//! files to ship and every platform draws identical pixels.

use super::*;

/// Smooth tileable value noise in 0..=1.
fn noise(w: usize, h: usize, cell: usize, seed: u64) -> Vec<f32> {
    let (gw, gh) = ((w / cell).max(1), (h / cell).max(1));
    let mut rng = Rng::new(seed);
    let grid: Vec<f32> = (0..gw * gh).map(|_| rng.unit()).collect();
    let at = |x: usize, y: usize| grid[(y % gh) * gw + x % gw];
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 * gw as f32 / w as f32, y as f32 * gh as f32 / h as f32);
            let (ix, iy, ax, ay) = (fx as usize, fy as usize, ease(fx.fract()), ease(fy.fract()));
            let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
            let bot = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
            out.push(top + (bot - top) * ay);
        }
    }
    out
}

fn to_bytes(v: impl IntoIterator<Item = f32>) -> Vec<u8> {
    v.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect()
}

fn paper(id: &str, coarse: usize, contrast: f32, seed: u64) -> Arc<Pattern> {
    let (w, h) = (256, 256);
    let layers = [noise(w, h, coarse, seed), noise(w, h, (coarse / 2).max(1), seed + 1), noise(w, h, 1, seed + 2)];
    let data = to_bytes((0..w * h).map(|i| {
        let v = layers[0][i] * 0.45 + layers[1][i] * 0.35 + layers[2][i] * 0.2;
        (v - 0.5) * contrast + 0.5
    }));
    Arc::new(Pattern { id: id.into(), name: id.into(), w, h, data })
}

/// A round tip eaten away by grain.
fn grainy_tip(n: usize, cell: usize, amount: f32, softness: f32, seed: u64) -> Arc<TipBitmap> {
    let grain = noise(n, n, cell, seed);
    let fine = noise(n, n, 1, seed + 9);
    let c = n as f32 / 2.0;
    let data = to_bytes((0..n * n).map(|i| {
        let (x, y) = ((i % n) as f32 + 0.5 - c, (i / n) as f32 + 0.5 - c);
        let d = x.hypot(y) / c;
        let body = ((1.0 - d) / softness).clamp(0.0, 1.0);
        let g = grain[i] * 0.7 + fine[i] * 0.3;
        body * (1.0 - amount * (1.0 - ((g - 0.35) * 3.0).clamp(0.0, 1.0)))
    }));
    Arc::new(TipBitmap::new(n, n, data))
}

/// A thin row of bristles, painted across the stroke direction.
fn bristle_tip(w: usize, h: usize, seed: u64) -> Arc<TipBitmap> {
    let mut rng = Rng::new(seed);
    let mut data = vec![0f32; w * h];
    for _ in 0..w * 2 / 3 {
        let (cx, cy) = (rng.unit() * w as f32, (0.5 + rng.signed() * 0.32) * h as f32);
        let (r, ink) = (1.0 + rng.unit() * 2.6, 0.35 + 0.65 * rng.unit());
        for y in (cy - r - 1.0).max(0.0) as usize..((cy + r + 2.0) as usize).min(h) {
            for x in (cx - r - 1.0).max(0.0) as usize..((cx + r + 2.0) as usize).min(w) {
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                let v = (r - d + 0.5).clamp(0.0, 1.0) * ink;
                data[y * w + x] = data[y * w + x].max(v);
            }
        }
    }
    Arc::new(TipBitmap::new(w, h, to_bytes(data)))
}

fn textured(pattern: &Arc<Pattern>, mode: MaskBlend, depth: f32) -> Option<Texture> {
    Some(Texture {
        pattern: pattern.clone(),
        scale: 1.0,
        invert: false,
        brightness: 0.0,
        contrast: 0.0,
        mode,
        depth,
        depth_dynamics: Dynamic::OFF,
        each_tip: false,
    })
}

/// The factory brush set. The first entry is the default brush.
pub fn builtin() -> Vec<Brush> {
    let tooth = paper("Paper tooth", 4, 2.2, 11);
    let rough = paper("Rough paper", 8, 3.2, 23);
    let mut out = Vec::new();
    let mut add = |name: &str, group: &str, shape: Shape, f: &dyn Fn(&mut Brush)| {
        let mut b = Brush::new(name, group, shape);
        f(&mut b);
        out.push(b);
    };

    add("Animation Pencil", "Sketch", Shape::sampled(grainy_tip(64, 5, 0.55, 0.45, 3), 7.0, 0.14), &|b| {
        b.dynamics.size = Dynamic::pressure(0.35);
        b.dynamics.angle.jitter = 1.0;
        b.flow = 0.75;
        b.flow_dynamics = Dynamic::pressure(0.05);
        b.texture = textured(&tooth, MaskBlend::LinearHeight, 0.55);
    });
    add("Rough Blue Pencil", "Sketch", Shape::sampled(grainy_tip(64, 4, 0.8, 0.6, 5), 16.0, 0.12), &|b| {
        b.dynamics.size = Dynamic::pressure(0.6);
        b.dynamics.angle.jitter = 1.0;
        b.flow = 0.35;
        b.flow_dynamics = Dynamic::pressure(0.0);
        b.texture = textured(&tooth, MaskBlend::Subtract, 0.6);
    });
    add("Charcoal", "Sketch", Shape::sampled(grainy_tip(128, 6, 0.95, 0.35, 8), 42.0, 0.1), &|b| {
        b.shape.roundness = 0.6;
        b.dynamics.angle.jitter = 0.25;
        b.dynamics.size = Dynamic::pressure(0.5);
        b.flow = 0.45;
        b.flow_dynamics = Dynamic::pressure(0.05);
        b.texture = textured(&rough, MaskBlend::Height, 0.85);
    });

    // For boards: lines that read at the size of a thumbnail, and tones that go
    // down in a few strokes.
    add("Board Pencil", "Storyboard", Shape::sampled(grainy_tip(64, 5, 0.6, 0.35, 17), 11.0, 0.16), &|b| {
        b.dynamics.size = Dynamic::pressure(0.3);
        b.dynamics.angle.jitter = 1.0;
        b.flow = 0.7;
        b.flow_dynamics = Dynamic::pressure(0.08);
        b.smoothing = 0.12;
        b.texture = textured(&tooth, MaskBlend::Subtract, 0.55);
    });
    add("Layout Pencil", "Storyboard", Shape::sampled(grainy_tip(96, 5, 0.7, 0.5, 19), 26.0, 0.1), &|b| {
        b.dynamics.size = Dynamic::pressure(0.45);
        b.dynamics.angle.jitter = 1.0;
        b.flow = 0.4;
        b.flow_dynamics = Dynamic::pressure(0.0);
        b.opacity = 0.7;
        b.texture = textured(&tooth, MaskBlend::Subtract, 0.45);
    });
    add("Thumbnail Marker", "Storyboard", Shape::round(15.0, 0.95, 0.06), &|b| {
        b.shape.roundness = 0.75;
        b.shape.angle = 35.0;
        b.dynamics.size = Dynamic::pressure(0.45);
        b.buildup = Buildup::Max;
        b.smoothing = 0.2;
    });
    add("Expressive Ink", "Storyboard", Shape::round(20.0, 0.97, 0.05), &|b| {
        b.dynamics.size = Dynamic::pressure(0.04);
        b.buildup = Buildup::Max;
        b.smoothing = 0.35;
    });
    add("Fineliner", "Storyboard", Shape::round(5.0, 1.0, 0.08), &|b| {
        b.dynamics.size = Dynamic::pressure(0.8);
        b.buildup = Buildup::Max;
        b.smoothing = 0.3;
    });
    add("Dry Brush", "Storyboard", Shape::sampled(bristle_tip(128, 22, 37), 44.0, 0.03), &|b| {
        b.shape.angle = 90.0;
        b.dynamics.angle.control = Control::Direction;
        b.dynamics.size = Dynamic::pressure(0.25);
        b.flow = 0.85;
        b.flow_dynamics = Dynamic::pressure(0.15);
        b.texture = textured(&rough, MaskBlend::Height, 0.45);
    });
    // Each stroke lies over the one before, as with real markers.
    add("Tone Marker", "Storyboard", Shape::round(90.0, 0.97, 0.04), &|b| {
        b.shape.roundness = 0.4;
        b.shape.angle = 40.0;
        b.opacity = 0.35;
        b.buildup = Buildup::Max;
        b.smoothing = 0.15;
    });
    add("Shadow Block", "Storyboard", Shape::round(130.0, 1.0, 0.015), &|b| {
        b.shape.roundness = 0.45;
        b.dynamics.angle.control = Control::Direction;
        b.shape.angle = 90.0;
        b.buildup = Buildup::Max;
    });
    add("Charcoal Tone", "Storyboard", Shape::sampled(grainy_tip(128, 3, 0.7, 0.3, 29), 140.0, 0.06), &|b| {
        b.dynamics.angle.jitter = 1.0;
        b.flow = 0.2;
        b.flow_dynamics = Dynamic::pressure(0.05);
        b.opacity = 0.85;
        b.texture = textured(&tooth, MaskBlend::Subtract, 0.7);
    });
    add("Atmosphere", "Storyboard", Shape::round(420.0, 0.0, 0.06), &|b| {
        b.flow = 0.07;
        b.flow_dynamics = Dynamic::pressure(0.0);
        b.opacity = 0.8;
    });
    add("Highlight Gouache", "Storyboard", Shape::sampled(grainy_tip(96, 6, 0.5, 0.12, 43), 26.0, 0.08), &|b| {
        b.dynamics.angle.jitter = 1.0;
        b.dynamics.size = Dynamic::pressure(0.2).with_jitter(0.1);
        b.flow = 0.6;
        b.flow_dynamics = Dynamic::pressure(0.2);
        b.smoothing = 0.15;
        b.texture = textured(&rough, MaskBlend::Height, 0.7);
    });

    add("Ink Pen", "Ink", Shape::round(9.0, 1.0, 0.08), &|b| {
        b.dynamics.size = Dynamic::pressure(0.08);
        b.buildup = Buildup::Max;
        b.smoothing = 0.3;
    });
    add("Clean-up Line", "Ink", Shape::round(4.0, 1.0, 0.08), &|b| {
        b.buildup = Buildup::Max;
        b.smoothing = 0.4;
    });
    add("Pixel Pen", "Ink", Shape::round(2.0, 1.0, 0.1), &|b| {
        b.antialias = false;
        b.buildup = Buildup::Max;
        b.smoothing = 0.2;
    });
    add("Calligraphy", "Ink", Shape::round(22.0, 1.0, 0.04), &|b| {
        b.shape.roundness = 0.18;
        b.shape.angle = 40.0;
        b.dynamics.size = Dynamic::pressure(0.4);
        b.buildup = Buildup::Max;
        b.smoothing = 0.3;
    });
    add("Dry Ink", "Ink", Shape::sampled(grainy_tip(96, 3, 0.7, 0.12, 13), 18.0, 0.06), &|b| {
        b.dynamics.size = Dynamic::pressure(0.1).with_jitter(0.12);
        b.dynamics.angle.jitter = 1.0;
        b.texture = textured(&rough, MaskBlend::Height, 0.7);
        b.flow = 0.8;
    });

    add("Flat Fill", "Paint", Shape::round(40.0, 1.0, 0.06), &|b| {
        b.buildup = Buildup::Max;
    });
    add("Soft Airbrush", "Paint", Shape::round(120.0, 0.0, 0.08), &|b| {
        b.flow = 0.12;
        b.flow_dynamics = Dynamic::pressure(0.0);
        b.airbrush = true;
    });
    add("Bristle", "Paint", Shape::sampled(bristle_tip(128, 28, 31), 60.0, 0.03), &|b| {
        b.shape.angle = 90.0;
        b.dynamics.angle.control = Control::Direction;
        b.dynamics.size = Dynamic::pressure(0.5);
        b.flow = 0.55;
        b.flow_dynamics = Dynamic::pressure(0.1);
        b.color = Some(ColorDynamics { brightness: 0.05, per_tip: false, ..Default::default() });
    });
    add("Gouache", "Paint", Shape::sampled(grainy_tip(128, 10, 0.35, 0.1, 41), 55.0, 0.07), &|b| {
        b.dynamics.angle.jitter = 1.0;
        b.dynamics.size = Dynamic::pressure(0.55);
        b.flow = 0.8;
        b.opacity_dynamics = Dynamic::pressure(0.3);
        b.texture = textured(&rough, MaskBlend::Height, 0.35);
    });
    add("Marker", "Paint", Shape::round(34.0, 0.92, 0.05), &|b| {
        b.shape.roundness = 0.55;
        b.shape.angle = 30.0;
        b.opacity = 0.65;
        b.buildup = Buildup::Max;
        b.wet_edges = false;
    });
    add("Watercolour", "Paint", Shape::round(70.0, 0.8, 0.06), &|b| {
        b.dynamics.size = Dynamic::pressure(0.3);
        b.opacity = 0.8;
        b.flow = 0.6;
        b.wet_edges = true;
        b.texture = textured(&tooth, MaskBlend::Subtract, 0.2);
    });
    add("Splatter", "FX", Shape::round(10.0, 0.95, 0.6), &|b| {
        b.dynamics.size = Dynamic::OFF.with_jitter(0.9);
        b.scatter = Some(Scatter {
            amount: Dynamic::OFF.with_jitter(5.0),
            both_axes: true,
            count: 3,
            count_dynamics: Dynamic::OFF.with_jitter(0.5),
        });
    });
    add("Foliage", "FX", Shape::round(26.0, 1.0, 0.35), &|b| {
        b.shape.roundness = 0.32;
        b.dynamics.angle.jitter = 1.0;
        b.dynamics.size = Dynamic::pressure(0.4).with_jitter(0.6);
        b.scatter = Some(Scatter {
            amount: Dynamic::OFF.with_jitter(1.4),
            both_axes: true,
            count: 2,
            count_dynamics: Dynamic::OFF,
        });
        b.color =
            Some(ColorDynamics { hue: 0.06, saturation: 0.15, brightness: 0.2, per_tip: true, ..Default::default() });
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::{Path, Stroke, StrokeParams};
    use crate::mask::Mask;

    #[test]
    fn every_builtin_draws_and_serialises() {
        for b in builtin() {
            let img = b.preview(220, 48);
            let cov: u64 = img.read_rect(IRect::from_size(220, 48)).iter().map(|p| p[3] as u64).sum();
            assert!(cov > 20_000, "{} is nearly invisible: {cov}", b.name);
            let json = serde_json::to_string(&b).unwrap();
            let back: Brush = serde_json::from_str(&json).unwrap();
            assert!(
                back.preview(220, 48).read_rect(IRect::from_size(220, 48)) == img.read_rect(IRect::from_size(220, 48)),
                "{}",
                b.name
            );
        }
    }

    #[test]
    fn with_a_pencil_every_brush_has_hard_edges() {
        let clip = IRect::from_size(300, 120);
        let way: Vec<_> = (0..=60).map(|i| (20.0 + i as f32 * 4.3, 60.0 + (i as f32 * 0.2).sin() * 25.0)).collect();
        for b in builtin() {
            let mut selection = Mask::full(IRect::from_size(300, 60));
            selection.data.iter_mut().skip(300 * 40).for_each(|v| *v = 90);
            for (selection, least) in [(None, 200), (Some(Arc::new(selection)), 10)] {
                let p = StrokeParams { hard: true, selection, seed: 3, ..StrokeParams::new([0.0; 3], clip) };
                let i = Stroke::replay(&Path::line(way.clone()), &b, p, &Arc::new(Image::new()));
                let i = i.unwrap_or_else(|| panic!("{} draws nothing", b.name));
                let px = i.read_rect(clip);
                assert!(px.iter().all(|p| p[3] == 0 || p[3] == 255), "{}", b.name);
                let n = px.iter().filter(|p| p[3] == 255).count();
                assert!(n > least, "{}: only {n} pixels", b.name);
            }
        }
    }

    #[test]
    fn paper_tiles_seamlessly() {
        let n = noise(64, 64, 8, 1);
        for i in 0..64 {
            assert!((n[i * 64] - n[i * 64 + 63]).abs() < 0.3);
        }
    }
}

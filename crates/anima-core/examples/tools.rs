//! `cargo run --release --example tools [part of a name] [HD or 4K]`
//! Uses every drawing tool on a page that is full of lines already, and
//! reports what the engine needs for each display frame, how many tiles the
//! graphics card has to be sent, and a number that is only the same as long as
//! every pixel is. The budget is 16.6 ms at 60 Hz and 8.3 ms at 120 Hz.

use anima_core::between::{Across, Ends};
use anima_core::fill::{flood_in, FillOptions};
use anima_core::geom::Affine;
use anima_core::gradient::{Gradient, Hue, Ramp, Style};
use anima_core::push::{Push, Shove};
use anima_core::transform::{paste, transform, Bend, Change, Shape};
use anima_core::varied::{Texture, Variation, Varied};
use anima_core::{brush, Brush, IRect, Image, InputSample, Mask, Stroke, StrokeMode, StrokeParams};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Pen samples for each display frame: 240 of them in a second.
const SAMPLES: usize = 4;

/// Ink lines all over, some flat colour, and some soft shading.
fn page(w: u32, h: u32) -> Arc<Image> {
    let area = IRect::from_size(w, h);
    let (w, h) = (w as f32, h as f32);
    let preset = |name: &str, size: f32| {
        let mut b = brush::builtin().into_iter().find(|b| b.name == name).unwrap();
        b.set_size(size);
        b
    };
    let mut page = Arc::new(Image::new());
    let mut draw = |b: &Brush, color: [f32; 3], at: &dyn Fn(f32) -> (f32, f32)| {
        let path = brush::Path::line((0..=60).map(|i| at(i as f32 / 60.0)));
        page = Arc::new(Stroke::replay(&path, b, StrokeParams::new(color, area), &page).unwrap());
    };
    draw(&preset("Flat Fill", h * 0.3), [0.9, 0.7, 0.5], &|t| (w * (0.2 + 0.3 * t), h * 0.35));
    draw(&preset("Soft Airbrush", h * 0.3), [0.3, 0.4, 0.7], &|t| (w * (0.5 + 0.4 * t), h * (0.4 + 0.3 * t)));
    for i in 0..48 {
        let f = i as f32;
        let ink = preset("Ink Pen", 5.0 + f % 7.0);
        draw(&ink, [0.05, 0.05, 0.1], &|t| {
            let (x, y) = (t, (f + 0.5) / 48.0 + 0.06 * (t * (5.0 + f % 5.0) + f).sin());
            match i % 2 {
                0 => (x * w, y * h),
                _ => (y * w, x * h),
            }
        });
    }
    page
}

/// What the pen does in display frame `f`: sweeps of `speed` pixels for each
/// frame over the middle of the page.
fn pen(area: IRect, speed: f32, f: usize) -> [InputSample; SAMPLES] {
    let (w, h) = (area.width() as f32, area.height() as f32);
    std::array::from_fn(|i| {
        let t = (f * SAMPLES + i) as f32 / SAMPLES as f32;
        let along = speed * t / (w * 0.7);
        let back = if (along as i32) % 2 == 0 { along.fract() } else { 1.0 - along.fract() };
        InputSample {
            x: w * (0.15 + 0.7 * back),
            y: h * (0.3 + 0.4 * (along * 0.37).fract()) + h * 0.1 * (along * 9.0).sin(),
            pressure: 0.7 + 0.3 * (t * 0.2).sin(),
            pen: true,
            time: t as f64 / 60.0,
            ..Default::default()
        }
    })
}

/// The same for the same pixels, on any computer.
fn mark(i: &Image) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut add = |v: u64| h = (h ^ v).wrapping_mul(0x0100_0000_01b3).rotate_left(23);
    for (k, t) in i.tiles() {
        add(k.0 as u64);
        add(k.1 as u64);
        t.px().iter().for_each(|p| add(u32::from_le_bytes(*p) as u64));
    }
    h
}

struct Report {
    only: Option<String>,
}

impl Report {
    /// Calls `step` for so many display frames. It returns what is shown then.
    fn frames(&self, name: &str, n: usize, base: &Arc<Image>, mut step: impl FnMut(usize) -> Arc<Image>) {
        if self.only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            return;
        }
        let ids = |i: &Image| i.tiles().map(|(_, t)| t.id()).collect::<HashSet<u64>>();
        let (mut known, mut times, mut sent, mut last) = (ids(base), Vec::new(), Vec::new(), base.clone());
        for f in 0..n {
            let t = Instant::now();
            last = step(f);
            times.push(t.elapsed());
            let now = ids(&last);
            sent.push(now.difference(&known).count());
            known = now;
        }
        times.sort();
        sent.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        println!(
            "  {name:44} {:>7.2} ms {:>7.2} ms worst {:>5} tiles  {:016x}",
            ms(times[n / 2]),
            ms(times[n - 1]),
            sent[n / 2],
            mark(&last)
        );
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (r, size) = (Report { only: args.next() }, args.next().unwrap_or_default());
    let sizes = [("HD 1920x1080", 1920, 1080), ("4K 3840x2160", 3840, 2160)];
    for (name, w, h) in sizes.into_iter().filter(|s| s.0.contains(&size)) {
        println!("{name}");
        let (area, base) = (IRect::from_size(w, h), page(w, h));
        base.tiles().for_each(|(_, t)| drop(t.px()));
        strokes(&r, area, &base);
        pushes(&r, area, &base);
        gradients(&r, area, &base);
        shapes(&r, area, &base);
        others(&r, area, &base);
    }
}

fn strokes(r: &Report, area: IRect, base: &Arc<Image>) {
    let (w, h) = (area.width() as f32, area.height() as f32);
    let round = (0..90).map(|i| (i as f32 / 90.0 * std::f32::consts::TAU).sin_cos());
    let round: Vec<_> = round.map(|(s, c)| (w * (0.5 + 0.45 * c), h * (0.5 + 0.45 * s))).collect();
    let whole = Arc::new(Mask::polygon(area, &round));
    let one = |name: &str, b: &Brush, speed: f32, change: &dyn Fn(&mut StrokeParams)| {
        let mut params = StrokeParams::new([0.8, 0.2, 0.2], area);
        change(&mut params);
        let mut s = Stroke::new(b, params, base.clone());
        let mut image = base.clone();
        let mut shown = base.clone();
        r.frames(name, 60, base, |f| {
            pen(area, speed, f).into_iter().for_each(|p| s.push(p));
            s.render(Arc::make_mut(&mut image));
            // The canvas remembers what it showed.
            shown = image.clone();
            shown.clone()
        });
    };
    let sized = |mut b: Brush, size: f32| {
        b.set_size(size);
        b
    };
    let smudge = |p: &mut StrokeParams| p.mode = StrokeMode::Smudge;
    for (size, speed) in [(40.0, 20.0), (40.0, 80.0), (120.0, 40.0), (120.0, 120.0), (300.0, 40.0), (300.0, 120.0)] {
        one(&format!("smudge {size} px, {speed} px a frame"), &sized(Brush::smudge(), size), speed, &smudge);
    }
    one("smudge 120 px, in a selection", &sized(Brush::smudge(), 120.0), 80.0, &|p| {
        p.mode = StrokeMode::Smudge;
        p.selection = Some(whole.clone());
    });
    one("smudge 120 px, transparency locked", &sized(Brush::smudge(), 120.0), 80.0, &|p| {
        p.mode = StrokeMode::Smudge;
        p.lock_alpha = true;
    });
    let presets = [("Ink Pen", 9.0), ("Animation Pencil", 12.0), ("Charcoal", 80.0), ("Bristle", 120.0)];
    let presets = presets.into_iter().chain([("Soft Airbrush", 300.0), ("Flat Fill", 600.0)]);
    for (preset, size) in presets {
        let b = brush::builtin().into_iter().find(|b| b.name == preset).unwrap();
        one(&format!("brush {preset} {size} px"), &sized(b, size), 80.0, &|_| {});
    }
    let ink = sized(brush::builtin().into_iter().find(|b| b.name == "Ink Pen").unwrap(), 30.0);
    one("eraser 30 px", &ink, 80.0, &|p| p.mode = StrokeMode::Erase);
    one("brush in a selection 30 px", &ink, 80.0, &|p| p.selection = Some(whole.clone()));
    one("brush behind 30 px", &ink, 80.0, &|p| p.mode = StrokeMode::Behind);
    one("brush shade 30 px", &ink, 80.0, &|p| p.mode = StrokeMode::Shade);
    let blend = |p: &mut StrokeParams| p.mode = StrokeMode::Blend;
    for (size, speed) in [(30.0, 80.0), (120.0, 80.0), (300.0, 80.0), (300.0, 250.0)] {
        one(&format!("blend {size} px, {speed} px a frame"), &sized(ink.clone(), size), speed, &blend);
    }
    let bristle = brush::builtin().into_iter().find(|b| b.name == "Bristle").unwrap();
    one("blend Bristle 120 px", &sized(bristle, 120.0), 80.0, &blend);
    one("pencil 3 px", &sized(Brush::new("p", "", brush::Shape::round(3.0, 1.0, 0.1)), 3.0), 80.0, &|p| p.hard = true);
}

fn pushes(r: &Report, area: IRect, base: &Arc<Image>) {
    for (size, speed) in [(60.0, 20.0), (120.0, 40.0), (120.0, 120.0), (300.0, 40.0), (300.0, 120.0), (800.0, 60.0)] {
        let (mut push, mut image) = (Push::default(), base.clone());
        let mut last = pen(area, speed, 0)[0];
        r.frames(&format!("push {size} px, {speed} px a frame"), 60, base, |f| {
            for p in pen(area, speed, f) {
                let radius = size / 2.0;
                push.shove(&Shove { from: (last.x, last.y), to: (p.x, p.y), radius, strength: 0.8 * p.pressure });
                last = p;
            }
            if let Some(changed) = push.take_changed() {
                push.render(base, Arc::make_mut(&mut image), changed.intersect(&area), None);
            }
            image.clone()
        });
    }
}

fn gradients(r: &Report, area: IRect, base: &Arc<Image>) {
    let (w, h) = (area.width() as f32, area.height() as f32);
    let flat = Ramp::new(&[(0.0, Hue::Front, 1.0), (1.0, Hue::Back, 1.0)]);
    let fading = Ramp::new(&[(0.0, Hue::Front, 1.0), (1.0, Hue::Front, 0.0)]);
    let one = |name: &str, style: Style, ramp: &Ramp, mode: StrokeMode, inside: Option<&Mask>| {
        let params = StrokeParams { mode, ..StrokeParams::new([0.9, 0.3, 0.1], area) };
        r.frames(&format!("gradient {name}"), 24, base, |f| {
            let t = f as f32 / 23.0;
            let (from, to) = ((w * 0.3, h * 0.3), (w * (0.4 + 0.3 * t), h * (0.5 + 0.2 * t)));
            let ramp = ramp.clone();
            let g = Gradient { style, from, to, ramp, reverse: false, opacity: 1.0, dither: true };
            g.paint(base, area, inside, &params).map_or_else(|| base.clone(), Arc::new)
        });
    };
    one("linear, opaque", Style::Linear, &flat, StrokeMode::Color, None);
    one("linear, fading", Style::Linear, &fading, StrokeMode::Color, None);
    one("linear, behind the lines", Style::Linear, &flat, StrokeMode::Behind, None);
    one("radial, fading", Style::Radial, &fading, StrokeMode::Color, None);
    one("radial, opaque", Style::Radial, &flat, StrokeMode::Color, None);
    one("angle, opaque", Style::Angle, &flat, StrokeMode::Color, None);
    one("diamond, fading", Style::Diamond, &fading, StrokeMode::Color, None);
    one("recolouring what is there", Style::Linear, &flat, StrokeMode::Recolor, None);
    one("shading", Style::Linear, &fading, StrokeMode::Shade, None);
    one("erasing", Style::Linear, &flat, StrokeMode::Erase, None);
    let o = FillOptions::default();
    let mask = flood_in(area, 20, area.y1 / 2, &o, |r| base.read_rect(r)).unwrap();
    one("inside an area", Style::Linear, &flat, StrokeMode::Color, Some(&mask));
}

/// What is drawn anew from the beginning whenever the pen moves.
fn shapes(r: &Report, area: IRect, base: &Arc<Image>) {
    let (w, h) = (area.width() as f32, area.height() as f32);
    let params = StrokeParams::new([0.8, 0.1, 0.1], area);
    let round = |f: usize, n: usize| -> Vec<(f32, f32)> {
        let k = 0.2 + 0.2 * f as f32 / 24.0;
        let at = |i: usize| (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
        (0..n).map(at).map(|(s, c)| (w * (0.5 + k * c), h * (0.5 + k * s))).collect()
    };
    for (preset, size) in [("Ink Pen", 9.0), ("Charcoal", 80.0), ("Soft Airbrush", 300.0)] {
        let mut b = brush::builtin().into_iter().find(|b| b.name == preset).unwrap();
        b.set_size(size);
        r.frames(&format!("line across the page, {preset} {size} px"), 24, base, |f| {
            let to = (w * 0.9, h * (0.3 + 0.02 * f as f32));
            let line =
                |i: i32| (w * 0.1 + (to.0 - w * 0.1) * i as f32 / 50.0, h * 0.2 + (to.1 - h * 0.2) * i as f32 / 50.0);
            Arc::new(Stroke::replay(&brush::Path::line((0..=50).map(line)), &b, params.clone(), base).unwrap())
        });
        r.frames(&format!("large ellipse, {preset} {size} px"), 24, base, |f| {
            Arc::new(Stroke::replay(&brush::Path::line(round(f, 1500)), &b, params.clone(), base).unwrap())
        });
    }
    r.frames("large ellipse, filled", 24, base, |f| {
        Arc::new(anima_core::paint::through(base, &Mask::polygon(area, &round(f, 1500)), &params))
    });
    for texture in Texture::ALL.into_iter().filter(|t| *t != Texture::Pattern) {
        let v = Varied::new(&Variation { texture, ..Default::default() }, &params, 1, None);
        r.frames(&format!("lasso fill, {}", texture.label()), 24, base, |f| {
            Arc::new(v.paint(base, &Mask::enclosed(area, &round(f, 1500)), 1.0, &params))
        });
        r.frames(&format!("blend in a lasso fill, {}", texture.label()), 24, base, |f| {
            let ends = Ends([0.8, 0.2, 0.2, 1.0], [0.2, 0.3, 0.01 * f as f32, 1.0]);
            let a = Across { from: (w * 0.1, h * 0.1), to: (w * 0.8, h * 0.8), ends };
            Arc::new(v.paint_across(base, &Mask::enclosed(area, &round(f, 1500)), 1.0, &params, &a))
        });
    }
}

fn others(r: &Report, area: IRect, base: &Arc<Image>) {
    let (w, h) = (area.width() as f32, area.height() as f32);
    let c = Affine::translate(-w / 2.0, -h / 2.0);
    r.frames("transform: turn everything", 8, base, |f| {
        let m = c.then(&Affine::rotate(0.05 * (f + 1) as f32)).then(&Affine::translate(w / 2.0, h / 2.0));
        Arc::new(paste(&Image::new(), &transform(base, &m, area)))
    });
    r.frames("transform: make everything smaller", 8, base, |f| {
        let k = 0.8 - 0.05 * f as f32;
        let m = c.then(&Affine::scale(k, k)).then(&Affine::translate(w / 2.0, h / 2.0));
        Arc::new(transform(base, &m, area))
    });
    let bent = |to: Shape| {
        let bend = Some(Bend { from: area, to });
        Arc::new(Change { there: Affine::IDENTITY, bend, then: Affine::IDENTITY }.apply(base, area))
    };
    r.frames("transform: pull a corner", 8, base, |f| {
        let d = 12.0 * (f + 1) as f32;
        bent(Shape::Corners([(d, d), (w, 0.0), (w - d, h), (0.0, h)]))
    });
    r.frames("transform: bend everything", 8, base, |f| {
        let mut p = Shape::plain(&area).sheet();
        p[5].0 += 15.0 * (f + 1) as f32;
        p[10].1 -= 15.0 * (f + 1) as f32;
        bent(Shape::Sheet(p))
    });
    for gaps in [0, 6] {
        r.frames(&format!("fill, closing gaps of {gaps} px"), 8, base, |f| {
            let o = FillOptions { close_gaps: gaps, ..Default::default() };
            let m = flood_in(area, 30 + 40 * f as i32, area.y1 / 2, &o, |r| base.read_rect(r)).unwrap();
            let flat = Gradient {
                style: Style::Linear,
                from: (-10.0, 0.0),
                to: (-9.0, 0.0),
                ramp: Ramp::new(&[(0.0, Hue::Front, 1.0)]),
                reverse: false,
                opacity: 1.0,
                dither: false,
            };
            let params = StrokeParams::new([0.2, 0.6, 0.3], area);
            flat.paint(base, m.rect, Some(&m), &params).map_or_else(|| base.clone(), Arc::new)
        });
    }
    let lasso: Vec<(f32, f32)> = (0..700)
        .map(|i| {
            let (s, c) = (i as f32 / 700.0 * std::f32::consts::TAU).sin_cos();
            let k = 0.4 + 0.02 * (i as f32 * 0.4).sin();
            (w * (0.5 + k * c), h * (0.5 + k * s))
        })
        .collect();
    r.frames("lasso around most of it", 8, base, |_| {
        let m = Mask::polygon(area, &lasso);
        let (cut, _) = m.cut(base);
        Arc::new(cut)
    });
}

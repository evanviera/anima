//! `cargo run --release --example heavy -- heavy.anima [width height frames]`
//! Makes a project that is hard work: 4K, more than forty layers, and hundreds
//! of different drawings with lines, flat colours, shading and dense paint. To
//! see in Anima how a computer copes with it. If the file is there already, it
//! measures what the engine needs for it.

use anima_core::geom::Affine;
use anima_core::transform::{paste, transform};
use anima_core::{
    brush, file, fill, render, BlendMode, IRect, Image, InputSample, Instance, Layer, Project, Px, Stroke, StrokeParams,
};
use rayon::prelude::*;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: heavy <file.anima> [width height frames]");
    if std::path::Path::new(&path).exists() {
        return measure(path.as_ref());
    }
    let mut number = |or: u32| args.next().map_or(or, |a| a.parse().expect("a number"));
    let (w, h, frames) = (number(3840), number(2160), number(48));
    let mut p = Project::new("heavy", w, h, 24.0);
    let (area, drawings) = (p.canvas(), frames / 2);
    let mut layers: Vec<Layer> = Vec::new();

    let still = |name: &str, image| Layer::with_instances(name, 0, vec![Instance::new(Arc::new(image), frames)]);
    let moving = |name: String, draw: &(dyn Fn(f32) -> Image + Sync)| {
        let all: Vec<Image> = (0..drawings).into_par_iter().map(|i| draw(i as f32 / drawings as f32)).collect();
        Layer::with_instances(name, 0, all.into_iter().map(|i| Instance::new(Arc::new(i), 2)).collect())
    };
    layers.push(still("Sky", painted(area, 1, [0.55, 0.7, 0.9], |_, _| 1.0)));
    for i in 0..5 {
        let (f, base) = (i as f32, 0.45 + 0.1 * i as f32);
        let hill = move |x: f32, y: f32| ((y - base - 0.08 * (x * (5.0 + f) + f).sin()) * 400.0).clamp(0.0, 1.0);
        layers.push(still(&format!("Hill {}", i + 1), painted(area, 10 + i, [0.3, 0.5 - 0.05 * f, 0.3], hill)));
    }
    for i in 0..3 {
        let paint = move |t: f32| {
            let seed = 100 * (i + 1) + (t * 1000.0) as u32;
            painted(area, seed, [0.4, 0.4, 0.5], move |x, y| 0.25 + 0.25 * (x * 9.0 + y * 7.0 + t * TAU).sin())
        };
        let mut l = moving(format!("Painted {}", i + 1), &paint);
        l.opacity = 0.5;
        layers.push(l);
    }
    for c in 0..7 {
        let at = move |t: f32| {
            let (x, y) = (0.14 * (c as f32 + 1.0) - 0.06, 0.62 + 0.05 * ((t * 2.0 + c as f32 * 0.3) * TAU).sin());
            (x * w as f32, y * h as f32, h as f32 * 0.24)
        };
        let blob = move |t: f32, grow: f32, shift: f32, color: Px| {
            let (x, y, r) = at(t);
            let (cx, cy, rx, ry) = (x + shift * r, y, r * 0.55 * grow, r * grow);
            let b = IRect::new((cx - rx) as i32, (cy - ry) as i32, (cx + rx) as i32, (cy + ry) as i32).intersect(&area);
            let inside = |i: usize| {
                let (px, py) = (b.x0 + i as i32 % b.width(), b.y0 + i as i32 / b.width());
                let d = ((px as f32 - cx) / rx).hypot((py as f32 - cy) / ry);
                if d < 1.0 {
                    color
                } else {
                    [0; 4]
                }
            };
            Image::from_pixels(b, &(0..b.area()).map(inside).collect::<Vec<_>>())
        };
        let shade = |name: &str, blend, draw: &(dyn Fn(f32) -> Image + Sync)| Layer {
            blend,
            clip: blend != BlendMode::Normal,
            depth: 1,
            ..moving(name.into(), draw)
        };
        layers.push(shade("Colour", BlendMode::Normal, &|t| blob(t, 1.0, 0.0, [200, 150, 120, 255])));
        layers.push(shade("Shadow", BlendMode::Multiply, &|t| blob(t, 0.9, 0.2, [120, 110, 150, 255])));
        layers.push(shade("Light", BlendMode::Screen, &|t| blob(t, 0.5, -0.3, [90, 80, 40, 255])));
        layers.push(shade("Ink", BlendMode::Normal, &|t| lines(at(t), area, c)));
        layers.push(Layer::folder(format!("Character {}", c + 1)));
    }
    p.shot_mut(0).layers = layers.into_iter().map(Arc::new).collect();
    let tiles: usize = p.shots[0].layers.iter().flat_map(|l| &l.instances).map(|i| i.image.tiles().len()).sum();
    println!("{} layers, {frames} frames, {tiles} tiles ({} MB of pixels)", p.shots[0].layers.len(), tiles >> 4);
    file::save(&p, path.as_ref()).expect("save");
}

/// Dense paint with a grain, as thick as `cover` says (places in 0..=1).
fn painted(area: IRect, seed: u32, rgb: [f32; 3], cover: impl Fn(f32, f32) -> f32 + Sync) -> Image {
    let (w, h) = (area.width() as usize, area.height() as usize);
    let hash = |x: i32, y: i32, s: u32| {
        let n =
            (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ s.wrapping_mul(0xC2B2_AE3D);
        let n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
        ((n ^ (n >> 13)) & 0xFFFF) as f32 / 65535.0
    };
    // Broad strokes, and the tooth of the paper.
    let noise = |x: f32, y: f32, s: u32| {
        let (ix, iy, fx, fy) = (x.floor() as i32, y.floor() as i32, x.fract(), y.fract());
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t * t * (3.0 - 2.0 * t);
        let row = |dy| mix(hash(ix, iy + dy, s), hash(ix + 1, iy + dy, s), fx);
        mix(row(0), row(1), fy)
    };
    let mut px = vec![[0u8; 4]; w * h];
    px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, d) in row.iter_mut().enumerate() {
            let (fx, fy) = (x as f32, y as f32);
            let a = cover(fx / w as f32, fy / h as f32);
            if a > 0.0 {
                let k = 0.6 + 0.5 * noise(fx / 190.0, fy / 40.0, seed) + 0.06 * noise(fx / 2.0, fy / 2.0, seed + 1);
                let c = |i: usize| ((rgb[i] * k).min(1.0) * a * 255.0) as u8;
                *d = [c(0), c(1), c(2), (a * 255.0) as u8];
            }
        }
    });
    Image::from_pixels(area, &px)
}

/// The outline of a figure and some strokes inside, with a pen.
fn lines((cx, cy, r): (f32, f32, f32), area: IRect, seed: u32) -> Image {
    let mut pen = brush::builtin().into_iter().find(|b| b.name == "Ink Pen").expect("it is built in");
    pen.set_size(area.height() as f32 / 180.0);
    let mut image = Arc::new(Image::new());
    for s in 0..14 {
        let mut stroke = Stroke::new(&pen, StrokeParams::new([0.1, 0.08, 0.15], area), image.clone());
        let size = if s < 2 { 1.0 } else { 0.15 + 0.05 * s as f32 };
        let from = (seed * 7 + s) as f32;
        for i in 0..90 {
            let t = i as f32 / 90.0;
            let a = from + t * if s < 2 { 3.6 } else { 2.0 };
            stroke.push(InputSample {
                x: cx + 0.55 * r * size * a.cos(),
                y: cy + r * size * a.sin(),
                pressure: 0.4 + 0.6 * (t * 9.0).sin().abs(),
                pen: true,
                time: t as f64,
                ..Default::default()
            });
        }
        stroke.finish();
        let mut out = Image::clone(&image);
        stroke.render(&mut out);
        image = Arc::new(out);
    }
    Image::clone(&image)
}

/// Reads one line of what Linux knows about this process, in MB.
fn memory(what: &str) -> u64 {
    let all = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = all.lines().find(|l| l.starts_with(what)).unwrap_or_default();
    line.split_whitespace().nth(1).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) / 1024
}

fn time<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let out = f();
    println!("  {label:40} {:>9.1} ms   {:>6} MB in use", t.elapsed().as_secs_f64() * 1000.0, memory("VmRSS"));
    out
}

fn measure(path: &std::path::Path) {
    let mut p = time("load", || file::load(path).expect("load"));
    let copy = path.with_extension("copy");
    time("save", || file::save(&p, &copy).unwrap());
    time("save again", || file::save(&p, &copy).unwrap());
    let mut journal = file::Journal::new(copy.clone());
    time("autosave", || journal.save(&p).unwrap());
    let area = p.canvas();
    let ink = p.shots[0].layers.iter().position(|l| l.name == "Ink").expect("made by this program");
    let image = p.shots[0].layers[ink].instances[3].image.clone();
    let line = brush::Path::line((0..240).map(|i| (area.x1 as f32 * i as f32 / 240.0, area.y1 as f32 * 0.5)));
    let pen = brush::builtin().into_iter().find(|b| b.name == "Ink Pen").expect("it is built in");
    let params = StrokeParams::new([0.0; 3], area);
    let new = time("a stroke across", || Stroke::replay(&line, &pen, params, &image).unwrap());
    p.shot_mut(0).layer_mut(ink).instances[3].image = Arc::new(new);
    println!("  {:40} {:>9} MB", "of it for pixels", anima_core::image::usage() >> 20);
    time("autosave after one stroke", || journal.save(&p).unwrap());
    time("save after one stroke", || file::save(&p, &copy).unwrap());
    let _ = std::fs::remove_file(&copy);
    for f in [0, 10, 11] {
        time(&format!("flatten frame {}", f + 1), || render::compose(&p, &p.shots[0], f, true));
    }
    let o = fill::FillOptions { close_gaps: 4, ..Default::default() };
    let steps = render::steps(&p.shots[0].layers, 10, &[], &|_| None);
    let fill = |x, y| fill::flood_in(area, x, y, &o, |r| render::flatten(&steps, r, None)).unwrap();
    time("fill the sky", || fill(2, 2));
    let small = time("fill a part of a figure", || fill(area.x1 * 5 / 8, area.y1 * 11 / 20));
    println!("  {:40} {:>9?}", "size of that part", (small.rect.width(), small.rect.height()));
    let whole = p.shots[0].layers.iter().map(|l| &l.instances[0].image).max_by_key(|i| i.tiles().len()).unwrap();
    time("move a whole drawing", || transform(whole, &Affine::translate(5.0, 3.0), area));
    time("turn a whole drawing", || transform(whole, &Affine::rotate(0.02), area));
    time("put a whole drawing on another", || paste(&image, whole));
    let images: Vec<_> = p.shots[0].layers.iter().flat_map(|l| &l.instances).map(|i| i.image.clone()).collect();
    time(&format!("{} thumbnails", images.len()), || {
        images.par_iter().for_each(|i| _ = render::thumbnail(i, render::thumbnail_area(i, area), 128, 72))
    });
    time("thumbnail of the shot", || render::shot_thumbnail(&p, &p.shots[0], 24, 170, 96));
    println!("  most memory in use: {} MB", memory("VmHWM"));
}

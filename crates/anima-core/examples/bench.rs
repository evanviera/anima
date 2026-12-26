//! `cargo run --release --example bench`
//! Simulates drawing at 60 fps and reports how long the engine needs per
//! display frame. The budget is 16.6 ms at 60 Hz and 8.3 ms at 120 Hz.

use anima_core::regions::Areas;
use anima_core::{brush, doc::*, file, fill, render, Image, InputSample, Project, Stroke, StrokeMode, StrokeParams};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A fast two-second scribble, 240 Hz pen, 4 samples per display frame.
fn scribble(b: &brush::Brush, p: &Project) -> (Duration, Duration, Image) {
    let (w, h) = (p.width as f32, p.height as f32);
    let params = StrokeParams::new([0.1, 0.2, 0.7], p.canvas());
    let mut img = Image::new();
    let mut s = Stroke::new(b, params, Arc::new(Image::new()));
    let mut frames = Vec::new();
    for f in 0..120 {
        let t0 = Instant::now();
        for i in 0..4 {
            let t = (f * 4 + i) as f32 / 480.0;
            s.push(InputSample {
                x: w * (0.5 + 0.42 * (t * 31.0).sin()),
                y: h * (0.1 + 0.8 * t),
                pressure: 0.6 + 0.4 * (t * 50.0).sin(),
                pen: true,
                time: t as f64 * 2.0,
                ..Default::default()
            });
        }
        s.render(&mut img);
        frames.push(t0.elapsed());
    }
    frames.sort();
    (frames[60], frames[118], img)
}

fn time<T>(label: &str, mut f: impl FnMut() -> T) -> T {
    let mut best = Duration::MAX;
    let mut out = None;
    for _ in 0..3 {
        let t = Instant::now();
        out = Some(f());
        best = best.min(t.elapsed());
    }
    println!("  {label:34} {best:>10.2?}");
    out.unwrap()
}

fn main() {
    for (name, w, h) in [("HD 1920x1080", 1920, 1080), ("4K 3840x2160", 3840, 2160)] {
        let mut p = Project::new("bench", w, h, 24.0);
        println!("{name}: engine time per display frame (median / worst)");
        let mut last = Image::new();
        for (preset, size) in [
            ("Ink Pen", 9.0),
            ("Animation Pencil", 12.0),
            ("Charcoal", 80.0),
            ("Bristle", 120.0),
            ("Soft Airbrush", 300.0),
            ("Flat Fill", 600.0),
        ] {
            let mut b = brush::builtin().into_iter().find(|b| b.name == preset).unwrap();
            b.set_size(size);
            let (mid, worst, img) = scribble(&b, &p);
            println!("  {preset:18} {size:>5} px {mid:>18.2?} {worst:>10.2?}");
            last = img;
        }
        // Smudging needs something to smudge.
        let mut smudge = brush::Brush::smudge();
        smudge.set_size(120.0);
        let base = Arc::new(last.clone());
        let line = brush::Path::line((0..240).map(|i| (w as f32 * i as f32 / 240.0, h as f32 * 0.5)));
        let params = StrokeParams { mode: StrokeMode::Smudge, ..StrokeParams::new([0.0; 3], p.canvas()) };
        time("smudge across, 120 px", || Stroke::replay(&line, &smudge, params.clone(), &base).unwrap());
        let image = Arc::new(last);
        let layers =
            (0..10).map(|i| Arc::new(Layer::with_instances(format!("{i}"), 0, vec![Instance::new(image.clone(), 1)])));
        p.shot_mut(0).layers = layers.collect();
        time("flatten 10 full layers (CPU)", || render::compose(&p, &p.shots[0], 0, true));
        time("thumbnail", || render::thumbnail(&image, p.canvas(), 96, 54));
        let flat = image.read_rect(p.canvas());
        let o = fill::FillOptions { close_gaps: 4, ..Default::default() };
        time("flood fill with gap closing", || fill::flood(&flat, w as usize, h as usize, 2, 2, &o));
        let lines = [image.clone()];
        let areas = time("find areas for colouring", || Areas::new(&lines, 6, 0.35, p.canvas()));
        let mut mark = brush::builtin().into_iter().find(|b| b.name == "Ink Pen").unwrap();
        mark.set_size(30.0);
        let red = StrokeParams::new([0.8, 0.1, 0.1], p.canvas());
        let marks = Stroke::replay(&line, &mark, red, &Arc::new(Image::new())).unwrap();
        time("colour them from marks", || areas.fill(&marks).image());
        time("undo snapshot (clone project)", || p.clone());
        // 100 distinct drawings.
        let px = image.read_rect(p.canvas());
        let drawings = (0..100).map(|_| Instance::new(Arc::new(Image::from_pixels(p.canvas(), &px)), 1)).collect();
        p.shot_mut(0).layers = vec![Arc::new(Layer::with_instances("a", 0, drawings))];
        let path = std::env::temp_dir().join(format!("anima-bench-{}.anima", std::process::id()));
        time("save 100 drawings", || file::save(&p, &path).unwrap());
        println!("  {:34} {:>7} MB", "file size", std::fs::metadata(&path).unwrap().len() / 1_000_000);
        time("load 100 drawings", || file::load(&path).unwrap());
        let _ = std::fs::remove_file(&path);
    }
}

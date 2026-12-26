//! Lists the shots and layers of a TVPaint project and, with `--png DIR`,
//! writes the picture at the mark in of every shot. A debugging aid.

use anima_core::{render, tvpaint};
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let mut out: Option<PathBuf> = None;
    if args.peek().is_some_and(|a| a == "--png") {
        args.next();
        out = args.next().map(PathBuf::from);
    }
    for path in args {
        let data = std::fs::read(&path).expect("read");
        let t = std::time::Instant::now();
        let p = match tvpaint::import(&data, "Import", &AtomicUsize::new(0), &AtomicUsize::new(0)) {
            Ok(p) => p,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        let took = t.elapsed();
        let mut tiles = std::collections::HashSet::new();
        let q = &p.project;
        for (i, s) in q.shots.iter().enumerate() {
            println!("{} ({} frames, marks {:?})", s.name, s.len(), s.marks);
            for l in s.layers.iter().rev() {
                l.instances.iter().for_each(|i| tiles.extend(i.image.tiles().map(|t| t.1.id())));
                println!(
                    "  {:24} {:?} {:.0}%{} from {} for {}, {} drawings, {:?}/{:?}, label {}",
                    l.name,
                    l.blend,
                    l.opacity * 100.0,
                    if l.visible { "" } else { " hidden" },
                    l.start,
                    l.len(),
                    l.instances.len(),
                    l.pre,
                    l.post,
                    l.tag
                );
            }
            if let Some(dir) = &out {
                let px = render::compose(q, s, s.range().start, true);
                let rgba: Vec<u8> = px.into_iter().flat_map(anima_core::color::unpremultiply).collect();
                let file = dir.join(format!("{i:03}.png"));
                anima_core::export::write_png(&file, q.width, q.height, &rgba).expect("write");
            }
        }
        p.notes.iter().for_each(|n| println!("! {n}"));
        println!("{}x{} at {} fps, paper {:?}", q.width, q.height, q.fps, q.background);
        println!("{} shots in {took:.0?}, {} MB of pixels", q.shots.len(), tiles.len() * 65536 / (1 << 20));
    }
}

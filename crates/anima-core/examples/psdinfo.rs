//! Lists the layers of Photoshop documents and, with `--png DIR`, writes the
//! composited picture there. Compares our compositing with the flattened
//! picture Photoshop stored in the file. A debugging aid for the importer.

use anima_core::{psd, render, IRect};
use std::path::PathBuf;
use std::sync::Arc;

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
        match psd::import(&data) {
            Err(e) => println!("{path}: {e}"),
            Ok(p) => {
                println!("{path}: {}x{}, {} layers, {:.0?}", p.width, p.height, p.layers.len(), t.elapsed());
                for l in p.layers.iter().rev() {
                    let b = l.instances[0].image.content_bounds();
                    println!(
                        "  {}{}{}{} [{:?} {:.0}%]{} {:?}",
                        "  ".repeat(l.depth as usize),
                        if l.folder { "/" } else { "" },
                        if l.clip { "^" } else { "" },
                        l.name,
                        l.blend,
                        l.opacity * 100.0,
                        if l.visible { "" } else { " hidden" },
                        b
                    );
                }
                p.notes.iter().for_each(|n| println!("  ! {n}"));
                let layers: Vec<_> = p.layers.into_iter().map(Arc::new).collect();
                let canvas = IRect::from_size(p.width, p.height);
                let steps = render::steps(&layers, 0, None, &|_| None);
                match psd::flattened(&data) {
                    Ok(theirs) => {
                        // Layers blend with each other first, then the result goes on white.
                        let mut ours = render::flatten(&steps, canvas, None);
                        ours.iter_mut().for_each(|p| *p = p.map(|c| c.saturating_add(255 - p[3])));
                        let off = |(a, b): (&[u8; 4], &[u8; 4])| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                        let d: Vec<u8> = ours.iter().zip(&theirs.read_rect(canvas)).map(off).collect();
                        let bad = d.iter().filter(|d| **d > 3).count() as f32 * 100.0 / d.len() as f32;
                        println!("  = differs by up to {}, {bad:.2}% by more than 3", d.iter().max().unwrap());
                    }
                    Err(e) => println!("  = no flattened picture: {e}"),
                }
                if let Some(dir) = &out {
                    let px = render::flatten(&steps, canvas, None);
                    let rgba: Vec<u8> = px.into_iter().flat_map(anima_core::color::unpremultiply).collect();
                    let name = PathBuf::from(&path).file_stem().unwrap().to_string_lossy().into_owned() + ".png";
                    anima_core::export::write_png(&dir.join(name), p.width, p.height, &rgba).expect("write");
                }
            }
        }
    }
}

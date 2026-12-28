//! `cargo run --example abr_sheet -- brushes.abr sheet.png`
//! Imports a Photoshop brush file and draws a contact sheet of its strokes.

use anima_core::{abr, brush, export, IRect};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (src, dst) = (
        args.next().ok_or("usage: abr_sheet <file.abr|builtin> <out.png>")?,
        args.next().unwrap_or("sheet.png".into()),
    );
    let brushes = if src == "builtin" {
        brush::builtin()
    } else {
        let t = std::time::Instant::now();
        let out = abr::import(&std::fs::read(&src)?, "Import")?;
        println!(
            "{} brushes in {:?}, {} skipped, {} differ",
            out.brushes.len(),
            t.elapsed(),
            out.skipped.len(),
            out.differs.len()
        );
        out.skipped.iter().chain(&out.differs).take(20).for_each(|n| println!("  note: {n}"));
        out.brushes
    };
    const COLS: usize = 4;
    let (w, h) = (260usize, 70usize);
    let rows = brushes.len().min(80).div_ceil(COLS);
    let (sw, sh) = (w * COLS, h * rows);
    let mut sheet = vec![255u8; sw * sh * 4];
    for (i, b) in brushes.iter().take(80).enumerate() {
        println!(
            "{:28} {:14} size {:6.1} spacing {:.2} flow {:.2} tex {} dual {} scatter {} colour {}",
            b.name,
            b.group,
            b.shape.size,
            b.shape.spacing,
            b.flow,
            b.texture.is_some(),
            b.dual.is_some(),
            b.scatter.is_some(),
            b.color.is_some()
        );
        let px = b.preview(w as u32, h as u32).read_rect(IRect::from_size(w as u32, h as u32));
        for (j, p) in px.iter().enumerate() {
            let at = ((i / COLS * h + j / w) * sw + i % COLS * w + j % w) * 4;
            (0..3).for_each(|c| sheet[at + c] = p[c] + (255 - p[3]));
        }
    }
    export::write_png(dst.as_ref(), sw as u32, sh as u32, &sheet)?;
    Ok(())
}

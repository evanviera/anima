//! CPU compositor: exports, fills, thumbnails and layer merges. The viewport
//! uses the GPU version in the app crate; both implement the same maths.

use crate::blend::{over_row, BlendMode};
use crate::color::to_u8;
use crate::doc::{Project, Shot};
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Px, TILE, TILE_LEN, TILE_US};
use rayon::prelude::*;
use std::sync::Arc;

struct Item<'a> {
    image: &'a Image,
    opacity: f32,
    blend: BlendMode,
}

/// Visible drawings of a frame, bottom to top.
fn stack(shot: &Shot, frame: u32) -> Vec<Item<'_>> {
    shot.layers
        .iter()
        .filter(|l| l.visible && l.opacity > 0.0)
        .filter_map(|l| {
            let image = &*l.instances[l.resolve(frame)?].image;
            (!image.is_blank()).then_some(Item { image, opacity: l.opacity, blend: l.blend })
        })
        .collect()
}

/// Flattens one frame to premultiplied pixels of canvas size.
pub fn compose(project: &Project, shot: &Shot, frame: u32, background: bool) -> Vec<Px> {
    let bg = match project.background.filter(|_| background) {
        Some(c) => [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0],
        None => [0.0; 4],
    };
    let items = stack(shot, frame);
    let canvas = project.canvas();
    let w = canvas.width() as usize;
    let mut out = vec![bg.map(to_u8); canvas.area()];
    out.par_chunks_mut(w * TILE_US).enumerate().for_each(|(band, rows)| {
        let mut acc = vec![bg; TILE_LEN];
        let h = rows.len() / w;
        for tx in 0..w.div_ceil(TILE_US) {
            let key = (tx as i32, band as i32);
            let mut touched = false;
            for item in &items {
                let Some(t) = item.image.tile(key) else { continue };
                if !touched {
                    acc.fill(bg);
                    touched = true;
                }
                over_row(&mut acc, t.px(), item.opacity, item.blend);
            }
            if touched {
                let n = TILE_US.min(w - tx * TILE_US);
                for y in 0..h {
                    let d = y * w + tx * TILE_US;
                    for (o, a) in rows[d..d + n].iter_mut().zip(&acc[y * TILE_US..]) {
                        *o = a.map(to_u8);
                    }
                }
            }
        }
    });
    out
}

/// Flattens two drawings into one.
pub fn merge(low: Option<(&Image, f32)>, top: Option<(&Image, f32)>, blend: BlendMode) -> Arc<Image> {
    let mut out = Image::new();
    let area = |i: &Option<(&Image, f32)>| i.map_or(IRect::new(0, 0, 0, 0), |i| i.0.tile_bounds());
    out.update_tiles(area(&low).union(&area(&top)), |key, px| {
        let mut acc = vec![[0f32; 4]; TILE_LEN];
        for (item, mode) in [(low, BlendMode::Normal), (top, blend)] {
            if let Some((t, o)) = item.and_then(|(i, o)| Some((i.tile(key)?, o))) {
                over_row(&mut acc, t.px(), o, mode);
            }
        }
        px.iter_mut().zip(&acc).for_each(|(p, a)| *p = a.map(to_u8));
    });
    Arc::new(out)
}

/// Box-filtered reduction of a drawing's `canvas` area to `tw` x `th`.
/// Averages every pixel, so thin line art stays visible.
pub fn thumbnail(image: &Image, canvas: IRect, tw: usize, th: usize) -> Vec<Px> {
    let mut sum = vec![[0u32; 5]; tw * th];
    let (cw, ch) = (canvas.width().max(1) as usize, canvas.height().max(1) as usize);
    let column: Vec<u32> = (0..cw).map(|x| (x * tw / cw) as u32).collect();
    let mut counts_x = vec![0u32; tw];
    column.iter().for_each(|c| counts_x[*c as usize] += 1);
    for key in tiles_in(canvas) {
        let Some(t) = image.tile(key) else { continue };
        let tr = tile_rect(key);
        let r = tr.intersect(&canvas);
        for y in r.y0..r.y1 {
            let row = (y - canvas.y0) as usize * th / ch * tw;
            let s = ((y - tr.y0) * TILE + r.x0 - tr.x0) as usize;
            let cols = &column[(r.x0 - canvas.x0) as usize..];
            for (p, c) in t.px()[s..s + r.width() as usize].iter().zip(cols) {
                if p[3] != 0 {
                    let b = &mut sum[row + *c as usize];
                    (0..4).for_each(|i| b[i] += p[i] as u32);
                }
            }
        }
    }
    let mut counts_y = vec![0u32; th];
    (0..ch).for_each(|y| counts_y[y * th / ch] += 1);
    sum.iter()
        .enumerate()
        .map(|(i, s)| {
            let n = (counts_x[i % tw] * counts_y[i / tw]).max(1);
            [s[0], s[1], s[2], s[3]].map(|v| (v / n) as u8)
        })
        .collect()
}

/// Thumbnail of a whole composited frame.
pub fn shot_thumbnail(project: &Project, shot: &Shot, frame: u32, tw: usize, th: usize) -> Vec<Px> {
    let img = Image::from_pixels(project.canvas(), &compose(project, shot, frame, true));
    thumbnail(&img, project.canvas(), tw, th)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Instance, Layer};

    fn solid(c: Px, r: IRect) -> Arc<Image> {
        Arc::new(Image::from_pixels(r, &vec![c; r.area()]))
    }

    #[test]
    fn compose_stacks_layers_over_paper() {
        let mut p = Project::new("p", 300, 200, 24.0);
        let low = Layer::with_instances("a", 0, vec![Instance::new(solid([255, 0, 0, 255], IRect::new(0, 0, 200, 200)), 1)]);
        let mut top = Layer::with_instances("b", 0, vec![Instance::new(solid([0, 0, 255, 255], IRect::new(100, 0, 300, 200)), 1)]);
        top.opacity = 0.5;
        p.shot_mut(0).layers = vec![Arc::new(low), Arc::new(top)];
        let px = compose(&p, &p.shots[0], 0, true);
        assert_eq!(px.len(), 60000);
        assert_eq!(px[0], [255, 0, 0, 255]);
        assert_eq!(px[150], [128, 0, 128, 255]);
        assert_eq!(px[250], [128, 128, 255, 255]);
        assert_eq!(compose(&p, &p.shots[0], 0, false)[250], [0, 0, 128, 128]);
        assert_eq!(compose(&p, &p.shots[0], 1, true)[0], [255; 4]);
    }

    #[test]
    fn thumbnail_averages() {
        let img = solid([0, 0, 0, 255], IRect::new(0, 0, 100, 200));
        let t = thumbnail(&img, IRect::from_size(200, 200), 4, 4);
        assert_eq!(t[0], [0, 0, 0, 255]);
        assert_eq!(t[3], [0; 4]);
    }

    #[test]
    fn merge_handles_missing_sides() {
        let a = solid([10, 20, 30, 255], IRect::new(0, 0, 5, 5));
        assert_eq!(merge(Some((&a, 1.0)), None, BlendMode::Multiply).get(1, 1), [10, 20, 30, 255]);
        assert_eq!(merge(None, Some((&a, 1.0)), BlendMode::Multiply).get(1, 1), [10, 20, 30, 255]);
        assert!(merge(None, None, BlendMode::Normal).is_blank());
    }
}

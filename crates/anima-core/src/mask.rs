//! Dense 8-bit masks: selections and fill results.

use crate::geom::{Affine, IRect};
use crate::image::{tile_rect, Image, TILE};

#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub rect: IRect,
    pub data: Vec<u8>,
}

impl Mask {
    pub fn new(rect: IRect) -> Self {
        Self { rect, data: vec![0; rect.area()] }
    }
    pub fn full(rect: IRect) -> Self {
        Self { rect, data: vec![255; rect.area()] }
    }
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u8 {
        if self.rect.contains(x, y) {
            self.data[((y - self.rect.y0) * self.rect.width() + x - self.rect.x0) as usize]
        } else {
            0
        }
    }
    /// One row of coverage starting at `x`, or `None` if it is outside.
    pub fn row(&self, x: i32, y: i32, len: usize) -> Option<(usize, &[u8])> {
        let r = IRect::new(x, y, x + len as i32, y + 1).intersect(&self.rect);
        if r.is_empty() {
            return None;
        }
        let s = ((y - self.rect.y0) * self.rect.width() + r.x0 - self.rect.x0) as usize;
        Some(((r.x0 - x) as usize, &self.data[s..s + r.width() as usize]))
    }
    pub fn is_empty(&self) -> bool {
        self.data.iter().all(|v| *v == 0)
    }
    pub fn bounds(&self) -> IRect {
        let w = self.rect.width().max(1) as usize;
        let mut out = IRect::new(0, 0, 0, 0);
        for (y, row) in self.data.chunks_exact(w).enumerate() {
            if let (Some(a), Some(b)) = (row.iter().position(|v| *v > 0), row.iter().rposition(|v| *v > 0)) {
                let y = self.rect.y0 + y as i32;
                out = out.union(&IRect::new(self.rect.x0 + a as i32, y, self.rect.x0 + b as i32 + 1, y + 1));
            }
        }
        out
    }
    pub fn invert(&mut self) {
        self.data.iter_mut().for_each(|v| *v = 255 - *v);
    }

    /// Rasterises a closed polygon (even-odd), anti-aliased, clipped to `clip`.
    /// The mask is no larger than the polygon.
    pub fn polygon(clip: IRect, pts: &[(f32, f32)]) -> Self {
        const SUB: i32 = 4;
        let span = |of: fn(&(f32, f32)) -> f32| {
            let v = pts.iter().map(of).filter(|v| v.is_finite());
            v.fold((f32::MAX, f32::MIN), |r, v| (r.0.min(v), r.1.max(v)))
        };
        let ((x0, x1), (y0, y1)) = (span(|p| p.0), span(|p| p.1));
        if pts.len() < 3 || x0 > x1 || y0 > y1 {
            return Mask::new(IRect::new(0, 0, 0, 0));
        }
        let around = IRect::new(x0.floor() as i32, y0.floor() as i32, x1.ceil() as i32, y1.ceil() as i32);
        let clip = clip.intersect(&around);
        let mut m = Mask::new(clip);
        if clip.is_empty() {
            return m;
        }
        let w = clip.width() as usize;
        let mut cover = vec![0f32; w];
        let mut xs: Vec<f32> = Vec::new();
        for y in clip.y0..clip.y1 {
            cover.fill(0.0);
            for s in 0..SUB {
                let sy = y as f32 + (s as f32 + 0.5) / SUB as f32;
                xs.clear();
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                    if (a.1 <= sy) != (b.1 <= sy) {
                        xs.push(a.0 + (sy - a.1) / (b.1 - a.1) * (b.0 - a.0));
                    }
                }
                xs.sort_by(f32::total_cmp);
                for span in xs.as_chunks::<2>().0 {
                    let x0 = (span[0] - clip.x0 as f32).clamp(0.0, w as f32);
                    let x1 = (span[1] - clip.x0 as f32).clamp(0.0, w as f32);
                    for x in x0.floor() as usize..(x1.ceil() as usize).min(w) {
                        cover[x] += (x1.min(x as f32 + 1.0) - x0.max(x as f32)).max(0.0);
                    }
                }
            }
            let row = (y - clip.y0) as usize * w;
            for (d, c) in m.data[row..row + w].iter_mut().zip(&cover) {
                *d = (c / SUB as f32 * 255.0 + 0.5) as u8;
            }
        }
        m
    }

    /// The same area on a sheet of paper that `m` leads to.
    pub fn moved(&self, m: &Affine, clip: IRect) -> Mask {
        let from = self.bounds();
        let Some(back) = m.invert().filter(|_| !from.is_empty()) else { return Mask::new(IRect::new(0, 0, 0, 0)) };
        let mut out = Mask::new(m.map_rect(&from.inflate(1)).intersect(&clip));
        let (r, w) = (out.rect, out.rect.width().max(1) as usize);
        for (y, row) in out.data.chunks_exact_mut(w).enumerate() {
            for (x, d) in row.iter_mut().enumerate() {
                let p = back.apply((r.x0 + x as i32) as f32 + 0.5, (r.y0 + y as i32) as f32 + 0.5);
                let (x, y) = (p.0 - 0.5, p.1 - 0.5);
                let (ix, iy, ax, ay) = (x.floor() as i32, y.floor() as i32, x - x.floor(), y - y.floor());
                let at = |x, y| self.get(ix + x, iy + y) as f32;
                let (a, b) = (at(0, 0) * (1.0 - ax) + at(1, 0) * ax, at(0, 1) * (1.0 - ax) + at(1, 1) * ax);
                *d = (a * (1.0 - ay) + b * ay + 0.5) as u8;
            }
        }
        out
    }

    /// Splits `img` into (selected part, remainder).
    pub fn cut(&self, img: &Image) -> (Image, Image) {
        let area = img.tile_bounds();
        let scale = |img: &Image, inside: bool| {
            let mut out = img.clone();
            out.update_tiles(area, |key, px| {
                let r = tile_rect(key);
                for (i, p) in px.iter_mut().enumerate() {
                    let v = self.get(r.x0 + i as i32 % TILE, r.y0 + i as i32 / TILE) as u32;
                    let v = if inside { v } else { 255 - v };
                    *p = p.map(|c| ((c as u32 * v + 127) / 255) as u8);
                }
            });
            out
        };
        (scale(img, true), scale(img, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polygon_fills_a_square() {
        let m = Mask::polygon(IRect::from_size(10, 10), &[(2.0, 2.0), (6.0, 2.0), (6.0, 5.0), (2.0, 5.0)]);
        assert_eq!(m.bounds(), IRect::new(2, 2, 6, 5));
        assert_eq!(m.get(3, 3), 255);
        assert_eq!(m.get(6, 3), 0);
        assert_eq!(m.rect, m.bounds(), "no larger than needed");
        let half = Mask::polygon(IRect::from_size(4, 4), &[(0.5, 0.0), (3.0, 0.0), (3.0, 4.0), (0.5, 4.0)]);
        assert_eq!(half.get(0, 1), 128);
    }

    #[test]
    fn a_mask_can_be_moved_to_another_sheet() {
        let clip = IRect::from_size(200, 200);
        let m = Mask::full(IRect::new(10, 20, 30, 50));
        assert_eq!(m.moved(&Affine::translate(7.0, -5.0), clip).bounds(), IRect::new(17, 15, 37, 45));
        let turn = Affine::rotate(std::f32::consts::FRAC_PI_2).then(&Affine::translate(100.0, 0.0));
        let turned = m.moved(&turn, clip);
        assert_eq!((turned.get(60, 20), turned.get(60, 35)), (255, 0));
        assert_eq!(turned.moved(&turn.invert().unwrap(), clip).get(20, 30), 255);
        let big = m.moved(&Affine::scale(3.0, 3.0), clip);
        assert_eq!((big.get(60, 100), big.get(20, 100)), (255, 0));
        assert!(m.moved(&Affine::scale(0.0, 1.0), clip).is_empty());
    }

    #[test]
    fn cut_partitions_pixels() {
        let img = Image::from_pixels(IRect::new(0, 0, 4, 1), &[[255; 4]; 4]);
        let m = Mask { rect: IRect::new(0, 0, 4, 1), data: vec![255, 255, 0, 0] };
        let (a, b) = m.cut(&img);
        assert_eq!((a.get(1, 0)[3], a.get(2, 0)[3]), (255, 0));
        assert_eq!((b.get(1, 0)[3], b.get(2, 0)[3]), (0, 255));
    }
}

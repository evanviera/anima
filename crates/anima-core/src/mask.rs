//! Dense 8-bit masks: selections and fill results.

use crate::geom::{Affine, IRect};
use crate::image::{tile_rect, Image, Tile, TILE_LEN, TILE_US};
use rayon::prelude::*;
use std::sync::Arc;

type Point = (f32, f32);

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
        // Many at a time, which computers are quick at.
        self.data.chunks(1024).all(|v| v.iter().fold(0, |a, b| a | b) == 0)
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

    /// Both of them together.
    pub fn with(&self, o: &Mask) -> Mask {
        self.over(self.rect.union(&o.rect)).changed_by(o, |a, b| a.max(b))
    }

    /// What is not in the other one.
    pub fn without(&self, o: &Mask) -> Mask {
        self.clone().changed_by(o, |a, b| a.min(255 - b))
    }

    /// The same for another area.
    fn over(&self, rect: IRect) -> Mask {
        let mut out = Mask::new(rect);
        let w = rect.width().max(1) as usize;
        for (y, row) in out.data.chunks_exact_mut(w).enumerate() {
            if let Some((x, own)) = self.row(rect.x0, rect.y0 + y as i32, w) {
                row[x..x + own.len()].copy_from_slice(own);
            }
        }
        out
    }

    fn changed_by(mut self, o: &Mask, f: impl Fn(u8, u8) -> u8) -> Mask {
        let (r, w) = (self.rect, self.rect.width().max(1) as usize);
        for (y, row) in self.data.chunks_exact_mut(w).enumerate() {
            if let Some((x, new)) = o.row(r.x0, r.y0 + y as i32, w) {
                row[x..x + new.len()].iter_mut().zip(new).for_each(|(a, b)| *a = f(*a, *b));
            }
        }
        self
    }

    /// Rasterises a closed polygon (even-odd), anti-aliased, clipped to `clip`.
    /// The mask is no larger than the polygon.
    pub fn polygon(clip: IRect, pts: &[(f32, f32)]) -> Self {
        Self::rasterised(clip, pts, false)
    }

    /// The same with everything that the outline goes around, also where it
    /// crosses itself or goes around twice.
    pub fn enclosed(clip: IRect, pts: &[(f32, f32)]) -> Self {
        Self::rasterised(clip, pts, true)
    }

    fn rasterised(clip: IRect, pts: &[(f32, f32)], whole: bool) -> Self {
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
        /// Rows that are done together.
        const ROWS: usize = 16;
        let w = clip.width() as usize;
        let edges: Vec<_> = pts.iter().copied().zip(pts.iter().copied().cycle().skip(1)).collect();
        m.data.par_chunks_mut(w * ROWS).enumerate().for_each(|(i, rows)| {
            let top = clip.y0 + (i * ROWS) as i32;
            let (from, to) = (top as f32, top as f32 + ROWS as f32);
            let near = |e: &&(Point, Point)| {
                let ((_, a), (_, b)) = **e;
                (a > from || b > from) && (a <= to || b <= to)
            };
            let edges: Vec<_> = edges.iter().filter(near).copied().collect();
            let (mut cover, mut xs) = (vec![0f32; w], Vec::new());
            let mut ways: Vec<(f32, bool)> = Vec::new();
            for (y, row) in (top..).zip(rows.chunks_exact_mut(w)) {
                cover.fill(0.0);
                for s in 0..SUB {
                    let sy = y as f32 + (s as f32 + 0.5) / SUB as f32;
                    xs.clear();
                    for (a, b) in &edges {
                        if (a.1 <= sy) != (b.1 <= sy) {
                            xs.push(a.0 + (sy - a.1) / (b.1 - a.1) * (b.0 - a.0));
                        }
                    }
                    if whole {
                        // Only where the outline is left for good.
                        let down = edges.iter().filter(|(a, b)| (a.1 <= sy) != (b.1 <= sy)).map(|(a, b)| a.1 <= b.1);
                        ways.clear();
                        ways.extend(xs.drain(..).zip(down));
                        ways.sort_by(|a, b| a.0.total_cmp(&b.0));
                        let mut around = 0;
                        for (x, down) in &ways {
                            let was = around;
                            around += if *down { 1 } else { -1 };
                            if (was == 0) != (around == 0) {
                                xs.push(*x);
                            }
                        }
                    }
                    xs.sort_by(f32::total_cmp);
                    for span in xs.as_chunks::<2>().0 {
                        let x0 = (span[0] - clip.x0 as f32).clamp(0.0, w as f32);
                        let x1 = (span[1] - clip.x0 as f32).clamp(0.0, w as f32);
                        // Pixels that are only partly in are at the ends.
                        let (a, b) = (x0.floor() as usize, (x1.ceil() as usize).min(w));
                        let mut part = |x: usize| {
                            cover[x] += (x1.min(x as f32 + 1.0) - x0.max(x as f32)).max(0.0);
                        };
                        if b > a {
                            part(a);
                        }
                        if b > a + 1 {
                            part(b - 1);
                            cover[a + 1..b - 1].iter_mut().for_each(|c| *c += 1.0);
                        }
                    }
                }
                for (d, c) in row.iter_mut().zip(&cover) {
                    *d = (c / SUB as f32 * 255.0 + 0.5) as i32 as u8;
                }
            }
        });
        m
    }

    /// The same area on a sheet of paper that `m` leads to.
    pub fn moved(&self, m: &Affine, clip: IRect) -> Mask {
        let from = self.bounds();
        let Some(back) = m.invert().filter(|_| !from.is_empty()) else { return Mask::new(IRect::new(0, 0, 0, 0)) };
        let mut out = Mask::new(m.map_rect(&from.inflate(1)).intersect(&clip));
        let (r, w) = (out.rect, out.rect.width().max(1) as usize);
        out.data.par_chunks_exact_mut(w).with_min_len(16).enumerate().for_each(|(y, row)| {
            for (x, d) in row.iter_mut().enumerate() {
                let p = back.apply((r.x0 + x as i32) as f32 + 0.5, (r.y0 + y as i32) as f32 + 0.5);
                let (x, y) = (p.0 - 0.5, p.1 - 0.5);
                let (ix, iy, ax, ay) = (x.floor() as i32, y.floor() as i32, x - x.floor(), y - y.floor());
                let at = |x, y| self.get(ix + x, iy + y) as f32;
                let (a, b) = (at(0, 0) * (1.0 - ax) + at(1, 0) * ax, at(0, 1) * (1.0 - ax) + at(1, 1) * ax);
                *d = (a * (1.0 - ay) + b * ay + 0.5) as u8;
            }
        });
        out
    }

    /// What is painted, as far as it is opaque.
    pub fn of(img: &Image) -> Mask {
        let rect = img.content_bounds();
        Mask { rect, data: img.read_rect(rect).iter().map(|p| p[3]).collect() }
    }

    /// Everything that is in one of the two, within the rectangle of this one.
    pub fn add(&mut self, o: &Mask) {
        let (r, w) = (self.rect, self.rect.width().max(1) as usize);
        for (y, row) in self.data.chunks_exact_mut(w).enumerate() {
            if let Some((x, src)) = o.row(r.x0, r.y0 + y as i32, w) {
                row[x..].iter_mut().zip(src).for_each(|(d, s)| *d = (*d).max(*s));
            }
        }
    }

    /// Without the steps at the edge of what is all or nothing.
    pub fn smoothed(&self) -> Mask {
        let mut out = self.within(self.rect.inflate(1));
        let w = out.rect.width() as usize;
        average(&mut out.data, w, 1);
        let mut turned = flipped(&out.data, w);
        average(&mut turned, out.rect.height() as usize, 1);
        out.data = flipped(&turned, out.rect.height() as usize);
        out
    }

    /// The part of it in another rectangle.
    pub fn within(&self, rect: IRect) -> Mask {
        let mut out = Mask::new(rect);
        let w = rect.width().max(1) as usize;
        for (y, row) in out.data.chunks_exact_mut(w).enumerate() {
            if let Some((x, src)) = self.row(rect.x0, rect.y0 + y as i32, w) {
                row[x..x + src.len()].copy_from_slice(src);
            }
        }
        out
    }

    /// With edges that go over into nothing, about as wide as `by` to both
    /// sides. At the end of `clip` it goes on as it is there.
    pub fn feathered(&self, by: f32, clip: IRect) -> Mask {
        let bounds = self.bounds();
        if by <= 0.0 || bounds.is_empty() {
            return self.clone();
        }
        // Three averages in a row are nearly a bell curve.
        let r = ((by * 0.74).round() as usize).max(1);
        let rect = bounds.inflate(3 * r as i32 + 1).intersect(&clip.union(&bounds));
        let mut out = self.within(rect);
        (0..3).for_each(|_| average(&mut out.data, rect.width() as usize, r));
        let mut turned = flipped(&out.data, rect.width() as usize);
        (0..3).for_each(|_| average(&mut turned, rect.height() as usize, r));
        out.data = flipped(&turned, rect.height() as usize);
        out
    }

    /// Larger by so many pixels all around, or smaller if it is less than 0.
    /// What ends with `clip` stays there.
    pub fn grown(&self, by: f32, clip: IRect) -> Mask {
        let bounds = self.bounds();
        if by == 0.0 || bounds.is_empty() {
            return self.clone();
        }
        let clip = clip.union(&bounds);
        if by > 0.0 {
            let mut out = self.within(bounds.inflate(by.ceil() as i32 + 1).intersect(&clip));
            widen(&mut out, by);
            return out;
        }
        let mut out = self.within(bounds.inflate(2).intersect(&clip));
        out.invert();
        widen(&mut out, -by);
        out.invert();
        out
    }

    /// Splits `img` into (selected part, remainder).
    pub fn cut(&self, img: &Image) -> (Image, Image) {
        let area = img.tile_bounds();
        let scale = |img: &Image, inside: bool| {
            let mut out = img.clone();
            out.replace_tiles(area, |key, old| {
                let (old, r) = (old?, tile_rect(key));
                let mut mask = [0u8; TILE_LEN];
                for (y, to) in (r.y0..r.y1).zip(mask.chunks_exact_mut(TILE_US)) {
                    if let Some((x, row)) = self.row(r.x0, y, TILE_US) {
                        to[x..x + row.len()].copy_from_slice(row);
                    }
                }
                if !inside {
                    mask.iter_mut().for_each(|v| *v = 255 - *v);
                }
                // Most tiles are not on the edge.
                let first = mask[0];
                match first {
                    0 | 255 if mask.iter().fold(0, |o, v| o | (v ^ first)) == 0 => {
                        return (first == 0).then(|| Arc::new(Tile::solid([0; 4])));
                    }
                    _ => {}
                }
                let mut px = old.px().to_vec();
                for (p, v) in px.iter_mut().zip(&mask) {
                    *p = p.map(|c| ((c as u32 * *v as u32 + 127) / 255) as u8);
                }
                Some(Arc::new(Tile::new(px)))
            });
            out
        };
        (scale(img, true), scale(img, false))
    }
}

/// Averages every row over `r` pixels to both sides. The ends go on.
fn average(data: &mut [u8], w: usize, r: usize) {
    let n = 2 * r as u32 + 1;
    data.par_chunks_exact_mut(w).with_min_len(16).for_each(|row| {
        let old = row.to_vec();
        let at = |i: isize| old[i.clamp(0, w as isize - 1) as usize] as u32;
        let r = r as isize;
        let mut sum: u32 = (-r..=r).map(at).sum();
        for (x, d) in row.iter_mut().enumerate() {
            *d = ((sum + n / 2) / n) as u8;
            let x = x as isize;
            sum = sum + at(x + r + 1) - at(x - r);
        }
    });
}

/// Rows become columns.
fn flipped(data: &[u8], w: usize) -> Vec<u8> {
    let h = data.len() / w.max(1);
    let mut out = vec![0; data.len()];
    out.par_chunks_exact_mut(h.max(1)).with_min_len(16).enumerate().for_each(|(x, col)| {
        col.iter_mut().enumerate().for_each(|(y, d)| *d = data[y * w + x]);
    });
    out
}

/// Adds all pixels that are not farther away than `by`.
fn widen(m: &mut Mask, by: f32) {
    let (w, h) = (m.rect.width() as usize, m.rect.height() as usize);
    // Pixels that are partly in count as a little away. All squared.
    let away = |v: u8| match v {
        0 => 1e12f32,
        v => (1.0 - v as f32 / 255.0).powi(2),
    };
    let reach = by.ceil() as usize + 1;
    // It is enough to know the closest one in each row.
    let mut near: Vec<f32> = m.data.par_iter().map(|v| away(*v)).collect();
    near.par_chunks_exact_mut(w).with_min_len(16).for_each(closest);
    let mut turned = vec![0f32; w * h];
    turned.par_chunks_exact_mut(h).with_min_len(16).enumerate().for_each(|(x, col)| {
        col.iter_mut().enumerate().for_each(|(y, d)| *d = near[y * w + x]);
        let old = col.to_vec();
        for (y, d) in col.iter_mut().enumerate() {
            for (i, v) in old[y.saturating_sub(reach)..(y + reach + 1).min(h)].iter().enumerate() {
                *d = d.min(v + (y.min(reach) as f32 - i as f32).powi(2));
            }
        }
    });
    m.data.par_chunks_exact_mut(w).with_min_len(16).enumerate().for_each(|(y, row)| {
        for (x, d) in row.iter_mut().enumerate() {
            let v = (1.0 + by - turned[x * h + y].sqrt()).clamp(0.0, 1.0);
            *d = (*d).max((v * 255.0 + 0.5) as u8);
        }
    });
}

/// How far it is to the closest pixel in a row, squared.
fn closest(row: &mut [f32]) {
    fn pass<'a>(row: impl Iterator<Item = &'a mut f32>) {
        let mut last = f32::MAX;
        for d in row {
            last = (last + 1.0).min(d.sqrt());
            *d = last * last;
        }
    }
    pass(row.iter_mut());
    pass(row.iter_mut().rev());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_are_put_together_and_taken_apart() {
        let soft = |r: IRect, n: usize| Mask { rect: r, data: (0..r.area()).map(|i| (i * n % 256) as u8).collect() };
        let (a, b) = (soft(IRect::new(-3, 2, 20, 30), 7), soft(IRect::new(10, -5, 40, 12), 13));
        let far = soft(IRect::new(100, 100, 105, 103), 3);
        for b in [b, far] {
            let (with, without) = (a.with(&b), a.without(&b));
            assert_eq!((with.rect, without.rect), (a.rect.union(&b.rect), a.rect));
            for y in -10..110 {
                for x in -10..110 {
                    let (m, n) = (a.get(x, y), b.get(x, y));
                    assert_eq!((with.get(x, y), without.get(x, y)), (m.max(n), m.min(255 - n)), "{x} {y}");
                }
            }
        }
    }

    #[test]
    fn going_around_twice_leaves_no_hole() {
        let area = IRect::from_size(20, 20);
        let square = [(2.0, 2.0), (18.0, 2.0), (18.0, 18.0), (2.0, 18.0)];
        assert_eq!(Mask::enclosed(area, &square), Mask::polygon(area, &square));
        let twice = [square, [(5.0, 5.0), (15.0, 5.0), (15.0, 15.0), (5.0, 15.0)]].concat();
        assert_eq!(Mask::polygon(area, &twice).get(10, 10), 0);
        assert_eq!(Mask::enclosed(area, &twice).get(10, 10), 255);
        // Both halves of an eight, although they go around in different ways.
        let eight = Mask::enclosed(area, &[(2.0, 2.0), (18.0, 18.0), (18.0, 2.0), (2.0, 18.0)]);
        assert_eq!((eight.get(4, 10), eight.get(16, 10), eight.get(10, 4)), (255, 255, 0));
    }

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
    fn a_mask_grows_and_shrinks() {
        let clip = IRect::from_size(200, 100);
        let m = Mask::full(IRect::new(50, 40, 90, 60));
        let big = m.grown(6.0, clip);
        assert_eq!(big.bounds(), IRect::new(44, 34, 96, 66));
        assert_eq!((big.get(44, 50), big.get(44, 34), big.get(46, 36)), (255, 0, 255), "with round corners");
        let small = m.grown(-6.0, clip);
        assert_eq!(small.bounds(), IRect::new(56, 46, 84, 54));
        assert!(m.grown(-30.0, clip).is_empty());
        // Where the paper ends, nothing was left out.
        let edge = Mask::full(IRect::new(0, 0, 90, 60));
        assert_eq!(edge.grown(-6.0, clip).bounds(), IRect::new(0, 0, 84, 54));
        assert_eq!(edge.grown(500.0, clip).bounds(), clip);
        // Half a pixel stays half a pixel.
        let soft = Mask { rect: IRect::new(0, 0, 3, 1), data: vec![255, 255, 128] };
        assert_eq!(soft.grown(3.0, clip).get(5, 0), 128);
    }

    #[test]
    fn a_soft_edge_is_even_on_both_sides() {
        let clip = IRect::from_size(400, 200);
        let m = Mask::full(IRect::new(0, 0, 200, 200)).feathered(10.0, clip);
        assert_eq!((m.get(150, 100), m.get(260, 100), m.get(0, 0), m.get(100, 199)), (255, 0, 255, 255));
        let (inside, outside) = (m.get(195, 100) as i32, m.get(204, 100) as i32);
        assert!((inside + outside - 255).abs() <= 3 && inside > 150 && outside > 40, "{inside} {outside}");
        assert!(m.get(185, 100) > 230 && m.get(214, 100) < 25);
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

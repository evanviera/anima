//! Flood fill made for line art: tolerance, gap closing, and growing under
//! the line so no halo is left between ink and colour.

use crate::color::unpremultiply;
use crate::geom::IRect;
use crate::image::Px;
use crate::mask::Mask;

#[derive(Clone, Copy, Debug)]
pub struct FillOptions {
    /// 0..=1 colour difference still considered the same area.
    pub tolerance: f32,
    /// Grow the result by this many pixels, under the surrounding line.
    pub expand: u32,
    /// Do not leak through openings up to this many pixels wide.
    pub close_gaps: u32,
    /// Fill only the connected area (false: everything of that colour).
    pub contiguous: bool,
}

impl Default for FillOptions {
    fn default() -> Self {
        Self { tolerance: 0.25, expand: 1, close_gaps: 0, contiguous: true }
    }
}

/// Finds the area around `(x, y)` in a dense premultiplied picture.
pub fn flood(px: &[Px], w: usize, h: usize, x: i32, y: i32, o: &FillOptions) -> Option<Mask> {
    assert_eq!(px.len(), w * h);
    if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
        return None;
    }
    let seed = y as usize * w + x as usize;
    let target = px[seed];
    let limit = (o.tolerance.clamp(0.0, 1.0) * 255.0) as i32;
    let same = |p: Px| -> bool {
        if p == target {
            return true;
        }
        // Compare opacity, and colour only as far as it is visible.
        let da = (p[3] as i32 - target[3] as i32).abs();
        if da > limit {
            return false;
        }
        let (a, b) = (unpremultiply(p), unpremultiply(target));
        let seen = p[3].max(target[3]) as i32;
        let dc = (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).max().unwrap();
        (p[3] == 0 || target[3] == 0) || dc * seen / 255 <= limit
    };
    let open: Vec<bool> = px.iter().map(|p| same(*p)).collect();

    let mut inside = if !o.contiguous {
        open.clone()
    } else {
        let mut result = None;
        // Try the requested gap first and relax it if the seed is in a spot
        // too tight for it.
        let mut r = o.close_gaps.div_ceil(2) as usize;
        while r > 0 {
            let mut walls: Vec<bool> = open.iter().map(|v| !v).collect();
            dilate(&mut walls, w, h, r);
            if !walls[seed] {
                let mut area = scan_fill(w, h, seed, |i| !walls[i]);
                // Undo the wall dilation. The area is more than `r` away from
                // every wall, so this cannot cross a line; the extra growth
                // steps then reach into acute corners.
                dilate(&mut area, w, h, r);
                for _ in 0..r.div_ceil(2) + 1 {
                    grow_within(&mut area, w, h, |i| open[i]);
                }
                result = Some(area);
                break;
            }
            r /= 2;
        }
        result.unwrap_or_else(|| scan_fill(w, h, seed, |i| open[i]))
    };
    for _ in 0..o.expand.min(64) {
        grow_within(&mut inside, w, h, |_| true);
    }
    let data = inside.into_iter().map(|v| if v { 255 } else { 0 }).collect();
    Some(Mask { rect: IRect::from_size(w as u32, h as u32), data })
}

fn scan_fill(w: usize, h: usize, seed: usize, open: impl Fn(usize) -> bool) -> Vec<bool> {
    let mut done = vec![false; w * h];
    let mut todo = vec![seed];
    while let Some(i) = todo.pop() {
        if done[i] || !open(i) {
            continue;
        }
        let row = i / w * w;
        let mut a = i;
        while a > row && !done[a - 1] && open(a - 1) {
            a -= 1;
        }
        let mut b = i + 1;
        while b < row + w && !done[b] && open(b) {
            b += 1;
        }
        done[a..b].fill(true);
        for up in [true, false] {
            let line = match up {
                true if row >= w => row - w,
                false if row + w < w * h => row + w,
                _ => continue,
            };
            let mut run = false;
            for x in a - row..b - row {
                let j = line + x;
                let hit = !done[j] && open(j);
                if hit && !run {
                    todo.push(j);
                }
                run = hit;
            }
        }
    }
    done
}

/// Square dilation by `r`, two linear passes.
fn dilate(m: &mut [bool], w: usize, h: usize, r: usize) {
    let pass = |m: &mut [bool], n: usize, len: usize, at: &dyn Fn(usize, usize) -> usize| {
        let mut line = vec![false; len];
        for k in 0..n {
            let mut left = 0;
            line.fill(false);
            for i in 0..len {
                left = if m[at(k, i)] { r + 1 } else { left };
                line[i] = left > 0;
                left = left.saturating_sub(1);
            }
            let mut left = 0;
            for i in (0..len).rev() {
                left = if m[at(k, i)] { r + 1 } else { left };
                line[i] |= left > 0;
                left = left.saturating_sub(1);
            }
            (0..len).for_each(|i| m[at(k, i)] = line[i]);
        }
    };
    pass(m, h, w, &|y, x| y * w + x);
    pass(m, w, h, &|x, y| y * w + x);
}

/// One 4-connected growth step limited to `allowed`.
fn grow_within(m: &mut [bool], w: usize, h: usize, allowed: impl Fn(usize) -> bool) {
    let mut add = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let near = || {
                (x > 0 && m[i - 1]) || (x + 1 < w && m[i + 1]) || (y > 0 && m[i - w]) || (y + 1 < h && m[i + w])
            };
            if !m[i] && near() && allowed(i) {
                add.push(i);
            }
        }
    }
    add.into_iter().for_each(|i| m[i] = true);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40x40 page with a 20x20 box outline whose right side has a hole.
    fn page(gap: usize) -> Vec<Px> {
        let mut px = vec![[0u8; 4]; 1600];
        for i in 10..30 {
            for j in [10 * 40 + i, 29 * 40 + i, i * 40 + 10, i * 40 + 29] {
                px[j] = [0, 0, 0, 255];
            }
        }
        for y in 20..20 + gap {
            px[y * 40 + 29] = [0; 4];
        }
        px
    }
    fn count(m: &Mask) -> usize {
        m.data.iter().filter(|v| **v > 0).count()
    }
    const EXACT: FillOptions = FillOptions { tolerance: 0.2, expand: 0, close_gaps: 0, contiguous: true };

    #[test]
    fn fills_a_closed_shape_and_grows_under_the_line() {
        let m = flood(&page(0), 40, 40, 20, 20, &EXACT).unwrap();
        assert_eq!(m.bounds(), IRect::new(11, 11, 29, 29));
        assert_eq!(count(&m), 18 * 18);
        let m = flood(&page(0), 40, 40, 20, 20, &FillOptions { expand: 1, ..EXACT }).unwrap();
        assert_eq!(m.bounds(), IRect::new(10, 10, 30, 30));
    }

    #[test]
    fn gap_closing_stops_leaks() {
        let leaky = flood(&page(3), 40, 40, 20, 20, &EXACT).unwrap();
        assert!(count(&leaky) > 1000);
        let m = flood(&page(3), 40, 40, 20, 20, &FillOptions { close_gaps: 4, ..EXACT }).unwrap();
        assert!((18 * 18..18 * 18 + 12).contains(&count(&m)), "{}", count(&m));
        assert_eq!(m.get(11, 11), 255, "corners are reached again");
    }

    #[test]
    fn global_fill_and_bounds() {
        let m = flood(&page(0), 40, 40, 20, 20, &FillOptions { contiguous: false, ..EXACT }).unwrap();
        assert_eq!(count(&m), 1600 - 76);
        assert!(flood(&page(0), 40, 40, 40, 0, &EXACT).is_none());
    }
}

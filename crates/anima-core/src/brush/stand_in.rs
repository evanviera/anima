//! Fixed tips in place of those that Photoshop simulates while you paint:
//! bundles of bristles, and chalks and pencils that wear off. They leave the
//! same kind of marks, but do not bend or get blunt.

use super::{Rng, TipBitmap};
use std::f32::consts::{PI, TAU};

/// Pixels along the longer side.
const SIDE: usize = 96;

/// Cross-section of a bundle of bristles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Bundle {
    Round,
    Flat,
    Fan,
}

/// The ends of the bristles, seen from above. `density` and `thickness` are
/// 0..=1. As a stroke each of them draws a streak.
pub(crate) fn bristles(bundle: Bundle, density: f32, thickness: f32) -> TipBitmap {
    let half = SIDE as f32 / 2.0;
    let flat = match bundle {
        Bundle::Round => 1.0,
        Bundle::Flat => 0.3,
        Bundle::Fan => 0.16,
    };
    let count = 24 + (density.clamp(0.0, 1.0) * 200.0) as usize;
    let radius = 1.6 + thickness.clamp(0.0, 1.0) * 3.0;
    let mut rng = Rng::new(0xB215_71E5);
    let mut data = vec![0f32; SIDE * SIDE];
    for i in 0..count {
        // Evenly spread over the disc, and a little out of order.
        let r = ((i as f32 + 0.5) / count as f32).sqrt();
        let a = i as f32 * PI * (3.0 - 5f32.sqrt()) + rng.signed() * 0.3;
        let reach = half - radius - 1.0;
        let (cx, cy) = (half + a.cos() * r * reach, half + a.sin() * r * reach * flat);
        let (r, ink) = (radius * (0.7 + 0.6 * rng.unit()), 0.5 + 0.5 * rng.unit());
        let (x0, x1) = ((cx - r - 1.0).max(0.0) as usize, ((cx + r + 2.0) as usize).min(SIDE));
        let (y0, y1) = ((cy - r - 1.0).max(0.0) as usize, ((cy + r + 2.0) as usize).min(SIDE));
        for y in y0..y1 {
            for x in x0..x1 {
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                let v = &mut data[y * SIDE + x];
                *v = v.max((r - d + 0.5).clamp(0.0, 1.0) * ink);
            }
        }
    }
    bitmap(data)
}

/// A tip with as many corners. The first one is at the top.
pub(crate) fn polygon(corners: u32) -> TipBitmap {
    let half = SIDE as f32 / 2.0;
    let step = TAU / corners.max(3) as f32;
    // Distance of the sides from the middle, so that the corners fit.
    let inner = (half - 1.0) * (step / 2.0).cos();
    // A square lies on one of its sides.
    let turn = if corners == 4 { step / 2.0 } else { 0.0 };
    let data = (0..SIDE * SIDE).map(|i| {
        let (x, y) = ((i % SIDE) as f32 + 0.5 - half, (i / SIDE) as f32 + 0.5 - half);
        let a = (x.atan2(-y) + turn).rem_euclid(step) - step / 2.0;
        (inner - x.hypot(y) * a.cos() + 0.5).clamp(0.0, 1.0)
    });
    bitmap(data.collect())
}

/// From the heights of the tip on a square grid, little-endian floats that go
/// from 0 to 1. What stands out touches the paper.
pub(crate) fn worn(grid: usize, heights: &[u8]) -> Option<TipBitmap> {
    let (heights, rest) = heights.as_chunks::<4>();
    if !(2..=512).contains(&grid) || heights.len() != grid * grid || !rest.is_empty() {
        return None;
    }
    let heights: Vec<f32> = heights.iter().map(|b| f32::from_le_bytes(*b)).collect();
    if heights.iter().any(|h| !h.is_finite()) || heights.iter().all(|h| *h <= 0.05) {
        return None;
    }
    let at = |x: usize, y: usize| heights[y.min(grid - 1) * grid + x.min(grid - 1)].clamp(0.0, 1.0);
    let scale = (grid - 1) as f32 / (SIDE - 1) as f32;
    let data = (0..SIDE * SIDE).map(|i| {
        let (x, y) = ((i % SIDE) as f32 * scale, (i / SIDE) as f32 * scale);
        let (ix, iy, ax, ay) = (x as usize, y as usize, x.fract(), y.fract());
        let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
        let low = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
        (top + (low - top) * ay) * 1.5
    });
    Some(bitmap(data.collect()))
}

fn bitmap(data: Vec<f32>) -> TipBitmap {
    TipBitmap::new(SIDE, SIDE, data.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered(t: &TipBitmap) -> f32 {
        t.data().iter().map(|v| *v as f32 / 255.0).sum::<f32>() / (SIDE * SIDE) as f32
    }

    #[test]
    fn bundles_have_gaps_and_their_shape() {
        let round = covered(&bristles(Bundle::Round, 0.3, 0.1));
        assert!((0.03..0.6).contains(&round), "{round}");
        assert!(covered(&bristles(Bundle::Round, 0.9, 0.1)) > round, "more of them");
        let rows = |t: TipBitmap| t.data().chunks(SIDE).filter(|r| r.iter().any(|v| *v > 0)).count();
        assert!(rows(bristles(Bundle::Flat, 0.3, 0.1)) * 2 < rows(bristles(Bundle::Round, 0.3, 0.1)));
    }

    #[test]
    fn polygons() {
        let (square, triangle) = (covered(&polygon(4)), covered(&polygon(3)));
        assert!((square - 0.48).abs() < 0.04, "{square}");
        assert!((triangle - 0.31).abs() < 0.04, "{triangle}");
        let t = polygon(3);
        assert!(t.data()[5 * SIDE + SIDE / 2] > 200 && t.data()[5 * SIDE + 5] == 0, "a corner at the top");
    }

    #[test]
    fn heights_make_a_tip() {
        let grid = |v: [f32; 9]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        assert_eq!(covered(&worn(3, &grid([1.0; 9])).unwrap()), 1.0);
        let cone = worn(3, &grid([0.0, 0.4, 0.0, 0.4, 0.9, 0.4, 0.0, 0.4, 0.0])).unwrap();
        assert!(cone.data()[0] == 0 && cone.data()[SIDE / 2 * SIDE + SIDE / 2] == 255);
        assert!(worn(3, &[0; 35]).is_none() && worn(3, &[0; 36]).is_none() && worn(0, &[]).is_none());
        assert!(worn(2, &[0xFF; 16]).is_none(), "not a number");
    }
}

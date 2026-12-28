//! Paint that goes from one colour of the picture to another one: from the one
//! where the pen went down to the one that it is over now. Nothing else counts,
//! and what lies between the two is painted over.
//!
//! These colours have their alpha multiplied in, so where there is no paint at
//! one end, the other one fades away.

use crate::blend::BlendMode;
use crate::gradient::noises;
use crate::image::{Image, Px, TILE_US};
use crate::paint;
use crate::render::{self, Step};
use std::sync::Arc;

pub type Color = [f32; 4];
type Point = (f32, f32);

/// The picture that the two colours are taken from, as it lies on the layer
/// that is painted on.
#[derive(Clone, Debug)]
pub struct Seen(Arc<[Step]>);

impl Seen {
    pub fn new(steps: Vec<Step>) -> Seen {
        Seen(steps.into())
    }

    /// Only this drawing.
    pub fn drawing(image: &Arc<Image>) -> Seen {
        let image = image.clone();
        Seen::new(vec![Step::Draw { layer: 0, image, opacity: 1.0, blend: BlendMode::Normal, atop: false }])
    }

    /// The colour of a spot that goes this far around a place. A single pixel
    /// of grainy paint could have any colour.
    pub fn at(&self, (x, y): Point, reach: f32) -> Color {
        let (cx, cy) = (x.floor() as i32, y.floor() as i32);
        let far = reach.max(0.0) + 1.0;
        let n = far.ceil() as i32;
        let (mut sum, mut all) = ([0f64; 4], 0f64);
        for py in cy - n..=cy + n {
            for px in cx - n..=cx + n {
                let (dx, dy) = (px as f32 + 0.5 - x, py as f32 + 0.5 - y);
                // The middle counts most, so nothing jumps while the pen moves.
                let k = (1.0 - (dx * dx + dy * dy) / (far * far)) as f64;
                if k > 0.0 {
                    let c = render::sample(&self.0, px, py, None);
                    (0..4).for_each(|i| sum[i] += c[i] as f64 * k);
                    all += k;
                }
            }
        }
        sum.map(|v| (v / all / 255.0).min(1.0) as f32)
    }
}

/// The two colours.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ends(pub Color, pub Color);

/// Steps between colours that are wider than this can be seen, in pixels. Noise
/// makes files larger, so there is none before that.
const WIDE: f32 = 8.0;

impl Ends {
    /// Both are the same.
    pub fn is_even(&self) -> bool {
        self.0 == self.1
    }

    /// Whether one would see steps if it takes this many pixels to get from one
    /// colour to the other.
    pub fn has_steps(&self, len: f32) -> bool {
        let most = (0..4).map(|i| (self.0[i] - self.1[i]).abs() * 255.0).fold(0.0, f32::max);
        most > 0.0 && len / most > WIDE
    }

    /// The colours for these parts of the way, 0..=1.
    #[inline]
    pub fn row(&self, t: &[f32], out: &mut [Color]) {
        let (a, b) = (self.0, self.1);
        let way = [b[0] - a[0], b[1] - a[1], b[2] - a[2], b[3] - a[3]];
        for (o, t) in out.iter_mut().zip(t) {
            *o = [a[0] + way[0] * t, a[1] + way[1] * t, a[2] + way[2] * t, a[3] + way[3] * t];
        }
    }
}

/// What to add before colours of a row become bytes. Noise hides steps, but
/// only where the colour changes.
pub fn rounding((x, y): (i32, i32), t: &[f32], noise: bool, up: &mut [f32]) {
    if !noise {
        return up.fill(0.5);
    }
    noises(x, y, up);
    for (u, t) in up.iter_mut().zip(t) {
        // Not quite from end to end, or a colour that is exact would change.
        *u = if *t > 0.0 && *t < 1.0 { 0.001 + *u * 0.998 } else { 0.5 };
    }
}

/// Paints a row of pixels that begins at a place. `t` is how far each of them
/// is on the way, and `lock` leaves the silhouette as it is.
pub fn lay(ends: &Ends, at: (i32, i32), px: &mut [Px], t: &[f32], cover: &[f32], lock: bool, noise: bool) {
    let n = px.len();
    let (mut new, mut up) = ([[0.0; 4]; TILE_US], [0.5; TILE_US]);
    ends.row(t, &mut new[..n]);
    rounding(at, t, noise, &mut up[..n]);
    paint::towards(px, &new[..n], cover, lock, &up[..n]);
}

/// Goes from one place straight to another one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Across {
    pub from: Point,
    pub to: Point,
    pub ends: Ends,
}

impl Across {
    pub fn len(&self) -> f32 {
        (self.to.0 - self.from.0).hypot(self.to.1 - self.from.1)
    }

    /// How far along each pixel of a row is.
    pub fn ways(&self, (x, y): (i32, i32), out: &mut [f32]) {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let square = dx * dx + dy * dy;
        if square < 1e-6 {
            return out.fill(0.0);
        }
        let (gx, gy) = (dx / square, dy / square);
        let from = (x as f32 + 0.5 - self.from.0) * gx + (y as f32 + 0.5 - self.from.1) * gy;
        out.iter_mut().enumerate().for_each(|(i, t)| *t = (from + gx * i as f32).clamp(0.0, 1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IRect;

    const RED: Px = [255, 0, 0, 255];

    #[test]
    fn a_spot_is_the_mean_of_what_is_around() {
        let area = IRect::new(0, 0, 40, 40);
        let plain = Arc::new(Image::from_pixels(area, &vec![RED; area.area()]));
        let seen = Seen::drawing(&plain);
        for reach in [0.0, 1.5, 6.0] {
            assert_eq!(seen.at((20.3, 20.8), reach), [1.0, 0.0, 0.0, 1.0], "even paint stays exactly what it is");
            assert_eq!(seen.at((80.0, 80.0), reach), [0.0; 4]);
        }
        // Grain of black and white is grey, wherever the pen is.
        let grain: Vec<Px> = (0..area.area()).map(|i| [((i * 7919) / 8 % 2) as u8 * 255; 3]).map(opaque).collect();
        let seen = Seen::drawing(&Arc::new(Image::from_pixels(area, &grain)));
        for i in 0..10 {
            let c = seen.at((15.0 + i as f32, 20.0), 6.0);
            assert!((c[0] - 0.5).abs() < 0.12 && c[3] == 1.0, "{c:?}");
        }
        // On the edge of paint it is half see-through.
        let c = Seen::drawing(&plain).at((40.0, 20.0), 4.0);
        assert!((c[3] - 0.5).abs() < 0.02 && (c[0] - c[3]).abs() < 1e-6, "{c:?}");
    }

    fn opaque([r, g, b]: [u8; 3]) -> Px {
        [r, g, b, 255]
    }

    #[test]
    fn it_goes_evenly_from_one_place_to_another() {
        let ends = Ends([1.0, 0.0, 0.0, 1.0], [0.0; 4]);
        let a = Across { from: (10.0, 5.0), to: (110.0, 5.0), ends };
        let mut t = [0.0; 128];
        a.ways((0, 77), &mut t);
        assert_eq!((t[0], t[9], t[110], t[127]), (0.0, 0.0, 1.0, 1.0));
        assert!((t[59] - 0.495).abs() < 1e-5);
        Across { to: a.from, ..a }.ways((0, 0), &mut t);
        assert_eq!(t, [0.0; 128], "no way at all");
    }

    #[test]
    fn noise_only_where_steps_would_be_seen() {
        let grey = |v: f32| [v, v, v, 1.0];
        let far = Ends(grey(0.2), grey(0.3));
        assert!(far.has_steps(1000.0) && !far.has_steps(100.0));
        assert!(!Ends(grey(0.2), grey(0.2)).has_steps(1e6));
        // Colours that are exact stay so.
        let mut px = [[0, 0, 0, 0]; TILE_US];
        let t: Vec<f32> = (0..TILE_US).map(|i| i as f32 / TILE_US as f32).collect();
        let ends = Ends([10.0 / 255.0, 0.0, 0.0, 1.0], [10.0 / 255.0, 0.2, 0.0, 1.0]);
        for y in 0..50 {
            lay(&ends, (0, y), &mut px, &t, &[1.0; TILE_US], false, true);
            assert!(px.iter().all(|p| p[0] == 10 && p[2] == 0 && p[3] == 255), "{px:?}");
        }
    }
}

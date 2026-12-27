//! Nodes that change colours, each pixel by itself.

use super::light::bright;
use super::Ctx;
use crate::color::{hsv_to_rgb, rgb_to_hsv};
use crate::comp::{table, Curve, Swap, Value};
use crate::pic::{light, shine, straight, with_alpha, Pic};

pub fn luma(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

pub fn to_linear(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
pub fn from_linear(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Changes the colour of what is painted and leaves the opacity. What is
/// brighter than white stays as much brighter.
fn recolour(c: &Ctx, pic: &Pic, f: impl Fn([f32; 3]) -> [f32; 3] + Sync) -> Pic {
    pic.cropped(c.rect).map(|p| {
        if p[3] <= 0.0 {
            return p;
        }
        let k = shine(p);
        with_alpha(f(straight(p)).map(|v| v.clamp(0.0, 1.0) * k), p[3])
    })
}

/// Makes the bright parts shine: they get as much light as lamps have, which is
/// seen in what glows, blurs and streaks do with them.
pub fn lamps(c: &Ctx, pic: &Pic) -> Pic {
    let (from, times) = (c.part("from"), c.number("times").max(1.0));
    pic.cropped(c.rect).map(|p| {
        // Less at soft edges, which would be hard ones otherwise.
        let k = bright(p, from) * p[3] * p[3];
        if k <= 0.0 {
            return p;
        }
        let by = 1.0 + (times - 1.0) * k;
        with_alpha(light(p).map(|v| from_linear(to_linear(v) * by)), p[3])
    })
}

/// A function of one value as a table, which is much faster.
struct Table(Vec<f32>);

impl Table {
    const N: usize = 1024;
    fn new(f: impl Fn(f32) -> f32) -> Table {
        Table((0..=Self::N).map(|i| f(i as f32 / Self::N as f32)).collect())
    }
    #[inline]
    fn get(&self, v: f32) -> f32 {
        let at = v.clamp(0.0, 1.0) * Self::N as f32;
        let i = (at as usize).min(Self::N - 1);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (at - i as f32)
    }
}

pub fn adjust(c: &Ctx, pic: &Pic) -> Pic {
    let light = 2f32.powf(c.number("exposure"));
    let contrast = c.part("contrast");
    // Up to about four times as steep, or down to an even grey.
    let slope = if contrast >= 0.0 { 1.0 + 3.0 * contrast * contrast + contrast } else { 1.0 + contrast };
    let warmth = c.part("warmth");
    // Warmer light has more red and less blue at about the same brightness.
    let tint = [1.0 + 0.35 * warmth, 1.0 + 0.02 * warmth, 1.0 - 0.35 * warmth];
    let tables: [Table; 3] = std::array::from_fn(|i| {
        Table::new(|v| {
            let v = from_linear((to_linear(v) * light * tint[i]).min(4.0)).min(1.0);
            ((v - 0.5) * slope + 0.5).clamp(0.0, 1.0)
        })
    });
    let same = c.number("exposure") == 0.0 && contrast == 0.0 && warmth == 0.0;
    let (sat, hue) = (1.0 + c.part("saturation"), c.number("hue") / 360.0);
    recolour(c, pic, |p| {
        let mut p = if same { p } else { std::array::from_fn(|i| tables[i].get(p[i])) };
        if hue != 0.0 {
            let l = luma(p);
            let [h, s, v] = rgb_to_hsv(p);
            p = hsv_to_rgb([(h + hue).rem_euclid(1.0), s, v]);
            // Yellow is brighter than blue: keep the brightness as it was.
            let d = l - luma(p);
            p = p.map(|v| (v + d).clamp(0.0, 1.0));
        }
        if sat != 1.0 {
            let l = luma(p);
            p = p.map(|v| l + (v - l) * sat);
        }
        p
    })
}

pub fn levels(c: &Ctx, pic: &Pic) -> Pic {
    let (black, white) = (c.part("black"), c.part("white"));
    let (low, high) = (c.part("low"), c.part("high"));
    let power = 1.0 / c.number("middle").max(0.01);
    let table = Table::new(|v| {
        let v = ((v - black) / (white - black).max(1e-3)).clamp(0.0, 1.0);
        low + (high - low) * v.powf(power)
    });
    recolour(c, pic, |p| p.map(|v| table.get(v)))
}

/// A smooth line through points that never swings past them.
pub fn curve_at(points: &Curve, x: f32) -> f32 {
    let Some(i) = points.iter().position(|p| p.0 >= x) else { return points.last().map_or(x, |p| p.1) };
    if i == 0 || points[i].0 == x {
        return points[i].1;
    }
    let slope = |i: usize| {
        let (a, b) = (points[i], points[i + 1]);
        (b.1 - a.1) / (b.0 - a.0).max(1e-6)
    };
    // Fritsch and Carlson's way to keep it from overshooting.
    let tangent = |i: usize| {
        if i == 0 {
            return slope(0);
        }
        if i + 1 == points.len() {
            return slope(i - 1);
        }
        let (a, b) = (slope(i - 1), slope(i));
        if a * b <= 0.0 {
            0.0
        } else {
            2.0 * a * b / (a + b)
        }
    };
    let (a, b) = (points[i - 1], points[i]);
    let w = b.0 - a.0;
    let t = (x - a.0) / w;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * a.1
        + (t3 - 2.0 * t2 + t) * w * tangent(i - 1)
        + (3.0 * t2 - 2.0 * t3) * b.1
        + (t3 - t2) * w * tangent(i)
}

pub fn curves(c: &Ctx, pic: &Pic) -> Pic {
    let Some(Value::Curves(lines)) = c.node.value("curves") else { return pic.cropped(c.rect) };
    let tables: [Table; 3] =
        std::array::from_fn(|i| Table::new(|v| curve_at(&lines[0], curve_at(&lines[i + 1], v).clamp(0.0, 1.0))));
    recolour(c, pic, |p| std::array::from_fn(|i| tables[i].get(p[i])))
}

pub fn balance(c: &Ctx, pic: &Pic) -> Pic {
    let by = |key: &str| c.colour(key).map(|v| (v - 0.5) * 1.2);
    let (dark, mid, light) = (by("shadows"), by("middle"), by("lights"));
    let keep = c.is_on("keep");
    recolour(c, pic, |p| {
        let l = luma(p);
        let (d, h) = ((1.0 - l) * (1.0 - l), l * l);
        let m = 1.0 - d - h;
        let q: [f32; 3] = std::array::from_fn(|i| p[i] + dark[i] * d + mid[i] * m * 1.5 + light[i] * h);
        if !keep {
            return q;
        }
        let k = l - luma(q);
        // Bright and dark ends have no room for colour without this.
        let q = q.map(|v| v + k);
        let over = q.iter().fold(0f32, |m, v| m.max(v - 1.0).max(-v));
        if over <= 0.0 {
            return q;
        }
        let far = q.iter().fold(0f32, |m, v| m.max((v - l).abs())).max(1e-6);
        let k = (1.0 - over / far).max(0.0);
        q.map(|v| l + (v - l) * k)
    })
}

pub fn gradient_at(stops: &[(f32, [f32; 3])], x: f32) -> [f32; 3] {
    let after = stops.iter().position(|s| s.0 > x);
    match after {
        None => stops.last().map_or([x; 3], |s| s.1),
        Some(0) => stops[0].1,
        Some(i) => {
            let (a, b) = (stops[i - 1], stops[i]);
            let t = (x - a.0) / (b.0 - a.0).max(1e-6);
            std::array::from_fn(|c| a.1[c] + (b.1[c] - a.1[c]) * t)
        }
    }
}

pub fn gradient_map(c: &Ctx, pic: &Pic) -> Pic {
    let Some(Value::Gradient(stops)) = c.node.value("gradient") else { return pic.cropped(c.rect) };
    let tables: [Table; 3] = std::array::from_fn(|i| Table::new(|v| gradient_at(stops, v)[i]));
    recolour(c, pic, |p| {
        let l = luma(p);
        std::array::from_fn(|i| tables[i].get(l))
    })
}

pub fn flat(c: &Ctx, pic: &Pic) -> Pic {
    let colour = c.colour("colour");
    recolour(c, pic, |_| colour)
}

pub fn lut(c: &Ctx, pic: &Pic) -> Pic {
    match table::of(c.node.value("file")) {
        Some(t) => recolour(c, pic, |p| t.at(p)),
        None => pic.cropped(c.rect),
    }
}

/// How different two colours look, about 0..=1.
#[inline]
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d: [f32; 3] = std::array::from_fn(|i| a[i] - b[i]);
    // A cheap stand-in for a colour space in which distances look even.
    ((d[0] * d[0] * 2.5 + d[1] * d[1] * 4.0 + d[2] * d[2] * 2.5) / 9.0).sqrt()
}

/// 1 up to `reach`, falling to 0 over the next `soft`.
#[inline]
fn within(d: f32, reach: f32, soft: f32) -> f32 {
    if d <= reach {
        1.0
    } else if d >= reach + soft {
        0.0
    } else {
        let t = 1.0 - (d - reach) / soft;
        t * t * (3.0 - 2.0 * t)
    }
}

pub fn select(c: &Ctx, pic: &Pic) -> Pic {
    let (want, reach, soft) = (c.colour("colour"), c.part("reach") + 0.002, c.part("soft"));
    let invert = c.is_on("invert");
    pic.cropped(c.rect).map(|p| {
        if p[3] <= 0.0 {
            return p;
        }
        let k = within(distance(straight(p), want), reach, soft);
        let k = if invert { 1.0 - k } else { k };
        p.map(|v| v * k)
    })
}

/// Exchanges the colours of a palette.
struct Palette {
    from: Vec<[f32; 3]>,
    to: Vec<[f32; 3]>,
    reach: f32,
    soft: f32,
    /// How many of them the person listed. Black and white come after.
    own: usize,
}

impl Palette {
    fn new(swaps: &[Swap], reach: f32, soft: f32) -> Palette {
        let unit = |c: [u8; 3]| c.map(|v| v as f32 / 255.0);
        let mut p = Palette {
            from: swaps.iter().map(|s| unit(s.0)).collect(),
            to: swaps.iter().map(|s| unit(s.1)).collect(),
            reach,
            soft,
            own: swaps.len(),
        };
        for c in [[0.0; 3], [1.0; 3]] {
            if !p.from.iter().any(|f| distance(*f, c) < 0.02) {
                p.from.push(c);
                p.to.push(c);
            }
        }
        p
    }

    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let near = (0..self.own).map(|i| (distance(c, self.from[i]), i)).min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((d, i)) = near else { return c };
        let moved = |k: f32| std::array::from_fn(|n| c[n] + (self.to[i][n] - self.from[i][n]) * k);
        if d <= self.reach {
            return moved(1.0);
        }
        // Where two areas meet, their colours are mixed. Such a colour gets
        // the same mix of the new colours, or old ones would shine through
        // along every edge.
        let mut best = (0.012f32, 0, 0, 0.0);
        for i in 0..self.own {
            for j in 0..self.from.len() {
                if j == i || (j < self.own && j < i) {
                    continue;
                }
                let (a, b) = (self.from[i], self.from[j]);
                let ab: [f32; 3] = std::array::from_fn(|n| b[n] - a[n]);
                let len: f32 = ab.iter().map(|v| v * v).sum();
                if len < 1e-6 {
                    continue;
                }
                let t = (0..3).map(|n| (c[n] - a[n]) * ab[n]).sum::<f32>() / len;
                if !(0.0..=1.0).contains(&t) {
                    continue;
                }
                let d = distance(c, std::array::from_fn(|n| a[n] + ab[n] * t));
                if d < best.0 {
                    best = (d, i, j, t);
                }
            }
        }
        if best.0 < 0.012 {
            let (_, i, j, t) = best;
            return std::array::from_fn(|n| self.to[i][n] + (self.to[j][n] - self.to[i][n]) * t);
        }
        moved(within(d, self.reach, self.soft))
    }
}

pub fn replace(c: &Ctx, pic: &Pic) -> Pic {
    let Some(Value::Palette(swaps)) = c.node.value("palette") else { return pic.cropped(c.rect) };
    if swaps.is_empty() {
        return pic.cropped(c.rect);
    }
    let palette = Palette::new(swaps, c.part("reach") + 0.002, c.part("soft"));
    let mut out = pic.cropped(c.rect);
    out.rows(|_, row| {
        // Paint comes in areas of one colour: mostly the last answer will do.
        let mut known: Vec<([u32; 3], [f32; 3])> = vec![([u32::MAX; 3], [0.0; 3]); 64];
        for p in row.iter_mut().filter(|p| p[3] > 0.0) {
            let c = straight(*p);
            let k = shine(*p);
            let key = c.map(|v| (v * 1023.0 + 0.5) as u32);
            let slot = &mut known[(key[0].wrapping_mul(7) ^ key[1].wrapping_mul(31) ^ key[2]) as usize % 64];
            if slot.0 != key {
                *slot = (key, palette.apply(key.map(|v| v as f32 / 1023.0)).map(|v| v.clamp(0.0, 1.0)));
            }
            *p = with_alpha(slot.1.map(|v| v * k), p[3]);
        }
    });
    out
}

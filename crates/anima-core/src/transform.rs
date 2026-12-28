//! Affine resampling of drawings.

use crate::color::to_u8;
use crate::geom::{Affine, IRect};
use crate::image::{tile_rect, Image, TILE};

/// Transforms `src` by `m`, keeping only what lands inside `clip`. Whole-pixel
/// moves are lossless; everything else is bilinear, supersampled when shrinking.
pub fn transform(src: &Image, m: &Affine, clip: IRect) -> Image {
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    let is_move = *m == Affine::translate(m.e, m.f);
    if is_move && whole(m.e) && whole(m.f) {
        return src.translated(m.e.round() as i32, m.f.round() as i32);
    }
    let mut out = Image::new();
    let bounds = src.content_bounds();
    let Some(inv) = m.invert() else { return out };
    if bounds.is_empty() {
        return out;
    }
    let src_rect = bounds.inflate(1);
    let (w, h) = (src_rect.width(), src_rect.height());
    let px = src.read_rect(src_rect);
    let at = |x: i32, y: i32| -> [f32; 4] {
        if x >= 0 && y >= 0 && x < w && y < h {
            px[(y * w + x) as usize].map(|c| c as f32)
        } else {
            [0.0; 4]
        }
    };
    let sample = |x: f32, y: f32| -> [f32; 4] {
        let (x, y) = (x - src_rect.x0 as f32 - 0.5, y - src_rect.y0 as f32 - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        let (ax, ay, ix, iy) = (x - fx, y - fy, fx as i32, fy as i32);
        if ix < -1 || iy < -1 || ix >= w || iy >= h {
            return [0.0; 4];
        }
        let (a, b, c, d) = (at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * ax;
            let bot = c[i] + (d[i] - c[i]) * ax;
            top + (bot - top) * ay
        })
    };
    let shrink = inv.a.hypot(inv.b).max(inv.c.hypot(inv.d));
    let taps = shrink.ceil().clamp(1.0, 6.0) as i32;
    let norm = 1.0 / (255.0 * (taps * taps) as f32);

    out.update_tiles(m.map_rect(&bounds).inflate(1).intersect(&clip), |key, out| {
        let r = tile_rect(key);
        for (i, p) in out.iter_mut().enumerate() {
            let (x, y) = (r.x0 + i as i32 % TILE, r.y0 + i as i32 / TILE);
            let mut sum = [0f32; 4];
            for j in 0..taps {
                for k in 0..taps {
                    let ox = (k as f32 + 0.5) / taps as f32;
                    let oy = (j as f32 + 0.5) / taps as f32;
                    let (sx, sy) = inv.apply(x as f32 + ox, y as f32 + oy);
                    let s = sample(sx, sy);
                    (0..4).for_each(|c| sum[c] += s[c]);
                }
            }
            *p = sum.map(|v| to_u8(v * norm));
        }
    });
    out
}

pub type Point = (f32, f32);

/// Another shape for a box: its corners pulled apart, or bent like a sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Top left, top right, bottom right, bottom left. Straight lines stay
    /// straight, as on something seen from the side.
    Corners([Point; 4]),
    /// Four rows of four points that pull at the sheet. It only goes through
    /// those in the corners.
    Sheet([Point; 16]),
}

/// Where the corners are among the points of a sheet.
pub const ENDS: [usize; 4] = [0, 3, 15, 12];

/// How much each of four points counts at `t`, and how that changes there.
/// Outside of 0 to 1 everything goes straight on.
fn weights(t: f32) -> ([f32; 4], f32) {
    let c = t.clamp(0.0, 1.0);
    let u = 1.0 - c;
    ([u * u * u, 3.0 * u * u * c, 3.0 * u * c * c, c * c * c], t - c)
}

impl Shape {
    /// The box as it is.
    pub fn plain(r: &IRect) -> Shape {
        let (x0, y0, x1, y1) = (r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32);
        Shape::Corners([(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
    }

    pub fn corners(&self) -> [Point; 4] {
        match self {
            Shape::Corners(c) => *c,
            Shape::Sheet(p) => ENDS.map(|i| p[i]),
        }
    }

    /// Where a place in the box ends up. Its corners are at 0 and 1.
    pub fn at(&self, u: f32, v: f32) -> Point {
        match self {
            Shape::Corners(c) => {
                let [x, y, w] = square_to(c).apply(u, v);
                (x / w, y / w)
            }
            Shape::Sheet(p) => {
                let ((a, past_u), (b, past_v)) = (weights(u), weights(v));
                let sum = |a: [f32; 4], b: [f32; 4]| {
                    p.iter().enumerate().fold((0.0, 0.0), |s, (i, p)| {
                        let k = a[i % 4] * b[i / 4];
                        (s.0 + p.0 * k, s.1 + p.1 * k)
                    })
                };
                let mut at = sum(a, b);
                // The slope of the edge it left by.
                let slope = |past: f32| if past < 0.0 { [-3.0, 3.0, 0.0, 0.0] } else { [0.0, 0.0, -3.0, 3.0] };
                for (past, s) in [(past_u, sum(slope(past_u), b)), (past_v, sum(a, slope(past_v)))] {
                    if past != 0.0 {
                        at = (at.0 + s.0 * past, at.1 + s.1 * past);
                    }
                }
                at
            }
        }
    }

    /// A sheet that lies just like this.
    pub fn sheet(&self) -> [Point; 16] {
        match self {
            Shape::Sheet(p) => *p,
            Shape::Corners(_) => {
                // Points that make it go through nine places of the old shape.
                let on: [Point; 16] = std::array::from_fn(|i| self.at((i % 4) as f32 / 3.0, (i / 4) as f32 / 3.0));
                let line = |p: [f32; 4]| {
                    let (a, b) = (
                        (-5.0 * p[0] + 18.0 * p[1] - 9.0 * p[2] + 2.0 * p[3]) / 6.0,
                        (2.0 * p[0] - 9.0 * p[1] + 18.0 * p[2] - 5.0 * p[3]) / 6.0,
                    );
                    [p[0], a, b, p[3]]
                };
                let both = |of: fn(&Point) -> f32| {
                    let rows: Vec<[f32; 4]> =
                        (0..4).map(|y| line(std::array::from_fn(|x| of(&on[y * 4 + x])))).collect();
                    let cols: Vec<[f32; 4]> = (0..4).map(|x| line(std::array::from_fn(|y| rows[y][x]))).collect();
                    move |i: usize| cols[i % 4][i / 4]
                };
                let (x, y) = (both(|p| p.0), both(|p| p.1));
                std::array::from_fn(|i| (x(i), y(i)))
            }
        }
    }

    /// Which place in the box is at this point now, if it is on it.
    pub fn find(&self, p: Point) -> Option<(f32, f32)> {
        const N: usize = 24;
        let knot = |x: usize, y: usize| {
            let (u, v) = (x as f32 / N as f32, y as f32 / N as f32);
            (self.at(u, v), (u, v))
        };
        let parts = (0..N * N).flat_map(|i| {
            let (x, y) = (i % N, i / N);
            let (a, b, c, d) = (knot(x, y), knot(x + 1, y), knot(x + 1, y + 1), knot(x, y + 1));
            [[a, b, c], [a, c, d]]
        });
        // What was drawn last is on top.
        let on = |t: [(Point, Point); 3]| {
            let part = Part::new(t)?;
            let side = |i: usize| {
                let (a, b) = (part.at[i], part.at[(i + 1) % 3]);
                (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
            };
            let sides = [side(0), side(1), side(2)];
            let inside = sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0);
            inside.then(|| part.back.apply(p.0, p.1))
        };
        parts.filter_map(on).next_back()
    }

    /// The same with its corners elsewhere, and all between them along with
    /// them. None if that would turn part of it inside out.
    pub fn with_corners(&self, to: [Point; 4]) -> Option<Shape> {
        if !is_open(&to) {
            return None;
        }
        Some(match self {
            Shape::Corners(_) => Shape::Corners(to),
            Shape::Sheet(p) => {
                let from = self.corners();
                if !is_open(&from) {
                    return None;
                }
                let way = square_to(&from).inverse().then(&square_to(&to));
                let moved = p.map(|p| {
                    let [x, y, w] = way.apply(p.0, p.1);
                    (w.abs() > 1e-6).then_some((x / w, y / w))
                });
                if moved.iter().any(Option::is_none) {
                    return None;
                }
                Shape::Sheet(moved.map(Option::unwrap))
            }
        })
    }

    pub fn moved(&self, m: &Affine) -> Shape {
        match self {
            Shape::Corners(p) => Shape::Corners(p.map(|p| m.apply(p.0, p.1))),
            Shape::Sheet(p) => Shape::Sheet(p.map(|p| m.apply(p.0, p.1))),
        }
    }

    /// Around all of it.
    pub fn bounds(&self) -> IRect {
        let n = if matches!(self, Shape::Corners(_)) { 1 } else { 24 };
        let at = |i: i32| self.at((i % (n + 1)) as f32 / n as f32, (i / (n + 1)) as f32 / n as f32);
        around((0..(n + 1) * (n + 1)).map(at))
    }
}

fn around(points: impl Iterator<Item = Point>) -> IRect {
    let first = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let r = points.fold(first, |r, p| (r.0.min(p.0), r.1.min(p.1), r.2.max(p.0), r.3.max(p.1)));
    let whole = |v: f32| v.clamp(-1e6, 1e6);
    IRect::new(whole(r.0).floor() as i32, whole(r.1).floor() as i32, whole(r.2).ceil() as i32, whole(r.3).ceil() as i32)
}

/// Whether four corners go around in one direction, with some room between.
fn is_open(c: &[Point; 4]) -> bool {
    let turn = |i: usize| {
        let (a, b, c) = (c[i], c[(i + 1) % 4], c[(i + 2) % 4]);
        (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0)
    };
    let turns: [f32; 4] = std::array::from_fn(turn);
    turns.iter().all(|t| *t > 0.5) || turns.iter().all(|t| *t < -0.5)
}

/// Straight lines to straight lines: three rows of three.
#[derive(Clone, Copy)]
struct Flat([[f64; 3]; 3]);

impl Flat {
    fn apply(&self, x: f32, y: f32) -> [f32; 3] {
        self.0.map(|r| (r[0] * x as f64 + r[1] * y as f64 + r[2]) as f32)
    }
    /// First this, then the other.
    fn then(&self, o: &Flat) -> Flat {
        Flat(o.0.map(|r| std::array::from_fn(|c| (0..3).map(|i| r[i] * self.0[i][c]).sum())))
    }
    fn of(m: &Affine) -> Flat {
        let v = [m.a, m.b, m.c, m.d, m.e, m.f].map(f64::from);
        Flat([[v[0], v[2], v[4]], [v[1], v[3], v[5]], [0.0, 0.0, 1.0]])
    }
    /// The way back. How large the numbers are does not matter, but on what
    /// can be seen the last one stays above 0.
    fn inverse(&self) -> Flat {
        let m = &self.0;
        let det = |r: [usize; 2], c: [usize; 2]| m[r[0]][c[0]] * m[r[1]][c[1]] - m[r[0]][c[1]] * m[r[1]][c[0]];
        const O: [[usize; 2]; 3] = [[1, 2], [0, 2], [0, 1]];
        let mut out: [[f64; 3]; 3] = std::array::from_fn(|r| {
            std::array::from_fn(|c| if (r + c) % 2 == 0 { det(O[c], O[r]) } else { -det(O[c], O[r]) })
        });
        let whole = (0..3).map(|i| m[0][i] * out[i][0]).sum::<f64>();
        if whole != 0.0 {
            out.iter_mut().flatten().for_each(|v| *v /= whole);
        }
        Flat(out)
    }
}

/// From the square between 0 and 1 to four corners.
fn square_to(c: &[Point; 4]) -> Flat {
    let p = c.map(|p| (p.0 as f64, p.1 as f64));
    let (dx1, dx2) = (p[1].0 - p[2].0, p[3].0 - p[2].0);
    let (dy1, dy2) = (p[1].1 - p[2].1, p[3].1 - p[2].1);
    let (sx, sy) = (p[0].0 - p[1].0 + p[2].0 - p[3].0, p[0].1 - p[1].1 + p[2].1 - p[3].1);
    let det = dx1 * dy2 - dx2 * dy1;
    let det = if det == 0.0 { 1e-9 } else { det };
    let (g, h) = ((sx * dy2 - dx2 * sy) / det, (dx1 * sy - sx * dy1) / det);
    Flat([
        [p[1].0 - p[0].0 + g * p[1].0, p[3].0 - p[0].0 + h * p[3].0, p[0].0],
        [p[1].1 - p[0].1 + g * p[1].1, p[3].1 - p[0].1 + h * p[3].1, p[0].1],
        [g, h, 1.0],
    ])
}

/// A box and the shape it gets.
#[derive(Clone, Debug, PartialEq)]
pub struct Bend {
    pub from: IRect,
    pub to: Shape,
}

/// Everything that can happen to a drawing: brought to where the box is, bent,
/// and moved.
#[derive(Clone, Debug)]
pub struct Change {
    pub there: Affine,
    pub bend: Option<Bend>,
    pub then: Affine,
}

impl Change {
    pub fn apply(&self, src: &Image, clip: IRect) -> Image {
        match &self.bend {
            None => transform(src, &self.there.then(&self.then), clip),
            Some(b) => bend(src, &self.there, b, &self.then, clip),
        }
    }
}

/// Where each point of a tile comes from, if it comes from anywhere.
type From = Option<Point>;

fn bend(src: &Image, there: &Affine, b: &Bend, then: &Affine, clip: IRect) -> Image {
    let mut out = Image::new();
    let bounds = src.content_bounds();
    if bounds.is_empty() || b.from.is_empty() {
        return out;
    }
    let to = b.to.moved(then);
    let (w, h) = (b.from.width() as f32, b.from.height() as f32);
    // From the drawing to the box between 0 and 1.
    let unit =
        there.then(&Affine::translate(-b.from.x0 as f32, -b.from.y0 as f32)).then(&Affine::scale(1.0 / w, 1.0 / h));
    let Some(from_unit) = unit.invert() else { return out };
    let r = bounds.inflate(1);
    let edges = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| unit.apply(p.0 as f32, p.1 as f32));
    let read = Reader::new(src, bounds);
    match &to {
        Shape::Corners(c) => {
            let flat = Flat::of(&unit).then(&square_to(c));
            let back = flat.inverse();
            let ends =
                [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| flat.apply(p.0 as f32, p.1 as f32));
            // Some of it may go past the horizon.
            let area = match ends.iter().all(|e| e[2] > 1e-3) {
                true => around(ends.iter().map(|e| (e[0] / e[2], e[1] / e[2]))),
                false => clip,
            };
            let from = |x: f32, y: f32| -> From {
                let [sx, sy, w] = back.apply(x, y);
                (w > 0.0).then_some((sx / w, sy / w))
            };
            out.update_tiles(area.inflate(1).intersect(&clip), |key, px| {
                let r = tile_rect(key);
                for (i, p) in px.iter_mut().enumerate() {
                    let (x, y) = ((r.x0 + i as i32 % TILE) as f32, (r.y0 + i as i32 / TILE) as f32);
                    let Some(a) = from(x + 0.5, y + 0.5) else { continue };
                    if !read.is_near(a, 60.0) {
                        continue;
                    }
                    // Far away, many pixels come together in one.
                    let step = [from(x + 1.5, y + 0.5), from(x + 0.5, y + 1.5)];
                    let wide = step.iter().flatten().map(|s| (s.0 - a.0).hypot(s.1 - a.1)).fold(1.0, f32::max);
                    let taps = wide.ceil().clamp(1.0, 8.0) as i32;
                    *p = read.mean(taps, |ox, oy| from(x + ox, y + oy));
                }
            });
        }
        Shape::Sheet(_) => {
            // So many small pieces that nobody sees that each is flat.
            const N: usize = 48;
            let (lo, hi) = edges.iter().fold(((f32::MAX, f32::MAX), (f32::MIN, f32::MIN)), |(lo, hi), p| {
                ((lo.0.min(p.0), lo.1.min(p.1)), (hi.0.max(p.0), hi.1.max(p.1)))
            });
            let knots: Vec<(Point, Point)> = (0..(N + 1) * (N + 1))
                .map(|i| {
                    let t = |i: usize, lo: f32, hi: f32| lo + (hi - lo) * i as f32 / N as f32;
                    let (u, v) = (t(i % (N + 1), lo.0, hi.0), t(i / (N + 1), lo.1, hi.1));
                    (to.at(u, v), from_unit.apply(u, v))
                })
                .collect();
            let mut parts = Vec::with_capacity(N * N * 2);
            for y in 0..N {
                for x in 0..N {
                    let i = y * (N + 1) + x;
                    let (a, b, c, d) = (knots[i], knots[i + 1], knots[i + N + 2], knots[i + N + 1]);
                    parts.extend([Part::new([a, b, c]), Part::new([a, c, d])].into_iter().flatten());
                }
            }
            let area = around(knots.iter().map(|k| k.0)).inflate(1).intersect(&clip);
            let wide = parts.iter().filter(|p| !p.area.intersect(&area).is_empty()).map(|p| p.wide);
            // Thin slivers would make all of it slow.
            let mut wide: Vec<f32> = wide.collect();
            wide.sort_by(f32::total_cmp);
            let taps = wide.get(wide.len() * 9 / 10).map_or(1, |w| (w - 0.05).ceil().clamp(1.0, 4.0) as i32);
            out.update_tiles(area, |key, px| {
                let r = tile_rect(key);
                let here: Vec<&Part> = parts.iter().filter(|p| !p.area.intersect(&r).is_empty()).collect();
                if here.is_empty() {
                    return;
                }
                let side = (TILE * taps) as usize;
                let mut from: Vec<From> = vec![None; side * side];
                here.iter().for_each(|p| p.mark(&mut from, &r, taps));
                for (i, p) in px.iter_mut().enumerate() {
                    let (x, y) = (i as i32 % TILE, i as i32 / TILE);
                    let at = |ox: f32, oy: f32| {
                        let (k, j) = ((ox * taps as f32) as usize, (oy * taps as f32) as usize);
                        from[((y * taps) as usize + j) * side + (x * taps) as usize + k]
                    };
                    *p = read.mean(taps, at);
                }
            });
        }
    }
    out
}

/// A triangle of a sheet, and where its corners were.
struct Part {
    at: [Point; 3],
    /// From the new place to the old one.
    back: Affine,
    area: IRect,
    /// How many old pixels lie next to each other in a new one.
    wide: f32,
}

impl Part {
    fn new(p: [(Point, Point); 3]) -> Option<Part> {
        let sides = |of: [Point; 3]| Affine {
            a: of[1].0 - of[0].0,
            b: of[1].1 - of[0].1,
            c: of[2].0 - of[0].0,
            d: of[2].1 - of[0].1,
            e: of[0].0,
            f: of[0].1,
        };
        let at = p.map(|p| p.0);
        let back = sides(at).invert()?.then(&sides(p.map(|p| p.1)));
        let wide = back.a.hypot(back.b).max(back.c.hypot(back.d));
        Some(Part { at, back, area: around(at.into_iter()).inflate(1), wide }).filter(|p| p.wide.is_finite())
    }

    /// Notes for all points of a tile in it where they come from.
    fn mark(&self, from: &mut [From], tile: &IRect, taps: i32) {
        let k = taps as f32;
        let p = self.at.map(|p| ((p.0 - tile.x0 as f32) * k - 0.5, (p.1 - tile.y0 as f32) * k - 0.5));
        let side = (TILE * taps) as usize;
        let (top, end) = (p[0].1.min(p[1].1).min(p[2].1), p[0].1.max(p[1].1).max(p[2].1));
        let first = top.ceil().max(0.0) as usize;
        let last = end.floor().min(side as f32 - 1.0);
        if last < 0.0 {
            return;
        }
        for y in first..=last as usize {
            let fy = y as f32;
            let (mut x0, mut x1) = (f32::MAX, f32::MIN);
            for i in 0..3 {
                let (a, b) = (p[i], p[(i + 1) % 3]);
                if a.1.min(b.1) <= fy && a.1.max(b.1) >= fy {
                    let t = if a.1 == b.1 { 0.0 } else { (fy - a.1) / (b.1 - a.1) };
                    let x = a.0 + (b.0 - a.0) * t;
                    (x0, x1) = (x0.min(x), x1.max(x));
                    if a.1 == b.1 {
                        (x0, x1) = (x0.min(b.0), x1.max(b.0));
                    }
                }
            }
            let (x0, x1) = ((x0 - 1e-3).ceil().max(0.0), (x1 + 1e-3).floor().min(side as f32 - 1.0));
            if x0 > x1 {
                continue;
            }
            for x in x0 as usize..=x1 as usize {
                let (px, py) = ((x as f32 + 0.5) / k + tile.x0 as f32, (fy + 0.5) / k + tile.y0 as f32);
                from[y * side + x] = Some(self.back.apply(px, py));
            }
        }
    }
}

/// Reads between the pixels of a drawing.
struct Reader {
    rect: IRect,
    px: Vec<crate::image::Px>,
}

impl Reader {
    fn new(src: &Image, bounds: IRect) -> Reader {
        let rect = bounds.inflate(1);
        Reader { rect, px: src.read_rect(rect) }
    }

    fn is_near(&self, p: Point, by: f32) -> bool {
        let r = &self.rect;
        p.0 > r.x0 as f32 - by && p.1 > r.y0 as f32 - by && p.0 < r.x1 as f32 + by && p.1 < r.y1 as f32 + by
    }

    #[inline]
    fn at(&self, p: Point) -> [f32; 4] {
        let (w, h) = (self.rect.width(), self.rect.height());
        let (x, y) = (p.0 - self.rect.x0 as f32 - 0.5, p.1 - self.rect.y0 as f32 - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        // There is nothing in the outermost pixels.
        if !(fx >= 0.0 && fy >= 0.0 && fx < (w - 1) as f32 && fy < (h - 1) as f32) {
            return [0.0; 4];
        }
        let (ax, ay, i) = (x - fx, y - fy, (fy as i32 * w + fx as i32) as usize);
        let (row, w) = (|i: usize| (self.px[i], self.px[i + 1]), w as usize);
        let ((a, b), (c, d)) = (row(i), row(i + w));
        std::array::from_fn(|k| {
            let top = a[k] as f32 + (b[k] as f32 - a[k] as f32) * ax;
            let low = c[k] as f32 + (d[k] as f32 - c[k] as f32) * ax;
            top + (low - top) * ay
        })
    }

    /// The mean of so many places in each direction within a pixel.
    #[inline]
    fn mean(&self, taps: i32, from: impl Fn(f32, f32) -> From) -> crate::image::Px {
        let mut sum = [0f32; 4];
        for j in 0..taps {
            for k in 0..taps {
                let o = |i: i32| (i as f32 + 0.5) / taps as f32;
                if let Some(p) = from(o(k), o(j)) {
                    let s = self.at(p);
                    (0..4).for_each(|c| sum[c] += s[c]);
                }
            }
        }
        let norm = 1.0 / (255.0 * (taps * taps) as f32);
        sum.map(|v| to_u8(v * norm))
    }
}

/// Pastes `top` over `low` with normal blending.
pub fn paste(low: &Image, top: &Image) -> Image {
    let mut out = low.clone();
    for (key, t) in top.tiles() {
        if out.tile(key).is_none() {
            out.set_tile(key, Some(t.clone()));
        } else {
            out.update_tiles(tile_rect(key), |_, px| {
                for (d, s) in px.iter_mut().zip(t.px().iter()) {
                    let k = 255 - s[3] as u32;
                    *d = std::array::from_fn(|i| (s[i] as u32 + (d[i] as u32 * k + 127) / 255).min(255) as u8);
                }
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: IRect = IRect::new(-500, -500, 500, 500);

    fn block() -> Image {
        let r = IRect::new(10, 20, 50, 40);
        Image::from_pixels(r, &vec![[200, 100, 0, 255]; r.area()])
    }
    fn mass(i: &Image) -> f64 {
        i.read_rect(CLIP).iter().map(|p| p[3] as f64 / 255.0).sum()
    }

    #[test]
    fn moves_are_lossless() {
        let out = transform(&block(), &Affine::translate(-30.0, 7.0), CLIP);
        assert_eq!(out.content_bounds(), IRect::new(-20, 27, 20, 47));
        assert_eq!(out.get(0, 30), [200, 100, 0, 255]);
    }

    #[test]
    fn area_follows_the_determinant() {
        let c = Affine::translate(-30.0, -30.0);
        for (m, k) in [
            (c.then(&Affine::rotate(0.6)), 1.0),
            (c.then(&Affine::scale(2.0, 3.0)), 6.0),
            (c.then(&Affine::scale(0.3, 0.3)), 0.09),
            (c.then(&Affine::scale(-1.0, 1.0)), 1.0),
        ] {
            let got = mass(&transform(&block(), &m, CLIP)) / 800.0;
            assert!((got - k).abs() < 0.03 * k.max(1.0), "{got} vs {k}");
        }
        assert!(transform(&block(), &Affine::scale(0.0, 1.0), CLIP).is_blank());
    }

    fn bent(i: &Image, to: Shape) -> Image {
        let from = i.content_bounds();
        Change { there: Affine::IDENTITY, bend: Some(Bend { from, to }), then: Affine::IDENTITY }.apply(i, CLIP)
    }

    #[test]
    fn a_shape_like_the_box_changes_nothing() {
        let plain = Shape::plain(&block().content_bounds());
        assert!(bent(&block(), plain.clone()).same_pixels(&block()));
        let sheet = Shape::Sheet(plain.sheet());
        assert!(bent(&block(), sheet.clone()).same_pixels(&block()));
        for (u, v) in [(0.0, 0.0), (0.3, 0.8), (1.0, 0.5), (-0.4, 1.7)] {
            let (a, b) = (plain.at(u, v), sheet.at(u, v));
            assert!((a.0 - b.0).hypot(a.1 - b.1) < 1e-3, "{a:?} {b:?}");
        }
    }

    #[test]
    fn corners_go_where_they_are_pulled() {
        let to = [(0.0, 0.0), (100.0, 20.0), (100.0, 60.0), (0.0, 80.0)];
        let shape = Shape::Corners(to);
        for (p, (u, v)) in to.iter().zip([(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]) {
            let q = shape.at(u, v);
            assert!((p.0 - q.0).hypot(p.1 - q.1) < 1e-3);
        }
        // The far side is the shorter one: the middle comes closer to it.
        assert!(shape.at(0.5, 0.5).0 > 60.0);
        let out = bent(&block(), shape);
        assert!((mass(&out) - 6000.0).abs() < 60.0, "{}", mass(&out));
        assert_eq!((out.get(2, 5)[3], out.get(98, 5)[3], out.get(98, 40)), (255, 0, [200, 100, 0, 255]));
        // Not inside out.
        let plain = Shape::plain(&IRect::new(0, 0, 100, 100));
        let bad = [(0.0, 0.0), (100.0, 0.0), (20.0, 20.0), (0.0, 100.0)];
        assert!(plain.with_corners(bad).is_none() && plain.with_corners(to).is_some());
    }

    #[test]
    fn a_sheet_bends_and_goes_along_with_its_corners() {
        let r = block().content_bounds();
        let mut p = Shape::plain(&r).sheet();
        // The middle of the upper edge goes up.
        (p[1].1, p[2].1) = (p[1].1 - 40.0, p[2].1 - 40.0);
        let bump = Shape::Sheet(p);
        assert!((bump.at(0.5, 0.0).1 - (20.0 - 30.0)).abs() < 1e-3);
        let out = bent(&block(), bump.clone());
        assert!(out.get(30, -5)[3] == 255 && out.get(11, 5)[3] == 0, "{:?}", out.content_bounds());
        assert!((mass(&out) - (800.0 + 800.0)).abs() < 25.0, "{}", mass(&out));
        let far = bump.corners().map(|c| (c.0 + 100.0, c.1));
        let on = bump.at(0.4, 0.7);
        let found = bump.find(on).unwrap();
        assert!((found.0 - 0.4).abs() < 0.01 && (found.1 - 0.7).abs() < 0.01 && bump.find((0.0, 0.0)).is_none());
        let gone = bump.with_corners(far).unwrap();
        assert!((gone.at(0.5, 0.0).0 - bump.at(0.5, 0.0).0 - 100.0).abs() < 1e-2);
        // Smaller stays smooth.
        let small = Shape::Sheet(Shape::plain(&IRect::new(0, 0, 10, 5)).sheet());
        assert!((mass(&bent(&block(), small)) - 50.0).abs() < 2.0);
    }

    #[test]
    fn paste_is_over() {
        let top = Image::from_pixels(IRect::new(10, 20, 11, 21), &[[0, 0, 128, 128]]);
        let out = paste(&block(), &top);
        assert_eq!(out.get(10, 20), [100, 50, 128, 255]);
        assert_eq!(out.get(11, 20), [200, 100, 0, 255]);
    }
}

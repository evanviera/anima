//! Integer rectangles and 2D affine transforms.

/// Half-open integer rectangle: `x0..x1`, `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl IRect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub const fn from_size(w: u32, h: u32) -> Self {
        Self::new(0, 0, w as i32, h as i32)
    }
    pub fn width(&self) -> i32 {
        (self.x1 - self.x0).max(0)
    }
    pub fn height(&self) -> i32 {
        (self.y1 - self.y0).max(0)
    }
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    pub fn area(&self) -> usize {
        self.width() as usize * self.height() as usize
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
    pub fn intersect(&self, o: &IRect) -> IRect {
        IRect::new(
            self.x0.max(o.x0),
            self.y0.max(o.y0),
            self.x1.min(o.x1),
            self.y1.min(o.y1),
        )
    }
    /// Smallest rectangle containing both. Empty rectangles are ignored.
    pub fn union(&self, o: &IRect) -> IRect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        IRect::new(
            self.x0.min(o.x0),
            self.y0.min(o.y0),
            self.x1.max(o.x1),
            self.y1.max(o.y1),
        )
    }
    pub fn inflate(&self, by: i32) -> IRect {
        IRect::new(self.x0 - by, self.y0 - by, self.x1 + by, self.y1 + by)
    }
    pub fn translate(&self, dx: i32, dy: i32) -> IRect {
        IRect::new(self.x0 + dx, self.y0 + dy, self.x1 + dx, self.y1 + dy)
    }
}

/// `[x', y'] = [a c; b d] [x, y] + [e, f]` (same layout as SVG / canvas).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub fn translate(x: f32, y: f32) -> Self {
        Affine { e: x, f: y, ..Self::IDENTITY }
    }
    pub fn scale(x: f32, y: f32) -> Self {
        Affine { a: x, d: y, ..Self::IDENTITY }
    }
    pub fn rotate(rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Affine { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }
    }
    /// The transform that applies `self` first and `next` second.
    pub fn then(&self, next: &Affine) -> Affine {
        Affine {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            e: next.a * self.e + next.c * self.f + next.e,
            f: next.b * self.e + next.d * self.f + next.f,
        }
    }
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }
    pub fn det(&self) -> f32 {
        self.a * self.d - self.b * self.c
    }
    /// `None` when the transform collapses to a line or a point.
    pub fn invert(&self) -> Option<Affine> {
        let det = self.det();
        if !det.is_finite() || det.abs() < 1e-9 {
            return None;
        }
        let i = 1.0 / det;
        let (a, b, c, d) = (self.d * i, -self.b * i, -self.c * i, self.a * i);
        Some(Affine {
            a,
            b,
            c,
            d,
            e: -(a * self.e + c * self.f),
            f: -(b * self.e + d * self.f),
        })
    }
    /// Bounding box of a transformed rectangle, rounded outwards.
    pub fn map_rect(&self, r: &IRect) -> IRect {
        if r.is_empty() {
            return *r;
        }
        let pts = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)]
            .map(|(x, y)| self.apply(x as f32, y as f32));
        let fold = |f: fn(f32, f32) -> f32, g: fn(&(f32, f32)) -> f32| pts.iter().map(g).reduce(f).unwrap();
        IRect::new(
            fold(f32::min, |p| p.0).floor() as i32,
            fold(f32::min, |p| p.1).floor() as i32,
            fold(f32::max, |p| p.0).ceil() as i32,
            fold(f32::max, |p| p.1).ceil() as i32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_inverse_round_trips() {
        let m = Affine::translate(-10.0, 4.0)
            .then(&Affine::rotate(0.7))
            .then(&Affine::scale(2.0, 0.5))
            .then(&Affine::translate(30.0, 8.0));
        let inv = m.invert().unwrap();
        let (x, y) = m.apply(12.0, -7.0);
        let (x, y) = inv.apply(x, y);
        assert!((x - 12.0).abs() < 1e-3 && (y + 7.0).abs() < 1e-3);
        assert!(Affine::scale(0.0, 1.0).invert().is_none());
    }

    #[test]
    fn rect_union_ignores_empty() {
        let e = IRect::new(5, 5, 5, 5);
        let r = IRect::new(1, 2, 3, 4);
        assert_eq!(e.union(&r), r);
        assert_eq!(r.union(&e), r);
    }
}

//! Titles: a few lines of text on the picture, or on a card of their own.

use super::fonts;
use crate::geom::IRect;
use crate::pic::{self, Pic, CLEAR};
use harfrust::font::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use harfrust::font::Font;
use harfrust::{Buffer, GlyphId, ShapeOptions, ShaperFont};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Align {
    Left,
    #[default]
    Centre,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Title {
    pub text: String,
    /// Family and style. If it is not installed, one that comes with the
    /// program is used.
    pub font: String,
    pub style: String,
    /// Size of the letters as part of the height of the frame.
    pub size: f32,
    /// Distance of the lines, in sizes.
    pub line: f32,
    /// Added between letters, in sizes.
    pub track: f32,
    pub colour: [u8; 3],
    pub align: Align,
    /// In parts of the frame. What `x` is the place of depends on `align`: the
    /// left end of the lines, their middle or their right end. `y` is the
    /// middle.
    pub x: f32,
    pub y: f32,
    pub shadow: bool,
    /// Fills the frame behind the text.
    pub card: Option<[u8; 3]>,
}

impl Default for Title {
    fn default() -> Self {
        Title {
            text: String::new(),
            font: String::new(),
            style: String::new(),
            size: 0.1,
            line: 1.2,
            track: 0.0,
            colour: [255; 3],
            align: Align::Centre,
            x: 0.5,
            y: 0.5,
            shadow: false,
            card: None,
        }
    }
}

/// A letter in place: which font, which sign, where on its line.
struct Glyph {
    font: usize,
    id: u32,
    x: f32,
    y: f32,
}

struct Line {
    glyphs: Vec<Glyph>,
    width: f32,
}

impl Title {
    pub const SIZE: std::ops::RangeInclusive<f32> = 0.01..=1.0;
    const MAX_TEXT: usize = 4000;

    /// Repairs numbers that would lead nowhere.
    pub fn sane(mut self) -> Title {
        let fix = |v: &mut f32, or: f32, low: f32, high: f32| {
            *v = if v.is_finite() { v.clamp(low, high) } else { or };
        };
        fix(&mut self.size, 0.1, *Self::SIZE.start(), *Self::SIZE.end());
        fix(&mut self.line, 1.2, 0.3, 5.0);
        fix(&mut self.track, 0.0, -0.5, 3.0);
        fix(&mut self.x, 0.5, -2.0, 3.0);
        fix(&mut self.y, 0.5, -2.0, 3.0);
        if let Some((i, _)) = self.text.char_indices().nth(Self::MAX_TEXT) {
            self.text.truncate(i);
        }
        self
    }

    /// The first line, to call it by.
    pub fn first_line(&self) -> &str {
        self.text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Title")
    }

    /// Lines in units of the size.
    fn lay_out(&self, fonts: &[Font]) -> Vec<Line> {
        let has = |f: &Font, c: char| f.charmap().map_unicode(c).is_some();
        self.text
            .split('\n')
            .map(|text| {
                let mut line = Line { glyphs: Vec::new(), width: 0.0 };
                // Runs of signs that are in the same font.
                let mut runs: Vec<(usize, String)> = Vec::new();
                for c in text.chars().filter(|c| !c.is_control()) {
                    let last = runs.last().map(|r| r.0);
                    let joins = !c.is_alphanumeric() && last.is_some_and(|f| has(&fonts[f], c));
                    let font = last.filter(|_| joins).or_else(|| fonts.iter().position(|f| has(f, c))).unwrap_or(0);
                    match runs.last_mut().filter(|r| r.0 == font) {
                        Some(r) => r.1.push(c),
                        None => runs.push((font, c.into())),
                    }
                }
                for (font, text) in runs {
                    let f = &fonts[font];
                    let em = f.units_per_em().max(1) as f32;
                    let mut buffer = Buffer::new();
                    buffer.push_str(&text);
                    buffer.guess_segment_properties();
                    if harfrust::shape(&ShaperFont::new(f), &mut buffer, ShapeOptions::new()).is_err() {
                        continue;
                    }
                    for (g, p) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
                        let (x, y) = (line.width + p.x_offset as f32 / em, p.y_offset as f32 / em);
                        line.glyphs.push(Glyph { font, id: g.glyph_id, x, y });
                        line.width += p.x_advance as f32 / em;
                        if p.x_advance != 0 {
                            line.width += self.track;
                        }
                    }
                }
                if !line.glyphs.is_empty() {
                    line.width -= self.track;
                }
                line
            })
            .collect()
    }

    /// Where the lines begin and what they cover, for a frame of this size.
    fn place(&self, lines: &[Line], w: f32, h: f32) -> (Vec<(f32, f32)>, [f32; 4]) {
        let size = self.size * h;
        let step = size * self.line;
        let width = lines.iter().map(|l| l.width).fold(0.0, f32::max) * size;
        let height = step * (lines.len() - 1) as f32 + size;
        let share = match self.align {
            Align::Left => 0.0,
            Align::Centre => 0.5,
            Align::Right => 1.0,
        };
        let (left, top) = (self.x * w - width * share, self.y * h - height / 2.0);
        // Capitals of most fonts are 0.7 high, which this puts in the middle.
        let at =
            |(i, l): (usize, &Line)| (left + (width - l.width * size) * share, top + step * i as f32 + size * 0.85);
        (lines.iter().enumerate().map(at).collect(), [left, top, left + width, top + height])
    }

    /// The box around the text in parts of the frame: left, top, right,
    /// bottom.
    pub fn bounds(&self, w: f32, h: f32) -> [f32; 4] {
        let lines = self.lay_out(&fonts::chain(&self.font, &self.style, &self.text));
        let b = self.place(&lines, w, h).1;
        [b[0] / w, b[1] / h, b[2] / w, b[3] / h]
    }

    /// The title in a frame of this size.
    pub fn draw(&self, w: u32, h: u32) -> Pic {
        let fonts = fonts::chain(&self.font, &self.style, &self.text);
        let lines = self.lay_out(&fonts);
        let (starts, _) = self.place(&lines, w as f32, h as f32);
        let size = self.size * h as f32;
        let mut ink = Ink::new(w as usize, h as usize);
        for (line, (x, y)) in lines.iter().zip(starts) {
            for g in &line.glyphs {
                let f = &fonts[g.font];
                let Some(outline) = f.outline_glyphs().get(GlyphId::new(g.id)) else { continue };
                ink.at = (x + g.x * size, y - g.y * size);
                ink.scale = size / f.units_per_em().max(1) as f32;
                let _ = outline.draw(&DrawOptions::new(), DrawMemory::Scratch, &mut ink);
                ink.close();
            }
        }
        let cover = ink.cover();
        let rect = IRect::from_size(w, h);
        let at = |x: i32, y: i32| cover[y as usize * w as usize + x as usize];
        let rgb = |c: [u8; 3]| c.map(|v| v as f32 / 255.0);
        let mut out = match self.card {
            Some(c) => Pic::filled(rect, pic::with_alpha(rgb(c), 1.0)),
            None => Pic::filled(rect, CLEAR),
        };
        let over = |a: pic::Rgba, b: pic::Rgba| std::array::from_fn(|i| b[i] + a[i] * (1.0 - b[3]));
        if self.shadow {
            let (reach, off) = (size * 0.06, (size * 0.035) as i32);
            let dark = Pic::from_fn(rect, |x, y| {
                let (x, y) = (x - off, y - off);
                [0.0, 0.0, 0.0, if x >= 0 && y >= 0 { at(x, y) } else { 0.0 }]
            });
            out = out.with(&pic::blur(&dark, reach, reach), |a, b| over(a, [0.0, 0.0, 0.0, (b[3] * 0.8).min(1.0)]));
        }
        let c = rgb(self.colour);
        out.rows(|y, row| {
            for (x, p) in row.iter_mut().enumerate() {
                let k = at(x as i32, y);
                if k > 0.0 {
                    *p = over(*p, pic::with_alpha(c, k));
                }
            }
        });
        out
    }
}

/// Fills outlines. Every line leaves in the pixels it crosses how much of the
/// row to the right of it is inside, and adding these up along the row gives
/// how much each pixel is covered.
struct Ink {
    w: usize,
    h: usize,
    sums: Vec<f32>,
    at: (f32, f32),
    scale: f32,
    first: (f32, f32),
    last: (f32, f32),
}

impl Ink {
    fn new(w: usize, h: usize) -> Ink {
        Ink { w, h, sums: vec![0.0; (w + 2) * h], at: (0.0, 0.0), scale: 1.0, first: (0.0, 0.0), last: (0.0, 0.0) }
    }

    /// From units of the font to pixels.
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (self.at.0 + x * self.scale, self.at.1 - y * self.scale)
    }

    fn line(&mut self, to: (f32, f32)) {
        let (a, b) = (std::mem::replace(&mut self.last, to), to);
        let (dir, a, b) = if a.1 < b.1 { (1.0, a, b) } else { (-1.0, b, a) };
        if b.1 <= 0.0 || a.1 >= self.h as f32 || b.1 - a.1 < 1e-9 || !(a.0 + b.0).is_finite() {
            return;
        }
        let slope = (b.0 - a.0) / (b.1 - a.1);
        for y in a.1.max(0.0) as usize..(b.1.ceil() as usize).min(self.h) {
            let (top, bottom) = (a.1.max(y as f32), b.1.min(y as f32 + 1.0));
            if bottom <= top {
                continue;
            }
            let x = |y: f32| (a.0 + (y - a.1) * slope).clamp(0.0, self.w as f32);
            let (p, q) = (x(top), x(bottom));
            let (p, q) = (p.min(q), p.max(q));
            let all = (bottom - top) * dir;
            let row = &mut self.sums[y * (self.w + 2)..(y + 1) * (self.w + 2)];
            // How much of each pixel lies to the right of the line, on average
            // over its height.
            let (from, to) = (p as usize, q as usize);
            let mut before = 0.0;
            for i in from..=to {
                let (start, end) = (i as f32, i as f32 + 1.0);
                let part = if q - p < 1e-6 {
                    (end - p).clamp(0.0, 1.0)
                } else {
                    let (low, high) = (p.max(start), q.min(end));
                    let slant = if high > low { (end - (low + high) / 2.0) * (high - low) } else { 0.0 };
                    ((start - p).max(0.0) + slant) / (q - p)
                };
                row[i] += all * (part - before);
                before = part;
            }
            row[to + 1] += all * (1.0 - before);
        }
    }

    fn cover(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.w * self.h);
        for row in self.sums.chunks_exact(self.w + 2) {
            let mut sum = 0.0;
            out.extend(row[..self.w].iter().map(|v| {
                sum += v;
                // What rounding leaves behind is not ink.
                let c = sum.abs();
                if c < 1e-3 {
                    0.0
                } else {
                    c.min(1.0)
                }
            }));
        }
        out
    }
}

impl PathSink for Ink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.first = self.map(x, y);
        self.last = self.first;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.line(p);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (a, c, b) = (self.last, self.map(cx, cy), self.map(x, y));
        let bend = (a.0 - 2.0 * c.0 + b.0).hypot(a.1 - 2.0 * c.1 + b.1);
        let n = (bend * 2.0).sqrt().ceil().clamp(1.0, 64.0) as usize;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let at = |a: f32, c: f32, b: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * c + t * t * b;
            self.line((at(a.0, c.0, b.0), at(a.1, c.1, b.1)));
        }
    }
    fn curve_to(&mut self, cx: f32, cy: f32, dx: f32, dy: f32, x: f32, y: f32) {
        let (a, c, d, b) = (self.last, self.map(cx, cy), self.map(dx, dy), self.map(x, y));
        let bend = |a: f32, c: f32, d: f32, b: f32| (a - 2.0 * c + d).abs().max((c - 2.0 * d + b).abs());
        let bend = bend(a.0, c.0, d.0, b.0) + bend(a.1, c.1, d.1, b.1);
        let n = (bend * 3.0).sqrt().ceil().clamp(1.0, 64.0) as usize;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let s = 1.0 - t;
            let at = |a: f32, c: f32, d: f32, b: f32| {
                s * s * s * a + 3.0 * s * s * t * c + 3.0 * s * t * t * d + t * t * t * b
            };
            self.line((at(a.0, c.0, d.0, b.0), at(a.1, c.1, d.1, b.1)));
        }
    }
    fn close(&mut self) {
        if self.last != self.first {
            self.line(self.first);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(text: &str) -> Title {
        Title { text: text.into(), size: 0.3, ..Title::default() }
    }

    #[test]
    fn shapes_are_covered_exactly() {
        let mut ink = Ink::new(8, 8);
        // A square of 3.5 x 2 and a triangle inside of nothing else.
        ink.at = (0.0, 8.0);
        [(1.0, 1.0), (4.5, 1.0), (4.5, 3.0), (1.0, 3.0)].iter().enumerate().for_each(|(i, p)| match i {
            0 => ink.move_to(p.0, p.1),
            _ => ink.line_to(p.0, p.1),
        });
        ink.close();
        let c = ink.cover();
        assert_eq!((c[5 * 8 + 1], c[5 * 8 + 3], c[5 * 8 + 4], c[5 * 8 + 5], c[4 * 8 + 2]), (1.0, 1.0, 0.5, 0.0, 0.0));
        let mut ink = Ink::new(8, 8);
        ink.at = (0.0, 8.0);
        ink.move_to(0.0, 0.0);
        ink.line_to(8.0, 0.0);
        ink.line_to(0.0, 8.0);
        ink.close();
        let area: f32 = ink.cover().iter().sum();
        assert!((area - 32.0).abs() < 1e-3, "{area}");
        assert!((ink.cover()[0] - 0.5).abs() < 1e-5);
        // Whatever is outside has no effect on what is inside.
        let mut ink = Ink::new(8, 8);
        ink.move_to(-50.0, 50.0);
        ink.line_to(50.0, 50.0);
        ink.line_to(50.0, -50.0);
        ink.line_to(-50.0, -50.0);
        ink.close();
        assert!(ink.cover().iter().all(|c| *c == 1.0));
    }

    #[test]
    fn text_is_where_it_says() {
        for (align, x) in [(Align::Left, 0.1), (Align::Centre, 0.5), (Align::Right, 0.9)] {
            let t = Title { align, x, y: 0.4, ..title("HOH\nI") };
            let (w, h) = (400, 200);
            let c = t.draw(w, h).content();
            let b = t.bounds(w as f32, h as f32);
            let near = |a: i32, b: f32| (a as f32 - b).abs() < 9.0;
            assert!(near(c.x0, b[0] * 400.0) && near(c.x1, b[2] * 400.0), "{align:?} {c:?} {b:?}");
            assert!(c.y0 as f32 >= b[1] * 200.0 && c.y1 as f32 <= b[3] * 200.0, "{c:?} {b:?}");
        }
        // Signs that the font does not have come from another one, and none of
        // this can fail.
        assert!(!title("→ ▶").draw(300, 100).content().is_empty());
        assert!(title("").draw(300, 100).content().is_empty() && title("\n\n").draw(30, 10).content().is_empty());
        assert_eq!(Title { card: Some([255, 0, 0]), ..title("") }.draw(3, 2).at(2, 1), [1.0, 0.0, 0.0, 1.0]);
        let bad = Title { size: f32::NAN, x: f32::INFINITY, line: 1e30, text: "é".repeat(9000), ..title("") }.sane();
        assert_eq!((bad.size, bad.x, bad.line, bad.text.chars().count()), (0.1, 0.5, 5.0, 4000));
    }

    #[test]
    fn a_shadow_lies_below_the_text() {
        let t = Title { shadow: true, colour: [255; 3], ..title("I") };
        let p = t.draw(900, 600);
        let c = title("I").draw(900, 600).content();
        let (x, y) = ((c.x0 + c.x1) / 2, (c.y0 + c.y1) / 2);
        assert!(p.at(x, y)[0] > 0.95 && p.at(c.x1 + 2, y)[3] > 0.2 && p.at(c.x1 + 2, y)[0] < 0.05);
    }

    #[test]
    fn installed_fonts_are_found() {
        let all = fonts::all();
        for f in all.iter().take(40) {
            assert!(!f.family.is_empty() && !f.style.is_empty(), "{f:?}");
        }
        if let Some(f) = all.first() {
            assert!(fonts::chain(&f.family, "no such style", "").len() >= 3);
        }
        assert!(fonts::chain("no such font", "", "").len() >= 2);
    }
}

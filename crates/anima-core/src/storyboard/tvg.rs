//! Reads a `.tvg`, one drawing of a Toon Boom program.
//!
//! There is no public description of the format; this follows from the files.
//! All numbers are little-endian. After `OTVGfull` and three numbers come
//! pieces with a tag of four letters. The one that counts is `UNCO`: its body
//! holds the drawing as chunks again, each stored as it is (`UNCO`) or packed
//! (`ZLIB`):
//!
//! ```text
//! TVCI, CREA                  who made it when: skipped
//! tUAA, tCAA, tLAA, tOAA      underlay, colour, line and overlay art
//! TPAL                        the colours, gradients and textures it uses
//! ```
//!
//! A piece of art is a list of groups (`TGLY`), drawn in turn; a group is a
//! list of strokes (`TGVS`). A stroke is a run of Bézier curves (`TGBP`) that
//! names the fill to its left and the fill to its right, as Flash does it: the
//! outline of a shape is put together from the strokes that have its fill on
//! one side. A pencil line is a stroke that has a thickness and a colour of its
//! own. Fills (`TGCO`) and curves are written out once and then called by their
//! number, counted from one over the whole piece of art.
//!
//! Drawings on bitmap layers have empty art. Their pixels come after the table
//! of contents (`TTOC`), in a chunk `TLAB` with a way of its own to write
//! things down: tag, a byte that says which of the four bytes of the length
//! follow (the others are zero), and the body. In there, one inside the other:
//!
//! ```text
//! TGBG TGND                   one or more bitmaps, the first at the bottom
//!   TGBL TGBR                 how many pixels there are to a unit
//!        TGBM                 where it was moved to: a matrix, in pixels
//!        TGBB TBBB TBTB       its tiles
//!          TBBM               a tile: its area (TBBH) and a PNG
//! ```
//!
//! Here a bitmap becomes a rectangle that is filled with a picture.

use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;

/// The file does not hold together.
#[derive(Debug, PartialEq)]
pub(super) struct Broken;

type Res<T> = Result<T, Broken>;

/// No chunk of a drawing is let grow beyond this. The biggest there are, big
/// screenshots on several layers, stay well below.
const MAX_CHUNK: u64 = 1 << 29;
/// Bigger textures than this are not unpacked.
const MAX_TEXTURE: usize = 1 << 27;

pub(super) struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub(super) fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let (head, rest) = self.data.split_at_checked(n).ok_or(Broken)?;
        self.data = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Res<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| Broken)
    }

    pub(super) fn u8(&mut self) -> Res<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub(super) fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(super) fn u64(&mut self) -> Res<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> Res<f32> {
        Some(f32::from_le_bytes(self.array()?)).filter(|v| v.is_finite()).ok_or(Broken)
    }

    fn f64(&mut self) -> Res<f64> {
        Some(f64::from_le_bytes(self.array()?)).filter(|v| v.is_finite()).ok_or(Broken)
    }

    fn tag(&mut self) -> Res<[u8; 4]> {
        self.array()
    }

    /// A length and as many bytes.
    fn body(&mut self) -> Res<&'a [u8]> {
        let n = self.u32()?;
        self.take(n as usize)
    }

    /// A longer length and as many bytes.
    fn long_body(&mut self) -> Res<&'a [u8]> {
        let n = self.u64()?;
        self.take(usize::try_from(n).map_err(|_| Broken)?)
    }

    /// What follows the tag `want` in the part with the bitmaps.
    fn piece(&mut self, want: &[u8; 4]) -> Res<Reader<'a>> {
        (self.tag()? == *want).then_some(()).ok_or(Broken)?;
        let given = self.u8()?;
        let mut n = 0;
        for i in 0..4 {
            if given >> i & 1 != 0 {
                n |= (self.u8()? as usize) << (8 * i);
            }
        }
        Ok(Reader::new(self.take(n)?))
    }

    /// The head of a bitmap or a tile: how much of it is painted on, as x, y,
    /// width and height.
    fn area(&mut self) -> Res<[i32; 4]> {
        let mut head = self.piece(b"TBBH")?;
        head.piece(b"TBBD")?;
        head.piece(b"TBBC")?;
        let mut part = head.piece(b"TBBA")?;
        let mut next = || Ok(i32::from_le_bytes(part.array()?));
        Ok([next()?, next()?, next()?, next()?])
    }

    /// What follows the tag `want`.
    fn chunk(&mut self, want: &[u8; 4]) -> Res<Reader<'a>> {
        (self.tag()? == *want).then_some(()).ok_or(Broken)?;
        Ok(Reader::new(self.body()?))
    }

    fn affine(&mut self) -> Res<Affine> {
        let mut m = [0.0; 6];
        for v in &mut m {
            *v = self.f64()?;
        }
        Ok(Affine(m))
    }

    /// How many things follow. As many as there are bytes at most, so that a
    /// wrong number does not ask for all the memory.
    fn count(&mut self) -> Res<usize> {
        let n = self.u32()? as usize;
        (n <= self.data.len()).then_some(n).ok_or(Broken)
    }
}

/// `x' = a x + c y + e`, `y' = b x + d y + f`. With more digits than
/// [`crate::geom::Affine`]: drawings go through several of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Affine(pub [f64; 6]);

impl Affine {
    pub(super) const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub(super) fn apply(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// First this one, then `next`.
    pub(super) fn then(&self, next: &Affine) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let [na, nb, nc, nd, ..] = next.0;
        let (x, y) = next.apply((e, f));
        Affine([na * a + nc * b, nb * a + nd * b, na * c + nc * d, nb * c + nd * d, x, y])
    }

    pub(super) fn invert(&self) -> Option<Affine> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let m = [d / det, -b / det, -c / det, a / det];
        Some(Affine([m[0], m[1], m[2], m[3], -(m[0] * e + m[2] * f), -(m[1] * e + m[3] * f)]))
    }

    /// The longest a step of one gets.
    pub(super) fn stretch(&self) -> f64 {
        let [a, b, c, d, ..] = self.0;
        a.hypot(b).max(c.hypot(d))
    }
}

/// What a shape is filled with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fill {
    pub colour: u64,
    /// From the unit square to where the gradient or the picture lies.
    pub place: Affine,
    /// Its opacity comes from this texture, with a place of its own.
    pub grain: Option<(u64, Affine)>,
}

/// One point of a run of curves. Two points on the curve after each other are
/// a straight line; with two others between them, those are the handles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Node {
    pub on: bool,
    pub at: (f32, f32),
}

/// How thick a pencil line is to its left and right at one place, and the
/// handles before and after it: how far along and how thick.
#[derive(Clone, Copy, Debug)]
pub(super) struct Knot {
    pub at: f32,
    pub sides: [Side; 2],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Side {
    pub width: f32,
    pub before: (f32, f32),
    pub after: (f32, f32),
}

/// What makes a stroke a pencil line.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pencil {
    pub colour: u64,
    pub width: f32,
    /// Into [`Drawing::knots`].
    pub knots: Option<usize>,
    /// Which part of the thickness this stroke covers.
    pub part: (f32, f32),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Stroke {
    /// Into [`Drawing::curves`].
    pub curve: usize,
    /// Into [`Drawing::fills`].
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub pencil: Option<Pencil>,
}

#[derive(Clone, Debug)]
pub(super) enum Ink {
    Solid([u8; 4]),
    /// Where along it (0 to 1) which colour.
    Gradient(Vec<(f64, [u8; 4])>),
    /// Where in the palette the picture is.
    Picture(Range<usize>),
    /// Tiles of a bitmap, and the area they lie in: x, y, width and height.
    Tiles(Vec<PngTile>, [i32; 4]),
}

/// Where in the bitmap it is, and the file.
#[derive(Clone, Debug)]
pub(super) struct PngTile {
    pub area: [i32; 4],
    pub png: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Drawing {
    pub fills: Vec<Fill>,
    pub curves: Vec<Vec<Node>>,
    pub knots: Vec<Vec<Knot>>,
    /// In the order they are drawn in: underlay, colour, line, overlay.
    pub groups: Vec<Vec<Stroke>>,
    pub inks: HashMap<u64, Ink>,
    /// It has text boxes. They are not read.
    pub text: bool,
    palette: Vec<u8>,
}

/// A picture or the grain of a brush, premultiplied. Rows from the bottom up,
/// as they are placed on a drawing whose y goes up.
pub(super) struct Texture {
    pub w: usize,
    pub h: usize,
    /// Bytes for one pixel: four, or one that is its opacity.
    pub depth: usize,
    pub px: Vec<u8>,
}

pub(super) fn read(data: &[u8]) -> Res<Drawing> {
    let mut r = Reader::new(data);
    (r.take(8)? == b"OTVGfull").then_some(()).ok_or(Broken)?;
    r.take(12)?;
    let mut out = loop {
        let tag = r.tag()?;
        let body = r.body()?;
        if &tag == b"UNCO" {
            break drawing(body)?;
        }
    };
    if r.data.starts_with(b"TTOC") {
        contents(&mut r, &mut out)?;
    }
    Ok(out)
}

/// The table of contents, and the pixels after it if it lists any.
fn contents(r: &mut Reader, out: &mut Drawing) -> Res<()> {
    r.tag()?;
    let short = r.count()?;
    r.take(short.checked_mul(8).ok_or(Broken)?)?;
    let long = r.count()?.saturating_sub(short);
    if long == 0 {
        return Ok(());
    }
    r.take(long.checked_mul(12).ok_or(Broken)?)?;
    (&r.tag()? == b"UNCO").then_some(()).ok_or(Broken)?;
    let mut chunks = Reader::new(r.long_body()?);
    while !chunks.is_empty() {
        let (tag, coding) = (chunks.tag()?, chunks.tag()?);
        let body = chunks.long_body()?;
        if &tag == b"TLAB" {
            (&coding == b"UNCO").then_some(()).ok_or(Broken)?;
            bitmaps(Reader::new(body), out)?;
        }
    }
    Ok(())
}

fn bitmaps(mut r: Reader, out: &mut Drawing) -> Res<()> {
    let mut all = r.piece(b"TGBG")?;
    all.u8()?;
    for _ in 0..all.count()? {
        let mut node = all.piece(b"TGND")?;
        for _ in 0..node.count()? {
            node.u32()?;
            if node.u8()? != 0 {
                bitmap(node.piece(b"TGBL")?, out)?;
            }
        }
    }
    Ok(())
}

fn bitmap(mut r: Reader, out: &mut Drawing) -> Res<()> {
    let per_unit = Some(r.piece(b"TGBR")?.f64()?).filter(|v| *v > 1e-6).ok_or(Broken)?;
    let mut moved = r.piece(b"TGBM")?;
    let matrix = if moved.u8()? != 0 {
        Affine::IDENTITY
    } else {
        let Affine([a, c, e, b, d, f]) = moved.affine()?;
        Affine([a, b, c, d, e, f])
    };
    let mut board = r.piece(b"TGBB")?;
    if board.u8()? == 0 {
        return Ok(());
    }
    let mut board = board.piece(b"TBBB")?;
    board.u32()?;
    let mut list = board.piece(b"TBTB")?;
    list.area()?;
    list.u32()?;
    let mut tiles: Vec<PngTile> = Vec::new();
    while list.u8()? == 0 {
        let mut tile = list.piece(b"TBBM")?;
        tile.u8()?;
        let area = tile.area()?;
        tile.u32()?;
        let png = tile.long_body()?.to_vec();
        if area[2] > 0 && area[3] > 0 {
            tiles.push(PngTile { area, png });
        }
    }
    let edge = |i: usize| tiles.iter().map(move |t| t.area[i]);
    let far = |i: usize| tiles.iter().map(move |t| t.area[i].saturating_add(t.area[i + 2])).max();
    let (Some(x), Some(y), Some(right), Some(top)) = (edge(0).min(), edge(1).min(), far(0), far(1)) else {
        return Ok(());
    };
    let (w, h) = (right.saturating_sub(x), top.saturating_sub(y));
    // Pictures have ids that programs draw at random, so this one is free.
    let mut id = 0;
    while out.inks.contains_key(&id) {
        id += 1;
    }
    out.inks.insert(id, Ink::Tiles(tiles, [x, y, w, h]));
    // The y of a bitmap goes down, that of a drawing up.
    let square = Affine([w as f64, 0.0, 0.0, -(h as f64), x as f64, y.saturating_add(h) as f64]);
    let place = square.then(&matrix).then(&Affine([1.0 / per_unit, 0.0, 0.0, -1.0 / per_unit, 0.0, 0.0]));
    let corner = |x: f64, y: f64| {
        let (x, y) = place.apply((x, y));
        Node { on: true, at: (x as f32, y as f32) }
    };
    out.curves.push(vec![corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0), corner(0.0, 0.0)]);
    out.fills.push(Fill { colour: id, place, grain: None });
    let (curve, left) = (out.curves.len() - 1, Some(out.fills.len() - 1));
    out.groups.push(vec![Stroke { curve, left, right: None, pencil: None }]);
    Ok(())
}

fn drawing(data: &[u8]) -> Res<Drawing> {
    let mut r = Reader::new(data);
    let mut out = Drawing::default();
    let mut arts: [Vec<Vec<Stroke>>; 4] = Default::default();
    while !r.is_empty() {
        let (tag, coding) = (r.tag()?, r.tag()?);
        let body = r.body()?;
        let place = [b"tUAA", b"tCAA", b"tLAA", b"tOAA"].iter().position(|t| **t == tag);
        if place.is_none() && &tag != b"TPAL" {
            continue;
        }
        let body = match &coding {
            b"UNCO" => body.to_vec(),
            b"ZLIB" => {
                let (size, packed) = body.split_at_checked(4).ok_or(Broken)?;
                let size = u32::from_le_bytes(size.try_into().map_err(|_| Broken)?) as u64;
                let mut raw = Vec::new();
                flate2::read::ZlibDecoder::new(packed)
                    .take(size.min(MAX_CHUNK))
                    .read_to_end(&mut raw)
                    .map_err(|_| Broken)?;
                raw
            }
            _ => return Err(Broken),
        };
        match place {
            Some(i) => arts[i] = art(&body, &mut out)?,
            None => palette(body, &mut out)?,
        }
    }
    out.groups = arts.into_iter().flatten().filter(|g| !g.is_empty()).collect();
    Ok(out)
}

/// What strokes can call by its number.
#[derive(Clone, Copy)]
enum Thing {
    Fill(usize),
    Curve(usize),
}

#[derive(Default)]
struct Art {
    things: Vec<Thing>,
    knots: HashMap<i32, usize>,
}

fn art(data: &[u8], out: &mut Drawing) -> Res<Vec<Vec<Stroke>>> {
    let mut r = Reader::new(data);
    let mut seen = Art::default();
    let mut groups = Vec::new();
    r.u8()?;
    if r.u8()? == 1 {
        for _ in 0..r.count()? {
            r.u32()?;
            let mut group = r.chunk(b"TGLY")?;
            group.u16()?;
            let n = group.count()?;
            let mut strokes = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                strokes.push(stroke(group.chunk(b"TGVS")?, &mut seen, out)?);
            }
            groups.push(strokes);
        }
    }
    out.text |= r.u8()? == 1;
    Ok(groups)
}

fn stroke(mut r: Reader, seen: &mut Art, out: &mut Drawing) -> Res<Stroke> {
    let mut style = r.chunk(b"TGSD")?;
    let kind = style.u8()?;
    let line = if kind & 4 != 0 { Some((style.f32()?, style.u64()?)) } else { None };
    let left = side(&mut style, seen, out)?;
    let right = side(&mut style, seen, out)?;
    let curve = if r.u8()? == 1 {
        out.curves.push(curve(r.chunk(b"TGBP")?)?);
        seen.things.push(Thing::Curve(out.curves.len() - 1));
        out.curves.len() - 1
    } else {
        match thing(seen, r.u32()?)? {
            Thing::Curve(i) => i,
            Thing::Fill(_) => return Err(Broken),
        }
    };
    let mut pencil = line.map(|(width, colour)| Pencil { colour, width, knots: None, part: (0.0, 1.0) });
    while !r.is_empty() {
        let tag = r.tag()?;
        let mut body = Reader::new(r.body()?);
        // The other one, `tGTI`, lays a texture along a pencil line. No file
        // seen makes use of it.
        if &tag != b"tGTB" {
            continue;
        }
        let new = body.u8()? != 0;
        let id = i32::from_le_bytes(body.array()?);
        if new {
            body.u16()?;
            let list = (0..body.count()?).map(|_| knot(&mut body)).collect::<Res<Vec<_>>>()?;
            body.take(5)?;
            out.knots.push(list);
            seen.knots.insert(id, out.knots.len() - 1);
        }
        let from = body.f32()?;
        body.take(8)?;
        let to = body.f32()?;
        if let Some(p) = &mut pencil {
            (p.knots, p.part) = (seen.knots.get(&id).copied(), (from, to));
        }
    }
    Ok(Stroke { curve, left, right, pencil })
}

fn thing(seen: &Art, number: u32) -> Res<Thing> {
    seen.things.get((number as usize).wrapping_sub(1)).copied().ok_or(Broken)
}

/// The fill on one side of a stroke.
fn side(r: &mut Reader, seen: &mut Art, out: &mut Drawing) -> Res<Option<usize>> {
    if r.u8()? == 0 {
        return match r.u32()? {
            0 => Ok(None),
            n => match thing(seen, n)? {
                Thing::Fill(i) => Ok(Some(i)),
                Thing::Curve(_) => Err(Broken),
            },
        };
    }
    r.u16()?;
    let mut c = r.chunk(b"TGCO")?;
    c.u8()?;
    let place = c.affine()?;
    let colour = c.u64()?;
    let grain = if c.u8()? != 0 { Some(c.affine()?) } else { None };
    let texture = c.u64()?;
    let grain = grain.filter(|_| texture != u64::MAX).map(|m| (texture, m));
    out.fills.push(Fill { colour, place, grain });
    seen.things.push(Thing::Fill(out.fills.len() - 1));
    Ok(Some(out.fills.len() - 1))
}

fn curve(mut r: Reader) -> Res<Vec<Node>> {
    let n = r.count()?;
    let on = r.take(n.div_ceil(8))?;
    (0..n).map(|i| Ok(Node { on: on[i / 8] >> (i % 8) & 1 == 1, at: (r.f32()?, r.f32()?) })).collect()
}

fn knot(r: &mut Reader) -> Res<Knot> {
    let at = r.f32()?;
    let mut side = || Ok(Side { width: r.f32()?, before: (r.f32()?, r.f32()?), after: (r.f32()?, r.f32()?) });
    Ok(Knot { at, sides: [side()?, side()?] })
}

fn palette(data: Vec<u8>, out: &mut Drawing) -> Res<()> {
    let mut r = Reader::new(&data);
    let mut inks = Vec::new();
    for _ in 0..r.count()? {
        let is_colour = match r.u16()? {
            0x79 => {
                r.u32()?;
                true
            }
            _ => false,
        };
        let tag = r.tag()?;
        let body = r.body()?;
        let end = data.len() - r.data.len();
        let ink = match &tag {
            b"TCSC" if is_colour => body.first_chunk().map(|c| Ink::Solid(*c)),
            b"TCGC" => Some(Ink::Gradient(gradient(Reader::new(body))?)),
            b"TCTC" => Some(Ink::Picture(end - body.len()..end)),
            _ => None,
        };
        let mut name = r.chunk(b"TCID")?;
        let chars = name.count()?;
        name.take(chars.checked_mul(2).ok_or(Broken)?)?;
        inks.extend(ink.map(|ink| (name.u64(), ink)));
    }
    for (id, ink) in inks {
        out.inks.insert(id?, ink);
    }
    out.palette = data;
    Ok(())
}

fn gradient(mut r: Reader) -> Res<Vec<(f64, [u8; 4])>> {
    (0..r.count()?).map(|_| Ok((r.f64()?, r.array()?))).collect()
}

impl Drawing {
    /// None if there is no such picture, or none that can be read.
    pub(super) fn texture(&self, id: u64) -> Option<Texture> {
        match self.inks.get(&id)? {
            Ink::Picture(at) => texture(Reader::new(self.palette.get(at.clone())?)).ok(),
            Ink::Tiles(tiles, area) => put_together(tiles, *area).ok(),
            _ => None,
        }
    }
}

fn put_together(tiles: &[PngTile], [x, y, w, h]: [i32; 4]) -> Res<Texture> {
    let (w, h) = (w.max(0) as usize, h.max(0) as usize);
    w.checked_mul(h).filter(|n| (1..=MAX_TEXTURE).contains(&(n * 4))).ok_or(Broken)?;
    let mut px = vec![0; w * h * 4];
    for tile in tiles {
        let (tw, th) = (tile.area[2] as usize, tile.area[3] as usize);
        let mut png = image::ImageReader::with_format(std::io::Cursor::new(&tile.png), image::ImageFormat::Png);
        // Tiles have 256 pixels a side.
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(4096), Some(4096));
        png.limits(limits);
        let png = png.decode().map_err(|_| Broken)?.into_rgba8();
        ((png.width() as usize, png.height() as usize) == (tw, th)).then_some(()).ok_or(Broken)?;
        let (left, low) = ((tile.area[0] - x) as usize, (tile.area[1] - y) as usize);
        for (i, row) in png.as_raw().chunks_exact(tw * 4).enumerate() {
            let at = ((h - 1 - low - i) * w + left) * 4;
            for (to, from) in px[at..at + tw * 4].chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                // Whatever wrote these took green for red, and so on.
                let [g, r, a, b] = [from[0], from[1], from[2], from[3]];
                to.copy_from_slice(&[times(r, a), times(g, a), times(b, a), a]);
            }
        }
    }
    Ok(Texture { w, h, depth: 4, px })
}

/// A colour for something that is only partly there.
fn times(v: u8, a: u8) -> u8 {
    ((v as u32 * a as u32 + 127) / 255) as u8
}

fn texture(mut r: Reader) -> Res<Texture> {
    r.u8()?;
    r.u32()?;
    let (w, h) = (r.u32()? as usize, r.u32()? as usize);
    let (depth, _, packed) = (r.u16()?, r.u16()?, r.u16()?);
    let len = w.checked_mul(h).filter(|n| (1..=MAX_TEXTURE).contains(n)).ok_or(Broken)?;
    // In the file the first row is the topmost.
    if depth == 32 && packed == 0 {
        // Colours are written as if there was nothing see-through.
        let one = |p: &[u8; 4]| [times(p[0], p[3]), times(p[1], p[3]), times(p[2], p[3]), p[3]];
        let rows = r.take(len * 4)?.chunks_exact(w * 4).rev();
        let px = rows.flat_map(|row| row.as_chunks::<4>().0).flat_map(one).collect();
        return Ok(Texture { w, h, depth: 4, px });
    }
    (depth == 8).then_some(()).ok_or(Broken)?;
    // Rows are filled up to a multiple of four.
    let stride = w.next_multiple_of(4);
    let mut px = vec![0; len];
    for row in px.chunks_exact_mut(w).rev() {
        let mut put = |x: usize, v: &[u8]| {
            let n = v.len().min(w.saturating_sub(x));
            if n > 0 {
                row[x..x + n].copy_from_slice(&v[..n]);
            }
        };
        if packed == 0 {
            put(0, r.take(stride)?);
            continue;
        }
        // In turn: how many are clear, how many follow, and those.
        let mut x = 0;
        while x < stride {
            x += run(&mut r)?;
            if x >= stride {
                break;
            }
            let n = run(&mut r)?;
            put(x, r.take(n)?);
            x += n;
        }
        (x == stride).then_some(()).ok_or(Broken)?;
    }
    Ok(Texture { w, h, depth: 1, px })
}

/// A number in one byte, or in several if it is 240 or more.
fn run(r: &mut Reader) -> Res<usize> {
    let mut sum = 0;
    loop {
        let b = r.u8()? as usize;
        if b < 0xF0 {
            return Ok(sum + b);
        }
        sum += (b - 0xF0) * 240;
    }
}

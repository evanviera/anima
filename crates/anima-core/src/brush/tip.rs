//! Bitmap brush tips and texture patterns.

use crate::image::Px;
use base64::prelude::{Engine, BASE64_STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Greyscale brush tip, 255 = full paint, with a prebuilt mip chain so small
/// sizes stay smooth and large ones stay fast.
#[derive(Debug)]
pub struct TipBitmap {
    levels: Vec<Level>,
}

#[derive(Debug)]
pub(crate) struct Level {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

impl TipBitmap {
    pub fn new(w: usize, h: usize, data: Vec<u8>) -> Self {
        assert!(w > 0 && h > 0 && data.len() == w * h);
        let mut levels = vec![Level { w, h, data }];
        while let Some(l) = levels.last().filter(|l| l.w > 1 || l.h > 1) {
            let (nw, nh) = (l.w.div_ceil(2), l.h.div_ceil(2));
            // Texels past an odd edge count as empty, which keeps the shape
            // centred on the same scale at every level.
            let at = |x: usize, y: usize| {
                if x < l.w && y < l.h {
                    l.data[y * l.w + x] as u32
                } else {
                    0
                }
            };
            let mut data = Vec::with_capacity(nw * nh);
            for y in 0..nh {
                for x in 0..nw {
                    let s = at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1);
                    data.push(((s + 2) / 4) as u8);
                }
            }
            levels.push(Level { w: nw, h: nh, data });
        }
        Self { levels }
    }

    pub fn width(&self) -> usize {
        self.levels[0].w
    }
    pub fn height(&self) -> usize {
        self.levels[0].h
    }
    pub fn data(&self) -> &[u8] {
        &self.levels[0].data
    }

    /// Mip level for drawing at `scale` (output pixels per tip pixel), and the
    /// number of tip pixels one of its texels covers.
    pub(crate) fn level(&self, scale: f32) -> (&Level, f32) {
        let i = (1.0 / scale.max(1e-4)).log2().floor().max(0.0) as usize;
        let i = i.min(self.levels.len() - 1);
        (&self.levels[i], (1u32 << i) as f32)
    }
}

/// Premultiplied colour picture used as a brush tip, with smaller versions.
#[derive(Debug)]
pub struct Picture {
    levels: Vec<(usize, usize, Vec<Px>)>,
}

/// The next smaller version of a picture.
fn halve((w, h, px): &(usize, usize, Vec<Px>)) -> (usize, usize, Vec<Px>) {
    let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
    let at = |x: usize, y: usize| if x < *w && y < *h { px[y * w + x] } else { [0; 4] };
    let mut out = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        for x in 0..nw {
            let four = [at(2 * x, 2 * y), at(2 * x + 1, 2 * y), at(2 * x, 2 * y + 1), at(2 * x + 1, 2 * y + 1)];
            out.push(std::array::from_fn(|c| ((four.iter().map(|p| p[c] as u32).sum::<u32>() + 2) / 4) as u8));
        }
    }
    (nw, nh, out)
}

impl Picture {
    pub fn new(w: usize, h: usize, px: Vec<Px>) -> Self {
        assert!(w > 0 && h > 0 && px.len() == w * h);
        let mut levels = vec![(w, h, px)];
        while let Some(l) = levels.last().filter(|l| l.0 > 1 || l.1 > 1) {
            levels.push(halve(l));
        }
        Self { levels }
    }
    /// Made smaller until neither side is longer than `max`.
    pub fn within(mut self, max: usize) -> Self {
        while self.width().max(self.height()) > max {
            self.levels.remove(0);
        }
        self
    }
    pub fn width(&self) -> usize {
        self.levels[0].0
    }
    pub fn height(&self) -> usize {
        self.levels[0].1
    }
    pub fn px(&self) -> &[Px] {
        &self.levels[0].2
    }
    /// False for a drawing in black, white or grey.
    pub fn is_colored(&self) -> bool {
        self.px().iter().any(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) > 24)
    }
    /// Like [`TipBitmap::level`].
    pub(crate) fn level(&self, scale: f32) -> (&(usize, usize, Vec<Px>), f32) {
        let i = (1.0 / scale.max(1e-4)).log2().floor().max(0.0) as usize;
        let i = i.min(self.levels.len() - 1);
        (&self.levels[i], (1u32 << i) as f32)
    }
}

impl Serialize for Picture {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // Stored as if it were four times as wide.
        Packed::pack("", "", self.width() * 4, self.height(), self.px().as_flattened()).serialize(s)
    }
}
impl<'de> Deserialize<'de> for Picture {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let p = Packed::deserialize(d)?;
        let data = p.unpack().map_err(serde::de::Error::custom)?;
        let (px, rest) = data.as_chunks::<4>();
        if p.w % 4 != 0 || !rest.is_empty() {
            return Err(serde::de::Error::custom("bad picture size"));
        }
        Ok(Picture::new(p.w / 4, p.h, px.to_vec()))
    }
}

/// Greyscale repeating pattern used by brush textures.
#[derive(Debug)]
pub struct Pattern {
    pub id: String,
    pub name: String,
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Packed {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    w: usize,
    h: usize,
    /// base64(lz4(pixels))
    data: String,
}

impl Packed {
    fn pack(id: &str, name: &str, w: usize, h: usize, data: &[u8]) -> Self {
        let data = BASE64_STANDARD.encode(lz4_flex::block::compress(data));
        Packed { id: id.into(), name: name.into(), w, h, data }
    }
    fn unpack(&self) -> Result<Vec<u8>, String> {
        let n = self.w.checked_mul(self.h).filter(|n| (1..=100_000_000).contains(n)).ok_or("bad bitmap size")?;
        let raw = BASE64_STANDARD.decode(&self.data).map_err(|e| e.to_string())?;
        let out = lz4_flex::block::decompress(&raw, n).map_err(|e| e.to_string())?;
        if out.len() == n {
            Ok(out)
        } else {
            Err("bitmap data is truncated".into())
        }
    }
}

impl Serialize for TipBitmap {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Packed::pack("", "", self.width(), self.height(), self.data()).serialize(s)
    }
}
impl<'de> Deserialize<'de> for TipBitmap {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let p = Packed::deserialize(d)?;
        let data = p.unpack().map_err(serde::de::Error::custom)?;
        Ok(TipBitmap::new(p.w, p.h, data))
    }
}
impl Serialize for Pattern {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Packed::pack(&self.id, &self.name, self.w, self.h, &self.data).serialize(s)
    }
}
impl<'de> Deserialize<'de> for Pattern {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let p = Packed::deserialize(d)?;
        let data = p.unpack().map_err(serde::de::Error::custom)?;
        Ok(Pattern { id: p.id, name: p.name, w: p.w, h: p.h, data })
    }
}

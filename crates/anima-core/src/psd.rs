//! Photoshop document (`.psd`, `.psb`) import.
//!
//! Layers come in with their names, positions, blend modes, opacity,
//! visibility, locks and label colours. Groups become folders and clipping
//! masks stay clipped. Everything Photoshop stores as pixels is kept as
//! pixels: text, shapes and smart objects look right but are not editable as
//! such. Layer masks are applied to the paint.
//!
//! What has no counterpart (adjustment layers, layer effects) is left out and
//! listed in [`Import::notes`]. Sizes in the file are never trusted.

use crate::adobe::*;
use crate::blend::BlendMode;
use crate::color::{premultiply, to_u8};
use crate::doc::{Behavior, Instance, Layer};
use crate::geom::IRect;
use crate::image::{Image, Px};
use rayon::prelude::*;
use std::io::Read;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum PsdError {
    #[error("this is not a Photoshop document")]
    NotPsd,
    #[error("{0} documents are not supported")]
    Mode(&'static str),
    #[error("the document contains no pictures")]
    Empty,
    #[error(transparent)]
    Data(#[from] DataError),
}

#[derive(Debug)]
pub struct Import {
    pub width: u32,
    pub height: u32,
    /// Bottom to top, ready for a shot.
    pub layers: Vec<Layer>,
    /// What could not be carried over, in plain words.
    pub notes: Vec<String>,
}

/// Photoshop's own limit for `.psb`.
const MAX_SIDE: i64 = 300_000;
/// Layers above this many pixels are not credible.
const MAX_AREA: i64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Bitmap,
    Gray,
    Indexed,
    Rgb,
    Cmyk,
    Lab,
}

struct Header<'a> {
    large: bool,
    channels: usize,
    width: u32,
    height: u32,
    depth: u16,
    mode: Mode,
    palette: &'a [u8],
}

impl Header<'_> {
    /// Channels that make up a colour.
    fn colors(&self) -> usize {
        match self.mode {
            Mode::Bitmap | Mode::Gray | Mode::Indexed => 1,
            Mode::Rgb | Mode::Lab => 3,
            Mode::Cmyk => 4,
        }
    }
}

pub fn import(data: &[u8]) -> Result<Import, PsdError> {
    let (h, mut r) = header(data)?;
    let n = length(&mut r, h.large)?;
    let mut section = r.sub(n);
    let mut notes = Notes::default();
    let (records, has_alpha) = layer_section(&mut section, &h)?;
    let mut layers = build(records, &h, &mut notes);
    if layers.is_empty() {
        let image = merged(&mut r, &h, has_alpha)?;
        layers.push(still("Picture", image));
    }
    match h.mode {
        Mode::Cmyk => notes.add("The document is CMYK. Colours were converted to RGB without a colour profile."),
        Mode::Lab => notes.add("The document is Lab. Colours were converted to RGB."),
        _ => {}
    }
    if h.depth > 8 {
        notes.add(&format!("The document has {} bits per channel. It was converted to 8.", h.depth));
    }
    Ok(Import { width: h.width, height: h.height, layers, notes: notes.finish() })
}

/// The flattened picture Photoshop saved along with the layers, on white.
pub fn flattened(data: &[u8]) -> Result<Image, PsdError> {
    let (h, mut r) = header(data)?;
    let n = length(&mut r, h.large)?;
    r.take(n)?;
    merged(&mut r, &h, false)
}

/// Reads up to the layer section.
fn header(data: &[u8]) -> Result<(Header<'_>, Reader<'_>), PsdError> {
    let mut r = Reader::new(data);
    if r.tag().ok() != Some(*b"8BPS") {
        return Err(PsdError::NotPsd);
    }
    let large = match r.u16()? {
        1 => false,
        2 => true,
        _ => return Err(PsdError::NotPsd),
    };
    r.take(6)?;
    let (channels, height, width, depth) = (r.u16()? as usize, r.u32()?, r.u32()?, r.u16()?);
    let mode = match r.u16()? {
        0 => Mode::Bitmap,
        1 | 8 => Mode::Gray, // duotones are stored as grey
        2 => Mode::Indexed,
        3 => Mode::Rgb,
        4 => Mode::Cmyk,
        7 => return Err(PsdError::Mode("Multichannel")),
        9 => Mode::Lab,
        _ => return Err(PsdError::Mode("Such")),
    };
    if width == 0 || height == 0 || width as i64 > MAX_SIDE || height as i64 > MAX_SIDE {
        return Err(DataError("bad document size").into());
    }
    let n = r.u32()? as usize;
    let palette = r.take(n)?;
    let h = Header { large, channels, width, height, depth, mode, palette };
    let n = r.u32()? as usize;
    r.take(n)?; // image resources
    Ok((h, r))
}

/// A layer that shows one picture throughout the shot.
fn still(name: &str, image: Image) -> Layer {
    let mut l = Layer::with_instances(name, 0, vec![Instance::new(Arc::new(image), 1)]);
    (l.pre, l.post) = (Behavior::Hold, Behavior::Hold);
    l
}

/// Collects names under a common explanation.
#[derive(Default)]
struct Notes {
    lines: Vec<String>,
    named: Vec<(&'static str, Vec<String>)>,
}

impl Notes {
    fn add(&mut self, line: &str) {
        self.lines.push(line.to_owned());
    }
    fn about(&mut self, what: &'static str, name: &str) {
        let name = format!("“{name}”");
        match self.named.iter_mut().find(|n| n.0 == what) {
            Some(n) => n.1.push(name),
            None => self.named.push((what, vec![name])),
        }
    }
    fn finish(mut self) -> Vec<String> {
        for (what, names) in self.named {
            let more = names.len().saturating_sub(8);
            let mut list = names[..names.len() - more].join(", ");
            if more > 0 {
                list.push_str(&format!(" and {more} more"));
            }
            self.lines.push(format!("{what}: {list}"));
        }
        self.lines
    }
}

fn length(r: &mut Reader, large: bool) -> Res<usize> {
    if large {
        let v = u64::from_be_bytes(r.arr()?);
        usize::try_from(v).map_err(|_| EOF)
    } else {
        Ok(r.u32()? as usize)
    }
}

// ------------------------------------------------------------ layer records

struct MaskInfo {
    rect: IRect,
    /// Value outside of `rect`.
    outside: u8,
    /// How much of the mask's effect applies.
    density: f32,
    feather: bool,
}

struct Record<'a> {
    rect: IRect,
    channels: Vec<(i16, usize, &'a [u8])>,
    blend: [u8; 4],
    opacity: u8,
    fill: u8,
    clip: bool,
    visible: bool,
    alpha_lock: bool,
    locked: bool,
    tag: u8,
    name: String,
    mask: Option<MaskInfo>,
    /// `lsct`: 1 open folder, 2 closed folder, 3 end of a folder.
    section: u32,
    adjustment: bool,
    effects: bool,
    /// Colour of a "solid colour" fill layer.
    solid: Option<[u8; 3]>,
}

/// The records and whether the merged picture has transparency.
fn layer_section<'a>(s: &mut Reader<'a>, h: &Header) -> Res<(Vec<Record<'a>>, bool)> {
    if s.left() == 0 {
        return Ok((Vec::new(), false));
    }
    let n = length(s, h.large)?;
    let mut info = s.sub(n);
    let mut has_alpha = false;
    if info.left() >= 2 {
        let (records, alpha) = layer_info(&mut info, h)?;
        if !records.is_empty() {
            return Ok((records, alpha));
        }
        has_alpha = alpha;
    }
    // Deep colour documents keep their layers in a tagged block instead.
    if let Ok(n) = s.u32() {
        s.sub(n as usize); // global mask
        while let Some((key, mut body)) = tagged_block(s, h.large) {
            if matches!(&key, b"Lr16" | b"Lr32" | b"Layr") && body.left() >= 2 {
                return layer_info(&mut body, h);
            }
        }
    }
    Ok((Vec::new(), has_alpha))
}

/// Next `8BIM` block, tolerating the odd padding found in the wild.
fn tagged_block<'a>(r: &mut Reader<'a>, large: bool) -> Option<([u8; 4], Reader<'a>)> {
    let sig = |r: &Reader, at: usize| r.d.get(at..at + 4).is_some_and(|s| s == b"8BIM" || s == b"8B64");
    r.at += (0..4).find(|skip| sig(r, r.at + skip))?;
    let wide = r.tag().ok()? == *b"8B64";
    let key = r.tag().ok()?;
    const WIDE: [&[u8; 4]; 13] = [
        b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2", b"FEid", b"FXid",
        b"PxSD",
    ];
    let n = length(r, wide || large && WIDE.contains(&&key)).ok()?;
    Some((key, r.sub(n)))
}

fn layer_info<'a>(r: &mut Reader<'a>, h: &Header) -> Res<(Vec<Record<'a>>, bool)> {
    let count = r.i16()?;
    let mut records = Vec::new();
    for _ in 0..count.unsigned_abs() {
        records.push(record(r, h)?);
    }
    // Some writers get the size of the last record slightly wrong. Look for
    // the position from which every channel starts with a valid marker.
    let lengths: Vec<usize> = records.iter().flat_map(|r| r.channels.iter().map(|c| c.1)).collect();
    let fits = |start: usize| {
        let mut at = start;
        lengths.iter().all(|n| {
            let ok = match r.d.get(at..at.saturating_add(*n).min(r.d.len())) {
                Some([0, 0 | 1, ..]) => true,
                Some([0, 2 | 3, a, b, ..]) => a & 15 == 8 && u16::from_be_bytes([*a, *b]) % 31 == 0,
                Some(d) => *n < 2 || (d.len() == 2 && d[0] == 0 && d[1] < 4),
                None => false,
            };
            at = at.saturating_add(*n);
            ok
        })
    };
    let shift = [0i64, -1, 1, -2, 2, -3, 3].into_iter().find(|s| {
        let at = r.at as i64 + s;
        at >= 0 && fits(at as usize)
    });
    r.at = (r.at as i64 + shift.unwrap_or(0)) as usize;
    for c in records.iter_mut().flat_map(|r| &mut r.channels) {
        let n = c.1.min(r.left());
        c.2 = r.take(n)?;
    }
    Ok((records, count < 0))
}

fn bounds(r: &mut Reader) -> Res<IRect> {
    let (y0, x0, y1, x1) = (r.i32()?, r.i32()?, r.i32()?, r.i32()?);
    let (w, h) = (x1 as i64 - x0 as i64, y1 as i64 - y0 as i64);
    if w <= 0 || h <= 0 {
        return Ok(IRect::new(0, 0, 0, 0));
    }
    let far = [x0, y0, x1, y1].iter().any(|v| (*v as i64).abs() > 2 * MAX_SIDE);
    if far || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_AREA {
        return Err(DataError("bad layer size"));
    }
    Ok(IRect::new(x0, y0, x1, y1))
}

fn record<'a>(r: &mut Reader<'a>, h: &Header) -> Res<Record<'a>> {
    let rect = bounds(r)?;
    let mut channels = Vec::new();
    for _ in 0..r.u16()? {
        let id = r.i16()?;
        channels.push((id, length(r, h.large)?, &[][..]));
    }
    if &r.tag()? != b"8BIM" {
        return Err(DataError("damaged layer list"));
    }
    let blend = r.tag()?;
    let (opacity, clip, flags) = (r.u8()?, r.u8()? != 0, r.u8()?);
    r.u8()?;
    let n = r.u32()? as usize;
    let mut extra = r.sub(n);
    let mut rec = Record {
        rect,
        channels,
        blend,
        opacity,
        fill: 255,
        clip,
        visible: flags & 2 == 0,
        alpha_lock: flags & 1 != 0,
        locked: false,
        tag: 0,
        name: String::new(),
        mask: None,
        section: 0,
        adjustment: false,
        effects: false,
        solid: None,
    };
    let n = extra.u32()? as usize;
    rec.mask = mask_info(&mut extra.sub(n)).unwrap_or(None);
    let n = extra.u32()? as usize;
    extra.sub(n); // blending ranges
    rec.name = extra.pascal().unwrap_or_default();
    while let Some((key, mut body)) = tagged_block(&mut extra, h.large) {
        // A block that cannot be read never spoils the layer.
        let _ = layer_block(&key, &mut body, &mut rec);
    }
    Ok(rec)
}

fn mask_info(r: &mut Reader) -> Res<Option<MaskInfo>> {
    if r.left() < 18 {
        return Ok(None);
    }
    let rect = bounds(r)?;
    let (outside, flags) = (r.u8()?, r.u8()?);
    let mut m = MaskInfo { rect, outside, density: 1.0, feather: false };
    if flags & 2 != 0 {
        return Ok(None); // switched off
    }
    if flags & 16 != 0 {
        // Comes after the "real" mask, if there is one.
        let params = |r: &mut Reader, m: &mut MaskInfo| -> Res<()> {
            let p = r.u8()?;
            for (bit, density) in [(1, true), (2, false), (4, true), (8, false)] {
                if p & bit != 0 && density {
                    m.density *= r.u8()? as f32 / 255.0;
                } else if p & bit != 0 {
                    m.feather |= r.f64()? > 0.0;
                }
            }
            Ok(())
        };
        if r.left() > 18 {
            r.take(18)?;
        }
        params(r, &mut m)?;
    }
    Ok(Some(m))
}

fn layer_block(key: &[u8; 4], r: &mut Reader, rec: &mut Record) -> Res<()> {
    match key {
        b"luni" => rec.name = r.unicode()?,
        b"lsct" | b"lsdk" => {
            rec.section = r.u32()?;
            if r.left() >= 8 && &r.tag()? == b"8BIM" {
                rec.blend = r.tag()?;
            }
        }
        b"iOpa" => rec.fill = r.u8()?,
        b"lspf" => {
            let v = r.u32()?;
            rec.alpha_lock |= v & 1 != 0;
            rec.locked = v & 0x8000_0002 != 0;
        }
        b"lclr" => {
            // none, red, orange, yellow, green, blue, violet, grey -> our labels
            rec.tag = [0, 1, 2, 3, 4, 6, 7, 0].get(r.u16()? as usize).copied().unwrap_or(0);
        }
        b"levl" | b"curv" | b"brit" | b"hue " | b"hue2" | b"blnc" | b"selc" | b"post" | b"thrs" | b"nvrt" | b"grdm"
        | b"vibA" | b"expA" | b"mixr" | b"blwh" | b"phfl" | b"clrL" => rec.adjustment = true,
        b"SoCo" => {
            let d = section_descriptor(r)?;
            if let Some(c) = d.obj("Clr ") {
                let v = ["Rd  ", "Grn ", "Bl  "].map(|k| c.num(k));
                if let [Some(r), Some(g), Some(b)] = v {
                    rec.solid = Some([r, g, b].map(|v| v.round().clamp(0.0, 255.0) as u8));
                }
            }
        }
        b"lfx2" | b"lmfx" => {
            r.u32()?;
            let d = section_descriptor(r)?;
            let on = |v: &Value| matches!(v, Value::Obj(o) if o.flag("enab"));
            let any = d.items.iter().any(|(_, v)| match v {
                Value::List(l) => l.iter().any(on),
                v => on(v),
            });
            rec.effects |= any && !matches!(d.get("masterFXSwitch"), Some(Value::Bool(false)));
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn blend_mode(key: &[u8; 4]) -> Option<BlendMode> {
    use BlendMode::*;
    Some(match key {
        b"pass" => PassThrough,
        b"norm" => Normal,
        b"dark" => Darken,
        b"mul " => Multiply,
        b"idiv" => ColorBurn,
        b"lbrn" => LinearBurn,
        b"dkCl" => DarkerColor,
        b"lite" => Lighten,
        b"scrn" => Screen,
        b"div " => ColorDodge,
        b"lddg" => Add,
        b"lgCl" => LighterColor,
        b"over" => Overlay,
        b"sLit" => SoftLight,
        b"hLit" => HardLight,
        b"vLit" => VividLight,
        b"lLit" => LinearLight,
        b"pLit" => PinLight,
        b"hMix" => HardMix,
        b"diff" => Difference,
        b"smud" => Exclusion,
        b"fsub" => Subtract,
        b"fdiv" => Divide,
        b"hue " => Hue,
        b"sat " => Saturation,
        b"colr" => Color,
        b"lum " => Luminosity,
        _ => return None,
    })
}

// ------------------------------------------------------------------ pixels

/// Straight or premultiplied pixels at a place on the canvas.
struct Pixels {
    rect: IRect,
    px: Vec<Px>,
}

fn build(records: Vec<Record>, h: &Header, notes: &mut Notes) -> Vec<Layer> {
    // Records run from bottom to top; a folder's own record is on top of its
    // contents and an end marker is below them. So depths are found top down.
    let mut depths = vec![0u8; records.len()];
    let mut depth = 0u8;
    for (i, rec) in records.iter().enumerate().rev() {
        depths[i] = depth;
        match rec.section {
            1 | 2 => depth = depth.saturating_add(1),
            3 => depth = depth.saturating_sub(1),
            _ => {}
        }
    }

    // A folder's mask acts on what is inside of it.
    let mut masks: Vec<Option<(MaskPlane, bool)>> = records.par_iter().map(|rec| mask_plane(rec, h)).collect();
    let folder_masks: Vec<Vec<usize>> = (0..records.len())
        .map(|i| {
            let mut around = Vec::new();
            let mut d = depths[i];
            for j in i + 1..records.len() {
                if d > 0 && matches!(records[j].section, 1 | 2) && depths[j] < d {
                    d = depths[j];
                    if masks[j].is_some() {
                        around.push(j);
                    }
                }
            }
            around
        })
        .collect();

    let images: Vec<Result<Option<Image>, DataError>> = records
        .par_iter()
        .enumerate()
        .map(|(i, rec)| {
            if rec.section != 0 || rec.adjustment {
                return Ok(None);
            }
            let mut p = pixels(rec, h)?;
            let mut apply = |m: &Option<(MaskPlane, bool)>| {
                if let Some((m, _)) = m {
                    m.apply(&mut p);
                }
            };
            apply(&masks[i]);
            // Clipped layers are bounded by the layer below them already.
            if !rec.clip {
                folder_masks[i].iter().for_each(|j| apply(&masks[*j]));
            }
            Ok(Some(Image::from_pixels(p.rect, &p.px)))
        })
        .collect();

    let mut out = Vec::new();
    for (i, (rec, image)) in records.iter().zip(images).enumerate() {
        if rec.section == 3 {
            continue;
        }
        let folder = matches!(rec.section, 1 | 2);
        let name = if rec.name.is_empty() {
            if folder {
                "Folder"
            } else {
                "Layer"
            }
        } else {
            rec.name.as_str()
        };
        if rec.adjustment {
            notes.about("Adjustment layers are not supported and were left out", name);
            continue;
        }
        let mut l = match image {
            Ok(Some(image)) => still(name, image),
            Ok(None) => Layer::folder(name),
            Err(e) => {
                notes.about("The pixels of these layers could not be read", &format!("{name}” ({e})").replace('”', ""));
                still(name, Image::new())
            }
        };
        l.blend = blend_mode(&rec.blend).unwrap_or_else(|| {
            if &rec.blend == b"diss" {
                notes.about("Dissolve was replaced by Normal", name);
            } else {
                notes.about("An unknown blend mode was replaced by Normal", name);
            }
            BlendMode::Normal
        });
        if !folder && l.blend == BlendMode::PassThrough {
            l.blend = BlendMode::Normal;
        }
        l.opacity = rec.opacity as f32 / 255.0 * (rec.fill as f32 / 255.0);
        l.visible = rec.visible;
        l.clip = rec.clip;
        l.alpha_lock = rec.alpha_lock && !folder;
        l.locked = rec.locked;
        l.tag = rec.tag;
        l.depth = depths[i];
        l.open = rec.section != 2;
        if rec.effects {
            notes.about("Layer effects (shadows, strokes, glows…) are not supported and were left out", name);
        }
        if let Some((_, feather)) = masks[i].take() {
            notes.about("Masks were applied to the paint", name);
            if feather {
                notes.about("The feathering of these masks was left out", name);
            }
        }
        out.push(l);
    }
    out
}

struct MaskPlane {
    rect: IRect,
    data: Vec<u8>,
    outside: u8,
}

impl MaskPlane {
    fn apply(&self, p: &mut Pixels) {
        let w = p.rect.width() as usize;
        if w == 0 {
            return;
        }
        let (r, mw) = (p.rect, self.rect.width() as usize);
        p.px.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
            let y = r.y0 + row as i32;
            let inside = y >= self.rect.y0 && y < self.rect.y1;
            for (i, px) in line.iter_mut().enumerate() {
                let x = r.x0 + i as i32;
                let m = if inside && x >= self.rect.x0 && x < self.rect.x1 {
                    self.data[(y - self.rect.y0) as usize * mw + (x - self.rect.x0) as usize]
                } else {
                    self.outside
                };
                if m < 255 {
                    *px = px.map(|c| ((c as u32 * m as u32 + 127) / 255) as u8);
                }
            }
        });
    }
}

/// The mask in effect for a layer or folder, and whether it was feathered.
/// Channel -2 already combines the painted and the vector mask.
fn mask_plane(rec: &Record, h: &Header) -> Option<(MaskPlane, bool)> {
    let m = rec.mask.as_ref()?;
    let c = rec.channels.iter().find(|c| c.0 == -2);
    let mut data = match c {
        Some(c) if !m.rect.is_empty() => {
            channel(c.2, m.rect.width() as usize, m.rect.height() as usize, h, false).ok()?
        }
        _ => Vec::new(),
    };
    let rect = if data.is_empty() { IRect::new(0, 0, 0, 0) } else { m.rect };
    let dense = |v: u8| (255.0 - (255.0 - v as f32) * m.density).round() as u8;
    if m.density < 1.0 {
        data.iter_mut().for_each(|v| *v = dense(*v));
    }
    let outside = dense(m.outside);
    if outside == 255 && data.iter().all(|v| *v == 255) {
        return None; // hides nothing
    }
    Some((MaskPlane { rect, data, outside }, m.feather))
}

fn pixels(rec: &Record, h: &Header) -> Res<Pixels> {
    if let (Some(c), true) = (rec.solid, rec.rect.is_empty()) {
        let rect = IRect::from_size(h.width, h.height);
        return Ok(Pixels { rect, px: vec![[c[0], c[1], c[2], 255]; rect.area()] });
    }
    if rec.rect.is_empty() {
        return Ok(Pixels { rect: rec.rect, px: Vec::new() });
    }
    let (w, ht) = (rec.rect.width() as usize, rec.rect.height() as usize);
    let get = |id: i16| rec.channels.iter().find(|c| c.0 == id && c.2.len() > 2);
    let alpha = get(-1).map(|c| channel(c.2, w, ht, h, false)).transpose()?;
    let planes = (0..h.colors() as i16)
        .map(|id| match get(id) {
            Some(c) => channel(c.2, w, ht, h, true),
            None => Ok(vec![0; w * ht]),
        })
        .collect::<Res<Vec<_>>>()?;
    Ok(Pixels { rect: rec.rect, px: assemble(&planes, alpha.as_deref(), h) })
}

/// Planes of 8-bit channel values to premultiplied RGBA.
fn assemble(planes: &[Vec<u8>], alpha: Option<&[u8]>, h: &Header) -> Vec<Px> {
    let n = planes[0].len();
    let rgb = |i: usize| -> [u8; 3] {
        match h.mode {
            Mode::Bitmap | Mode::Gray => [planes[0][i]; 3],
            Mode::Indexed => {
                let at = planes[0][i] as usize;
                [0, 256, 512].map(|o| h.palette.get(o + at).copied().unwrap_or(0))
            }
            Mode::Rgb => [planes[0][i], planes[1][i], planes[2][i]],
            Mode::Cmyk => {
                // Stored inverted: 255 is no ink.
                let k = planes[3][i] as u32;
                [0, 1, 2].map(|c: usize| ((planes[c][i] as u32 * k + 127) / 255) as u8)
            }
            Mode::Lab => lab(planes[0][i], planes[1][i], planes[2][i]),
        }
    };
    (0..n)
        .into_par_iter()
        .with_min_len(1 << 14)
        .map(|i| {
            let [r, g, b] = rgb(i);
            premultiply([r, g, b, alpha.map_or(255, |a| a[i])])
        })
        .collect()
}

/// CIE Lab (D50) to sRGB.
fn lab(l: u8, a: u8, b: u8) -> [u8; 3] {
    let fy = (l as f32 / 2.55 + 16.0) / 116.0;
    let (fx, fz) = (fy + (a as f32 - 128.0) / 500.0, fy - (b as f32 - 128.0) / 200.0);
    let inv = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (t - 4.0 / 29.0) * 0.128_418_55 };
    let (x, y, z) = (0.9642 * inv(fx), inv(fy), 0.8249 * inv(fz));
    [
        3.133_856 * x - 1.616_866_7 * y - 0.490_614_6 * z,
        -0.978_768_4 * x + 1.916_141_5 * y + 0.033_454 * z,
        0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z,
    ]
    .map(|v| to_u8(encode(v)))
}

/// Linear light to sRGB.
fn encode(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v.max(0.0) * 12.92
    } else {
        1.055 * v.min(1.0).powf(1.0 / 2.4) - 0.055
    }
}

/// Decodes one channel, compression marker included, to 8 bits per pixel.
fn channel(data: &[u8], w: usize, h: usize, head: &Header, color: bool) -> Res<Vec<u8>> {
    let mut r = Reader::new(data);
    let method = r.u16()?;
    let raw = decompress(&mut r, method, w, h, head)?;
    Ok(to_bytes(raw, w, head.depth, color))
}

fn row_bytes(w: usize, depth: u16) -> Res<usize> {
    match depth {
        1 => Ok(w.div_ceil(8)),
        8 => Ok(w),
        16 => Ok(w * 2),
        32 => Ok(w * 4),
        _ => Err(DataError("unknown bit depth")),
    }
}

fn decompress(r: &mut Reader, method: u16, w: usize, h: usize, head: &Header) -> Res<Vec<u8>> {
    let row = row_bytes(w, head.depth)?;
    let len = row * h;
    match method {
        0 => Ok(r.take(len)?.to_vec()),
        1 => {
            let sizes = row_sizes(r, h, head.large)?;
            unpack_rows(r, &sizes, row)
        }
        2 | 3 => {
            // Trust the data, not the size the file claims.
            let mut out = Vec::with_capacity(len.min(r.left().saturating_mul(1100)));
            let rest = r.take(r.left())?;
            let done = flate2::read::ZlibDecoder::new(rest).take(len as u64).read_to_end(&mut out);
            if done.is_err() && out.is_empty() {
                return Err(DataError("damaged compressed data"));
            }
            out.resize(len, 0);
            if method == 3 {
                out.par_chunks_mut(row).for_each(|line| undo_prediction(line, w, head.depth));
            }
            Ok(out)
        }
        _ => Err(DataError("unknown compression")),
    }
}

fn row_sizes(r: &mut Reader, rows: usize, large: bool) -> Res<Vec<usize>> {
    (0..rows).map(|_| if large { r.u32().map(|v| v as usize) } else { r.u16().map(|v| v as usize) }).collect()
}

fn unpack_rows(r: &mut Reader, sizes: &[usize], row: usize) -> Res<Vec<u8>> {
    let mut out = Vec::with_capacity((row * sizes.len()).min(r.left().saturating_mul(64) + row));
    for n in sizes {
        let n = (*n).min(r.left());
        out.extend_from_slice(&unpack_bits(r.take(n)?, row));
    }
    Ok(out)
}

/// Rows are stored as differences to the pixel on the left.
fn undo_prediction(line: &mut [u8], w: usize, depth: u16) {
    match depth {
        16 => {
            let mut last = 0u16;
            for c in line.as_chunks_mut::<2>().0 {
                last = last.wrapping_add(u16::from_be_bytes([c[0], c[1]]));
                c.copy_from_slice(&last.to_be_bytes());
            }
        }
        32 => {
            // All first bytes, then all second bytes, and so on.
            for i in 1..line.len() {
                line[i] = line[i].wrapping_add(line[i - 1]);
            }
            let planes = line.to_vec();
            for (i, c) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                (0..4).for_each(|b| c[b] = planes[b * w + i]);
            }
        }
        _ => {
            for i in 1..line.len() {
                line[i] = line[i].wrapping_add(line[i - 1]);
            }
        }
    }
}

fn to_bytes(raw: Vec<u8>, w: usize, depth: u16, color: bool) -> Vec<u8> {
    match depth {
        1 => raw
            .chunks(w.div_ceil(8).max(1))
            .flat_map(|row| (0..w).map(move |x| if row[x / 8] >> (7 - x % 8) & 1 == 1 { 0 } else { 255 }))
            .collect(),
        16 => raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| ((u16::from_be_bytes([c[0], c[1]]) as u32 * 255 + 32767) / 65535) as u8)
            .collect(),
        32 => raw
            .par_chunks_exact(4)
            .map(|c| {
                let v = f32::from_be_bytes([c[0], c[1], c[2], c[3]]);
                to_u8(if color { encode(v) } else { v })
            })
            .collect(),
        _ => raw,
    }
}

/// The flattened picture at the end of the file.
fn merged(r: &mut Reader, h: &Header, has_alpha: bool) -> Result<Image, PsdError> {
    let (w, ht) = (h.width as usize, h.height as usize);
    if (w * ht) as i64 > MAX_AREA {
        return Err(DataError("bad document size").into());
    }
    let method = r.u16().map_err(|_| PsdError::Empty)?;
    let want = (h.colors() + has_alpha as usize).min(h.channels);
    if want < h.colors() {
        return Err(PsdError::Empty);
    }
    let row = row_bytes(w, h.depth)?;
    let raw = match method {
        1 => {
            let sizes = row_sizes(r, ht * h.channels, h.large)?;
            unpack_rows(r, &sizes[..ht * want], row)?
        }
        0 => r.take(row * ht * want)?.to_vec(),
        m => decompress(r, m, w, ht * want, h)?,
    };
    let planes: Vec<Vec<u8>> =
        raw.chunks(row * ht).enumerate().map(|(i, p)| to_bytes(p.to_vec(), w, h.depth, i < h.colors())).collect();
    let alpha = has_alpha.then(|| planes.get(h.colors())).flatten();
    let px = assemble(&planes, alpha.map(|a| a.as_slice()), h);
    Ok(Image::from_pixels(IRect::from_size(h.width, h.height), &px))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render;

    // Both written with ag-psd: groups, masks, clipping, an adjustment layer,
    // effects, unicode names; the second one is a zip compressed `.psb`.
    const FILES: [&[u8]; 2] = [include_bytes!("../tests/data/layers.psd"), include_bytes!("../tests/data/layers.psb")];

    fn layer<'a>(p: &'a Import, name: &str) -> &'a Layer {
        p.layers.iter().find(|l| l.name == name).unwrap_or_else(|| panic!("no layer {name}"))
    }

    #[test]
    fn structure() {
        for data in FILES {
            let p = import(data).unwrap();
            assert_eq!((p.width, p.height), (64, 48));
            let tree: Vec<_> = p.layers.iter().rev().map(|l| (l.name.as_str(), l.depth, l.folder)).collect();
            assert_eq!(
                tree,
                [
                    ("Solid", 0, false),
                    ("Off mask", 0, false),
                    ("Glow", 0, false),
                    ("Folder", 0, true),
                    ("Inner", 1, true),
                    ("Deep", 2, false),
                    ("Hidden", 2, false),
                    ("Clipped", 1, false),
                    ("Masked", 1, false),
                    ("Línea “ü” 線", 0, false),
                    ("Background", 0, false),
                ]
            );
            let l = layer(&p, "Línea “ü” 線");
            assert_eq!((l.blend, l.tag), (BlendMode::Multiply, 4));
            assert!((l.opacity - 0.5).abs() < 0.01);
            assert_eq!(l.instances[0].image.content_bounds(), IRect::new(-8, 4, 16, 20));
            assert_eq!(l.resolve(500), Some(0), "stills are held for the whole shot");
            assert_eq!(layer(&p, "Folder").blend, BlendMode::PassThrough);
            assert!(!layer(&p, "Folder").open && layer(&p, "Inner").open);
            assert!(layer(&p, "Clipped").clip && !layer(&p, "Hidden").visible);
            assert!((layer(&p, "Glow").opacity - 0.25).abs() < 0.01, "fill opacity counts");
            assert!(layer(&p, "Off mask").locked && layer(&p, "Background").alpha_lock);
            assert_eq!(layer(&p, "Solid").instances[0].image.get(3, 3), [12, 34, 56, 255]);
        }
    }

    #[test]
    fn masks_become_paint() {
        for data in FILES {
            let p = import(data).unwrap();
            let m = &layer(&p, "Masked").instances[0].image;
            assert_eq!(m.get(22, 12), [0, 255, 0, 255]);
            assert_eq!(m.get(22, 25), [0; 4], "outside of its own mask");
            assert_eq!(m.get(33, 12), [0; 4], "outside of the folder's mask");
            let off = &layer(&p, "Off mask").instances[0].image;
            assert_eq!(off.get(41, 1), [7, 7, 7, 255], "a disabled mask does nothing");
            assert!(p.notes.iter().any(|n| n.contains("“Curves 1”")));
            assert!(p.notes.iter().any(|n| n.contains("effects") && n.contains("“Glow”")));
            assert!(p.notes.iter().any(|n| n.contains("Dissolve") && n.contains("“Deep”")));
        }
    }

    #[test]
    fn composites() {
        let p = import(FILES[0]).unwrap();
        let layers: Vec<_> = p.layers.into_iter().map(Arc::new).collect();
        let px = render::flatten(&render::steps(&layers, 0, &[], &|_| None), IRect::from_size(64, 48), None);
        // Green, magenta screened on top = white, then 20% of 12, 34, 56.
        let got = px[12 * 64 + 22];
        assert!(got.iter().zip([206, 211, 215, 255]).all(|(a, b)| a.abs_diff(b) <= 1), "{got:?}");
    }

    #[test]
    fn damaged_files_do_not_panic() {
        assert!(matches!(import(b""), Err(PsdError::NotPsd)));
        assert!(matches!(import(b"GIF89a"), Err(PsdError::NotPsd)));
        for data in FILES {
            for cut in (0..data.len()).step_by(7) {
                let _ = import(&data[..cut]);
            }
            let mut seed = 1u32;
            for _ in 0..600 {
                let mut d = data.to_vec();
                for _ in 0..3 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    // The first bytes hold the size; huge canvases are only slow.
                    let at = 26 + (seed >> 8) as usize % (d.len() - 26);
                    d[at] = (seed >> 3) as u8;
                }
                let _ = import(&d);
            }
        }
    }

    #[test]
    fn colour_spaces() {
        assert_eq!(lab(255, 128, 128), [255, 255, 255]);
        assert_eq!(lab(0, 128, 128), [0, 0, 0]);
        let red = lab(138, 209, 198); // sRGB red in D50 Lab: 54, 81, 70
        assert!(red[0] > 250 && red[1] < 12 && red[2] < 12, "{red:?}");
        assert_eq!(to_bytes(vec![0b1010_0000], 3, 1, true), [0, 255, 0]);
        let mut line = 1000u16.to_be_bytes().into_iter().chain(24u16.to_be_bytes()).collect::<Vec<_>>();
        undo_prediction(&mut line, 2, 16);
        assert_eq!(line[2..], 1024u16.to_be_bytes());
    }
}

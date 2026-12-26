//! Photoshop brush (`.abr`) import.
//!
//! Handles the old list format (versions 1 and 2) and the sectioned format
//! used since Photoshop 7 (versions 6, 7, 9 and 10): sampled tips (`samp`),
//! texture patterns (`patt`), full preset settings (`desc`) and folders
//! (`phry`). Presets map onto [`Brush`] with their dynamics, scattering,
//! texture, dual brush, colour dynamics and transfer settings intact.
//!
//! The parser never trusts sizes in the file. Whatever it cannot read is
//! skipped and reported in [`Import::skipped`] instead of failing the import.

use crate::brush::*;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum AbrError {
    #[error("this is not a Photoshop brush file")]
    NotAbr,
    #[error("Photoshop brush format version {0} is not supported")]
    Version(u16),
    #[error("the brush file contains no usable brushes")]
    Empty,
    #[error("{0}")]
    Data(&'static str),
}

type Res<T> = Result<T, AbrError>;
const EOF: AbrError = AbrError::Data("unexpected end of data");
/// Photoshop tops out at 5000 px.
const MAX_TIP: i64 = 10_000;

#[derive(Debug, Default)]
pub struct Import {
    pub brushes: Vec<Brush>,
    /// Human-readable notes about anything that could not be read.
    pub skipped: Vec<String>,
}

/// `group` names the brushes' library group, normally the file name.
pub fn import(data: &[u8], group: &str) -> Res<Import> {
    let mut r = Reader { d: data, at: 0 };
    let mut out = Import::default();
    match r.u16().map_err(|_| AbrError::NotAbr)? {
        v @ (1 | 2) => legacy(&mut r, v, group, &mut out)?,
        6 | 7 | 9 | 10 => sections(&mut r, group, &mut out)?,
        v @ 3..=20 => return Err(AbrError::Version(v)),
        _ => return Err(AbrError::NotAbr),
    }
    if out.brushes.is_empty() {
        return Err(AbrError::Empty);
    }
    Ok(out)
}

// ---------------------------------------------------------------- reading

struct Reader<'a> {
    d: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn left(&self) -> usize {
        self.d.len() - self.at
    }
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if n > self.left() {
            return Err(EOF);
        }
        self.at += n;
        Ok(&self.d[self.at - n..self.at])
    }
    /// A sub-reader over the next `n` bytes (or what is left of them).
    fn sub(&mut self, n: usize) -> Reader<'a> {
        let n = n.min(self.left());
        Reader { d: self.take(n).unwrap(), at: 0 }
    }
    fn arr<const N: usize>(&mut self) -> Res<[u8; N]> {
        Ok(self.take(N)?.try_into().unwrap())
    }
    fn u8(&mut self) -> Res<u8> {
        Ok(self.arr::<1>()?[0])
    }
    fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.arr()?))
    }
    fn i16(&mut self) -> Res<i16> {
        Ok(i16::from_be_bytes(self.arr()?))
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_be_bytes(self.arr()?))
    }
    fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_be_bytes(self.arr()?))
    }
    fn f64(&mut self) -> Res<f64> {
        Ok(f64::from_be_bytes(self.arr()?))
    }
    fn tag(&mut self) -> Res<[u8; 4]> {
        self.arr()
    }
    fn pascal(&mut self) -> Res<String> {
        let n = self.u8()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn unicode(&mut self) -> Res<String> {
        let n = self.u32()? as usize;
        let raw = self.take(n.checked_mul(2).ok_or(EOF)?)?;
        let units = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]));
        let s: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
        Ok(s.trim_end_matches('\0').to_string())
    }
    /// Descriptor key: explicit string, or a four-character code.
    fn key(&mut self) -> Res<String> {
        let n = match self.u32()? as usize {
            0 => 4,
            n => n,
        };
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

/// Top, left, bottom, right -> width, height.
fn size(r: &mut Reader) -> Res<(usize, usize)> {
    let (t, l, b, rt) = (r.i32()? as i64, r.i32()? as i64, r.i32()? as i64, r.i32()? as i64);
    let (w, h) = (rt - l, b - t);
    if w <= 0 || h <= 0 || w > MAX_TIP || h > MAX_TIP {
        return Err(AbrError::Data("bad bitmap size"));
    }
    Ok((w as usize, h as usize))
}

/// Decodes one channel to 8 bits. Compression 1 is PackBits by scanline.
fn channel(r: &mut Reader, w: usize, h: usize, depth: u16, rle: u8) -> Res<Vec<u8>> {
    let row = w * match depth {
        8 => 1,
        16 => 2,
        _ => return Err(AbrError::Data("unsupported bit depth")),
    };
    let mut raw;
    match rle {
        0 => raw = r.take(row * h)?.to_vec(),
        1 => {
            let sizes = (0..h).map(|_| r.u16()).collect::<Res<Vec<_>>>()?;
            raw = Vec::with_capacity((row * h).min(r.left().saturating_mul(64)));
            for n in sizes {
                let line = unpack_bits(r.take(n as usize)?, row);
                raw.extend_from_slice(&line);
            }
        }
        _ => return Err(AbrError::Data("unsupported compression")),
    }
    if depth == 8 {
        return Ok(raw);
    }
    // 16-bit data is nominally 0..=32768, but some writers use the full range.
    let v: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    let top = if v.iter().any(|v| *v > 32768) { 65535 } else { 32768 };
    Ok(v.iter().map(|v| ((*v as u32 * 255 + top / 2) / top) as u8).collect())
}

fn unpack_bits(src: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut i = 0;
    while i < src.len() && out.len() < len {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let end = (i + n as usize + 1).min(src.len());
            out.extend_from_slice(&src[i..end]);
            i = end;
        } else if n != -128 {
            let Some(v) = src.get(i) else { break };
            out.extend(std::iter::repeat_n(*v, 1 - n as isize as usize));
            i += 1;
        }
    }
    out.resize(len, 0);
    out
}

fn bitmap(r: &mut Reader) -> Res<TipBitmap> {
    let (w, h) = size(r)?;
    let (depth, rle) = (r.u16()?, r.u8()?);
    Ok(TipBitmap::new(w, h, channel(r, w, h, depth, rle)?))
}

// ---------------------------------------------------------- versions 1 and 2

fn legacy(r: &mut Reader, version: u16, group: &str, out: &mut Import) -> Res<()> {
    let count = r.u16()?;
    for i in 1..=count {
        let (Ok(kind), Ok(len)) = (r.u16(), r.u32()) else {
            break;
        };
        let mut b = r.sub(len as usize);
        match legacy_brush(&mut b, kind, version) {
            Ok((name, shape)) => {
                let name = if name.is_empty() { format!("{group} {i}") } else { name };
                out.brushes.push(finish(Brush::new(&name, group, shape)));
            }
            Err(e) => out.skipped.push(format!("Brush {i}: {e}")),
        }
    }
    Ok(())
}

fn legacy_brush(r: &mut Reader, kind: u16, version: u16) -> Res<(String, Shape)> {
    r.take(4)?; // misc
    let spacing = r.u16()? as f32 / 100.0;
    match kind {
        1 => {
            let (size, roundness, angle, hard) = (r.u16()?, r.u16()?, r.i16()?, r.u16()?);
            let mut s = Shape::round(size.max(1) as f32, hard as f32 / 100.0, step(spacing));
            s.roundness = (roundness as f32 / 100.0).clamp(0.01, 1.0);
            s.angle = angle as f32;
            Ok((String::new(), s))
        }
        2 => {
            let name = if version == 2 { r.unicode()? } else { String::new() };
            r.take(1 + 8)?; // anti-alias flag, 16-bit bounds
            let tip = bitmap(r)?;
            let size = tip.width().max(tip.height()) as f32;
            Ok((name, Shape::sampled(Arc::new(tip), size, step(spacing))))
        }
        _ => Err(AbrError::Data("unknown brush type")),
    }
}

/// "Spacing off" is stored as 0; Photoshop then spaces by speed.
fn step(spacing: f32) -> f32 {
    if spacing > 0.0 {
        spacing.clamp(0.01, 10.0)
    } else {
        0.1
    }
}

// ------------------------------------------------------------- version 6 up

fn sections(r: &mut Reader, group: &str, out: &mut Import) -> Res<()> {
    let minor = r.u16()?;
    if !(1..=2).contains(&minor) {
        return Err(AbrError::Data("unknown brush file sub-version"));
    }
    let mut tips: Vec<(String, Arc<TipBitmap>)> = Vec::new();
    let mut patterns: HashMap<String, Arc<Pattern>> = HashMap::new();
    let (mut presets, mut folders) = (None, None);

    while r.left() >= 12 {
        if &r.tag()? != b"8BIM" {
            break;
        }
        let kind = r.tag()?;
        let len = r.u32()? as usize;
        let mut s = r.sub(len);
        r.sub((4 - r.at % 4) % 4);
        match &kind {
            b"samp" => {
                while s.left() > 4 {
                    let len = s.u32()? as usize;
                    let mut b = s.sub(len.next_multiple_of(4));
                    let tip = b.pascal().and_then(|id| {
                        b.take(if minor == 1 { 10 } else { 264 })?;
                        Ok((id, Arc::new(bitmap(&mut b)?)))
                    });
                    match tip {
                        Ok(t) => tips.push(t),
                        Err(e) => out.skipped.push(format!("Brush tip {}: {e}", tips.len() + 1)),
                    }
                }
            }
            b"patt" => {
                while s.left() > 4 {
                    let len = s.u32()? as usize;
                    match pattern(&mut s.sub(len.next_multiple_of(4))) {
                        Ok(p) => {
                            patterns.insert(p.id.clone(), Arc::new(p));
                        }
                        Err(e) => out.skipped.push(format!("Texture pattern: {e}")),
                    }
                }
            }
            b"desc" => match section_descriptor(&mut s) {
                Ok(d) => presets = Some(d),
                Err(e) => out.skipped.push(format!("Brush settings: {e}")),
            },
            b"phry" => folders = section_descriptor(&mut s).ok(),
            _ => {}
        }
    }

    let by_id: HashMap<&str, &Arc<TipBitmap>> = tips.iter().map(|(id, t)| (id.as_str(), t)).collect();
    let folder = folders.map(|f| folder_names(&f, group)).unwrap_or_default();
    for (i, item) in presets.iter().flat_map(|p| p.list("Brsh")).enumerate() {
        let Value::Obj(d) = item else { continue };
        let name = d.text("Nm  ").filter(|n| !n.is_empty()).unwrap_or("Brush").to_string();
        let group = folder.get(i).map_or(group, |g| g.as_str());
        match preset(d, &name, group, &by_id, &patterns, &mut out.skipped) {
            Ok(b) => out.brushes.push(b),
            Err(e) => out.skipped.push(format!("“{name}”: {e}")),
        }
    }
    if out.brushes.is_empty() {
        // Settings missing or unreadable: the tips alone are still useful.
        for (i, (_, t)) in tips.iter().enumerate() {
            let size = t.width().max(t.height()) as f32;
            let shape = Shape::sampled(t.clone(), size, 0.25);
            out.brushes.push(finish(Brush::new(&format!("{group} {}", i + 1), group, shape)));
        }
    }
    Ok(())
}

fn pattern(r: &mut Reader) -> Res<Pattern> {
    if r.u32()? != 1 {
        return Err(AbrError::Data("unknown pattern version"));
    }
    let mode = r.u32()?;
    r.take(4)?; // size, repeated below
    let name = r.unicode()?;
    let id = r.pascal()?;
    let mut palette = None;
    if mode == 2 {
        palette = Some(r.take(768)?);
        if r.d.get(r.at..r.at + 4).is_some_and(|v| v != [0, 0, 0, 3]) {
            r.take(4)?;
        }
    }
    if r.u32()? != 3 {
        return Err(AbrError::Data("unknown pattern layout"));
    }
    r.u32()?; // length
    let (w, h) = size(r)?;
    let slots = r.u32()?.min(64) + 2;
    let colors = match mode {
        3 => 3,
        1 | 2 | 8 => 1,
        _ => return Err(AbrError::Data("unsupported pattern colour mode")),
    };
    let mut planes: Vec<Vec<u8>> = Vec::new();
    for _ in 0..slots {
        if planes.len() == colors || r.left() < 4 {
            break;
        }
        if r.u32()? == 0 {
            continue;
        }
        let len = r.u32()? as usize;
        if len == 0 {
            continue;
        }
        let mut c = r.sub(len);
        c.u32()?; // depth, repeated below
        let (cw, ch) = size(&mut c)?;
        if (cw, ch) != (w, h) {
            return Err(AbrError::Data("pattern channel size mismatch"));
        }
        let (depth, rle) = (c.u16()?, c.u8()?);
        planes.push(channel(&mut c, w, h, depth, rle)?);
    }
    let luma = |r: u8, g: u8, b: u8| ((r as u32 * 77 + g as u32 * 151 + b as u32 * 28) >> 8) as u8;
    let data = match (planes.as_slice(), palette) {
        ([g], None) => g.clone(),
        ([idx], Some(p)) => {
            idx.iter().map(|i| luma(p[*i as usize * 3], p[*i as usize * 3 + 1], p[*i as usize * 3 + 2])).collect()
        }
        ([r, g, b], _) => (0..w * h).map(|i| luma(r[i], g[i], b[i])).collect(),
        _ => return Err(AbrError::Data("pattern has no pixels")),
    };
    Ok(Pattern { id, name, w, h, data })
}

// ------------------------------------------------------------- descriptors

enum Value {
    Obj(Desc),
    List(Vec<Value>),
    Num(f64),
    Bool(bool),
    Text(String),
    Enum(String),
    Other,
}

struct Desc {
    class: String,
    items: Vec<(String, Value)>,
}

impl Desc {
    fn get(&self, key: &str) -> Option<&Value> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    fn num(&self, key: &str) -> Option<f32> {
        match self.get(key)? {
            Value::Num(v) if v.is_finite() => Some(*v as f32),
            _ => None,
        }
    }
    fn percent(&self, key: &str, default: f32) -> f32 {
        self.num(key).map_or(default, |v| v / 100.0)
    }
    fn flag(&self, key: &str) -> bool {
        matches!(self.get(key), Some(Value::Bool(true)))
    }
    fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
    fn choice(&self, key: &str) -> &str {
        match self.get(key) {
            Some(Value::Enum(t)) => t,
            _ => "",
        }
    }
    fn obj(&self, key: &str) -> Option<&Desc> {
        match self.get(key)? {
            Value::Obj(d) => Some(d),
            _ => None,
        }
    }
    fn list(&self, key: &str) -> &[Value] {
        match self.get(key) {
            Some(Value::List(l)) => l,
            _ => &[],
        }
    }
}

fn section_descriptor(r: &mut Reader) -> Res<Desc> {
    if r.u32()? != 16 {
        return Err(AbrError::Data("unknown descriptor version"));
    }
    descriptor(r, 0)
}

fn descriptor(r: &mut Reader, depth: u32) -> Res<Desc> {
    if depth > 32 {
        return Err(AbrError::Data("settings nested too deeply"));
    }
    r.unicode()?;
    let class = r.key()?;
    let count = r.u32()?;
    let mut items = Vec::new();
    for _ in 0..count {
        let key = r.key()?;
        let kind = r.tag()?;
        items.push((key, value(r, &kind, depth)?));
    }
    Ok(Desc { class, items })
}

fn value(r: &mut Reader, kind: &[u8; 4], depth: u32) -> Res<Value> {
    Ok(match kind {
        b"Objc" | b"GlbO" => Value::Obj(descriptor(r, depth + 1)?),
        b"VlLs" => {
            if depth > 32 {
                return Err(AbrError::Data("settings nested too deeply"));
            }
            let n = r.u32()?;
            let mut v = Vec::new();
            for _ in 0..n {
                let kind = r.tag()?;
                v.push(value(r, &kind, depth + 1)?);
            }
            Value::List(v)
        }
        b"doub" => Value::Num(r.f64()?),
        b"UntF" => {
            r.tag()?;
            Value::Num(r.f64()?)
        }
        b"UnFl" => {
            r.tag()?;
            Value::Num(f32::from_be_bytes(r.arr()?) as f64)
        }
        b"long" => Value::Num(r.i32()? as f64),
        b"comp" => Value::Num(i64::from_be_bytes(r.arr()?) as f64),
        b"bool" => Value::Bool(r.u8()? != 0),
        b"TEXT" => Value::Text(r.unicode()?),
        b"enum" => {
            r.key()?;
            Value::Enum(r.key()?)
        }
        b"type" | b"GlbC" => {
            r.unicode()?;
            r.key()?;
            Value::Other
        }
        b"tdta" | b"alis" | b"Pth " => {
            let n = r.u32()? as usize;
            r.take(n)?;
            Value::Other
        }
        _ => return Err(AbrError::Data("unknown setting type")),
    })
}

/// Folder path for each preset, in preset order.
fn folder_names(d: &Desc, group: &str) -> Vec<String> {
    let mut path: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for item in d.list("hierarchy") {
        let Value::Obj(o) = item else { continue };
        match o.class.as_str() {
            "Grup" => path.push(o.text("Nm  ").unwrap_or("Folder")),
            "groupEnd" => {
                path.pop();
            }
            "preset" => out.push(if path.is_empty() { group.to_string() } else { path.join(" / ") }),
            _ => {}
        }
    }
    out
}

fn dynamic(d: Option<&Desc>) -> Dynamic {
    let Some(d) = d else { return Dynamic::OFF };
    Dynamic {
        control: Control::ALL.get(d.num("bVTy").unwrap_or(0.0) as usize).copied().unwrap_or_default(),
        fade: d.num("fStp").unwrap_or(25.0).max(1.0) as u32,
        jitter: d.percent("jitter", 0.0).max(0.0),
        min: d.percent("Mnm ", 0.0).clamp(0.0, 1.0),
    }
}

/// Blend mode names appear as four-character codes or as long names.
fn mask_blend(name: &str) -> MaskBlend {
    match name {
        "Sbtr" | "blendSubtraction" => MaskBlend::Subtract,
        "Drkn" => MaskBlend::Darken,
        "Ovrl" => MaskBlend::Overlay,
        "CDdg" => MaskBlend::ColorDodge,
        "CBrn" => MaskBlend::ColorBurn,
        "linearBurn" => MaskBlend::LinearBurn,
        "hardMix" => MaskBlend::HardMix,
        "linearHeight" => MaskBlend::LinearHeight,
        "Hght" | "height" => MaskBlend::Height,
        _ => MaskBlend::Multiply,
    }
}

fn shape(d: &Desc, tips: &HashMap<&str, &Arc<TipBitmap>>) -> Res<(Shape, bool)> {
    let mut exact = true;
    let size = d.num("Dmtr").unwrap_or(10.0).clamp(0.5, 5000.0);
    let tip = match d.class.as_str() {
        "sampledBrush" => {
            let id = d.text("sampledData").unwrap_or_default();
            Tip::Sampled((*tips.get(id).ok_or(AbrError::Data("its brush tip is missing from the file"))?).clone())
        }
        "computedBrush" => Tip::Round { hardness: d.percent("Hrdn", 1.0).clamp(0.0, 1.0) },
        // Simulated bristle and erodible tips: use a round stand-in.
        "dBrush" | "dTips" => {
            exact = false;
            Tip::Round { hardness: d.percent("dtipsHardness", 0.8).clamp(0.0, 1.0) }
        }
        _ => return Err(AbrError::Data("unknown tip type")),
    };
    let spacing_on = d.get("Intr").is_none() || d.flag("Intr");
    let s = Shape {
        tip,
        size,
        angle: d.num("Angl").unwrap_or(0.0),
        roundness: d.percent("Rndn", 1.0).clamp(0.01, 1.0),
        spacing: step(if spacing_on { d.percent("Spcn", 0.25) } else { 0.0 }),
        flip_x: d.flag("flipX"),
        flip_y: d.flag("flipY"),
    };
    Ok((s, exact))
}

fn scatter(d: &Desc) -> Option<Scatter> {
    d.flag("useScatter").then(|| Scatter {
        amount: dynamic(d.obj("scatterDynamics")),
        both_axes: d.flag("bothAxes"),
        count: d.num("Cnt ").unwrap_or(1.0).clamp(1.0, 16.0) as u32,
        count_dynamics: dynamic(d.obj("countDynamics")),
    })
}

fn preset(
    d: &Desc,
    name: &str,
    group: &str,
    tips: &HashMap<&str, &Arc<TipBitmap>>,
    patterns: &HashMap<String, Arc<Pattern>>,
    notes: &mut Vec<String>,
) -> Res<Brush> {
    let (tip, exact) = shape(d.obj("Brsh").ok_or(AbrError::Data("it has no tip"))?, tips)?;
    if !exact {
        notes.push(format!("“{name}”: simulated bristle/erodible tip replaced by a round one"));
    }
    let mut b = Brush::new(name, group, tip);

    if d.flag("useTipDynamics") {
        let mut size = dynamic(d.obj("szVr"));
        size.min = d.percent("minimumDiameter", size.min).clamp(0.0, 1.0);
        let mut roundness = dynamic(d.obj("roundnessDynamics"));
        roundness.min = d.percent("minimumRoundness", 0.25).clamp(0.01, 1.0);
        b.dynamics = ShapeDynamics {
            size,
            angle: dynamic(d.obj("angleDynamics")),
            roundness,
            flip_x: d.flag("flipX"),
            flip_y: d.flag("flipY"),
        };
    }
    b.scatter = scatter(d);

    if d.flag("useTexture") {
        let id = d.obj("Txtr").and_then(|t| t.text("Idnt")).unwrap_or_default();
        match patterns.get(id) {
            Some(p) => {
                let mut depth_dynamics = dynamic(d.obj("textureDepthDynamics"));
                depth_dynamics.min = d.percent("minimumDepth", 0.0).clamp(0.0, 1.0);
                b.texture = Some(Texture {
                    pattern: p.clone(),
                    scale: d.percent("textureScale", 1.0).clamp(0.01, 10.0),
                    invert: d.flag("InvT"),
                    brightness: d.num("textureBrightness").unwrap_or(0.0).clamp(-150.0, 150.0),
                    contrast: d.num("textureContrast").unwrap_or(0.0).clamp(-50.0, 100.0),
                    mode: mask_blend(d.choice("textureBlendMode")),
                    depth: d.percent("textureDepth", 1.0).clamp(0.0, 1.0),
                    depth_dynamics,
                    each_tip: d.flag("TxtC"),
                });
            }
            None => notes.push(format!("“{name}”: texture pattern is not in the file")),
        }
    }

    if let Some(dual) = d.obj("dualBrush").filter(|x| x.flag("useDualBrush")) {
        match dual.obj("Brsh").ok_or(AbrError::Data("no tip")).and_then(|s| shape(s, tips)) {
            Ok((mut s, _)) => {
                s.spacing = step(dual.percent("Spcn", s.spacing));
                b.dual = Some(DualBrush { shape: s, scatter: scatter(dual), mode: mask_blend(dual.choice("BlnM")) });
            }
            Err(e) => notes.push(format!("“{name}”: dual brush: {e}")),
        }
    }

    if d.flag("useColorDynamics") {
        b.color = Some(ColorDynamics {
            fg_bg: dynamic(d.obj("clVr")),
            hue: d.percent("H   ", 0.0).clamp(0.0, 1.0),
            saturation: d.percent("Strt", 0.0).clamp(0.0, 1.0),
            brightness: d.percent("Brgh", 0.0).clamp(0.0, 1.0),
            purity: d.percent("purity", 0.0).clamp(-1.0, 1.0),
            per_tip: d.get("colorDynamicsPerTip").is_none() || d.flag("colorDynamicsPerTip"),
        });
    }
    if d.flag("usePaintDynamics") {
        b.flow_dynamics = dynamic(d.obj("prVr"));
        b.opacity_dynamics = dynamic(d.obj("opVr"));
    }
    b.noise = d.flag("Nose");
    b.wet_edges = d.flag("Wtdg");
    b.airbrush = d.flag("Rpt ");

    if let Some(t) = d.obj("toolOptions") {
        b.opacity = t.percent("Opct", 1.0).clamp(0.01, 1.0);
        b.flow = t.percent("flow", 1.0).clamp(0.01, 1.0);
        if t.flag("smoothing") {
            // Stored as 0..=255.
            b.smoothing = (t.num("smoothingValue").unwrap_or(25.0) / 255.0).clamp(0.0, 1.0);
        }
        for (key, slot) in [("szVr", 0), ("opVr", 1)] {
            // The "always use pressure" buttons of the options bar.
            let on = t.flag(["usePressureOverridesSize", "usePressureOverridesOpacity"][slot]);
            let dynm = if on {
                Dynamic::pressure(dynamic(t.obj(key)).min)
            } else {
                continue;
            };
            *[&mut b.dynamics.size, &mut b.opacity_dynamics][slot] = dynm;
        }
    }
    Ok(finish(b))
}

/// Hard round brushes keep a clean anti-aliased edge by not accumulating.
fn finish(mut b: Brush) -> Brush {
    let hard = matches!(b.shape.tip, Tip::Round { hardness } if hardness >= 0.95);
    if hard && b.flow >= 1.0 && b.flow_dynamics == Dynamic::OFF && b.scatter.is_none() {
        b.buildup = Buildup::Max;
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal big-endian writer for building test files.
    #[derive(Default)]
    struct W(Vec<u8>);
    impl W {
        fn b(&mut self, v: &[u8]) -> &mut Self {
            self.0.extend_from_slice(v);
            self
        }
        fn u16(&mut self, v: u16) -> &mut Self {
            self.b(&v.to_be_bytes())
        }
        fn u32(&mut self, v: u32) -> &mut Self {
            self.b(&v.to_be_bytes())
        }
        fn uni(&mut self, s: &str) -> &mut Self {
            let v: Vec<u16> = s.encode_utf16().chain([0]).collect();
            self.u32(v.len() as u32);
            v.iter().for_each(|c| {
                self.u16(*c);
            });
            self
        }
        fn key(&mut self, k: &str) -> &mut Self {
            if k.len() == 4 { self.u32(0) } else { self.u32(k.len() as u32) }.b(k.as_bytes())
        }
        fn head(&mut self, class: &str, n: u32) -> &mut Self {
            self.uni("").key(class).u32(n)
        }
        fn unit(&mut self, k: &str, unit: &[u8; 4], v: f64) -> &mut Self {
            self.key(k).b(b"UntF").b(unit).b(&v.to_be_bytes())
        }
        fn flag(&mut self, k: &str, v: bool) -> &mut Self {
            self.key(k).b(b"bool").b(&[v as u8])
        }
        fn text(&mut self, k: &str, v: &str) -> &mut Self {
            self.key(k).b(b"TEXT").uni(v)
        }
        fn section(&mut self, kind: &[u8; 4], body: &W) -> &mut Self {
            self.b(b"8BIM").b(kind).u32(body.0.len() as u32).b(&body.0);
            while !self.0.len().is_multiple_of(4) {
                self.0.push(0);
            }
            self
        }
    }

    fn bitmap_block(w: &mut W, bw: u32, bh: u32, px: &[u8]) {
        w.u32(0).u32(0).u32(bh).u32(bw).u16(8).b(&[1]);
        for _ in 0..bh {
            w.u16(1 + bw as u16);
        }
        for row in px.chunks(bw as usize) {
            w.b(&[bw as u8 - 1]).b(row);
        }
    }

    fn sample_v6() -> Vec<u8> {
        const ID: &str = "$0a1b2c3d-0000-0000-0000-00000000abcd";
        let mut samp = W::default();
        let mut one = W::default();
        one.b(&[ID.len() as u8]).b(ID.as_bytes()).b(&[0; 264]);
        bitmap_block(&mut one, 4, 2, &[255, 0, 0, 255, 10, 20, 30, 40]);
        samp.u32(one.0.len() as u32).b(&one.0);
        while !samp.0.len().is_multiple_of(4) {
            samp.0.push(0);
        }

        let mut desc = W::default();
        desc.u32(16).head("null", 1).key("Brsh").b(b"VlLs").u32(1).b(b"Objc");
        desc.head("brushPreset", 8);
        desc.text("Nm  ", "Ünï Brush");
        desc.key("Brsh").b(b"Objc").head("sampledBrush", 6);
        desc.unit("Dmtr", b"#Pxl", 33.0).unit("Angl", b"#Ang", 45.0).unit("Rndn", b"#Prc", 50.0);
        desc.unit("Spcn", b"#Prc", 12.0).flag("Intr", true).text("sampledData", ID);
        desc.flag("useTipDynamics", true).unit("minimumDiameter", b"#Prc", 20.0);
        desc.key("szVr").b(b"Objc").head("brVr", 3);
        desc.key("bVTy").b(b"long").u32(2).unit("jitter", b"#Prc", 10.0).unit("Mnm ", b"#Prc", 0.0);
        desc.flag("useScatter", true).flag("Wtdg", true);
        desc.key("toolOptions").b(b"Objc").head("PbTl", 2);
        desc.key("Opct").b(b"long").u32(80).key("flow").b(b"long").u32(35);

        let mut f = W::default();
        f.u16(6).u16(2).section(b"samp", &samp).section(b"desc", &desc);
        f.0
    }

    #[test]
    fn modern_file_with_settings() {
        let out = import(&sample_v6(), "Pack").unwrap();
        assert!(out.skipped.is_empty(), "{:?}", out.skipped);
        let b = &out.brushes[0];
        assert_eq!((b.name.as_str(), b.group.as_str()), ("Ünï Brush", "Pack"));
        assert_eq!((b.shape.size, b.shape.angle, b.shape.roundness), (33.0, 45.0, 0.5));
        assert!((b.shape.spacing - 0.12).abs() < 1e-6);
        assert_eq!(b.dynamics.size.control, Control::Pressure);
        assert!((b.dynamics.size.min - 0.2).abs() < 1e-6 && (b.dynamics.size.jitter - 0.1).abs() < 1e-6);
        assert!((b.opacity - 0.8).abs() < 1e-6 && (b.flow - 0.35).abs() < 1e-6);
        assert!(b.wet_edges && b.scatter.is_some());
        let Tip::Sampled(t) = &b.shape.tip else { panic!("not sampled") };
        assert_eq!((t.width(), t.height(), t.data()), (4, 2, &[255, 0, 0, 255, 10, 20, 30, 40][..]));
    }

    #[test]
    fn legacy_file() {
        let mut computed = W::default();
        computed.u32(0).u16(25).u16(19).u16(60).u16((-30i16) as u16).u16(100);
        let mut sampled = W::default();
        sampled.u32(0).u16(30).uni("Old").b(&[1]).b(&[0; 8]);
        bitmap_block(&mut sampled, 3, 3, &[9; 9]);
        let mut f = W::default();
        f.u16(2).u16(3);
        f.u16(1).u32(computed.0.len() as u32).b(&computed.0);
        f.u16(7).u32(4).b(&[0; 4]);
        f.u16(2).u32(sampled.0.len() as u32).b(&sampled.0);
        let out = import(&f.0, "Old set").unwrap();
        assert_eq!((out.brushes.len(), out.skipped.len()), (2, 1));
        let (a, b) = (&out.brushes[0], &out.brushes[1]);
        assert_eq!((a.shape.size, a.shape.angle, a.name.as_str()), (19.0, -30.0, "Old set 1"));
        assert_eq!((b.shape.size, b.name.as_str()), (3.0, "Old"));
    }

    #[test]
    fn garbage_is_an_error_and_never_a_panic() {
        assert!(matches!(import(b"", "x"), Err(AbrError::NotAbr)));
        assert!(matches!(import(b"\x89PNG....", "x"), Err(AbrError::NotAbr)));
        assert!(matches!(import(&[0, 6, 0, 1], "x"), Err(AbrError::Empty)));
        let good = sample_v6();
        for i in 0..good.len() {
            let _ = import(&good[..i], "x");
            for v in [0x00, 0x7F, 0xFF] {
                let mut bad = good.clone();
                bad[i] = v;
                let _ = import(&bad, "x");
            }
        }
    }

    #[test]
    fn packbits() {
        assert_eq!(unpack_bits(&[2, 1, 2, 3, 0xFE, 9, 0x80, 0, 7], 7), [1, 2, 3, 9, 9, 9, 7]);
        assert_eq!(unpack_bits(&[0x81], 3), [0, 0, 0]);
    }
}

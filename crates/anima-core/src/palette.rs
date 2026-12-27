//! Palettes: colours that belong together, with names if they need any. They
//! can be exchanged with Procreate, Photoshop and others, and be taken from a
//! picture.

use crate::adobe::{DataError, Reader, Res};
use crate::color::{hsv_to_rgb, rgb_to_hsv, to_u8};
use crate::image::Px;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Swatch {
    pub rgb: [u8; 3],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

impl Swatch {
    pub fn new(rgb: [u8; 3]) -> Swatch {
        Swatch { rgb, name: String::new() }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Palette {
    pub name: String,
    #[serde(default)]
    pub colors: Vec<Swatch>,
}

/// More than this nobody finds anything in.
pub const MOST: usize = 1024;

/// Endings of the files that can be read.
pub const READS: [&str; 6] = ["swatches", "ase", "aco", "act", "gpl", "hex"];
/// And of those that can be written.
pub const WRITES: [&str; 3] = ["swatches", "ase", "gpl"];

const EMPTY: DataError = DataError("there are no colours in it");

impl Palette {
    pub fn new(name: impl Into<String>, colors: &[u32]) -> Palette {
        let rgb = |c: &u32| [(c >> 16) as u8, (c >> 8) as u8, *c as u8];
        Palette { name: name.into(), colors: colors.iter().map(|c| Swatch::new(rgb(c))).collect() }
    }

    /// Reads a file, going by its ending. `name` is for those that have none.
    pub fn read(data: &[u8], extension: &str, name: &str) -> Res<Palette> {
        let mut out = match extension.to_ascii_lowercase().as_str() {
            "swatches" => procreate(data)?,
            "ase" => exchange(data)?,
            "aco" => photoshop(data)?,
            "act" => table(data)?,
            "gpl" => gimp(data)?,
            "hex" | "txt" => codes(data)?,
            _ => return Err(DataError("this is not a palette")),
        };
        out.colors.truncate(MOST);
        if out.name.trim().is_empty() {
            out.name = name.into();
        }
        if out.colors.is_empty() {
            return Err(EMPTY);
        }
        Ok(out)
    }

    /// Writes a file of one of the kinds in [`WRITES`].
    pub fn write(&self, extension: &str) -> Vec<u8> {
        match extension {
            "swatches" => self.to_procreate(),
            "ase" => self.to_exchange(),
            _ => self.to_gimp(),
        }
    }

    /// The colours of a picture. A flat one gives exactly those it has, others
    /// about `most` that stand for all.
    pub fn of_picture(name: &str, px: &[Px], most: usize) -> Palette {
        let mut count: HashMap<[u8; 3], usize> = HashMap::new();
        let step = (px.len() / 400_000).max(1);
        // Soft edges are mixtures and not colours of their own.
        for p in px.iter().step_by(step).filter(|p| p[3] == 255) {
            *count.entry([p[0], p[1], p[2]]).or_default() += 1;
        }
        let all: usize = count.values().sum();
        let mut list: Vec<([u8; 3], usize)> = count.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let flat: Vec<_> = list.iter().take_while(|c| c.1 * 700 > all).copied().collect();
        let covered: usize = flat.iter().map(|c| c.1).sum();
        let mut colors = if flat.len() <= most && covered * 10 > all * 8 {
            flat.into_iter().map(|c| c.0).collect()
        } else {
            groups(&list, most)
        };
        // Greys first, then around the circle, from dark to light.
        let order = |c: &[u8; 3]| {
            let [h, s, v] = rgb_to_hsv(c.map(|c| c as f32 / 255.0));
            let hue = if s < 0.12 || v < 0.08 { 0 } else { 1 + (h * 12.0) as i32 % 12 };
            (hue, (v * 1000.0) as i32)
        };
        colors.sort_by_key(order);
        Palette { name: name.into(), colors: colors.into_iter().map(Swatch::new).collect() }
    }

    fn to_gimp(&self) -> Vec<u8> {
        let one_line = |t: &str| t.replace(['\n', '\r'], " ");
        let mut out = format!("GIMP Palette\nName: {}\nColumns: 8\n#\n", one_line(&self.name));
        for c in &self.colors {
            let [r, g, b] = c.rgb;
            let name = if c.name.is_empty() { format!("{r:02X}{g:02X}{b:02X}") } else { one_line(&c.name) };
            out += &format!("{r:3} {g:3} {b:3}\t{name}\n");
        }
        out.into_bytes()
    }

    fn to_exchange(&self) -> Vec<u8> {
        let text = |t: &str| {
            let units: Vec<u16> = t.encode_utf16().take(500).chain([0]).collect();
            let mut out = (units.len() as u16).to_be_bytes().to_vec();
            units.iter().for_each(|u| out.extend(u.to_be_bytes()));
            out
        };
        let block = |kind: u16, body: &[u8]| {
            [&kind.to_be_bytes()[..], &(body.len() as u32).to_be_bytes(), body].concat()
        };
        let mut out = b"ASEF\0\x01\0\0".to_vec();
        out.extend((self.colors.len() as u32 + 2).to_be_bytes());
        out.extend(block(0xC001, &text(&self.name)));
        for c in &self.colors {
            let mut body = text(&c.name);
            body.extend(b"RGB ");
            c.rgb.iter().for_each(|v| body.extend((*v as f32 / 255.0).to_be_bytes()));
            body.extend([0, 2]);
            out.extend(block(1, &body));
        }
        out.extend(block(0xC002, &[]));
        out
    }

    /// Procreate has 30 places in each.
    fn to_procreate(&self) -> Vec<u8> {
        let one = |c: &Swatch| {
            let [h, s, v] = rgb_to_hsv(c.rgb.map(|c| c as f32 / 255.0));
            serde_json::json!({"hue": h, "saturation": s, "brightness": v, "alpha": 1, "colorSpace": 0})
        };
        let parts = self.colors.chunks(30).enumerate();
        let list: Vec<_> = parts
            .map(|(i, part)| {
                let name = if i == 0 { self.name.clone() } else { format!("{} {}", self.name, i + 1) };
                serde_json::json!({"name": name, "swatches": part.iter().map(one).collect::<Vec<_>>()})
            })
            .collect();
        zip("Swatches.json", &serde_json::to_vec(&list).unwrap_or_default())
    }
}

/// Groups of similar colours, each with the one that stands for it.
fn groups(list: &[([u8; 3], usize)], most: usize) -> Vec<[u8; 3]> {
    // Those that are nearly the same count together. That makes few enough.
    let mut near: HashMap<[u8; 3], ([f64; 3], f64)> = HashMap::new();
    for (c, n) in list {
        let e = near.entry(c.map(|c| c >> 3)).or_default();
        (0..3).for_each(|i| e.0[i] += c[i] as f64 * *n as f64);
        e.1 += *n as f64;
    }
    let mut points: Vec<([f64; 3], f64)> = near.into_values().map(|(s, n)| (s.map(|v| v / n), n)).collect();
    points.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0[0].total_cmp(&b.0[0])).then(a.0[1].total_cmp(&b.0[1])));
    let dist = |a: &[f64; 3], b: &[f64; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>();
    let Some(first) = points.first() else { return Vec::new() };
    let mut middles = vec![first.0];
    // Each new one is where most is missing: far from all others, and not rare.
    while middles.len() < most.min(points.len()) {
        let miss = |p: &([f64; 3], f64)| {
            middles.iter().map(|m| dist(m, &p.0)).fold(f64::MAX, f64::min) * p.1.powf(0.4)
        };
        let Some(next) = points.iter().max_by(|a, b| miss(a).total_cmp(&miss(b))) else { break };
        if middles.iter().any(|m| dist(m, &next.0) < 60.0) {
            break;
        }
        middles.push(next.0);
    }
    for _ in 0..12 {
        let mut sums = vec![([0.0; 3], 0.0); middles.len()];
        for (p, n) in &points {
            let k = (0..middles.len()).min_by(|a, b| dist(&middles[*a], p).total_cmp(&dist(&middles[*b], p)));
            let s = &mut sums[k.unwrap_or(0)];
            (0..3).for_each(|i| s.0[i] += p[i] * n);
            s.1 += n;
        }
        for (m, (s, n)) in middles.iter_mut().zip(sums) {
            if n > 0.0 {
                *m = s.map(|v| v / n);
            }
        }
    }
    middles.into_iter().map(|m| m.map(|v| v.round().clamp(0.0, 255.0) as u8)).collect()
}

fn rgb(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| to_u8(if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }))
}

fn from_cmyk([c, m, y, k]: [f32; 4]) -> [u8; 3] {
    rgb([c, m, y].map(|v| (1.0 - v) * (1.0 - k)))
}

fn from_lab([l, a, b]: [f32; 3]) -> [u8; 3] {
    let y = (l + 16.0) / 116.0;
    let un = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (t - 4.0 / 29.0) * 0.128_418_55 };
    // The usual white of printing, brought to that of screens.
    let (x, y, z) = (0.9642 * un(y + a / 500.0), un(y), 0.8249 * un(y - b / 200.0));
    let lin = [
        3.1339 * x - 1.6169 * y - 0.4906 * z,
        -0.9788 * x + 1.9161 * y + 0.0335 * z,
        0.0719 * x - 0.2290 * y + 1.4052 * z,
    ];
    rgb(lin.map(|v| if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.max(0.0).powf(1.0 / 2.4) - 0.055 }))
}

/// Adobe Swatch Exchange.
fn exchange(data: &[u8]) -> Res<Palette> {
    let mut r = Reader::new(data);
    if r.tag()? != *b"ASEF" {
        return Err(DataError("this is not a swatch file"));
    }
    r.take(8)?;
    let mut out = Palette::default();
    let name = |r: &mut Reader| -> Res<String> {
        let n = r.u16()? as usize;
        let units: Vec<u16> = r.take(n * 2)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        Ok(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
    };
    while r.left() >= 6 {
        let (kind, len) = (r.u16()?, r.u32()? as usize);
        let mut b = r.sub(len);
        match kind {
            0xC001 if out.name.is_empty() => out.name = name(&mut b)?,
            1 => {
                let name = name(&mut b)?;
                let model = b.tag()?;
                let mut f = || -> Res<f32> { Ok(f32::from_be_bytes(b.arr()?)) };
                let rgb = match &model {
                    b"RGB " => rgb([f()?, f()?, f()?]),
                    b"CMYK" => from_cmyk([f()?, f()?, f()?, f()?]),
                    b"LAB " => from_lab([f()? * 100.0, f()?, f()?]),
                    b"Gray" => rgb([f()?; 3]),
                    _ => continue,
                };
                out.colors.push(Swatch { rgb, name });
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Photoshop's own swatches.
fn photoshop(data: &[u8]) -> Res<Palette> {
    let mut r = Reader::new(data);
    let mut out = Vec::new();
    while r.left() >= 4 {
        let (version, count) = (r.u16()?, r.u16()?);
        if !(1..=2).contains(&version) {
            break;
        }
        let mut list = Vec::new();
        for _ in 0..count {
            let space = r.u16()?;
            let v = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
            let part = v.map(|v| v as f32 / 65535.0);
            let name = if version == 2 { r.unicode()? } else { String::new() };
            let rgb = match space {
                0 => rgb([part[0], part[1], part[2]]),
                1 => rgb(hsv_to_rgb([part[0], part[1], part[2]])),
                2 => from_cmyk(part.map(|v| 1.0 - v)),
                7 => from_lab([v[0] as f32 / 100.0, v[1] as i16 as f32 / 100.0, v[2] as i16 as f32 / 100.0]),
                8 => rgb([1.0 - v[0] as f32 / 10000.0; 3]),
                _ => continue,
            };
            list.push(Swatch { rgb, name });
        }
        // The second part has the same colours again, with names.
        out = list;
    }
    Ok(Palette { name: String::new(), colors: out })
}

/// A colour table: three bytes for each.
fn table(data: &[u8]) -> Res<Palette> {
    if data.len() < 768 {
        return Err(crate::adobe::EOF);
    }
    let count = match data.get(768..770) {
        Some(n) => u16::from_be_bytes([n[0], n[1]]).clamp(1, 256) as usize,
        None => 256,
    };
    let colors = data[..count * 3].chunks_exact(3).map(|c| Swatch::new([c[0], c[1], c[2]])).collect();
    Ok(Palette { name: String::new(), colors })
}

fn gimp(data: &[u8]) -> Res<Palette> {
    let text = String::from_utf8_lossy(data);
    if !text.trim_start_matches('\u{FEFF}').starts_with("GIMP Palette") {
        return Err(DataError("this is not a GIMP palette"));
    }
    let mut out = Palette::default();
    for line in text.lines().skip(1) {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("Name:") {
            out.name = name.trim().to_owned();
        }
        let mut parts = line.split_whitespace();
        let mut number = || parts.next().and_then(|p| p.parse::<u8>().ok());
        let (Some(r), Some(g), Some(b)) = (number(), number(), number()) else { continue };
        let name = parts.collect::<Vec<_>>().join(" ");
        // Some programs put the number of the colour there.
        let code = name.trim_start_matches('#').eq_ignore_ascii_case(&format!("{r:02x}{g:02x}{b:02x}"));
        out.colors.push(Swatch { rgb: [r, g, b], name: if code || name == "Untitled" { String::new() } else { name } });
    }
    Ok(out)
}

/// One code like `ff8800` in each line.
fn codes(data: &[u8]) -> Res<Palette> {
    let text = String::from_utf8_lossy(data);
    let one = |w: &str| {
        let w = w.trim_start_matches('#');
        // Eight digits begin with how opaque it is.
        let w = if w.len() == 8 && w.is_ascii() { &w[2..] } else { w };
        let v = u32::from_str_radix(w, 16).ok().filter(|_| w.len() == 6)?;
        Some(Swatch::new([(v >> 16) as u8, (v >> 8) as u8, v as u8]))
    };
    let lines = text.lines().filter(|l| !l.trim_start().starts_with(';'));
    let colors = lines.flat_map(|l| l.split([' ', ',', '\t'])).filter_map(|w| one(w.trim())).collect();
    Ok(Palette { name: String::new(), colors })
}

/// Procreate: a zip file with a list in it.
fn procreate(data: &[u8]) -> Res<Palette> {
    const WRONG: DataError = DataError("this is not a Procreate palette");
    let json = unzip(data, "Swatches.json")?;
    let v: serde_json::Value = serde_json::from_slice(&json).map_err(|_| WRONG)?;
    let list = match &v {
        serde_json::Value::Array(a) => a.iter().collect(),
        one => vec![one],
    };
    let mut out = Palette::default();
    for p in list {
        if out.name.is_empty() {
            out.name = p["name"].as_str().unwrap_or_default().to_owned();
        }
        for s in p["swatches"].as_array().ok_or(WRONG)? {
            let n = |k: &str| s[k].as_f64().map(|v| v as f32);
            if let (Some(h), Some(sat), Some(v)) = (n("hue"), n("saturation"), n("brightness")) {
                out.colors.push(Swatch::new(rgb(hsv_to_rgb([h, sat, v]))));
            }
        }
    }
    Ok(out)
}

/// One file out of a zip file.
fn unzip(data: &[u8], name: &str) -> Res<Vec<u8>> {
    /// Nobody has that many colours.
    const LIMIT: u64 = 16 << 20;
    let bad = DataError("the zip file is damaged");
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or(bad);
    let u32_at =
        |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or(bad);
    let end = data.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or(DataError("this is not a zip file"))?;
    let mut at = u32_at(end + 16)?;
    for _ in 0..u16_at(end + 10)? {
        if data.get(at..at + 4) != Some(b"PK\x01\x02") {
            return Err(bad);
        }
        let (method, packed, local) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 42)?);
        let long = u16_at(at + 28)?;
        let own = data.get(at + 46..at + 46 + long).ok_or(bad)?;
        if own.ends_with(name.as_bytes()) {
            let from = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
            let body = data.get(from..from.saturating_add(packed)).ok_or(bad)?;
            if method == 0 {
                return Ok(body.to_vec());
            }
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(body).take(LIMIT).read_to_end(&mut out).map_err(|_| bad)?;
            return Ok(out);
        }
        at += 46 + long + u16_at(at + 30)? + u16_at(at + 32)?;
    }
    Err(DataError("there is no palette in the zip file"))
}

/// A zip file with one file in it.
fn zip(name: &str, body: &[u8]) -> Vec<u8> {
    let mut crc = flate2::Crc::new();
    crc.update(body);
    let (sum, len, long) = (crc.sum().to_le_bytes(), (body.len() as u32).to_le_bytes(), name.len() as u16);
    // Version, flags, not packed, no time.
    let about = [&[20u8, 0, 0, 0, 0, 0, 0, 0, 0x21, 0][..], &sum, &len, &len, &long.to_le_bytes(), &[0, 0]].concat();
    let mut out = [b"PK\x03\x04", &about[..], name.as_bytes(), body].concat();
    let start = out.len() as u32;
    out.extend([b"PK\x01\x02\x14\0", &about[..], &[0; 14], name.as_bytes()].concat());
    let size = out.len() as u32 - start;
    out.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    out.extend([&size.to_le_bytes()[..], &start.to_le_bytes(), &[0, 0]].concat());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Palette {
        let mut p = Palette::new("Haut & Haar", &[0xFF8800, 0x102030, 0xFFFFFF, 0x000000, 0x7FC97F]);
        p.colors[1].name = "Night – blue".into();
        p
    }

    #[test]
    fn what_is_written_can_be_read() {
        let p = some();
        for ext in WRITES {
            let q = Palette::read(&p.write(ext), ext, "other").unwrap();
            assert_eq!(q.name, p.name, "{ext}");
            for (a, b) in p.colors.iter().zip(&q.colors) {
                assert!(a.rgb.iter().zip(b.rgb).all(|(a, b)| a.abs_diff(b) <= 1), "{ext}: {a:?} {b:?}");
            }
            assert_eq!(q.colors.len(), p.colors.len());
            if ext != "swatches" {
                assert_eq!(q, p, "{ext} keeps names as well");
            }
        }
    }

    #[test]
    fn long_palettes_become_several_in_procreate() {
        let p = Palette::new("Big", &(0..70).map(|i| i * 0x020101).collect::<Vec<_>>());
        assert_eq!(Palette::read(&p.write("swatches"), "swatches", "").unwrap().colors.len(), 70);
    }

    #[test]
    fn procreate_leaves_places_empty() {
        let json = br#"[{"name":"P","swatches":[null,{"hue":0,"saturation":1,"brightness":1,"alpha":1,"colorSpace":0},null]}]"#;
        let p = Palette::read(&zip("Swatches.json", json), "swatches", "").unwrap();
        assert_eq!((p.name.as_str(), p.colors), ("P", vec![Swatch::new([255, 0, 0])]));
        // Packed, as Procreate does it.
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
        std::io::Write::write_all(&mut z, json).unwrap();
        let mut packed = zip("Swatches.json", &z.finish().unwrap());
        let central = packed.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        (packed[8], packed[central + 10]) = (8, 8);
        assert_eq!(Palette::read(&packed, "swatches", "").unwrap().colors.len(), 1);
    }

    #[test]
    fn photoshop_swatches() {
        let mut d = vec![0, 1, 0, 2];
        d.extend([0, 0, 0xFF, 0xFF, 0x80, 0x80, 0, 0, 0, 0]);
        d.extend([0, 8, 0x27, 0x10, 0, 0, 0, 0, 0, 0]);
        let p = Palette::read(&d, "aco", "Mine").unwrap();
        assert_eq!((p.name.as_str(), p.colors[0].rgb, p.colors[1].rgb), ("Mine", [255, 128, 0], [0, 0, 0]));
        // Version 2 comes after that and has names.
        d.extend([0, 2, 0, 1, 0, 1, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 2, 0, b'R', 0, 0]);
        let p = Palette::read(&d, "aco", "Mine").unwrap();
        assert_eq!(p.colors, [Swatch { rgb: [255, 0, 0], name: "R".into() }]);
        assert_eq!(from_cmyk([0.0, 1.0, 1.0, 0.0]), [255, 0, 0]);
        assert!(from_lab([100.0, 0.0, 0.0]).iter().all(|c| *c >= 253));
        assert!(from_lab([53.0, 80.0, 67.0])[0] > 240);
    }

    #[test]
    fn plain_text() {
        let gpl = "GIMP Palette\nName: Two\nColumns: 2\n# hello\n  0 128 255\tSky blue\n255 0 0 Untitled\n";
        let p = Palette::read(gpl.as_bytes(), "gpl", "").unwrap();
        assert_eq!((p.colors[0].name.as_str(), p.colors[1].name.as_str(), p.colors.len()), ("Sky blue", "", 2));
        assert_eq!(Palette::read(b"ff8800\n#102030\n;no\nnothing\n", "hex", "x").unwrap().colors.len(), 2);
        assert_eq!(Palette::read(&[7; 768], "act", "x").unwrap().colors.len(), 256);
    }

    #[test]
    fn damaged_files_are_refused() {
        for ext in READS {
            assert!(Palette::read(b"", ext, "").is_err(), "{ext}");
            assert!(Palette::read(b"PK\x05\x06 what is this", ext, "").is_err(), "{ext}");
        }
        for ext in WRITES {
            let good = some().write(ext);
            for i in 0..good.len() {
                let mut bad = good.clone();
                bad[i] ^= 0x55;
                _ = Palette::read(&bad, ext, "");
                _ = Palette::read(&good[..i], ext, "");
            }
        }
    }

    #[test]
    fn a_flat_picture_gives_its_colours() {
        let mut px = vec![[200, 30, 30, 255]; 5000];
        px.extend(vec![[20, 20, 20, 255]; 3000]);
        px.extend(vec![[250, 250, 250, 255]; 2000]);
        // Soft edges and a few stray pixels.
        px.extend((0..200).map(|i| [i as u8, 20, 20, 120]));
        px.extend([[1, 2, 3, 255], [9, 9, 80, 255]]);
        let p = Palette::of_picture("Flat", &px, 24);
        assert_eq!(p.colors.iter().map(|c| c.rgb).collect::<Vec<_>>(), [[20; 3], [250; 3], [200, 30, 30]]);
    }

    #[test]
    fn a_painting_gives_colours_that_stand_for_it() {
        let px: Vec<Px> = (0..60_000u32)
            .map(|i| [(i % 256) as u8, ((i / 256) % 200) as u8, if i % 7 == 0 { 220 } else { 40 }, 255])
            .collect();
        let p = Palette::of_picture("Many", &px, 16);
        assert_eq!(p.colors.len(), 16);
        assert!(Palette::of_picture("None", &[], 16).colors.is_empty());
    }
}

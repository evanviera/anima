//! TVPaint project import (`.tvpp`, and clips saved on their own as `.tvp`).
//!
//! The format is not published; this follows what was worked out from project
//! files. Everything is big-endian. A project is a tree of chunks, each a
//! 16-byte id, a 64-bit size and a body:
//!
//! ```text
//! project ─ settings (key/value pairs), sound and interface settings (ini)
//!   scene ─ name
//!     clip ─ name, marks (key/value pairs)
//!       FORM/TVPP (IFF) ─ size, paper, then for every layer from the top down
//!         LNAM name, LRHD header, one ZCHK per frame
//! ```
//!
//! A `ZCHK` is a complete picture (`DBOD`), a picture in tiles that may refer
//! back to the previous one (`SRAW`), or a note that the frame repeats another.
//! Clips become shots. Runs of repeated frames become held drawings. Tiles that
//! did not change between two drawings stay shared in memory.

use crate::adobe::{DataError, Reader, Res};
use crate::blend::BlendMode;
use crate::color::rgb_to_hsv;
use crate::doc::{Behavior, Instance, Layer, Project, Shot, MAX_FRAME};
use crate::export::Progress;
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Px, Tile, TILE, TILE_LEN};
use crate::render;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum TvpError {
    #[error("this is not a TVPaint project")]
    NotTvp,
    #[error("the project is protected by a password")]
    Protected,
    #[error("the project contains no clips")]
    Empty,
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Data(#[from] DataError),
}

#[derive(Debug)]
pub struct Import {
    pub project: Project,
    /// What could not be carried over, in plain words.
    pub notes: Vec<String>,
    /// The sound is not in the file, only where it was.
    pub sounds: Vec<SoundFile>,
}

/// A sound of the whole project.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundFile {
    /// On the computer the project was last saved on.
    pub path: String,
    /// Seconds from the start of the project.
    pub offset: f64,
    pub volume: f32,
    pub muted: bool,
}

impl SoundFile {
    /// The file name without folders, whichever system they are from.
    pub fn name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or_default()
    }
}

// The first four bytes tell chunk types apart; the rest varies by version.
const PROJECT: u32 = 0x3384780e;
const PROJECT_INFO: u32 = 0x3385553a;
const SOUND: u32 = 0x04566928;
const INTERFACE: u32 = 0x338e0aea;
const SCENE: u32 = 0x338631b2;
const CLIP: u32 = 0x3389b846;
const CLIP_INFO: u32 = 0x3387e34a;
const CLIP_DATA: u32 = 0x33871154;

/// `name` is used if the project does not have one, normally the file name.
/// `progress` counts layers.
pub fn import(data: &[u8], name: &str, progress: &Progress) -> Result<Import, TvpError> {
    let mut clips: Vec<Clip> = Vec::new();
    let mut info = Pairs::new();
    let (mut sounds, mut group_tags) = (Vec::new(), Vec::new());
    if data.starts_with(b"FORM") {
        clips.push(clip_data(data, Pairs::new())?);
    } else {
        let root = chunks(data).find(|c| c.0 == PROJECT).ok_or(TvpError::NotTvp)?;
        for (id, body) in chunks(root.1) {
            match id {
                PROJECT_INFO => info = pairs(body).unwrap_or_default(),
                SOUND => sounds = sound_files(body),
                INTERFACE => group_tags = colour_groups(body),
                SCENE => {
                    for (_, body) in chunks(body).filter(|c| c.0 == CLIP) {
                        let parts: HashMap<u32, &[u8]> = chunks(body).collect();
                        let Some(form) = parts.get(&CLIP_DATA) else { continue };
                        let info = parts.get(&CLIP_INFO).and_then(|b| pairs(b).ok()).unwrap_or_default();
                        clips.push(clip_data(form, info)?);
                    }
                }
                _ => {}
            }
        }
    }
    if info.get("Protected").is_some_and(|v| v == "1") {
        return Err(TvpError::Protected);
    }
    let first = clips.first().ok_or(TvpError::Empty)?;

    let number = |key: &str| info.get(key).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| *v > 0.0);
    let width = number("Width").map_or(first.width, |v| v as u32);
    let height = number("Height").map_or(first.height, |v| v as u32);
    let mut project = Project::new(name, width, height, number("FrameRate").map_or(first.fps, |v| v as f32));
    let mut notes = Notes::default();
    if (project.width, project.height) != (width, height) {
        notes.add(format!("The picture size of {width} × {height} was cut to {} × {}.", project.width, project.height));
    }
    if number("PixelAspectRatio").is_some_and(|v| (v - 1.0).abs() > 1e-3) {
        notes.add("The project uses non-square pixels. They are shown square.".into());
    }

    // The paper most clips use.
    let mut papers: BTreeMap<Option<[u8; 3]>, usize> = BTreeMap::new();
    clips.iter().for_each(|c| *papers.entry(c.paper).or_default() += 1);
    project.background = papers.iter().max_by_key(|p| p.1).and_then(|p| *p.0);
    let jobs: Vec<(usize, &RawLayer)> =
        clips.iter().enumerate().flat_map(|(i, c)| c.layers.iter().map(move |l| (i, l))).collect();
    progress.total.store(jobs.len() as u32, Ordering::Relaxed);
    let layers: Vec<(Layer, Report)> = jobs
        .par_iter()
        .with_max_len(1)
        .map(|(i, l)| {
            if progress.cancel.load(Ordering::Relaxed) {
                return Err(TvpError::Cancelled);
            }
            let c = &clips[*i];
            let offset = ((width as i32 - c.width as i32) / 2, (height as i32 - c.height as i32) / 2);
            let r = layer(l, c.width, c.height, offset);
            progress.done.fetch_add(1, Ordering::Relaxed);
            Ok(r)
        })
        .collect::<Result<_, _>>()?;

    let mut layers = layers.into_iter();
    project.shots.clear();
    for c in &clips {
        let mut stack = Vec::new();
        for (raw, (mut l, report)) in c.layers.iter().zip(&mut layers) {
            let at = format!("{} / {}", c.name, l.name);
            l.tag = group_tags.get(raw.group).copied().unwrap_or(0);
            let (blend, exact) = blend_mode(raw.blend);
            l.blend = blend;
            if !exact {
                let theirs = MODES.get(raw.blend).copied().unwrap_or("unknown");
                notes.mode(theirs, blend, at.clone());
            }
            if report.external > 0 {
                notes.about("These layers use picture or movie files that are not part of the project; only the frames stored in it were imported", [at.clone()]);
            }
            if report.damaged > 0 {
                notes.about("Some drawings could not be read", [format!("{at} ({})", report.damaged)]);
            }
            stack.push(Arc::new(l));
        }
        stack.reverse(); // stored from the top down
        let mut shot = Shot::new(c.name.clone());
        if !stack.is_empty() {
            shot.set_layers(stack);
        }
        if c.marks != (None, None) {
            let end = c.marks.1.unwrap_or(shot.len() - 1);
            shot.marks = Some((c.marks.0.unwrap_or(0).min(end), end));
        }
        // Only worth a mention if the paper can be seen.
        if c.paper != project.background {
            let px = render::flatten(
                &render::steps(&shot.layers, shot.range().start, None, &|_| None),
                project.canvas(),
                None,
            );
            if px.iter().any(|p| p[3] < 255) {
                notes.about("These shots had a different background", [c.name.clone()]);
            }
        }
        project.shots.push(Arc::new(shot));
    }
    let hidden: Vec<_> = clips.iter().filter(|c| c.hidden).map(|c| c.name.clone()).collect();
    if !hidden.is_empty() {
        notes.about("These shots were hidden in TVPaint and are shown here", hidden);
    }
    let texts: Vec<_> = clips.iter().filter(|c| c.has_text).map(|c| c.name.clone()).collect();
    if !texts.is_empty() {
        notes.about("The dialogue, action and note texts of these shots were left out", texts);
    }
    Ok(Import { project, notes: notes.finish(), sounds })
}

/// Collects names under a common explanation.
#[derive(Default)]
struct Notes {
    lines: Vec<String>,
    named: Vec<(String, Vec<String>)>,
}

impl Notes {
    fn add(&mut self, line: String) {
        self.lines.push(line);
    }
    fn about(&mut self, what: &str, names: impl IntoIterator<Item = String>) {
        let at = self.named.iter().position(|n| n.0 == what).unwrap_or_else(|| {
            self.named.push((what.to_owned(), Vec::new()));
            self.named.len() - 1
        });
        self.named[at].1.extend(names);
    }
    fn mode(&mut self, theirs: &str, ours: BlendMode, name: String) {
        self.about(&format!("Blend mode “{theirs}” was replaced by “{}”, the closest match", ours.label()), [name]);
    }
    fn finish(mut self) -> Vec<String> {
        for (what, names) in self.named {
            let more = names.len().saturating_sub(12);
            let mut list = names[..names.len() - more].join(", ");
            if more > 0 {
                list.push_str(&format!(" and {more} more"));
            }
            self.lines.push(format!("{what}: {list}"));
        }
        self.lines
    }
}

// ---------------------------------------------------------------- containers

/// The chunks directly inside `data`, as type and body.
fn chunks(data: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut r = Reader::new(data);
    std::iter::from_fn(move || {
        let id = r.u32().ok()?;
        r.take(12).ok()?;
        let size = u64::from_be_bytes(r.arr().ok()?);
        Some((id, r.take(usize::try_from(size).ok()?).ok()?))
    })
}

/// The chunks of an IFF form.
fn iff(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut r = Reader::new(data);
    std::iter::from_fn(move || {
        let id = r.tag().ok()?;
        let size = r.u32().ok()? as usize;
        let body = r.take(size).ok()?;
        let _ = r.take(size & 1);
        Some((id, body))
    })
}

type Pairs = HashMap<String, String>;

fn pairs(data: &[u8]) -> Res<Pairs> {
    let mut r = Reader::new(data);
    let text = |r: &mut Reader| -> Res<String> {
        let n = r.u16()? as usize;
        let units: Vec<u16> =
            r.take(2 * n)?.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        Ok(String::from_utf16_lossy(&units))
    };
    let mut out = Pairs::new();
    for _ in 0..r.u32()? {
        let key = text(&mut r)?;
        out.insert(key, text(&mut r)?);
    }
    Ok(out)
}

/// `key=value` lines with the section they are in.
fn ini(data: &[u8]) -> Vec<(String, String, String)> {
    let mut section = String::new();
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(data).lines() {
        let line = line.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\0']);
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s.to_owned();
        } else if let Some((k, v)) = line.split_once('=') {
            out.push((section.clone(), k.to_owned(), v.to_owned()));
        }
    }
    out
}

fn sound_files(data: &[u8]) -> Vec<SoundFile> {
    let list = ini(data);
    let value = |section: &str, key: &str| list.iter().find(|l| l.0 == section && l.1 == key).map(|l| l.2.as_str());
    let number = |section: &str, key: &str, usual: f64| {
        value(section, key).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(usual)
    };
    let on = |section: &str, key: &str| value(section, key).is_some_and(|v| v.trim() == "1");
    let files = list.iter().filter(|(_, k, v)| k == "filepath" && !v.is_empty());
    files
        .map(|(track, _, path)| SoundFile {
            path: path.clone(),
            offset: number(track, "offset", 0.0),
            volume: (number(track, "volume", 1.0) * number("sound", "volume", 1.0)) as f32,
            muted: on(track, "mute") || on("sound", "mute"),
        })
        .collect()
}

/// Our label colour for each of TVPaint's colour groups.
fn colour_groups(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0; 27];
    for (section, key, value) in ini(data) {
        let Some(i) = key.strip_prefix("color").and_then(|n| n.parse::<usize>().ok()) else { continue };
        let rgb: Vec<f32> = value.split(' ').filter_map(|v| v.parse::<f32>().ok()).map(|v| v / 255.0).collect();
        if section == "guigroup" && (1..out.len()).contains(&i) && rgb.len() >= 3 {
            let [h, s, _] = rgb_to_hsv([rgb[0], rgb[1], rgb[2]]);
            // Red, orange, yellow, green, teal, blue, violet, pink.
            let hues = [0.0, 30.0, 55.0, 110.0, 175.0, 220.0, 262.0, 318.0f32];
            let far = |a: f32| ((h * 360.0 - a).abs()).min(360.0 - (h * 360.0 - a).abs());
            let near = (0..hues.len()).min_by(|a, b| far(hues[*a]).total_cmp(&far(hues[*b]))).unwrap();
            out[i] = if s < 0.15 { 0 } else { near as u8 + 1 };
        }
    }
    out
}

struct Clip<'a> {
    name: String,
    width: u32,
    height: u32,
    fps: f32,
    paper: Option<[u8; 3]>,
    marks: (Option<u32>, Option<u32>),
    hidden: bool,
    has_text: bool,
    /// Top to bottom.
    layers: Vec<RawLayer<'a>>,
}

struct RawLayer<'a> {
    name: String,
    start: i32,
    end: i32,
    opacity: f32,
    visible: bool,
    pre: Behavior,
    post: Behavior,
    group: usize,
    blend: usize,
    /// One picture shown throughout the clip.
    still: bool,
    frames: Vec<&'a [u8]>,
}

fn clip_data(form: &[u8], info: Pairs) -> Result<Clip<'_>, TvpError> {
    let on = |key: &str| info.get(key).is_some_and(|v| v == "1");
    let mark = |switch: &str, at: &str| {
        let at = info.get(at).and_then(|v| v.parse::<u32>().ok()).map(|v| v.min(MAX_FRAME));
        at.filter(|_| on(switch))
    };
    let mut c = Clip {
        name: info.get("Name").filter(|n| !n.trim().is_empty()).cloned().unwrap_or("Shot".into()),
        width: 0,
        height: 0,
        fps: 24.0,
        paper: Some([255; 3]),
        marks: (mark("MarkIn", "MarkInPosition"), mark("MarkOut", "MarkOutPosition")),
        hidden: on("Hidden"),
        has_text: ["Dialog", "Action", "Note"].iter().any(|k| info.get(*k).is_some_and(|v| !v.trim().is_empty())),
        layers: Vec::new(),
    };
    let mut r = Reader::new(form);
    if &r.tag()? != b"FORM" || r.u32().is_err() || &r.tag()? != b"TVPP" {
        return Err(TvpError::NotTvp);
    }
    for (id, body) in iff(&form[12..]) {
        let mut r = Reader::new(body);
        match &id {
            b"DLOC" => (c.width, c.height) = (r.u16()? as u32, r.u16()? as u32),
            b"FRAT" => c.fps = r.u32()? as f32 / 1000.0,
            b"BGMD" if r.u32()? != 16 => c.paper = None,
            b"BGP1" => c.paper = c.paper.and(Some([r.u8()?, r.u8()?, r.u8()?])),
            b"LNAM" | b"LNAW" => {
                let raw = body.split(|b| *b == 0).next().unwrap_or_default();
                let latin = || raw.iter().map(|b| *b as char).collect::<String>();
                let name = std::str::from_utf8(raw).map_or_else(|_| latin(), |s| s.to_owned());
                match c.layers.last_mut() {
                    Some(l) if &id == b"LNAW" => l.name = name,
                    _ => c.layers.push(RawLayer::named(name)),
                }
            }
            b"LRHD" => {
                if let Some(l) = c.layers.last_mut() {
                    l.header(&mut r)?;
                }
            }
            b"ZCHK" => {
                if let Some(l) = c.layers.last_mut() {
                    l.frames.push(body);
                }
            }
            _ => {}
        }
    }
    if c.width == 0 || c.height == 0 || c.width as usize * c.height as usize > 1 << 28 {
        return Err(DataError("bad picture size").into());
    }
    Ok(c)
}

impl RawLayer<'_> {
    fn named(name: String) -> Self {
        RawLayer {
            name,
            start: 0,
            end: 0,
            opacity: 1.0,
            visible: true,
            pre: Behavior::None,
            post: Behavior::None,
            group: 0,
            blend: 0,
            still: false,
            frames: Vec::new(),
        }
    }

    fn header(&mut self, r: &mut Reader) -> Res<()> {
        let v = (0..17).map(|_| r.i32()).collect::<Res<Vec<_>>>()?;
        let behavior = |v: i32| match v >> 16 {
            1 => Behavior::Repeat,
            2 => Behavior::PingPong,
            3 => Behavior::Hold,
            _ => Behavior::None,
        };
        (self.start, self.end) = (v[1], v[2]);
        self.opacity = (v[4] as f32 / 255.0).clamp(0.0, 1.0);
        self.visible = v[7] & 1 == 0;
        (self.post, self.pre) = (behavior(v[11]), behavior(v[13]));
        self.group = (v[14] >> 16).max(0) as usize;
        self.blend = v[15].max(0) as usize;
        self.still = v[16] == 0x10000;
        Ok(())
    }
}

/// TVPaint's names for its layer blend modes, by number.
const MODES: [&str; 28] = [
    "Color",
    "Behind",
    "Erase",
    "Shade",
    "Light",
    "Colorize",
    "Hue",
    "Saturation",
    "Value",
    "Add",
    "Sub",
    "Multiply",
    "Screen",
    "Replace",
    "Copy",
    "Difference",
    "Divide",
    "Overlay",
    "Overlay2",
    "Light2",
    "Shade2",
    "HardLight",
    "SoftLight",
    "GrainExtract",
    "GrainMerge",
    "Sub2",
    "Darken",
    "Lighten",
];

/// Our counterpart, and whether it is the same thing.
fn blend_mode(index: usize) -> (BlendMode, bool) {
    use BlendMode::*;
    match MODES.get(index).copied().unwrap_or_default() {
        "Color" => (Normal, true),
        "Erase" => (Erase, true),
        "Shade" | "Shade2" => (Multiply, false),
        "Light" | "Light2" => (Screen, false),
        "Colorize" => (Color, true),
        "Hue" => (Hue, true),
        "Saturation" => (Saturation, true),
        "Value" => (Luminosity, true),
        "Add" => (Add, true),
        "Sub" => (Subtract, true),
        "Sub2" => (Subtract, false),
        "Multiply" => (Multiply, true),
        "Screen" => (Screen, true),
        "Difference" => (Difference, true),
        "Divide" => (Divide, true),
        "Overlay" => (Overlay, true),
        "Overlay2" => (Overlay, false),
        "HardLight" => (HardLight, true),
        "SoftLight" => (SoftLight, true),
        "GrainExtract" => (GrainExtract, true),
        "GrainMerge" => (GrainMerge, true),
        "Darken" => (Darken, true),
        "Lighten" => (Lighten, true),
        _ => (Normal, false),
    }
}

// ------------------------------------------------------------------ pictures

#[derive(Default)]
struct Report {
    /// Frames whose pictures live outside of the project.
    external: usize,
    damaged: usize,
}

/// What a frame turned out to be.
enum Frame {
    Picture(Arc<Image>),
    /// The same as the frame before.
    Repeat,
    /// The same as another frame of the layer.
    Same(usize),
    External,
}

fn layer(raw: &RawLayer, w: u32, h: u32, offset: (i32, i32)) -> (Layer, Report) {
    let mut report = Report::default();
    let mut decoder = Decoder::new(w as usize, h as usize);
    let blank = Arc::new(Image::new());
    let mut frames: Vec<Arc<Image>> = Vec::with_capacity(raw.frames.len());
    let mut instances: Vec<Instance> = Vec::new();
    // Unpacking is most of the work and independent between frames.
    for batch in raw.frames.chunks(32) {
        let unpacked: Vec<_> = batch.par_iter().map(|z| unpack(z, decoder.limit())).collect();
        for u in unpacked {
            let frame = u.and_then(|(kind, body)| decoder.frame(&kind, &body)).unwrap_or_else(|_| {
                report.damaged += 1;
                Frame::Picture(blank.clone())
            });
            let last = frames.last().cloned();
            let image = match frame {
                Frame::Picture(i) => i,
                Frame::Same(at) => frames.get(at).cloned().unwrap_or(blank.clone()),
                Frame::Repeat | Frame::External => {
                    report.external += matches!(frame, Frame::External) as usize;
                    if let (Some(image), Some(held)) = (last, instances.last_mut()) {
                        held.len += 1;
                        frames.push(image);
                        continue;
                    }
                    blank.clone()
                }
            };
            instances.push(Instance::new(image.clone(), 1));
            frames.push(image);
        }
    }
    if instances.is_empty() {
        instances.push(Instance::new(blank, 1));
    }
    // Frames before the start of the clip cannot be shown.
    let mut cut = (-(raw.start as i64)).clamp(0, MAX_FRAME as i64) as u32;
    while cut > 0 {
        let n = instances[0].len.min(cut);
        cut -= n;
        if instances[0].len > n {
            instances[0].len -= n;
        } else if instances.len() > 1 {
            instances.remove(0);
        } else {
            break;
        }
    }
    if offset != (0, 0) {
        let mut moved: HashMap<u64, Arc<Image>> = HashMap::new();
        for i in &mut instances {
            let m = moved.entry(i.image.rev()).or_insert_with(|| Arc::new(i.image.translated(offset.0, offset.1)));
            i.image = m.clone();
        }
    }
    let start = raw.start.clamp(0, MAX_FRAME as i32) as u32;
    let mut l = Layer::with_instances(raw.name.clone(), start, instances);
    (l.pre, l.post) = (raw.pre, raw.post);
    if raw.still {
        l.instances.truncate(1);
        l.instances[0].len = (raw.end as i64 - raw.start as i64 + 1).clamp(1, MAX_FRAME as i64) as u32;
        (l.pre, l.post) = (Behavior::Hold, Behavior::Hold);
    }
    l.opacity = raw.opacity;
    l.visible = raw.visible;
    (l, report)
}

/// Undoes the zip compression of a `ZCHK`, returning the kind of the content.
fn unpack(z: &[u8], limit: usize) -> Res<([u8; 4], Vec<u8>)> {
    let mut r = Reader::new(z);
    let kind = r.tag()?;
    let size = r.u32()? as usize;
    if size > limit {
        return Err(DataError("picture too large"));
    }
    if &r.tag()? != b"czmp" {
        return Err(DataError("unknown compression"));
    }
    r.u32()?;
    let mut out = Vec::with_capacity(size);
    for _ in 0..r.u32()? {
        r.u32()?; // compression level
        let (full, packed) = (r.u32()? as u64, r.u32()? as usize);
        let from = out.len();
        flate2::read::ZlibDecoder::new(r.take(packed)?)
            .take(full.min((limit - from) as u64))
            .read_to_end(&mut out)
            .map_err(|_| DataError("damaged compressed data"))?;
    }
    if out.len() < 8 {
        return Err(DataError("picture without content"));
    }
    out.drain(..8); // kind and size once more
    Ok((kind, out))
}

/// PackBits on whole pixels, up to exactly `out.len()` of them.
fn pack_bits(r: &mut Reader, out: &mut [Px]) -> Res<()> {
    let mut at = 0;
    while at < out.len() {
        let c = r.u8()? as usize;
        let n = if c < 128 { c + 1 } else { 257 - c };
        let run = out.get_mut(at..at + n).ok_or(DataError("damaged picture"))?;
        if c < 128 {
            for (o, p) in run.iter_mut().zip(r.take(4 * n)?.chunks_exact(4)) {
                *o = [p[0], p[1], p[2], p[3]];
            }
        } else {
            run.fill(r.arr()?);
        }
        at += n;
    }
    Ok(())
}

/// Their tile size.
const PATCH: usize = 64;

enum Patch<'a> {
    Data(&'a [u8]),
    /// Copy of an earlier patch of this picture.
    This(usize),
    /// Copy of a patch of the previous picture.
    Before(usize),
}

struct Decoder {
    w: usize,
    h: usize,
    /// The last decoded picture.
    px: Vec<Px>,
    image: Arc<Image>,
}

impl Decoder {
    fn new(w: usize, h: usize) -> Self {
        Decoder { w, h, px: vec![[0; 4]; w * h], image: Arc::new(Image::new()) }
    }

    /// Nothing a valid picture unpacks to is larger than this.
    fn limit(&self) -> usize {
        self.w * self.h * 10 + (1 << 20)
    }

    fn frame(&mut self, kind: &[u8; 4], body: &[u8]) -> Res<Frame> {
        let mut r = Reader::new(body);
        if kind == b"DBOD" {
            pack_bits(&mut r, &mut self.px)?;
            let area = IRect::from_size(self.w as u32, self.h as u32);
            self.image = Arc::new(Image::from_pixels(area, &self.px));
            return Ok(Frame::Picture(self.image.clone()));
        }
        if kind != b"SRAW" {
            return Err(DataError("unknown picture type"));
        }
        match r.u32()? {
            6 => Ok(Frame::Repeat),
            5 => Ok(Frame::Picture(Arc::new(Image::new()))),
            2 => {
                let (a, b) = (r.i32()?, r.i32()?);
                match (usize::try_from(a), b) {
                    (Ok(a), 0) => Ok(Frame::Same(a)),
                    _ => Ok(Frame::External),
                }
            }
            0x40 => self.patches(&mut r),
            _ => Err(DataError("unknown picture type")),
        }
    }

    fn patches(&mut self, r: &mut Reader) -> Res<Frame> {
        let n = r.u32()? as usize;
        r.take(n)?; // a thumbnail
        let count = r.u32()? as usize;
        let across = self.w.div_ceil(PATCH);
        if count != across * self.h.div_ceil(PATCH) {
            return Err(DataError("damaged picture"));
        }
        let patches = (0..count)
            .map(|_| {
                let n = r.u32()? as usize;
                if n > 0 {
                    return Ok(Patch::Data(r.take(n)?));
                }
                let (from, at) = (r.u32()?, r.u32()? as usize);
                match from {
                    0 if at < count => Ok(Patch::This(at)),
                    1 if at < count => Ok(Patch::Before(at)),
                    _ => Err(DataError("damaged picture")),
                }
            })
            .collect::<Res<Vec<_>>>()?;

        // The new picture is made in place, so patches that will be copied
        // from the old one to elsewhere are put aside first.
        let mut aside: HashMap<usize, Vec<Px>> = HashMap::new();
        for (i, p) in patches.iter().enumerate() {
            if let Patch::Before(at) = p {
                if *at != i {
                    aside.entry(*at).or_insert_with(|| self.read(*at));
                }
            }
        }
        let mut dirty: BTreeSet<(i32, i32)> = BTreeSet::new();
        for (i, p) in patches.iter().enumerate() {
            let rect = self.rect(i);
            match p {
                Patch::Before(at) if *at == i => continue,
                Patch::Before(at) => self.write(i, &aside[at]),
                Patch::This(at) => {
                    let px = self.read(*at);
                    self.write(i, &px);
                }
                Patch::Data(d) => {
                    let mut r = Reader::new(d);
                    for y in rect.y0..rect.y1 {
                        let row = y as usize * self.w;
                        pack_bits(&mut r, &mut self.px[row + rect.x0 as usize..row + rect.x1 as usize])?;
                    }
                }
            }
            dirty.extend(tiles_in(rect));
        }
        let mut image = Image::clone(&self.image);
        for key in dirty {
            let r = tile_rect(key).intersect(&IRect::from_size(self.w as u32, self.h as u32));
            let mut px = vec![[0u8; 4]; TILE_LEN];
            for (y, out) in (r.y0..r.y1).zip(px.chunks_exact_mut(TILE as usize)) {
                let row = y as usize * self.w;
                out[..r.width() as usize].copy_from_slice(&self.px[row + r.x0 as usize..row + r.x1 as usize]);
            }
            image.set_tile(key, Some(Arc::new(Tile::new(px))));
        }
        self.image = Arc::new(image);
        Ok(Frame::Picture(self.image.clone()))
    }

    fn rect(&self, i: usize) -> IRect {
        let across = self.w.div_ceil(PATCH);
        let (x, y) = (i % across * PATCH, i / across * PATCH);
        IRect::new(x as i32, y as i32, (x + PATCH).min(self.w) as i32, (y + PATCH).min(self.h) as i32)
    }

    /// A patch padded to its full size.
    fn read(&self, i: usize) -> Vec<Px> {
        let r = self.rect(i);
        let mut out = vec![[0; 4]; PATCH * PATCH];
        for (y, o) in (r.y0..r.y1).zip(out.chunks_exact_mut(PATCH)) {
            let row = y as usize * self.w;
            o[..r.width() as usize].copy_from_slice(&self.px[row + r.x0 as usize..row + r.x1 as usize]);
        }
        out
    }

    fn write(&mut self, i: usize, px: &[Px]) {
        let r = self.rect(i);
        for (y, o) in (r.y0..r.y1).zip(px.chunks_exact(PATCH)) {
            let row = y as usize * self.w;
            self.px[row + r.x0 as usize..row + r.x1 as usize].copy_from_slice(&o[..r.width() as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const W: usize = 150; // three patches across, the last one narrow
    const H: usize = 70;
    const RED: Px = [255, 0, 0, 255];
    const BLUE: Px = [0, 0, 128, 128];

    fn chunk(id: u32, body: &[u8]) -> Vec<u8> {
        [&id.to_be_bytes()[..], &[7; 12], &(body.len() as u64).to_be_bytes(), body].concat()
    }
    fn part(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = [&id[..], &(body.len() as u32).to_be_bytes(), body].concat();
        out.resize(out.len().next_multiple_of(2), 0);
        out
    }
    fn settings(list: &[(&str, &str)]) -> Vec<u8> {
        let mut out = (list.len() as u32).to_be_bytes().to_vec();
        for t in list.iter().flat_map(|(k, v)| [k, v]) {
            let units: Vec<u16> = t.encode_utf16().collect();
            out.extend((units.len() as u16).to_be_bytes());
            out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        }
        out
    }
    fn words(v: &[i32]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_be_bytes()).collect()
    }
    fn frame(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let full = part(kind, body);
        let mut out = [&kind[..], &(full.len() as u32).to_be_bytes(), b"czmp"].concat();
        // Two blocks, as large pictures have.
        let blocks: Vec<Vec<u8>> = full
            .chunks(full.len().div_ceil(2))
            .map(|c| {
                let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
                z.write_all(c).unwrap();
                let z = z.finish().unwrap();
                [&words(&[100, c.len() as i32, z.len() as i32])[..], &z].concat()
            })
            .collect();
        let all = blocks.concat();
        out.extend(words(&[all.len() as i32 + 4, blocks.len() as i32]));
        out.extend(all);
        part(b"ZCHK", &out)
    }
    /// A run of `n` equal pixels.
    fn run(px: Px, mut n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        while n > 0 {
            let k = n.min(129);
            match k {
                1 => out.push(0),
                k => out.push((257 - k) as u8),
            }
            out.extend(px);
            n -= k;
        }
        out
    }
    fn solid(px: Px) -> Vec<u8> {
        frame(b"DBOD", &run(px, W * H))
    }
    /// `None` keeps the patch; `Some(Ok(px))` fills it; `Some(Err)` is a reference.
    fn tiled(patches: [Option<Result<Px, (i32, i32)>>; 6]) -> Vec<u8> {
        let mut body = words(&[0x40, 3]);
        body.extend([1, 2, 3]); // thumbnail
        body.extend(words(&[6]));
        for (i, p) in patches.into_iter().enumerate() {
            let (w, h) = ([64, 64, 22][i % 3], [64, 6][i / 3]);
            match p {
                None => body.extend(words(&[0, 1, i as i32])),
                Some(Err((from, at))) => body.extend(words(&[0, from, at])),
                Some(Ok(px)) => {
                    let mut d: Vec<u8> = (0..h).flat_map(|_| run(px, w)).collect();
                    d.resize(d.len().next_multiple_of(2), 0);
                    body.extend(words(&[d.len() as i32]));
                    body.extend(d);
                }
            }
        }
        frame(b"SRAW", &body)
    }
    struct Head {
        start: i32,
        end: i32,
        opacity: i32,
        flags: i32,
        post: i32,
        pre: i32,
        blend: i32,
        still: bool,
    }
    const HEAD: Head = Head { start: 0, end: 0, opacity: 255, flags: 0, post: 0, pre: 0, blend: 0, still: false };
    fn raw_layer(name: &str, h: Head, frames: &[Vec<u8>]) -> Vec<u8> {
        let mut v = [0; 26];
        (v[0], v[1], v[2], v[3], v[4], v[7]) = (1, h.start, h.end, frames.len() as i32, h.opacity, h.flags);
        (v[11], v[13], v[14], v[15], v[16]) = (h.post << 16, h.pre << 16 | 1, 1 << 16, h.blend, (h.still as i32) << 16);
        let name = [name.as_bytes(), b"\0"].concat();
        [part(b"LNAM", &name), part(b"LRHD", &words(&v)), frames.concat()].concat()
    }
    fn clip(info: &[(&str, &str)], layers: &[Vec<u8>]) -> Vec<u8> {
        let mut form = b"TVPP".to_vec();
        form.extend(part(b"DLOC", &[0, W as u8, 0, H as u8, 0, 0, 0, 0]));
        form.extend(part(b"BGMD", &words(&[16])));
        form.extend(part(b"BGP1", &[250, 240, 230, 255]));
        form.extend(part(b"FRAT", &words(&[25000])));
        form.extend(layers.concat());
        chunk(CLIP, &[chunk(CLIP_INFO, &settings(info)), chunk(CLIP_DATA, &part(b"FORM", &form))].concat())
    }
    fn project(clips: &[Vec<u8>]) -> Vec<u8> {
        let ini = "\u{feff}[guigroup]\r\ncolor00=80 80 80 255\r\ncolor01=62 62 255 255\r\n";
        let sound =
            "[sound]\nmute=0\nvolume=0.5\n[sound+0]\nfilepath=C:\\music\\song.wav\nmute=1\noffset=1.5\nvolume=0.5\n";
        let info = settings(&[("Width", "150"), ("Height", "70"), ("FrameRate", "12.500000")]);
        chunk(
            PROJECT,
            &[
                chunk(PROJECT_INFO, &info),
                chunk(SOUND, sound.as_bytes()),
                chunk(INTERFACE, ini.as_bytes()),
                chunk(SCENE, &[chunk(1, b"other"), clips.concat()].concat()),
            ]
            .concat(),
        )
    }
    fn sample() -> Vec<u8> {
        let same = |a: i32, b: i32| frame(b"SRAW", &words(&[2, a, b]));
        let again = || frame(b"SRAW", &words(&[6, 1, 0]));
        let moving = raw_layer(
            "Línea",
            Head { start: 2, end: 9, opacity: 51, post: 3, pre: 1, blend: 11, ..HEAD },
            &[
                solid(RED),
                again(),
                again(),
                // One new patch, a copy of it, the old first patch moved.
                tiled([Some(Ok(BLUE)), None, None, Some(Err((0, 0))), Some(Err((1, 0))), None]),
                frame(b"SRAW", &words(&[5])),
                same(0, 0),
                same(-4, -1),
                again(),
            ],
        );
        let still = raw_layer("bg", Head { end: 11, flags: 1, blend: 18, still: true, ..HEAD }, &[solid(BLUE)]);
        let marks =
            [("Name", "0010"), ("MarkIn", "0"), ("MarkInPosition", "5"), ("MarkOut", "1"), ("MarkOutPosition", "7")];
        project(&[clip(&marks, &[moving, still]), clip(&[("Name", "0020"), ("Hidden", "1"), ("Note", "hi")], &[])])
    }
    fn open(data: &[u8]) -> Result<Import, TvpError> {
        import(data, "Test", &Progress::default())
    }

    #[test]
    fn project_structure() {
        let p = open(&sample()).unwrap();
        let q = &p.project;
        assert_eq!((q.name.as_str(), q.width, q.height, q.fps), ("Test", 150, 70, 12.5));
        assert_eq!(q.background, Some([250, 240, 230]));
        assert_eq!(q.shots.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["0010", "0020"]);
        let s = &q.shots[0];
        assert_eq!(s.marks, Some((0, 7)));
        assert_eq!(s.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["bg", "Línea"]);
        let l = &s.layers[1];
        assert_eq!((l.start, l.pre, l.post), (2, Behavior::Repeat, Behavior::Hold));
        assert_eq!((l.blend, l.visible, l.tag), (BlendMode::Multiply, true, 6));
        assert!((l.opacity - 0.2).abs() < 1e-3);
        let bg = &s.layers[0];
        assert!(!bg.visible && bg.len() == 12 && bg.resolve(900) == Some(0));
        let has = |a: &str, b: &str| assert!(p.notes.iter().any(|n| n.contains(a) && n.contains(b)), "{a} {b}");
        let song = &p.sounds[0];
        assert_eq!((song.name(), song.offset, song.volume, song.muted), ("song.wav", 1.5, 0.25, true));
        has("Overlay2", "0010 / bg");
        has("not part of the project", "0010 / Línea");
        has("hidden", "0020");
        has("note texts", "0020");
    }

    #[test]
    fn exposures_and_pictures() {
        let p = open(&sample()).unwrap();
        let l = &p.project.shots[0].layers[1];
        assert_eq!(l.instances.iter().map(|i| i.len).collect::<Vec<_>>(), [3, 1, 1, 3]);
        let image = |i: usize| &l.instances[i].image;
        assert_eq!(image(0).get(149, 69), RED);
        assert_eq!(image(0).get(150, 69), [0; 4]);
        let two = image(1);
        assert_eq!([(0, 0), (63, 63), (64, 0), (149, 0)].map(|(x, y)| two.get(x, y)), [BLUE, BLUE, RED, RED]);
        assert_eq!([(5, 66), (70, 66), (140, 69)].map(|(x, y)| two.get(x, y)), [BLUE, RED, RED]);
        assert!(image(2).is_blank());
        assert!(Arc::ptr_eq(image(0), image(3)), "repeated drawings share their picture");
        let tile = |i: usize| image(i).tile((1, 0)).unwrap().id();
        assert_eq!(tile(0), tile(1), "tiles that did not change are shared");
    }

    #[test]
    fn single_clips() {
        let form = [b"TVPP".to_vec(), part(b"DLOC", &[0, W as u8, 0, H as u8]), raw_layer("a", HEAD, &[solid(RED)])];
        let p = open(&part(b"FORM", &form.concat())).unwrap();
        assert_eq!((p.project.width, p.project.shots.len()), (150, 1));
        assert_eq!(p.project.shots[0].layers[0].instances[0].image.get(9, 9), RED);
    }

    #[test]
    fn layers_that_start_before_the_clip_are_cut() {
        let again = frame(b"SRAW", &words(&[6, 1, 0]));
        let l = raw_layer("a", Head { start: -2, ..HEAD }, &[solid(RED), solid(BLUE), again.clone(), again]);
        let p = open(&project(&[clip(&[], &[l])])).unwrap();
        let l = &p.project.shots[0].layers[0];
        assert_eq!((l.start, l.instances.len(), l.len()), (0, 1, 2));
        assert_eq!(l.instances[0].image.get(0, 0), BLUE);
    }

    #[test]
    fn damaged_files_do_not_panic() {
        assert!(matches!(open(b""), Err(TvpError::NotTvp)));
        assert!(matches!(open(b"FORM\0\0\0\x04AIFF"), Err(TvpError::NotTvp)));
        let data = sample();
        for cut in (0..data.len()).step_by(5) {
            let _ = open(&data[..cut]);
        }
        let mut seed = 5u32;
        for _ in 0..1500 {
            let mut d = data.clone();
            for _ in 0..2 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let at = (seed >> 8) as usize % d.len();
                d[at] = (seed >> 3) as u8;
            }
            let _ = open(&d);
        }
    }
}

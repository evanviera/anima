//! The film for Premiere, Resolve and other editing programs: an XML file in
//! the format of Final Cut Pro 7, which all of them read, and a folder with
//! everything it needs.
//!
//! Shots go over whole, so that they can still be trimmed there. What these
//! programs would show differently (moves into the picture, fades, other
//! speeds) is worked into a movie of its own for that strip.

use super::{Cut, Moment, Source, Strip, Track};
use crate::blend::BlendMode;
use crate::camera::View;
use crate::color::unpremultiply;
use crate::comp::Looks;
use crate::doc::Project;
use crate::export::{self, Codec, Movies, Progress, Range, Recording};
use crate::keyed::Keyed;
use crate::sound::{Bits, Mix};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Frames to spare on both sides of a strip with a movie of its own.
const HANDLE: u32 = 24;

/// Where everything went, and what could not be taken along.
#[derive(Debug)]
pub struct Sent {
    pub file: PathBuf,
    pub notes: Vec<String>,
}

/// A file that strips make use of.
struct Media {
    path: PathBuf,
    name: String,
    /// Frames of the film. None for a still.
    len: Option<u32>,
    kind: Kind,
    size: (u32, u32),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Picture,
    Sound,
}

/// Something still to be written.
enum Job {
    /// A cut with nothing but this strip, from a frame on, so many frames.
    Movie {
        strip: Box<Strip>,
        len: u32,
        codec: Codec,
    },
    Still(Box<Strip>),
    Wave {
        track: Box<Track>,
        len: u32,
    },
}

/// A strip in the finished file: which media, and from which frame on.
struct Item {
    media: usize,
    from: u32,
    /// Scale in percent.
    scale: f32,
    level: f32,
}

struct Sender<'a> {
    p: &'a Project,
    /// The looks of the film, which every picture is made with.
    looks: Looks,
    dir: PathBuf,
    media: Vec<Media>,
    jobs: Vec<(usize, Job)>,
    /// Shots with or without paper, and other sources, that are there already.
    known: HashMap<String, (usize, u32)>,
    names: HashSet<String>,
    notes: Vec<String>,
}

/// Letters that are fine in file names everywhere.
pub(crate) fn file_name(name: &str) -> String {
    let ok = |c: char| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c };
    let name: String = name.trim().chars().map(ok).take(80).collect();
    let name = name.trim_matches(['.', ' ']);
    if name.is_empty() { "Untitled" } else { name }.to_owned()
}

/// A plain version of a strip, to be made anew.
fn bare(s: &Strip) -> Strip {
    let mut s = s.clone();
    (s.start, s.on, s.dissolve, s.blend, s.whole) = (0, true, 0, BlendMode::Normal, false);
    s
}

impl Sender<'_> {
    fn add(&mut self, name: &str, ending: &str, len: Option<u32>, kind: Kind, size: (u32, u32)) -> usize {
        let name = file_name(name.strip_suffix(&format!(".{ending}")).unwrap_or(name));
        let mut n = 1;
        // Some systems do not tell capital letters apart.
        let name = loop {
            let name = if n == 1 { format!("{name}.{ending}") } else { format!("{name} ({n}).{ending}") };
            if self.names.insert(name.to_lowercase()) {
                break name;
            }
            n += 1;
        };
        self.media.push(Media { path: self.dir.join(&name), name, len, kind, size });
        self.media.len() - 1
    }

    /// Frames to spare before and after a strip, of `need` at least.
    fn handles(&self, s: &Strip, need: (u32, u32)) -> (u32, u32) {
        let Some(all) = s.available(self.p).filter(|_| s.speed != 0.0) else { return need };
        let used = s.used();
        let (low, high) = (used.start - all.start, all.end - used.end);
        let (before, after) = if s.speed < 0.0 { (high, low) } else { (low, high) };
        // Nothing can be spared where it fades: that is worked into the movie.
        let frames = |v: f64, fade: u32| match fade {
            0 => (v / s.speed.abs() + 1e-6).floor().clamp(0.0, HANDLE as f64) as u32,
            _ => 0,
        };
        (frames(before, s.fade[0]).max(need.0), frames(after, s.fade[1]).max(need.1))
    }

    /// The same strip with more at both ends.
    fn longer(s: &Strip, before: u32, after: u32) -> Strip {
        let mut s = bare(s);
        s.from = s.position(-(before as f64));
        s.len += before + after;
        s.shift_keys(before as i32);
        for (fade, more) in s.fade.iter_mut().zip([before, after]) {
            if *fade > 0 {
                *fade += more;
            }
        }
        s
    }

    /// The picture of a strip. `need` is how much of it is seen in dissolves
    /// before its start and after its end.
    fn picture(&mut self, s: &Strip, need: (u32, u32)) -> Option<Item> {
        let size = (self.p.width, self.p.height);
        let item = |media, from| Item { media, from, scale: 100.0, level: s.opacity.value.clamp(0.0, 1.0) };
        let still = s.view == View::default() && !s.opacity.is_keyed() && s.fade == [0; 2];
        let title = s.title(self.p).to_owned();
        match &s.source {
            Source::Sound(_) => return None,
            // The whole shot, for all strips that show it.
            Source::Shot(id) if still && s.speed == 1.0 && s.from.fract() == 0.0 => {
                let len = self.p.shot_by_id(*id)?.len() as i64;
                let first = s.from as i64 - need.0 as i64;
                let last = s.from as i64 + (s.len + need.1) as i64;
                if first >= 0 && last <= len {
                    let key = format!("shot {id} {} {:?}", s.paper, s.looks);
                    if let Some(&(m, _)) = self.known.get(&key) {
                        return Some(item(m, s.from as u32));
                    }
                    let opaque = s.paper && self.p.background.is_some();
                    let codec = if opaque { Codec::ProRes } else { Codec::ProResAlpha };
                    let shot = self.p.shot_by_id(*id)?;
                    let name = if s.paper { shot.name.clone() } else { format!("{} no paper", shot.name) };
                    let m = self.add(&name, "mov", Some(len as u32), Kind::Picture, size);
                    let strip = Strip { paper: s.paper, looks: s.looks, ..Strip::new(s.source.clone(), 0, len as u32) };
                    self.jobs.push((m, Job::Movie { strip: Box::new(strip), len: len as u32, codec }));
                    self.known.insert(key, (m, 0));
                    return Some(item(m, s.from as u32));
                }
            }
            Source::Picture(_) | Source::Title(_) if still => {
                let m = self.add(&title, "png", None, Kind::Picture, size);
                self.jobs.push((m, Job::Still(Box::new(Strip { opacity: Keyed::new(1.0), ..bare(s) }))));
                return Some(item(m, need.0));
            }
            // The movie itself, if it does not have to be changed.
            Source::Movie(f)
                if still
                    && s.speed == 1.0
                    && (f.fps - self.p.fps as f64).abs() < 0.005
                    && s.from >= need.0 as f64
                    && s.from + (s.len + need.1) as f64 <= f.frames(self.p.fps) as f64
                    && f.path.is_file() =>
            {
                let (w, h) = (f.width as f32, f.height as f32);
                let fit = (size.0 as f32 / w).min(size.1 as f32 / h);
                let m = match self.known.get(&format!("movie {}", f.id)) {
                    Some(m) => m.0,
                    None => {
                        let len = Some(f.frames(self.p.fps));
                        let path = std::path::absolute(&f.path).unwrap_or_else(|_| f.path.clone());
                        let (name, size) = (f.name.clone(), (f.width, f.height));
                        self.media.push(Media { path, name, len, kind: Kind::Picture, size });
                        self.known.insert(format!("movie {}", f.id), (self.media.len() - 1, 0));
                        self.media.len() - 1
                    }
                };
                return Some(Item { scale: fit * 100.0, ..item(m, s.from.round() as u32) });
            }
            _ => {}
        }
        let (before, after) = self.handles(s, need);
        let mut strip = Self::longer(s, before, after);
        if !strip.opacity.is_keyed() {
            strip.opacity.value = 1.0;
        }
        let len = strip.len;
        let m = self.add(&title, "mov", Some(len), Kind::Picture, size);
        self.jobs.push((m, Job::Movie { strip: Box::new(strip), len, codec: Codec::ProResAlpha }));
        let level = if s.opacity.is_keyed() { 1.0 } else { s.opacity.value.clamp(0.0, 1.0) };
        Some(Item { level, ..item(m, before) })
    }

    /// Another strip needs more of a sound: what is said in a shot may run on
    /// over its last drawing.
    fn lengthen(&mut self, media: usize, to: u32) {
        for (_, job) in self.jobs.iter_mut().filter(|j| j.0 == media) {
            if let Job::Wave { track, len } = job {
                *len = to.max(*len);
                track.strips.iter_mut().for_each(|s| Arc::make_mut(s).len = *len);
                self.media[media].len = Some(*len);
            }
        }
    }

    fn sound(&mut self, t: &Track, s: &Strip, need: (u32, u32)) -> Option<Item> {
        // Nothing to hear.
        let mut alone = Track::new("");
        alone.strips.push(Arc::new(bare(s)));
        let mut cut = Cut::new("");
        cut.audio = vec![alone];
        if Mix::film(self.p, &cut).is_empty() {
            return None;
        }
        let title = s.title(self.p).to_owned();
        let level = t.sound.volume * if s.volume.is_keyed() { 1.0 } else { s.volume.value };
        let plain = !s.volume.is_keyed() && s.fade == [0; 2] && s.speed == 1.0 && s.from.fract() == 0.0;
        let all = s.available(self.p).map_or(0, |a| a.end.ceil() as u32);
        let key = match &s.source {
            Source::Shot(id) => format!("sound of {id}"),
            Source::Sound(c) => format!("sound {}", c.id),
            Source::Movie(m) => format!("sound of {}", m.id),
            Source::Linked(l) => format!("sound of {}", l.id),
            Source::Part(o) => format!("sound of {} {} {}", o.scene.id, o.which.key, o.which.nth),
            _ => return None,
        };
        let (strip, from, key) = if plain && s.from >= need.0 as f64 {
            let len = all.max((s.from + (s.len + need.1) as f64).ceil() as u32).max(1);
            if let Some(&(media, _)) = self.known.get(&key) {
                self.lengthen(media, len);
                return Some(Item { media, from: s.from as u32, scale: 100.0, level });
            }
            (Strip::new(s.source.clone(), 0, len), s.from as u32, Some(key))
        } else {
            let (before, after) = self.handles(s, need);
            let mut strip = Self::longer(s, before, after);
            if !strip.volume.is_keyed() {
                strip.volume.value = 1.0;
            }
            (strip, before, None)
        };
        let len = strip.len;
        let media = self.add(title.rsplit_once('.').map_or(&title, |t| t.0), "wav", Some(len), Kind::Sound, (0, 0));
        if let Some(key) = key {
            self.known.insert(key, (media, 0));
        }
        let mut track = Track::new("");
        track.strips.push(Arc::new(strip));
        self.jobs.push((media, Job::Wave { track: Box::new(track), len }));
        Some(Item { media, from, scale: 100.0, level })
    }

    fn work(&self, media: usize, job: &Job, progress: &Progress) -> Result<(), String> {
        let (p, path) = (self.p, &self.media[media].path);
        let one = |s: &Strip| {
            let mut cut = Cut { looks: self.looks, ..Cut::new("") };
            cut.video[0].strips = vec![Arc::new(s.clone())];
            cut
        };
        let rgba = |cut: &Cut, frame: u32, paper: bool| {
            let s = &cut.video[0].strips[0];
            let px = match (&s.source, paper) {
                (Source::Shot(_), true) => super::final_px(p, cut, frame, true),
                _ => {
                    let m = Moment { black: false, full: true, ..Moment::new(p, cut, frame) };
                    m.picture().expect("nobody can cancel it").to_px()
                }
            };
            px.into_iter().map(unpremultiply).collect::<Vec<_>>().into_flattened()
        };
        match job {
            Job::Movie { strip, len, codec } => {
                let cut = one(strip);
                let (path, size, codec) = (path.as_path(), (p.width, p.height), *codec);
                let at_once = export::at_once(p, Range::Film, 8);
                let movie = Recording { path, size, fps: p.fps, codec, sound: None, at_once };
                movie.write(*len, |f| rgba(&cut, f, codec == Codec::ProRes), progress)
            }
            Job::Still(s) => {
                export::write_png(path, p.width, p.height, &rgba(&one(s), 0, false))?;
                progress.step()
            }
            Job::Wave { track, len } => {
                let mut cut = Cut::new("");
                cut.audio = vec![(**track).clone()];
                let seconds = *len as f64 / p.fps as f64;
                let mut told = export::watching(progress);
                let r = Mix::film(p, &cut).write(path, 0.0, seconds, Bits::Sixteen, &mut told);
                // Whether it was cancelled is said by the step.
                progress.step()?;
                r.map_err(|e| format!("{}: {e}", path.display()))
            }
        }
    }
}

/// Writes the film and all it needs into a new folder within `dir`.
pub fn send(p: &Project, cut: &Cut, dir: &Path, name: &str, progress: &Progress) -> Result<Sent, String> {
    let name = file_name(name);
    let mut folder = dir.join(&name);
    let mut n = 1;
    // Never into something that is there already.
    while folder.exists() {
        n += 1;
        folder = dir.join(format!("{name} {n}"));
    }
    let folder = std::path::absolute(&folder).map_err(|e| e.to_string())?;
    let r = send_to(p, cut, &folder, &name, progress);
    if r.is_err() {
        // It was made just now, and is of no use without the rest.
        let _ = std::fs::remove_dir_all(&folder);
    }
    r
}

fn send_to(p: &Project, cut: &Cut, folder: &Path, name: &str, progress: &Progress) -> Result<Sent, String> {
    let media = folder.join("Media");
    let mut s = Sender {
        p,
        looks: cut.looks,
        dir: media.clone(),
        media: Vec::new(),
        jobs: Vec::new(),
        known: HashMap::new(),
        names: HashSet::new(),
        notes: Vec::new(),
    };
    let text = s.sequence(cut, name);
    let frames = |j: &(usize, Job)| match &j.1 {
        Job::Movie { len, .. } => *len,
        _ => 1,
    };
    let (mix, seconds) = (Mix::film(p, cut), cut.len() as f64 / p.fps.max(1.0) as f64);
    let mixed = cut.is_mixed() && !mix.is_empty();
    let sound = if mixed { export::steps_of_groups(seconds) } else { 0 };
    progress.total.store(s.jobs.iter().map(frames).sum::<u32>() + sound, Ordering::Relaxed);
    std::fs::create_dir_all(&media).map_err(|e| format!("{}: {e}", media.display()))?;
    let _movies = Movies(p);
    for (m, job) in &s.jobs {
        s.work(*m, job, progress)?;
    }
    if mixed {
        export::write_groups(&mix, 0.0, seconds, &folder.join("Mix"), name, Bits::TwentyFour, progress)?;
        s.notes.push(
            "What the mixer does is in the folder Mix: the finished sound, and every group on its own. \
             The clips go over as they were, without groups, pan and effects."
                .into(),
        );
    }
    s.notes.extend(crate::export::without(&mix));
    let file = folder.join(format!("{name}.xml"));
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(Sent { file, notes: s.notes })
}

/// Text inside of XML.
fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn url(path: &Path) -> String {
    let path = path.to_string_lossy();
    // What Windows puts in front of paths that may be long.
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path).replace(std::path::MAIN_SEPARATOR, "/");
    let mut out = String::from("file://localhost");
    if !path.starts_with('/') {
        out.push('/');
    }
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02x}");
        }
    }
    out
}

/// Frames per second as whole numbers: most programs do not know others.
fn rate(fps: f32) -> (u32, bool) {
    let whole = fps.round().max(1.0);
    let ntsc = (fps - whole * 1000.0 / 1001.0).abs() < 0.005 && (fps - whole).abs() > 0.005;
    (whole as u32, ntsc)
}

fn mode(b: BlendMode) -> Option<&'static str> {
    Some(match b {
        BlendMode::Normal => "normal",
        BlendMode::Add => "add",
        BlendMode::Subtract => "subtract",
        BlendMode::Difference => "difference",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::HardLight => "hardlight",
        BlendMode::SoftLight => "softlight",
        BlendMode::Darken => "darken",
        BlendMode::Lighten => "lighten",
        _ => return None,
    })
}

/// A setting of a strip in the way of the format.
fn effect(name: &str, id: &str, kind: &str, media: &str, parameter: (&str, &str, f32, f32)) -> String {
    let (key, title, most, value) = parameter;
    format!(
        "<filter><effect><name>{name}</name><effectid>{id}</effectid><effectcategory>{kind}</effectcategory>\
         <effecttype>{kind}</effecttype><mediatype>{media}</mediatype><parameter><parameterid>{key}</parameterid>\
         <name>{title}</name><valuemin>0</valuemin><valuemax>{most}</valuemax><value>{value}</value></parameter>\
         </effect></filter>\n"
    )
}

/// A strip and where it goes, before it is written.
struct Line<'a> {
    strip: &'a Strip,
    item: Item,
    /// First frame and length of the dissolve into it, and of the one after.
    into: Option<(u32, u32)>,
    out: Option<(u32, u32)>,
    ids: Vec<String>,
}

impl Sender<'_> {
    fn sequence(&mut self, cut: &Cut, name: &str) -> String {
        let (base, ntsc) = rate(self.p.fps);
        if !ntsc && (self.p.fps - base as f32).abs() > 0.005 {
            let fps = self.p.fps;
            self.notes.push(format!("These programs do not know {fps} frames per second, so it goes over as {base}."));
        }
        let rate = format!("<rate><timebase>{base}</timebase><ntsc>{}</ntsc></rate>", yes(ntsc));
        let mut count = 0;
        let mut id = || {
            count += 1;
            format!("clipitem-{count}")
        };
        let mut video: Vec<(&Track, Vec<Line>)> = Vec::new();
        // The sounds of shots and movies come before the sound tracks.
        let mut audio: Vec<(&Track, Vec<Line>)> = Vec::new();
        let ends = |t: &Track, i: usize| {
            let after = (i + 1 < t.strips.len()).then(|| t.dissolve(i + 1)).flatten();
            (t.dissolve(i), after)
        };
        let need = |s: &Strip, (into, out): (Option<(u32, u32)>, Option<(u32, u32)>)| {
            (into.map_or(0, |d| s.start - d.0), out.map_or(0, |d| d.0 + d.1 - s.end()))
        };
        for t in &cut.video {
            let mut lines = Vec::new();
            for (i, s) in t.strips.iter().enumerate() {
                let (into, out) = ends(t, i);
                let shown = Strip { fade: t.fades(i), ..(**s).clone() };
                let item = self.picture(&shown, need(s, (into, out)));
                lines.extend(item.map(|item| Line { strip: s, item, into, out, ids: vec![id()] }));
                if mode(s.blend).is_none() {
                    let note =
                        format!("“{}” is mixed as “{}”, which goes over as Normal.", s.title(self.p), s.blend.label());
                    self.notes.push(note);
                }
            }
            video.push((t, lines));
        }
        for t in cut.video.iter().filter(|t| t.on).chain(&cut.audio) {
            let own = cut.audio.iter().any(|a| std::ptr::eq(a, t));
            let mut lines = Vec::new();
            for (i, s) in t.strips.iter().enumerate().filter(|s| own || !s.1.silent) {
                let (into, out) = ends(t, i);
                let heard = Strip { fade: t.fades(i), ..(**s).clone() };
                let item = self.sound(t, &heard, need(s, (into, out)));
                lines.extend(item.map(|item| Line { strip: s, item, into, out, ids: vec![id(), id()] }));
            }
            if own || !lines.is_empty() {
                audio.push((t, lines));
            }
        }
        let mut written = vec![false; self.media.len()];
        let (w, h) = (self.p.width, self.p.height);
        let mut o =
            String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE xmeml>\n<xmeml version=\"4\">\n");
        let _ = writeln!(
            o,
            "<sequence id=\"sequence-1\">\n<name>{}</name>\n<duration>{}</duration>",
            escape(name),
            cut.len()
        );
        let _ = writeln!(
            o,
            "{rate}\n<timecode>{rate}<string>00:00:00:00</string><frame>0</frame><displayformat>NDF</displayformat></timecode>"
        );
        let _ = writeln!(
            o,
            "<media>\n<video>\n<format><samplecharacteristics>{rate}<width>{w}</width><height>{h}</height>\
             <anamorphic>FALSE</anamorphic><pixelaspectratio>square</pixelaspectratio>\
             <fielddominance>none</fielddominance></samplecharacteristics></format>"
        );
        // Everything that belongs together, by the strip it comes from.
        let mut friends: HashMap<u64, Vec<(bool, usize, usize, String)>> = HashMap::new();
        let group = |s: &Strip| s.link.unwrap_or(s.id);
        for (i, (_, lines)) in video.iter().enumerate() {
            for (k, l) in lines.iter().enumerate() {
                friends.entry(group(l.strip)).or_default().push((true, i + 1, k + 1, l.ids[0].clone()));
            }
        }
        for (i, (_, lines)) in audio.iter().enumerate() {
            for (k, l) in lines.iter().enumerate() {
                for c in 0..2 {
                    friends.entry(group(l.strip)).or_default().push((false, i * 2 + c + 1, k + 1, l.ids[c].clone()));
                }
            }
        }
        // A dissolve is written with the strip after it. If that is not there,
        // because it has no sound, it still belongs to the one before.
        let last = |o: &mut String, lines: &[Line], k: usize, side: Option<usize>| {
            let next = lines.get(k + 1).is_some_and(|n| n.into == lines[k].out);
            if let (Some(d), false) = (lines[k].out, next) {
                transition(o, d, side, &rate);
            }
        };
        // What is soloed here is all that is seen and heard there.
        let (seen, passes): (HashSet<u64>, _) = (cut.active(true).map(|t| t.id).collect(), cut.passes());
        for (t, lines) in &video {
            o.push_str("<track>\n");
            for (k, l) in lines.iter().enumerate() {
                self.clip(&mut o, l, None, &rate, &friends[&group(l.strip)], &mut written);
                last(&mut o, lines, k, None);
            }
            let _ = writeln!(
                o,
                "<enabled>{}</enabled><locked>{}</locked>\n</track>",
                yes(seen.contains(&t.id)),
                yes(t.locked)
            );
        }
        o.push_str("</video>\n<audio>\n<numOutputChannels>2</numOutputChannels>\n");
        o.push_str(
            "<format><samplecharacteristics><depth>16</depth><samplerate>48000</samplerate></samplecharacteristics></format>\n\
             <outputs><group><index>1</index><numchannels>2</numchannels><downmix>0</downmix>\
             <channel><index>1</index></channel><channel><index>2</index></channel></group></outputs>\n",
        );
        for (t, lines) in &audio {
            for side in 0..2 {
                let _ = writeln!(
                    o,
                    "<track currentExplodedTrackIndex=\"{side}\" totalExplodedTrackCount=\"2\" premiereTrackType=\"Stereo\">"
                );
                for (k, l) in lines.iter().enumerate() {
                    self.clip(&mut o, l, Some(side), &rate, &friends[&group(l.strip)], &mut written);
                    last(&mut o, lines, k, Some(side));
                }
                let _ = writeln!(
                    o,
                    "<enabled>{}</enabled><locked>{}</locked><outputchannelindex>{}</outputchannelindex>\n</track>",
                    yes(passes.is_heard(t.id)),
                    yes(t.locked),
                    side + 1
                );
            }
        }
        o.push_str("</audio>\n</media>\n");
        for m in &cut.markers {
            let name = escape(&m.name);
            let _ =
                writeln!(o, "<marker><comment></comment><name>{name}</name><in>{}</in><out>-1</out></marker>", m.frame);
        }
        o.push_str("</sequence>\n</xmeml>\n");
        o
    }

    #[allow(clippy::too_many_arguments)]
    fn clip(
        &self,
        o: &mut String,
        l: &Line,
        side: Option<usize>,
        rate: &str,
        friends: &[(bool, usize, usize, String)],
        written: &mut [bool],
    ) {
        let (s, media) = (l.strip, &self.media[l.item.media]);
        if let Some(d) = l.into {
            transition(o, d, side, rate);
        }
        // Next to a dissolve the strip has no end of its own; the frames under
        // the dissolve count as part of it.
        let before = l.into.map_or(0, |d| s.start - d.0);
        let after = l.out.map_or(0, |d| d.0 + d.1 - s.end());
        let (from, to) = (l.item.from - before, l.item.from + s.len + after);
        let place = |known: bool, v: u32| if known { v as i64 } else { -1 };
        let (start, end) = (place(l.into.is_none(), s.start), place(l.out.is_none(), s.end()));
        let id = &l.ids[side.unwrap_or(0)];
        let stereo = if side.is_some() { " premiereChannelType=\"stereo\"" } else { "" };
        let title = escape(s.title(self.p));
        let all = media.len.unwrap_or(to).max(to);
        let _ = writeln!(
            o,
            "<clipitem id=\"{id}\"{stereo}>\n<name>{title}</name><enabled>{}</enabled><duration>{all}</duration>{rate}\
             <start>{start}</start><end>{end}</end><in>{from}</in><out>{to}</out>",
            yes(s.on)
        );
        if media.len.is_none() {
            o.push_str("<stillframe>TRUE</stillframe>\n");
        }
        if side.is_none() {
            o.push_str("<alphatype>straight</alphatype><pixelaspectratio>square</pixelaspectratio><anamorphic>FALSE</anamorphic>\n");
            let _ = writeln!(o, "<compositemode>{}</compositemode>", mode(s.blend).unwrap_or("normal"));
        }
        let file = l.item.media + 1;
        if std::mem::replace(&mut written[l.item.media], true) {
            let _ = writeln!(o, "<file id=\"file-{file}\"/>");
        } else {
            let (name, place) = (escape(&media.name), url(&media.path));
            let _ = write!(o, "<file id=\"file-{file}\"><name>{name}</name><pathurl>{place}</pathurl>{rate}");
            let _ = write!(o, "<duration>{}</duration>", media.len.unwrap_or(1));
            let (w, h) = media.size;
            let about = match media.kind {
                Kind::Picture => format!(
                    "<video><samplecharacteristics>{rate}<width>{w}</width><height>{h}</height>\
                     <pixelaspectratio>square</pixelaspectratio></samplecharacteristics></video>"
                ),
                Kind::Sound => "<audio><samplecharacteristics><depth>16</depth><samplerate>48000</samplerate>\
                                </samplecharacteristics><channelcount>2</channelcount></audio>"
                    .to_owned(),
            };
            let _ = writeln!(o, "<media>{about}</media></file>");
        }
        match side {
            None => {
                if (l.item.scale - 100.0).abs() > 0.01 {
                    o.push_str(&effect(
                        "Basic Motion",
                        "basic",
                        "motion",
                        "video",
                        ("scale", "Scale", 1000.0, l.item.scale),
                    ));
                }
                if l.item.level < 1.0 {
                    let level = l.item.level * 100.0;
                    o.push_str(&effect("Opacity", "opacity", "motion", "video", ("opacity", "opacity", 100.0, level)));
                }
            }
            Some(side) => {
                let _ = writeln!(
                    o,
                    "<sourcetrack><mediatype>audio</mediatype><trackindex>{}</trackindex></sourcetrack>",
                    side + 1
                );
                if (l.item.level - 1.0).abs() > 1e-4 {
                    let level = l.item.level;
                    let kind = "audiolevels";
                    o.push_str(&effect("Audio Levels", kind, kind, "audio", ("level", "Level", 3.98107, level)));
                }
            }
        }
        for (video, track, index, id) in friends.iter().filter(|_| friends.len() > 1) {
            let kind = if *video { "video" } else { "audio" };
            let _ = writeln!(
                o,
                "<link><linkclipref>{id}</linkclipref><mediatype>{kind}</mediatype><trackindex>{track}</trackindex>\
                 <clipindex>{index}</clipindex></link>"
            );
        }
        o.push_str("</clipitem>\n");
    }
}

fn transition(o: &mut String, (from, len): (u32, u32), side: Option<usize>, rate: &str) {
    let (name, id, kind) = match side {
        None => ("Cross Dissolve", "Cross Dissolve", "video"),
        Some(_) => ("Cross Fade (+3dB)", "KGAudioTransCrossFade3dB", "audio"),
    };
    let _ = writeln!(
        o,
        "<transitionitem>{rate}<start>{from}</start><end>{}</end><alignment>center</alignment><effect><name>{name}</name>\
         <effectid>{id}</effectid><effectcategory>Dissolve</effectcategory><effecttype>transition</effecttype>\
         <mediatype>{kind}</mediatype></effect></transitionitem>",
        from + len
    );
}

fn yes(v: bool) -> &'static str {
    if v {
        "TRUE"
    } else {
        "FALSE"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Instance, Layer, Shot};
    use crate::film::Movie;
    use crate::sound::{Audio, Clip};

    /// What is between the first `<name>` after `from` and its end.
    fn value<'a>(text: &'a str, name: &str) -> &'a str {
        let a = text.find(&format!("<{name}>")).unwrap_or_else(|| panic!("{name} in {text}")) + name.len() + 2;
        &text[a..a + text[a..].find('<').unwrap()]
    }
    fn clips(text: &str) -> Vec<&str> {
        text.split("<clipitem ").skip(1).map(|c| c.split("</clipitem>").next().unwrap()).collect()
    }
    /// Start, end, in and out.
    fn times(clip: &str) -> [i64; 4] {
        ["start", "end", "in", "out"].map(|n| value(clip, n).parse().unwrap())
    }

    /// Every element is closed in the right order.
    fn well_formed(text: &str) {
        let mut open: Vec<&str> = Vec::new();
        for part in text.split('<').skip(1) {
            let tag = part.split('>').next().unwrap();
            assert!(part.contains('>') && !part.split('>').nth(1).unwrap().contains('&') || part.contains(';'));
            if tag.starts_with(['?', '!']) || tag.ends_with('/') {
                continue;
            }
            match tag.strip_prefix('/') {
                Some(t) => assert_eq!(open.pop(), Some(t)),
                None => open.push(tag.split(' ').next().unwrap()),
            }
        }
        assert!(open.is_empty());
    }

    fn painted(name: &str, len: u32, blue: u8) -> Arc<Shot> {
        let r = crate::geom::IRect::from_size(64, 32);
        let one = |i: u32| {
            let px = vec![[20 + i as u8 * 10, 0, blue, 255]; r.area()];
            Instance::new(Arc::new(crate::image::Image::from_pixels(r, &px)), 1)
        };
        let mut s = Shot::new(name);
        s.layers = vec![Arc::new(Layer::with_instances("L", 0, (0..len).map(one).collect()))];
        Arc::new(s)
    }

    #[test]
    fn other_programs_get_the_same_film() {
        if !export::has_ffmpeg() {
            return;
        }
        let mut p = Project::new("p", 64, 32, 24.0);
        p.shots = vec![painted("A/1 <x>", 20, 0), painted("B", 20, 200)];
        let tone = |i: usize| [if i % 100 < 50 { 8000 } else { -8000 }; 2];
        let clip = Arc::new(Clip::from_audio("music.mp3", Audio::new(48_000, (0..96_000).map(tone).collect())));
        p.shot_mut(1).sounds = vec![crate::sound::Sound::new(clip.clone(), 0)];
        let mut c = Cut::from_shots(&p);
        let (a, b) = (c.video[0].strips[0].id, c.video[0].strips[1].id);
        c.trim(&p, a, super::super::Edge::End, -6, super::super::Trim::Ripple);
        c.trim(&p, b, super::super::Edge::Start, 5, super::super::Trim::Ripple);
        c.strip_mut(b).unwrap().dissolve = 4;
        // The first shot again, slowly, moving in, and fading out.
        let mut again = Strip::of_shot(&p.shots[0], c.len());
        (again.speed, again.len, again.fade, again.whole) = (0.5, 40, [0, 10], false);
        again.view.add_key(0, crate::camera::Pose::default());
        again.view.add_key(39, crate::camera::Pose { zoom: 2.0, ..Default::default() });
        let mut music = Strip::new(Source::Sound(clip), 3, 30);
        (music.from, music.volume.value) = (7.0, 0.5);
        let title = crate::film::Title { text: "A & B".into(), ..Default::default() };
        let mut title = Strip::new(Source::Title(Arc::new(title)), 70, 12);
        title.opacity.value = 0.4;
        title.blend = BlendMode::Hue;
        let at = [super::super::Place::video(0), super::super::Place::audio(0), super::super::Place::video(0)];
        c.place(at.into_iter().zip([again, music, title]).collect(), false);
        c.markers.push(crate::film::Marker { frame: 9, name: "Look".into(), tag: 0 });

        let dir = std::env::temp_dir().join(format!("anima send {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let progress = Progress::default();
        let sent = send(&p, &c, &dir, "My film", &progress).unwrap();
        assert_eq!(progress.done.load(Ordering::Relaxed), progress.total.load(Ordering::Relaxed));
        assert_eq!(sent.file, dir.join("My film").join("My film.xml"));
        assert!(sent.notes.len() == 1 && sent.notes[0].contains("Hue"), "{:?}", sent.notes);
        let text = std::fs::read_to_string(&sent.file).unwrap();
        well_formed(&text);
        let clips = clips(&text);
        assert_eq!(clips.len(), 4 + 2 * 2, "{text}");
        assert_eq!((value(clips[0], "name"), value(clips[3], "name")), ("A/1 &lt;x&gt;", "A &amp; B"));
        // Two frames of the dissolve on each side.
        assert_eq!(times(clips[0]), [0, -1, 0, 16]);
        assert_eq!(times(clips[1]), [-1, 29, 3, 20]);
        assert!(text.contains("<start>12</start><end>16</end><alignment>center"));
        assert_eq!(times(clips[2])[..2], [29, 69]);
        assert_eq!(times(clips[3])[..2], [70, 82]);
        assert_eq!(value(clips[3], "value"), "40");
        // Sound of the second shot, linked with its picture, then the music.
        assert_eq!(times(clips[4]), [-1, 29, 3, 20]);
        assert_eq!(clips[1].matches("<linkclipref>").count(), 3);
        assert_eq!((times(clips[6]), value(clips[6], "value")), ([3, 33, 7, 37], "0.5"));

        // The files show what the film shows.
        let place = |clip: &str| {
            let id = clip.split("<file id=\"").nth(1).unwrap().split('"').next().unwrap();
            let file = text.split(&format!("<file id=\"{id}\">")).nth(1).unwrap();
            let path = value(file, "pathurl").strip_prefix("file://localhost").unwrap();
            assert!(!path.contains(' '));
            PathBuf::from(path.replace("%20", " ").replace("%28", "(").replace("%29", ")"))
        };
        let colour = |path: &Path, frame: u32| {
            let m = Movie::open(path).unwrap();
            let px = m.full(frame, 24.0).unwrap();
            px.2[64 * 16 + 32]
        };
        let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 5);
        let (first, second, slow) = (place(clips[0]), place(clips[1]), place(clips[2]));
        assert_eq!(first, sent.file.parent().unwrap().join("Media").join("A-1 -x-.mov"));
        for f in [0, 7, 11] {
            let (got, want) = (colour(&first, f), super::super::final_px(&p, &c, f, true)[64 * 16 + 32]);
            assert!(near(got, want), "{f}: {got:?} {want:?}");
        }
        for f in [16, 20, 28] {
            let from = times(clips[1])[2] as u32 + f - 12;
            let (got, want) = (colour(&second, from), super::super::final_px(&p, &c, f, true)[64 * 16 + 32]);
            assert!(near(got, want), "{f}: {got:?} {want:?}");
        }
        for f in [29, 45, 58, 63, 68] {
            let from = times(clips[2])[2] as u32 + f - 29;
            let (got, want) = (colour(&slow, from), super::super::final_px(&p, &c, f, true)[64 * 16 + 32]);
            assert!(near(got.map(|v| v), want) || near([got[0], got[1], got[2], 255], want), "{f}: {got:?} {want:?}");
        }
        // The next one gets a folder of its own.
        let next = send(&p, &c, &dir, "My film", &Progress::default()).unwrap();
        assert_eq!(next.file, dir.join("My film 2").join("My film.xml"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_sound_is_written_once_and_solo_is_kept() {
        let mut p = Project::new("p", 64, 32, 24.0);
        p.shots = vec![painted("A", 20, 0)];
        // What is said goes on for longer than the drawings.
        let clip = Arc::new(Clip::from_audio("line.wav", Audio::new(2400, vec![[9000; 2]; 2400 * 5])));
        p.shot_mut(0).sounds = vec![crate::sound::Sound::new(clip, 0)];
        let shot = p.shots[0].clone();
        let mut c = Cut::new("a");
        [true, false].into_iter().for_each(|v| c.add_track(v));
        let strip = |start, len| Strip { len, whole: false, ..Strip::of_shot(&shot, start) };
        c.place(
            vec![(super::super::Place::audio(0), strip(0, 12)), (super::super::Place::audio(1), strip(20, 70))],
            false,
        );
        (c.audio[1].solo, c.video[0].solo) = (true, true);
        let dir = std::env::temp_dir().join(format!("anima send once {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sent = send(&p, &c, &dir, "film", &Progress::default()).unwrap();
        let text = std::fs::read_to_string(&sent.file).unwrap();
        well_formed(&text);
        let waves: Vec<_> = std::fs::read_dir(sent.file.parent().unwrap().join("Media")).unwrap().flatten().collect();
        assert_eq!(waves.len(), 1);
        let long = Clip::read(&waves[0].path()).unwrap().audio().seconds();
        assert!((long - 70.0 / 24.0).abs() < 0.01, "as long as the longest needs it: {long}");
        assert!(text.contains("<duration>70</duration>"), "{text}");
        // Every sound track is there for the left and for the right.
        let (video, audio) = text.split_once("</video>").unwrap();
        let on = |t: &str| -> Vec<bool> {
            t.split("<enabled>").skip(1).filter(|e| e.contains("<locked>")).map(|e| e.starts_with("TRUE")).collect()
        };
        let tracks = |t: &str| t.split("</track>").filter_map(|t| on(t).pop()).collect::<Vec<_>>();
        assert_eq!((tracks(video), tracks(audio)), (vec![true, false], vec![false, false, true, true]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn other_programs_get_no_looks_if_they_are_off() {
        if !export::has_ffmpeg() {
            return;
        }
        use crate::comp::{Kind, Look, Node};
        let mut p = Project::new("p", 64, 32, 24.0);
        p.shots = vec![painted("A", 4, 200), painted("B", 4, 100)];
        let mut look = Look::new("dark");
        let id = look.add(Node::new(Kind::Levels, [0.0; 2]));
        look.node_mut(id).unwrap().set_number("high", 60.0);
        assert!(look.insert_in(look.links[0], id));
        p.film_look = Some(look.id);
        p.looks = vec![Arc::new(look)];
        let mut c = Cut::from_shots(&p);
        // One that is taken as it is, and one that is made anew.
        let second = c.video[0].strips[1].id;
        c.strip_mut(second).unwrap().view.value.zoom = 1.5;
        let dir = std::env::temp_dir().join(format!("anima send looks {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut seen = Vec::new();
        for looks in [Looks::All, Looks::None] {
            c.looks = looks;
            let sent = send(&p, &c, &dir, "film", &Progress::default()).unwrap();
            for (name, at) in [("A.mov", 1), ("B.mov", 5)] {
                let m = Movie::open(&sent.file.parent().unwrap().join("Media").join(name)).unwrap();
                let (got, want) = (m.full(1, 24.0).unwrap().2[16 * 64 + 32], super::super::final_px(&p, &c, at, true));
                let want = want[16 * 64 + 32];
                assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 5), "{name} {looks:?}: {got:?} {want:?}");
                seen.push(got[2]);
            }
        }
        assert!(seen[0] + 50 < seen[2] && seen[1] + 30 < seen[3], "{seen:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_places_and_rates() {
        assert_eq!(
            (file_name(" a/b:c?. "), file_name(".."), file_name("…é")),
            ("a-b-c-".into(), "Untitled".into(), "…é".into())
        );
        assert_eq!(url(Path::new("/a b/é&.mov")), "file://localhost/a%20b/%c3%a9%26.mov");
        assert_eq!(
            (rate(24.0), rate(23.976), rate(29.97), rate(12.0)),
            ((24, false), (24, true), (30, true), (12, false))
        );
        assert_eq!(rate(12.5), (13, false));
    }
}

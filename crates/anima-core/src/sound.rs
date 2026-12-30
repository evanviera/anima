//! Sound: files, and mixing them for playback and movies.
//!
//! A [`Clip`] is a sound file, a [`Sound`] is a clip placed on the timeline.
//! The file stays where it is; the project remembers its path. Only sounds that
//! have no file of their own, such as recordings, are part of the project.
//! They are decoded when they are first needed.

use crate::big::Big;
use crate::doc::{Project, MAX_FRAME};
use crate::film::{movie, Cut, Source, Strip, Track};
use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::TrackType;
use symphonia::core::io::{MediaSource, MediaSourceStream};

/// File name endings that can be imported.
pub const EXTENSIONS: [&str; 12] =
    ["wav", "mp3", "m4a", "aac", "flac", "ogg", "oga", "aif", "aiff", "mp4", "mov", "wave"];

/// Decoded sound, always stereo.
#[derive(Debug, Default)]
pub struct Audio {
    pub rate: u32,
    pub frames: Big<[i16; 2]>,
    /// Lowest and highest value of every [`PEAK`] frames, for drawing.
    peaks: Vec<(i16, i16)>,
}

const PEAK: usize = 256;
/// Four hours at 48 kHz. Longer files are cut off.
pub(crate) const MAX_FRAMES: usize = 4 * 3600 * 48_000;

impl Audio {
    pub fn new(rate: u32, frames: Vec<[i16; 2]>) -> Audio {
        let peaks = frames
            .chunks(PEAK)
            .map(|c| c.iter().flatten().fold((i16::MAX, i16::MIN), |r, v| (r.0.min(*v), r.1.max(*v))))
            .collect();
        Audio { rate: rate.max(1), frames: Big::new(frames), peaks }
    }

    pub fn seconds(&self) -> f64 {
        self.frames.len() as f64 / self.rate.max(1) as f64
    }

    /// Lowest and highest value (-1..=1) between two times.
    pub fn peak(&self, from: f64, to: f64) -> Option<(f32, f32)> {
        let at = |t: f64| (t * self.rate as f64).max(0.0) as usize;
        let (a, b) = (at(from), at(to).max(at(from) + 1));
        let range = |v: (i16, i16)| (v.0 as f32 / 32768.0, v.1 as f32 / 32768.0);
        let widest = |r: (i16, i16), v: (i16, i16)| (r.0.min(v.0), r.1.max(v.1));
        if b <= a + 2 * PEAK {
            let part = self.frames.get(a..b.min(self.frames.len()))?;
            let part = part.iter().map(|f| (f[0].min(f[1]), f[0].max(f[1])));
            return part.reduce(widest).map(range);
        }
        let part = self.peaks.get(a / PEAK..(b / PEAK).min(self.peaks.len()))?;
        part.iter().copied().reduce(widest).map(range)
    }
}

/// Where the file of a sound is.
enum Home {
    Disk(PathBuf),
    /// The first sound track of this movie.
    Movie(PathBuf),
    Project(Vec<u8>),
}

/// A sound file.
pub struct Clip {
    pub id: u64,
    pub name: String,
    home: Home,
    /// Or why it cannot be heard.
    audio: OnceLock<Result<Audio, String>>,
}

impl std::fmt::Debug for Clip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.home {
            Home::Disk(path) | Home::Movie(path) => write!(f, "Clip({}, {})", self.name, path.display()),
            Home::Project(file) => write!(f, "Clip({}, {} bytes)", self.name, file.len()),
        }
    }
}

fn new_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Clip {
    /// One that is part of the project, because there is no other file of it.
    /// Does not look into it.
    pub fn new(name: impl Into<String>, file: Vec<u8>) -> Clip {
        Clip { id: new_id(), name: name.into(), home: Home::Project(file), audio: OnceLock::new() }
    }

    /// One that stays where it is, whether it is there or not.
    pub fn at(path: &Path) -> Clip {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
        Clip { id: new_id(), name: name.into(), home: Home::Disk(path), audio: OnceLock::new() }
    }

    /// One that is decoded already, without a file.
    #[cfg(test)]
    pub(crate) fn from_audio(name: &str, audio: Audio) -> Clip {
        let clip = Clip::new(name, Vec::new());
        let _ = clip.audio.set(Ok(audio));
        clip
    }

    /// The sound of a movie, which stays in there.
    pub fn of_movie(path: &Path) -> Clip {
        let clip = Clip::at(path);
        Clip { home: Home::Movie(path.into()), ..clip }
    }

    pub fn is_of_movie(&self) -> bool {
        matches!(self.home, Home::Movie(_))
    }

    /// Like [`Clip::at`], but makes sure that it can be played. Slow.
    pub fn read(path: &Path) -> Result<Clip, String> {
        let clip = Clip::at(path);
        match clip.decoded() {
            Ok(_) => Ok(clip),
            Err(e) => Err(e.clone()),
        }
    }

    /// Where the file is, unless it is part of the project or of a movie.
    pub fn path(&self) -> Option<&Path> {
        match &self.home {
            Home::Disk(path) => Some(path),
            Home::Movie(_) | Home::Project(_) => None,
        }
    }

    /// The file, if it is part of the project.
    pub fn inside(&self) -> Option<&[u8]> {
        match &self.home {
            Home::Disk(_) | Home::Movie(_) => None,
            Home::Project(file) => Some(file),
        }
    }

    /// Whether the file at `path` is the same as the one in the project.
    pub fn is_copy_of(&self, path: &Path) -> bool {
        let Some(file) = self.inside().filter(|f| !f.is_empty()) else { return false };
        let same_size = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == file.len() as u64);
        same_size && std::fs::read(path).is_ok_and(|f| f == file)
    }

    fn decoded(&self) -> &Result<Audio, String> {
        self.audio.get_or_init(|| match &self.home {
            Home::Disk(path) => {
                let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                decode(Box::new(file), path.extension().and_then(|e| e.to_str()))
            }
            Home::Movie(path) => movie::sound(path),
            Home::Project(file) => {
                let ending = Path::new(&self.name).extension().and_then(|e| e.to_str());
                decode(Box::new(Cursor::new(file.clone())), ending)
            }
        })
    }

    /// The decoded sound. Slow the first time; silent if it cannot be read.
    pub fn audio(&self) -> &Audio {
        static SILENCE: LazyLock<Audio> = LazyLock::new(|| Audio::new(48_000, Vec::new()));
        self.decoded().as_ref().unwrap_or(&SILENCE)
    }

    /// The decoded sound if it is there already.
    pub fn ready(&self) -> Option<&Audio> {
        self.audio.get()?.as_ref().ok()
    }

    /// Why it cannot be heard, if somebody has tried.
    pub fn lost(&self) -> Option<&str> {
        self.audio.get()?.as_ref().err().map(String::as_str)
    }
}

fn decode(file: Box<dyn MediaSource>, ending: Option<&str>) -> Result<Audio, String> {
    // Damaged files must never take the program down with them.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_inner(file, ending)));
    result.unwrap_or_else(|_| Err("the sound file is damaged".into()))
}

fn decode_inner(mut file: Box<dyn MediaSource>, ending: Option<&str>) -> Result<Audio, String> {
    let begins = crate::mp4::sound_begins(&mut *file).unwrap_or(0.0);
    file.rewind().map_err(|e| e.to_string())?;
    let mut hint = Hint::new();
    if let Some(e) = ending {
        hint.with_extension(e);
    }
    let stream = MediaSourceStream::new(file, Default::default());
    let unknown = |e: Error| match e {
        Error::Unsupported(_) | Error::IoError(_) => "this kind of sound file is not supported".to_owned(),
        e => e.to_string(),
    };
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, Default::default(), Default::default())
        .map_err(unknown)?;
    let track = format.default_track(TrackType::Audio).ok_or("there is no sound in this file")?;
    let id = track.id;
    let params = track.codec_params.as_ref().and_then(|c| c.audio()).ok_or("there is no sound in this file")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(unknown)?;
    let (mut rate, mut out, mut part) = (0, Vec::new(), Vec::<i16>::new());
    // What was read before an error is still good.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                rate = buffer.spec().rate();
                let n = buffer.num_planes().max(1);
                buffer.copy_to_vec_interleaved(&mut part);
                out.extend(part.chunks_exact(n).map(|f| [f[0], f[n.min(2) - 1]]));
            }
            Err(Error::DecodeError(_)) => {}
            Err(_) => break,
        }
        if out.len() > MAX_FRAMES {
            break;
        }
    }
    let before = (begins * rate as f64).round() as usize;
    out.drain(..before.min(out.len()));
    if rate == 0 || out.is_empty() {
        return Err("there is no sound in this file".into());
    }
    Ok(Audio::new(rate, out))
}

/// A clip on the timeline.
#[derive(Clone, Debug)]
pub struct Sound {
    pub id: u64,
    pub clip: Arc<Clip>,
    /// Frame at which the file begins. May be negative.
    pub start: i64,
    /// 1 is as recorded.
    pub volume: f32,
    pub muted: bool,
}

impl Sound {
    pub const MAX_VOLUME: f32 = 4.0;

    pub fn new(clip: Arc<Clip>, start: i64) -> Sound {
        let limit = MAX_FRAME as i64;
        Sound { id: new_id(), clip, start: start.clamp(-limit, limit), volume: 1.0, muted: false }
    }
    /// The same with an id of its own.
    pub fn copy(&self) -> Sound {
        Sound { id: new_id(), ..self.clone() }
    }
}

/// One clip in a [`Mix`]. All times are in seconds on the clock of the mix.
#[derive(Clone)]
struct Part {
    clip: Arc<Clip>,
    /// When its position in the file is `begin`.
    at: f64,
    begin: f64,
    /// Below 0 it runs backwards. Never 0.
    speed: f64,
    /// It is only heard between these.
    from: f64,
    to: f64,
    gain: f32,
    /// Each makes it louder or quieter over time.
    curves: Vec<Curve>,
}

/// How loud a part is over time.
#[derive(Clone)]
struct Curve {
    /// When the first point is.
    from: f64,
    /// Points per second. Below 0 they go backwards.
    rate: f64,
    points: Arc<[f32]>,
}

impl Curve {
    fn at(&self, time: f64) -> f32 {
        let pos = ((time - self.from) * self.rate).clamp(0.0, (self.points.len() - 1) as f64);
        let i = pos as usize;
        let (a, b) = (self.points[i], self.points[(i + 1).min(self.points.len() - 1)]);
        a + (b - a) * (pos - i as f64) as f32
    }
}

/// How loud a strip is at the start of a frame of the film. `into` and `out`
/// are the dissolves at its ends.
fn level(s: &Strip, frame: u32, into: Option<(u32, u32)>, out: Option<(u32, u32)>) -> f32 {
    let n = frame as i64 - s.start as i64;
    let mut v = s.volume.at(n as i32).clamp(0.0, Track::MAX_VOLUME);
    let part = |a: i64, len: u32| if len == 0 { 1.0 } else { (a as f32 / len as f32).clamp(0.0, 1.0) };
    if (0..=s.len as i64).contains(&n) {
        v *= part(n, s.fade[0]) * part(s.len as i64 - n, s.fade[1]);
    }
    // Two sounds are as loud as one while they change over like this.
    let turn = |k: f32| (k * std::f32::consts::FRAC_PI_2).sin();
    if let Some((from, len)) = into {
        v *= turn(part(frame as i64 - from as i64, len));
    }
    if let Some((from, len)) = out {
        v *= turn(1.0 - part(frame as i64 - from as i64, len));
    }
    v
}

/// All sounds of a shot or project, ready to be played.
#[derive(Clone, Default)]
pub struct Mix {
    parts: Vec<Part>,
}

/// How the film of a scene runs in ours: second `x` of ours is second
/// `begin + (x - at) * speed` of the scene.
struct Inner {
    at: f64,
    begin: f64,
    speed: f64,
}

impl Inner {
    fn when(&self, t: f64) -> f64 {
        self.at + (t - self.begin) / self.speed
    }
}

/// What is heard in the films of scenes. A scene that was broken up has many
/// clips, and all of them are parts of the same film.
#[derive(Default)]
struct Scenes(HashMap<*const Cut, (Arc<Cut>, Mix)>);

impl Scenes {
    fn heard(&mut self, p: &Project, cut: &Arc<Cut>) -> &Mix {
        let key = Arc::as_ptr(cut);
        if !self.0.contains_key(&key) {
            let mix = Mix::film_with(p, cut, self);
            self.0.insert(key, (cut.clone(), mix));
        }
        &self.0[&key].1
    }
}

impl Mix {
    /// Adds what is heard in a scene during some seconds of our film.
    fn add_inner(&mut self, scene: &Mix, inner: &Inner, seconds: Range<f64>, gain: f32, curve: &Option<Curve>) {
        let (when, speed) = (|t| inner.when(t), inner.speed);
        for part in &scene.parts {
            let ends = [when(part.from), when(part.to)];
            let (from, to) = (ends[0].min(ends[1]).max(seconds.start), ends[0].max(ends[1]).min(seconds.end));
            let gain = part.gain * gain;
            if gain <= 0.0 || from >= to {
                continue;
            }
            let turned = |c: &Curve| Curve { from: when(c.from), rate: c.rate * speed, points: c.points.clone() };
            self.parts.push(Part {
                at: inner.at,
                begin: part.begin + (inner.begin - part.at) * part.speed,
                speed: part.speed * speed,
                from,
                to,
                gain,
                curves: part.curves.iter().map(turned).chain(curve.clone()).collect(),
                clip: part.clip.clone(),
            });
        }
    }

    fn add(&mut self, sounds: &[Sound], fps: f64, offset: i64, from: f64, to: f64) {
        for s in sounds.iter().filter(|s| !s.muted && s.volume > 0.0) {
            let at = (s.start + offset) as f64 / fps;
            let clip = s.clip.clone();
            self.parts.push(Part { clip, at, begin: 0.0, speed: 1.0, from, to, gain: s.volume, curves: Vec::new() });
        }
    }

    /// A strip of the film: the `i`th of a track.
    fn add_strip(&mut self, p: &Project, t: &Track, i: usize, gain: f32, scenes: &mut Scenes) {
        let (s, fps) = (&t.strips[i], p.fps.max(1.0) as f64);
        if !s.on || s.speed == 0.0 {
            return;
        }
        // Dissolves begin before the strip and end after it.
        let (into, out) = (t.dissolve(i), (i + 1 < t.strips.len()).then(|| t.dissolve(i + 1)).flatten());
        let from = into.map_or(s.start, |d| d.0);
        let to = out.map_or(s.end(), |d| d.0 + d.1);
        let curve = (s.volume.is_keyed() || s.fade != [0; 2] || into.is_some() || out.is_some()).then(|| {
            // From the last key on it stays as loud as it is, however long.
            let last = s.volume.keys().last().map_or(0, |k| k.frame.max(0) as u32 + 1);
            let still = (s.fade[1] == 0 && out.is_none()).then(|| s.start + last.max(s.fade[0]));
            let end = still.map_or(to, |f| f.max(into.map_or(0, |d| d.0 + d.1)).clamp(from, to));
            let points = (from..=end).map(|f| level(s, f, into, out)).collect();
            Curve { from: from as f64 / fps, rate: fps, points }
        });
        let gain = gain * if curve.is_some() { 1.0 } else { s.volume.value };
        let mut add = |clip: &Arc<Clip>, begin: f64, gain: f32| {
            let (at, from, to) = (s.start as f64 / fps, from as f64 / fps, to as f64 / fps);
            let curves = curve.iter().cloned().collect();
            let part = Part { clip: clip.clone(), at, begin, speed: s.speed, from, to, gain, curves };
            if gain > 0.0 {
                self.parts.push(part);
            }
        };
        match &s.source {
            Source::Sound(c) => add(c, s.from / fps, gain),
            Source::Movie(m) => m.sound.iter().for_each(|c| add(c, s.from / fps, gain)),
            Source::Shot(id) => {
                let sounds = p.shot_by_id(*id).map(|s| &s.sounds[..]).unwrap_or(&[]);
                for o in sounds.iter().filter(|o| !o.muted) {
                    add(&o.clip, (s.from - o.start as f64) / fps, gain * o.volume);
                }
            }
            Source::Linked(l) => {
                let Some(l) = l.loaded() else { return };
                let inner = Inner { at: s.start as f64 / fps, begin: s.from / fps, speed: s.speed };
                let mix = scenes.heard(&l.project, &l.cut);
                self.add_inner(mix, &inner, from as f64 / fps..to as f64 / fps, gain, &curve);
            }
            Source::Part(o) => {
                let Some(l) = o.scene.loaded() else { return };
                let (at, seconds) = (s.start as f64 / fps, from as f64 / fps..to as f64 / fps);
                // The film of the scene as long as it shows this clip, and only
                // the clip where the scene leaves out what is seen here.
                let own = s.from * l.project.fps.max(1.0) as f64 / fps;
                for r in o.heard(&l, own, s.speed) {
                    let inner = Inner { at, begin: r.begin, speed: r.speed };
                    let ends = [inner.when(r.heard.start), inner.when(r.heard.end)];
                    let start = ends[0].min(ends[1]).max(seconds.start);
                    let end = ends[0].max(ends[1]).min(seconds.end);
                    if start < end {
                        self.add_inner(scenes.heard(&l.project, &r.cut), &inner, start..end, gain, &curve);
                    }
                }
            }
            Source::Picture(_) | Source::Title(_) => {}
        }
    }

    /// Lowest and highest value (-1..=1) between two times, as far as it can be
    /// told without mixing: the widest of all that is heard there.
    pub fn peak(&self, from: f64, to: f64) -> Option<(f32, f32)> {
        let heard = self.parts.iter().filter(|p| p.from < to && p.to > from);
        let of = |p: &Part| {
            let (a, b) = (from.max(p.from), to.min(p.to));
            let at = |t: f64| p.begin + (t - p.at) * p.speed;
            let (start, end) = (at(a).min(at(b)), at(a).max(at(b)));
            let (low, high) = p.clip.ready().filter(|_| end > 0.0)?.peak(start.max(0.0), end)?;
            let gain = p.curves.iter().fold(p.gain, |g, c| g * c.at((a + b) / 2.0));
            Some((low * gain, high * gain))
        };
        heard.filter_map(of).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// The film. Its frame 0 is at 0 seconds.
    pub fn film(p: &Project, cut: &Cut) -> Mix {
        Mix::film_with(p, cut, &mut Scenes::default())
    }

    fn film_with(p: &Project, cut: &Cut, scenes: &mut Scenes) -> Mix {
        let mut m = Mix::default();
        for t in cut.active(true) {
            (0..t.strips.len()).filter(|i| !t.strips[*i].silent).for_each(|i| m.add_strip(p, t, i, 1.0, scenes));
        }
        for t in cut.active(false) {
            (0..t.strips.len()).for_each(|i| m.add_strip(p, t, i, t.volume, scenes));
        }
        m
    }

    /// One strip on its own, as it is in the film, for looking at its sound.
    pub fn source(p: &Project, source: &Source) -> Mix {
        let mut t = Track::new("");
        t.strips.push(Arc::new(Strip::new(source.clone(), 0, MAX_FRAME)));
        let mut m = Mix::default();
        m.add_strip(p, &t, 0, 1.0, &mut Scenes::default());
        m
    }

    /// What the sound tracks of the film have to say while a shot is drawn
    /// that `place` shows. The frame 0 of that shot is at `zero` seconds, and
    /// only what is within `heard` counts.
    fn add_film(&mut self, p: &Project, cut: &Cut, place: &Strip, zero: f64, heard: Range<f64>) {
        let Some(shift) = place.shift() else { return };
        let (mut m, mut scenes, fps) = (Mix::default(), Scenes::default(), p.fps.max(1.0) as f64);
        let shift = shift / fps + zero;
        // Frames of the film that are heard. A dissolve may reach as far as its
        // neighbours do.
        let (from, to) = ((heard.start - shift) * fps, (heard.end - shift) * fps);
        for t in cut.active(false) {
            let first = t.strips.partition_point(|s| (s.end() as f64) < from).saturating_sub(1);
            let last = (t.strips.partition_point(|s| (s.start as f64) <= to) + 1).min(t.strips.len());
            // The sounds of the shot itself are there already.
            let own = |i: &usize| t.strips[*i].source == place.source;
            (first..last).filter(|i| !own(i)).for_each(|i| m.add_strip(p, t, i, t.volume, &mut scenes));
        }
        for mut part in m.parts {
            part.at += shift;
            part.from = (part.from + shift).max(heard.start);
            part.to = (part.to + shift).min(heard.end);
            part.curves.iter_mut().for_each(|c| c.from += shift);
            if part.from < part.to {
                self.parts.push(part);
            }
        }
    }

    /// What is heard in one shot. Its frame 0 is at 0 seconds. With a strip of
    /// the film that shows it, the sound tracks are heard as well.
    pub fn shot(p: &Project, shot: usize, place: Option<&Strip>) -> Mix {
        let (mut m, fps) = (Mix::default(), p.fps.max(1.0) as f64);
        let s = &p.shots[shot];
        m.add(&s.sounds, fps, 0, f64::MIN, f64::MAX);
        let offset = s.range().start as i64 - p.shot_start(shot) as i64;
        m.add(&p.sounds, fps, offset, f64::MIN, f64::MAX);
        if let (Some(cut), Some(place)) = (p.cut(), place) {
            m.add_film(p, cut, place, 0.0, f64::MIN..f64::MAX);
        }
        m
    }

    /// The whole project as it plays, shot after shot. See [`Mix::pieces`].
    pub fn project(p: &Project, film: bool, seen: Option<&Strip>) -> Mix {
        let all: Vec<_> = p.shots.iter().map(|s| s.range()).enumerate().collect();
        Mix::pieces(p, &all, film, seen)
    }

    /// Frames of shots, one stretch after the other. The first frame of them is
    /// at 0 seconds. With `film`, every shot comes with what the sound tracks of
    /// the film have there: where `seen` shows it, or else where it comes first.
    pub fn pieces(p: &Project, pieces: &[(usize, Range<u32>)], film: bool, seen: Option<&Strip>) -> Mix {
        let (mut m, fps) = (Mix::default(), p.fps.max(1.0) as f64);
        let mut start = 0;
        for (shot, r) in pieces {
            let s = &p.shots[*shot];
            let end = start + r.len() as i64;
            let (from, to) = (start as f64 / fps, end as f64 / fps);
            m.add(&s.sounds, fps, start - r.start as i64, from, to);
            if let Some(cut) = p.cut().filter(|_| film) {
                let seen = seen.filter(|o| o.source == Source::Shot(s.id));
                let there = cut.strip_with(s.id, r, seen.map(|s| s.id)).map(|s| &**s);
                if let Some(place) = there.or(seen).or_else(|| cut.first_of(s.id).map(|s| &**s)) {
                    m.add_film(p, cut, place, from - r.start as f64 / fps, from..to);
                }
            }
            // Where this is while all of the project plays.
            let usual = p.shot_start(*shot) as i64 + r.start as i64 - s.range().start as i64;
            m.add(&p.sounds, fps, start - usual, from, to);
            start = end;
        }
        m
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// What was meant to be heard but cannot be, one name each. Reads all of it.
    pub fn lost(&self) -> Vec<String> {
        self.prepare();
        let mut names: Vec<String> =
            self.parts.iter().filter(|p| p.clip.lost().is_some()).map(|p| p.clip.name.clone()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// Decodes everything, so that [`Mix::render`] never has to wait.
    pub fn prepare(&self) {
        self.parts.iter().for_each(|p| {
            p.clip.audio();
        });
    }

    /// Fills `out` with what is heard from `time` on. Clips that are not
    /// decoded yet are left out.
    pub fn render(&self, time: f64, rate: u32, out: &mut [[f32; 2]]) {
        out.fill([0.0; 2]);
        let step = 1.0 / rate.max(1) as f64;
        for p in &self.parts {
            let Some(audio) = p.clip.ready() else { continue };
            let n = audio.frames.len() as i64;
            // The samples during which this part is heard.
            let ends = [0.0, audio.seconds()].map(|s| p.at + (s - p.begin) / p.speed);
            let (start, end) = (ends[0].min(ends[1]).max(p.from), ends[0].max(ends[1]).min(p.to));
            let first = (((start - time) / step).ceil().max(0.0) as usize).min(out.len());
            let last = (((end - time) / step).ceil().max(0.0) as usize).min(out.len());
            let at = |i: i64| audio.frames[i.clamp(0, n - 1) as usize];
            let gain = p.gain / 32768.0;
            for i in first..last {
                let now = time + i as f64 * step;
                let pos = (p.begin + (now - p.at) * p.speed) * audio.rate as f64;
                let gain = p.curves.iter().fold(gain, |g, c| g * c.at(now));
                let base = pos.floor();
                let (t, i0) = ((pos - base) as f32, base as i64);
                let near = [at(i0 - 1), at(i0), at(i0 + 1), at(i0 + 2)];
                for c in 0..2 {
                    let [a, b, d, e] = near.map(|f| f[c] as f32);
                    // Catmull-Rom.
                    let v = b + 0.5 * t * (d - a + t * (2.0 * a - 5.0 * b + 4.0 * d - e + t * (3.0 * (b - d) + e - a)));
                    out[i][c] += v * gain;
                }
            }
        }
        out.iter_mut().flatten().for_each(|v| *v = v.clamp(-1.0, 1.0));
    }

    /// Writes `seconds` of sound from `time` on as a 16 bit wave file.
    pub fn write_wav(&self, path: &Path, time: f64, seconds: f64) -> std::io::Result<()> {
        const RATE: u32 = 48_000;
        self.prepare();
        let total = (seconds * RATE as f64).round() as usize;
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        let bytes = u32::try_from(total * 4).map_err(std::io::Error::other)?;
        f.write_all(b"RIFF")?;
        f.write_all(&(36 + bytes).to_le_bytes())?;
        f.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x02\0")?;
        f.write_all(&RATE.to_le_bytes())?;
        f.write_all(&(RATE * 4).to_le_bytes())?;
        f.write_all(b"\x04\0\x10\0data")?;
        f.write_all(&bytes.to_le_bytes())?;
        let mut done = 0;
        let mut buffer = vec![[0f32; 2]; 1 << 14];
        while done < total {
            let n = buffer.len().min(total - done);
            self.render(time + done as f64 / RATE as f64, RATE, &mut buffer[..n]);
            for v in buffer[..n].iter().flatten() {
                f.write_all(&((v * 32767.0).round() as i16).to_le_bytes())?;
            }
            done += n;
        }
        f.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Layer, Shot};

    /// A tone as a clip that is already decoded.
    fn tone(rate: u32, seconds: f64, hz: f64) -> Arc<Clip> {
        let n = (rate as f64 * seconds) as usize;
        let v = |i: usize| ((i as f64 / rate as f64 * hz * std::f64::consts::TAU).sin() * 16000.0) as i16;
        let clip = Clip::new("tone.wav", Vec::new());
        clip.audio.set(Ok(Audio::new(rate, (0..n).map(|i| [v(i), -v(i)]).collect()))).unwrap();
        Arc::new(clip)
    }
    fn loud(m: &Mix, time: f64) -> bool {
        let mut out = [[0f32; 2]; 480];
        m.render(time, 48_000, &mut out);
        out.iter().any(|v| v[0].abs() > 0.1)
    }

    #[test]
    fn resampling_keeps_the_pitch_and_level() {
        let m = Mix {
            parts: vec![Part {
                clip: tone(22_050, 1.0, 440.0),
                at: 0.0,
                begin: 0.0,
                speed: 1.0,
                from: 0.0,
                to: 9.0,
                gain: 1.0,
                curves: Vec::new(),
            }],
        };
        let mut out = vec![[0f32; 2]; 48_000];
        m.render(0.0, 48_000, &mut out);
        for (i, v) in out.iter().enumerate().take(47_000) {
            let want = (i as f64 / 48_000.0 * 440.0 * std::f64::consts::TAU).sin() as f32 * 16000.0 / 32768.0;
            assert!((v[0] - want).abs() < 0.005 && (v[1] + want).abs() < 0.005, "{i}: {v:?} {want}");
        }
        m.render(1.0, 48_000, &mut out);
        assert!(out.iter().all(|v| *v == [0.0; 2]), "silent after the end");
    }

    #[test]
    fn sounds_stay_with_their_shot_or_run_through() {
        let mut p = Project::new("p", 10, 10, 24.0);
        let layer = |n| Arc::new(Layer::with_instances("a", 0, vec![crate::doc::Instance::blank(n)]));
        p.shot_mut(0).layers = vec![layer(48)];
        let mut two = Shot::new("two");
        two.layers = vec![layer(100)];
        two.marks = Some((12, 59));
        // Heard from frame 24 of the second shot on, for half a second.
        two.sounds = vec![Sound::new(tone(48_000, 0.5, 300.0), 24)];
        p.shots.push(Arc::new(two));
        assert_eq!(p.shot_start(1), 48);
        let own = Mix::shot(&p, 1, None);
        assert!(!loud(&own, 0.9) && loud(&own, 1.1) && !loud(&own, 1.6));
        // In the project that is 2 s + (24 - 12) frames.
        let all = Mix::project(&p, true, None);
        assert!(!loud(&all, 2.4) && loud(&all, 2.6) && !loud(&all, 3.1));
        // A sound of the project that starts 1.5 s in and lasts for 1 s.
        p.shot_mut(1).sounds.clear();
        p.sounds = vec![Sound::new(tone(48_000, 1.0, 300.0), 36)];
        let first = Mix::shot(&p, 0, None);
        assert!(!loud(&first, 1.4) && loud(&first, 1.6));
        let second = Mix::shot(&p, 1, None);
        assert!(loud(&second, 0.6) && loud(&second, 0.9) && !loud(&second, 1.1), "2.0 s is frame 12 of the shot");
        p.sounds[0].muted = true;
        assert!(Mix::project(&p, true, None).is_empty());
    }

    /// The highest value in a short moment of a mix.
    fn level_at(m: &Mix, time: f64) -> f32 {
        let mut out = [[0f32; 2]; 480];
        m.render(time, 48_000, &mut out);
        out.iter().map(|v| v[0].abs()).fold(0.0, f32::max)
    }

    #[test]
    fn the_film_sounds_as_it_was_cut() {
        let full = 16000.0 / 32768.0;
        let near = |a: f32, b: f32| (a - b).abs() < 0.02;
        let mut p = Project::new("p", 10, 10, 24.0);
        // One second of silence, then one of sound.
        let quiet = |v: usize| if v < 48_000 { [0; 2] } else { [if v % 100 < 50 { 16000 } else { -16000 }; 2] };
        let clip = Arc::new(Clip::from_audio("c", Audio::new(48_000, (0..96_000).map(quiet).collect())));
        let layer = Arc::new(Layer::with_instances("a", 0, vec![crate::doc::Instance::blank(48)]));
        p.shot_mut(0).layers = vec![layer];
        p.shot_mut(0).sounds = vec![Sound { volume: 0.5, ..Sound::new(clip.clone(), 0) }];
        let mut cut = Cut::from_shots(&p);
        let shot = cut.video[0].strips[0].id;
        let at = |cut: &Cut, t: f64| level_at(&Mix::film(&p, cut), t);
        assert!(near(at(&cut, 0.5), 0.0) && near(at(&cut, 1.5), full * 0.5), "sounds of the shot");
        cut.strip_mut(shot).unwrap().silent = true;
        assert!(Mix::film(&p, &cut).is_empty());
        // From the middle of the file on, so that it is silent for half a second.
        let mut s = Strip::new(Source::Sound(clip.clone()), 24, 36);
        s.from = 12.0;
        let id = s.id;
        cut.place(vec![(crate::film::Place::audio(0), s)], false);
        assert!(near(at(&cut, 1.4), 0.0) && near(at(&cut, 1.6), full) && near(at(&cut, 2.6), 0.0));
        cut.audio[0].volume = 0.5;
        assert!(near(at(&cut, 1.6), full * 0.5));
        cut.audio[0].volume = 1.0;
        // Louder and quieter over time.
        let s = cut.strip_mut(id).unwrap();
        s.volume.add_key(12, 1.0);
        s.volume.add_key(36, 0.0);
        assert!(near(at(&cut, 1.5), full) && near(at(&cut, 1.995), full * 0.5) && at(&cut, 2.45) < 0.03);
        let s = cut.strip_mut(id).unwrap();
        (s.volume, s.fade) = (crate::keyed::Keyed::new(1.0), [0, 12]);
        assert!(near(at(&cut, 1.95), full) && near(at(&cut, 2.245), full * 0.5));
        // Backwards, the sound comes first.
        let s = cut.strip_mut(id).unwrap();
        (s.fade, s.from, s.speed) = ([0; 2], 48.0, -1.0);
        assert!(near(at(&cut, 1.1), full) && near(at(&cut, 1.9), full) && near(at(&cut, 2.1), 0.0));
        // Twice as fast there is twice as much of it.
        let s = cut.strip_mut(id).unwrap();
        (s.from, s.speed) = (0.0, 2.0);
        assert!(near(at(&cut, 1.4), 0.0) && near(at(&cut, 1.6), full) && near(at(&cut, 2.1), 0.0));
        // What stays as loud as it is does not have to be written down for all of
        // a long clip.
        let s = cut.strip_mut(id).unwrap();
        (s.from, s.speed, s.len) = (24.0, 1.0, 100_000);
        s.volume.add_key(0, 0.0);
        s.volume.add_key(12, 0.5);
        assert!(
            near(at(&cut, 1.25), full * 0.25) && near(at(&cut, 1.6), full * 0.5) && near(at(&cut, 1.9), full * 0.5)
        );
        assert!(Mix::film(&p, &cut).parts.iter().all(|p| p.curves.iter().all(|c| c.points.len() < 40)));
        cut.audio[0].on = false;
        assert!(Mix::film(&p, &cut).is_empty());
    }

    #[test]
    fn a_shot_is_drawn_to_the_sound_of_the_film() {
        let mut p = Project::new("p", 10, 10, 24.0);
        let layer = |n| Arc::new(Layer::with_instances("a", 0, vec![crate::doc::Instance::blank(n)]));
        p.shot_mut(0).layers = vec![layer(24)];
        let mut two = Shot::new("two");
        two.layers = vec![layer(48)];
        p.shots.push(Arc::new(two));
        let cut = p.film_mut();
        let second = cut.video[0].strips[1].id;
        // Music under the film from 1.5 s to 2 s. The second shot begins at 1 s,
        // with its frame 12 after a trim.
        let mut s = Strip::new(Source::Sound(tone(48_000, 0.5, 300.0)), 36, 12);
        s.tag = 1;
        cut.place(vec![(crate::film::Place::audio(0), s)], false);
        let film = |p: &Project, i: usize| Mix::shot(p, i, p.film().first_of(p.shots[i].id).map(|s| &**s));
        assert!(!loud(&Mix::shot(&p, 1, None), 0.6));
        let own = film(&p, 1);
        assert!(!loud(&own, 0.4) && loud(&own, 0.6) && !loud(&own, 1.1));
        let all = p.clone();
        p.film_mut().trim(&all, second, crate::film::Edge::Start, 12, crate::film::Trim::Plain);
        let start = p.film().strip(second).unwrap().start;
        assert_eq!(start, 36);
        let own = film(&p, 1);
        assert!(!loud(&own, 0.4) && loud(&own, 0.6) && !loud(&own, 1.1), "the drawings are where they were");
        assert!(!loud(&film(&p, 0), 0.5));
    }

    #[test]
    fn stretches_of_shots_bring_their_sound_along() {
        let mut p = Project::new("p", 10, 10, 24.0);
        let layer = |n| Arc::new(Layer::with_instances("a", 0, vec![crate::doc::Instance::blank(n)]));
        // Heard from frame 24 on, for half a second.
        let sound = Sound::new(tone(48_000, 0.5, 300.0), 24);
        let shot = Arc::make_mut(&mut p.shots[0]);
        (shot.layers, shot.sounds) = (vec![layer(72)], vec![sound]);
        let mut two = Shot::new("two");
        two.layers = vec![layer(24)];
        p.shots.push(Arc::new(two));
        // The second one goes on 6 frames before the end of the sound.
        let m = Mix::pieces(&p, &[(0, 0..12), (0, 30..60), (1, 0..24)], false, None);
        assert!(!loud(&m, 0.2) && loud(&m, 0.6) && !loud(&m, 0.8));
        // A sound of the project stays with the pictures.
        Arc::make_mut(&mut p.shots[0]).sounds.clear();
        p.sounds.push(Sound::new(tone(48_000, 0.5, 300.0), 72));
        assert!(loud(&Mix::project(&p, false, None), 3.2));
        let m = Mix::pieces(&p, &[(0, 0..12), (1, 6..24)], false, None);
        assert!(!loud(&m, 0.4) && loud(&m, 0.6) && !loud(&m, 0.8));
        // The music under the film goes with the clip that shows a stretch.
        let id = p.shots[1].id;
        let cut = p.film_mut();
        let from = |from: f64, start| Strip { from, ..Strip::new(Source::Shot(id), start, 6) };
        cut.place(vec![(crate::film::Place::video(0), from(18.0, 200))], false);
        let first = cut.video[0].strips[1].id;
        cut.strip_mut(first).unwrap().len = 6;
        let s = Strip::new(Source::Sound(tone(48_000, 0.25, 300.0)), 200, 6);
        cut.place(vec![(crate::film::Place::audio(1), s)], false);
        let m = Mix::pieces(&p, &[(1, 0..6), (1, 18..24)], true, None);
        assert!(loud(&m, 0.3) && loud(&m, 0.45) && !loud(&m, 0.55));
    }

    #[test]
    fn playing_everything_has_the_sound_of_the_film() {
        let mut p = Project::new("p", 10, 10, 24.0);
        let layer = |n| Arc::new(Layer::with_instances("a", 0, vec![crate::doc::Instance::blank(n)]));
        p.shot_mut(0).layers = vec![layer(24)];
        let mut two = Shot::new("two");
        two.layers = vec![layer(48)];
        two.marks = Some((12, 47));
        p.shots.push(Arc::new(two));
        let cut = p.film_mut();
        // Music under all of the film, silent for its first half second and
        // getting louder until then.
        let mut s = Strip::new(Source::Sound(tone(48_000, 4.0, 300.0)), 12, 48);
        s.fade = [24, 0];
        cut.place(vec![(crate::film::Place::audio(0), s)], false);
        let (film, all) = (Mix::film(&p, &p.film()), Mix::project(&p, true, None));
        for ms in [100, 400, 600, 900, 990, 1010, 1300, 2000, 2400] {
            let (a, b) = (level_at(&film, ms as f64 / 1000.0), level_at(&all, ms as f64 / 1000.0));
            assert!((a - b).abs() < 1e-3, "{ms}: {a} {b}");
        }
        assert!(loud(&all, 0.9) && loud(&all, 1.5) && !loud(&all, 0.4));
        assert!(Mix::project(&p, false, None).is_empty(), "switched off");
        // The second shot comes twice, the second time without any music.
        let id = p.shots[1].id;
        let cut = p.film_mut();
        let again = Strip::new(Source::Shot(id), 200, 36);
        cut.place(vec![(crate::film::Place::video(0), again)], false);
        let place = cut.video[0].strips.iter().find(|s| s.start == 200).unwrap().clone();
        let there = Mix::project(&p, true, Some(&place));
        assert!(loud(&there, 0.9) && !loud(&there, 1.5) && loud(&Mix::project(&p, true, None), 1.5));
    }

    #[test]
    fn wave_files_round_trip() {
        let m = Mix {
            parts: vec![Part {
                clip: tone(48_000, 1.0, 440.0),
                at: 0.5,
                begin: 0.0,
                speed: 1.0,
                from: 0.0,
                to: 9.0,
                gain: 0.5,
                curves: Vec::new(),
            }],
        };
        let path = std::env::temp_dir().join(format!("anima-sound-{}.wav", std::process::id()));
        m.write_wav(&path, 0.25, 1.0).unwrap();
        let clip = Clip::read(&path).unwrap();
        let file = std::fs::read(&path).unwrap();
        assert!(clip.path() == Some(&path) && clip.inside().is_none(), "it stays where it is");
        let within = Clip::new("a.wav", file.clone());
        assert!(within.is_copy_of(&path) && *within.audio().frames == *clip.audio().frames);
        std::fs::write(&path, &file[..file.len() - 1]).unwrap();
        assert!(!within.is_copy_of(&path));
        std::fs::remove_file(&path).unwrap();
        assert!(!within.is_copy_of(&path));
        // One that is gone is silent, and says so once somebody wants to hear it.
        let gone = Clip::at(&path);
        assert!(gone.lost().is_none() && gone.audio().frames.is_empty());
        assert!(gone.lost().is_some() && gone.ready().is_none());
        let a = clip.audio();
        assert_eq!((a.rate, a.frames.len()), (48_000, 48_000));
        assert!(a.frames[..12_000].iter().all(|f| *f == [0; 2]));
        let (low, high) = a.peak(0.3, 0.9).unwrap();
        assert!((high - 0.244).abs() < 0.01 && (low + 0.244).abs() < 0.01, "{low} {high}");
        assert_eq!(a.peak(2.0, 2.1), None);
        // Whatever happens to a file, it is refused or cut short, not crashed on.
        assert!(Clip::read(Path::new("/nowhere.wav")).is_err());
        let decode = |file: &[u8]| super::decode(Box::new(Cursor::new(file.to_vec())), Some("wav"));
        assert!(decode(b"not a sound").is_err());
        for i in 0..60 {
            let mut bad = file[..file.len() / 40].to_vec();
            bad[i] ^= 0xA5;
            let _ = decode(&bad);
        }
    }

    /// Encoders put silence before the sound of an `.m4a`.
    #[test]
    fn sounds_of_every_kind_begin_when_they_should() {
        let Ok(ffmpeg) = crate::export::ffmpeg() else { return };
        let dir = std::env::temp_dir().join(format!("anima-kinds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // One second of silence, and then a tone.
        let tone = "aevalsrc=if(gte(t\\,1)\\,0.5*sin(2500*t)\\,0):s=48000:d=2";
        for name in ["a.wav", "a.m4a", "a.mov", "a.flac"] {
            let path = dir.join(name);
            let mut cmd = crate::export::program(ffmpeg);
            cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i", tone]).arg(&path);
            assert!(cmd.status().unwrap().success(), "{name}");
            let a = Clip::read(&path).unwrap();
            let a = a.audio();
            let first = a.frames.iter().position(|f| f[0].abs() > 3000).unwrap() as f64 / a.rate as f64;
            assert!((first - 1.0).abs() < 0.002, "{name} begins at {first}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

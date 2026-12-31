//! Sound: files, and mixing them for playback and movies.
//!
//! A [`Clip`] is a sound file, a [`Sound`] is a clip placed on the timeline.
//! The file stays where it is; the project remembers its path. Only sounds that
//! have no file of their own, such as recordings, are part of the project.
//! They are decoded when they are first needed.
//!
//! A [`Mix`] says what is heard when, and through which channels of the mixer it
//! goes. An [`Engine`] plays it.

mod desk;
mod dsp;
pub mod effects;
mod engine;
mod loudness;
#[cfg(test)]
#[path = "sound/tests.rs"]
mod mixing;

use crate::big::{Big, Growing};
use crate::doc::{Project, MAX_FRAME};
use crate::film::{movie, Cut, Place, Source, Strip, Track};
use desk::{Desk, Scenes, Stretch};
pub use dsp::eq_at;
pub use engine::{Engine, Level, Meters};
use engine::{Node, Part, Plan};
pub use loudness::Loudness;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, Weak};
use std::time::SystemTime;
use symphonia::core::audio::{Channels, Position};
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
    /// Lowest and highest value of every [`PEAK`] frames, for drawing, and of
    /// every [`PEAK`] of those, for hours of it.
    peaks: Vec<(i16, i16)>,
    wide: Vec<(i16, i16)>,
}

const PEAK: usize = 256;
/// Four hours at 48 kHz. Longer files are cut off.
pub(crate) const MAX_FRAMES: usize = 4 * 3600 * 48_000;

impl Audio {
    pub fn new(rate: u32, frames: Vec<[i16; 2]>) -> Audio {
        Audio::of(rate, Big::new(frames))
    }

    pub fn of(rate: u32, frames: Big<[i16; 2]>) -> Audio {
        let peaks = frames
            .chunks(PEAK)
            .map(|c| c.iter().flatten().fold((i16::MAX, i16::MIN), |r, v| (r.0.min(*v), r.1.max(*v))))
            .collect::<Vec<_>>();
        let wide = peaks.chunks(PEAK).map(|c| c.iter().copied().fold((i16::MAX, i16::MIN), widest)).collect();
        Audio { rate: rate.max(1), frames, peaks, wide }
    }

    pub fn seconds(&self) -> f64 {
        self.frames.len() as f64 / self.rate.max(1) as f64
    }

    /// Lowest and highest value (-1..=1) between two times.
    pub fn peak(&self, from: f64, to: f64) -> Option<(f32, f32)> {
        let at = |t: f64| (t * self.rate as f64).max(0.0) as usize;
        let (a, b) = (at(from), at(to).max(at(from) + 1));
        let range = |v: (i16, i16)| (v.0 as f32 / 32768.0, v.1 as f32 / 32768.0);
        if b <= a + 2 * PEAK {
            let part = self.frames.get(a..b.min(self.frames.len()))?;
            let part = part.iter().map(|f| (f[0].min(f[1]), f[0].max(f[1])));
            return part.reduce(widest).map(range);
        }
        let (a, b) = (a / PEAK, (b / PEAK).min(self.peaks.len()));
        let (first, last) = (a.div_ceil(PEAK), b / PEAK);
        let of = |list: &[(i16, i16)]| list.iter().copied().reduce(widest);
        if first >= last {
            return of(self.peaks.get(a..b)?).map(range);
        }
        let parts = [&self.peaks[a..first * PEAK], &self.wide[first..last], &self.peaks[last * PEAK..b]];
        parts.into_iter().filter_map(of).reduce(widest).map(range)
    }
}

fn widest(r: (i16, i16), v: (i16, i16)) -> (i16, i16) {
    (r.0.min(v.0), r.1.max(v.1))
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
    /// The same for all clips of one file.
    audio: OnceLock<Arc<Heard>>,
}

/// What was read of a file, or why it cannot be heard.
type Heard = OnceLock<Result<Audio, String>>;

/// Thirty scenes may all have the same music. It is read, and kept, only once.
fn heard_of(home: &Home) -> Arc<Heard> {
    type Key = (PathBuf, bool, u64, Option<SystemTime>);
    static ALL: LazyLock<Mutex<HashMap<Key, Weak<Heard>>>> = LazyLock::new(Default::default);
    let (path, movie) = match home {
        Home::Disk(path) => (path, false),
        Home::Movie(path) => (path, true),
        Home::Project(_) => return Arc::default(),
    };
    // It may be there later on.
    let Ok(about) = std::fs::metadata(path) else { return Arc::default() };
    let key = (path.clone(), movie, about.len(), about.modified().ok());
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(heard) = all.get(&key).and_then(Weak::upgrade) {
        return heard;
    }
    all.retain(|_, h| h.strong_count() > 0);
    let heard = Arc::default();
    all.insert(key, Arc::downgrade(&heard));
    heard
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
        let _ = clip.audio.set(Arc::new(OnceLock::from(Ok(audio))));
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
        self.audio.get_or_init(|| heard_of(&self.home)).get_or_init(|| match &self.home {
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
        self.audio.get()?.get()?.as_ref().ok()
    }

    /// Why it cannot be heard, if somebody has tried.
    pub fn lost(&self) -> Option<&str> {
        self.audio.get()?.get()?.as_ref().err().map(String::as_str)
    }
}

fn decode(file: Box<dyn MediaSource>, ending: Option<&str>) -> Result<Audio, String> {
    // Damaged files must never take the program down with them.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_inner(file, ending)));
    result.unwrap_or_else(|_| Err("the sound file is damaged".into()))
}

/// How much of each channel is heard on the left and on the right when there are
/// more than two, such as with speech in the middle and sound from behind. Never
/// louder than a file can be, which is also how ffmpeg does it for movies.
fn two_sides(channels: &Channels, n: usize) -> Vec<[f32; 2]> {
    const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let of = |p: Position| {
        let (l, r) = (Position::FRONT_LEFT, Position::FRONT_RIGHT);
        let left = Position::REAR_LEFT | Position::SIDE_LEFT | Position::FRONT_LEFT_CENTER;
        let right = Position::REAR_RIGHT | Position::SIDE_RIGHT | Position::FRONT_RIGHT_CENTER;
        match p {
            _ if l.contains(p) => [1.0, 0.0],
            _ if r.contains(p) => [0.0, 1.0],
            _ if left.contains(p) => [HALF, 0.0],
            _ if right.contains(p) => [0.0, HALF],
            // Only a rumble, and small speakers cannot play it. A file with a few
            // channels has something else there.
            Position::LFE1 | Position::LFE2 if n >= 6 => [0.0; 2],
            _ => [HALF; 2],
        }
    };
    let mut out: Vec<[f32; 2]> = match channels {
        Channels::Positioned(all) => all.iter().map(of).collect(),
        // Nobody knows what they are.
        _ => (0..n).map(|i| [[1.0, 0.0], [0.0, 1.0], [HALF; 2]][i.min(2)]).collect(),
    };
    out.resize(n, [HALF; 2]);
    let most = [0, 1].map(|c| out.iter().map(|s| s[c]).sum::<f32>());
    let most = most[0].max(most[1]).max(1.0);
    out.iter_mut().flatten().for_each(|v| *v /= most);
    out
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
    let (mut rate, mut out, mut part) = (0, Growing::<[i16; 2]>::default(), Vec::<i16>::new());
    let mut stereo = Vec::new();
    // What is before the beginning.
    let mut before = None;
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
                stereo.clear();
                if n <= 2 {
                    stereo.extend(part.chunks_exact(n).map(|f| [f[0], f[n - 1]]));
                } else {
                    let sides = two_sides(buffer.spec().channels(), n);
                    let sum = |f: &[i16], c: usize| f.iter().zip(&sides).map(|(v, s)| *v as f32 * s[c]).sum::<f32>();
                    stereo.extend(part.chunks_exact(n).map(|f| [0, 1].map(|c| sum(f, c).round() as i16)));
                }
                let before = before.get_or_insert_with(|| (begins * rate as f64).round() as usize);
                let skip = stereo.len().min(*before);
                *before -= skip;
                out.add(&stereo[skip..]);
            }
            Err(Error::DecodeError(_)) => {}
            Err(_) => break,
        }
        if out.len() > MAX_FRAMES {
            break;
        }
    }
    if rate == 0 || out.len() == 0 {
        return Err("there is no sound in this file".into());
    }
    Ok(Audio::of(rate, out.end()))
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

/// How loud a strip is at the start of a frame of the film. `into` and `out`
/// are the dissolves at its ends.
fn level(s: &Strip, frame: u32, into: Option<(u32, u32)>, out: Option<(u32, u32)>) -> f32 {
    let n = frame as i64 - s.start as i64;
    let mut v = s.volume.at(n as i32).clamp(0.0, Track::MAX_VOLUME);
    let part = |a: i64, len: u32| if len == 0 { 1.0 } else { (a as f32 / len as f32).clamp(0.0, 1.0) };
    // Where it dissolves it does not fade as well.
    if (0..=s.len as i64).contains(&n) {
        let fade = |off: bool, len: u32| if off { 0 } else { len.min(s.len) };
        v *= part(n, fade(into.is_some(), s.fade[0]));
        v *= part(s.len as i64 - n, fade(out.is_some(), s.fade[1]));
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
    /// The channels of the mixer. Without any, everything is only added up. The
    /// first one is the master.
    nodes: Vec<Node>,
    plan: Plan,
}

/// How far a mix goes up and down, as far as it can be told without mixing.
pub struct Peaks<'a> {
    /// Everything that is heard, and how loud.
    all: Vec<(&'a Part, f32)>,
    /// Some seconds, and what is heard in them. The next pixel is mostly there as
    /// well, and a scene may have hundreds of sounds.
    near: RefCell<(Range<f64>, Vec<(&'a Part, f32)>)>,
}

impl Peaks<'_> {
    /// Lowest and highest value (-1..=1) between two times: the widest of all
    /// that is heard there.
    pub fn between(&self, from: f64, to: f64) -> Option<(f32, f32)> {
        let mut near = self.near.borrow_mut();
        if from < near.0.start || to > near.0.end {
            let more = (to - from) * 30.0;
            let r = from - more..to + more;
            near.1.clear();
            near.1.extend(self.all.iter().filter(|(p, _)| p.from < r.end && p.to > r.start));
            near.0 = r;
        }
        let heard = near.1.iter().filter(|(p, _)| p.from < to && p.to > from);
        let of = |(p, gain): &(&Part, f32)| {
            let (a, b) = (from.max(p.from), to.min(p.to));
            let at = |t: f64| p.begin + (t - p.at) * p.speed;
            let (start, end) = (at(a).min(at(b)), at(a).max(at(b)));
            let (low, high) = p.clip.ready().filter(|_| end > 0.0)?.peak(start.max(0.0), end)?;
            let gain = p.curves.iter().fold(*gain, |g, c| g * c.at((a + b) / 2.0));
            Some((low * gain, high * gain))
        };
        heard.filter_map(of).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }
}

/// A sound that is written to a file, on its own or with others. Its name is
/// that of the group, or nothing for all that is in none.
pub struct Stem {
    pub name: Option<String>,
    pub path: PathBuf,
}

/// How a wave file is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bits {
    Sixteen,
    TwentyFour,
}

impl Mix {
    /// Sounds from `offset` frames on, as far as they are heard `within`.
    fn add(&mut self, sounds: &[Sound], fps: f64, offset: i64, within: Range<f64>, node: usize) {
        for s in sounds.iter().filter(|s| !s.muted && s.volume > 0.0) {
            let (at, clip) = ((s.start + offset) as f64 / fps, s.clip.clone());
            let (from, to, gain) = (within.start, within.end, [s.volume; 2]);
            self.parts.push(Part { clip, at, begin: 0.0, speed: 1.0, from, to, gain, curves: Vec::new(), node });
        }
    }

    /// What becomes of a sound on its way through the channels, without their
    /// effects: how loud it is before it gets to the master, and which group it
    /// comes out of.
    fn out_of(&self, mut node: usize) -> (Option<&str>, [f32; 2]) {
        let (mut group, mut gain) = (None, [1.0; 2]);
        while let Some((n, way)) = self.nodes.get(node).and_then(|n| Some((n, n.ways.iter().find(|w| w.main)?))) {
            gain = [0, 1].map(|c| gain[c] * n.gain[c] * way.gain[c]);
            (group, node) = (n.group.as_deref(), way.to);
        }
        (group, gain)
    }

    /// For drawing what is heard, one pixel after the other.
    pub fn peaks(&self) -> Peaks<'_> {
        let gain = |p: &Part| {
            let way = self.out_of(p.node).1;
            (p.gain[0] * way[0]).max(p.gain[1] * way[1])
        };
        Peaks { all: self.parts.iter().map(|p| (p, gain(p))).collect(), near: RefCell::new((0.0..0.0, Vec::new())) }
    }

    /// The film. Its frame 0 is at 0 seconds.
    pub fn film(p: &Project, cut: &Cut) -> Mix {
        Mix::film_during(p, cut, f64::MIN..f64::MAX)
    }

    /// The same, but only what is heard during some seconds.
    pub fn film_during(p: &Project, cut: &Cut, seconds: Range<f64>) -> Mix {
        Desk::film(p, cut, &Stretch { zero: 0.0, heard: seconds }, &mut Scenes::default())
    }

    /// One strip on its own, as it is in the film, for looking at its sound.
    pub fn source(p: &Project, source: &Source) -> Mix {
        let mut cut = Cut::new("");
        cut.audio[0].strips.push(Arc::new(Strip::new(source.clone(), 0, MAX_FRAME)));
        Mix::film(p, &cut)
    }

    /// What is heard in one shot. Its frame 0 is at 0 seconds. With a strip of
    /// the film that shows it, the sound tracks are heard as well.
    pub fn shot(p: &Project, shot: usize, place: Option<&Strip>) -> Mix {
        let s = &p.shots[shot];
        let offset = s.range().start as i64 - p.shot_start(shot) as i64;
        let all = f64::MIN..f64::MAX;
        if let (Some(cut), Some(place)) = (p.cut(), place) {
            let mut d = Desk::new(p, cut);
            d.mix.add(&p.sounds, d.fps(), offset, all.clone(), 0);
            d.add_shot(s, place, 0, all);
            return d.finish();
        }
        let (mut m, fps) = (Mix::default(), p.fps.max(1.0) as f64);
        m.add(&s.sounds, fps, 0, all.clone(), 0);
        m.add(&p.sounds, fps, offset, all, 0);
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
        let mut desk = p.cut().filter(|_| film).map(|cut| Desk::new(p, cut));
        let mut start = 0;
        for (shot, r) in pieces {
            let s = &p.shots[*shot];
            let end = start + r.len() as i64;
            let within = start as f64 / fps..end as f64 / fps;
            let zero = start - r.start as i64;
            // Where this is while all of the project plays.
            let usual = p.shot_start(*shot) as i64 + r.start as i64 - s.range().start as i64;
            if let Some(d) = &mut desk {
                d.mix.add(&p.sounds, fps, start - usual, within.clone(), 0);
                let cut = d.cut();
                let seen = seen.filter(|o| o.source == Source::Shot(s.id));
                let there = cut.strip_with(s.id, r, seen.map(|s| s.id)).map(|s| &**s);
                match there.or(seen).or_else(|| cut.first_of(s.id).map(|s| &**s)) {
                    Some(place) => d.add_shot(s, place, zero, within),
                    None => d.mix.add(&s.sounds, fps, zero, within, 0),
                }
            } else {
                m.add(&s.sounds, fps, zero, within.clone(), 0);
                m.add(&p.sounds, fps, start - usual, within, 0);
            }
            start = end;
        }
        desk.map_or(m, Desk::finish)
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

    /// Decodes everything, so that an [`Engine`] never has to wait.
    pub fn prepare(&self) {
        self.parts.iter().for_each(|p| {
            p.clip.audio();
        });
    }

    /// Fills `out` with what is heard from `time` on, as if it began there.
    pub fn render(&self, time: f64, rate: u32, out: &mut [[f32; 2]]) {
        Engine::new(self.clone()).render(time, 1.0 / rate.max(1) as f64, rate, None, out);
        out.iter_mut().flatten().for_each(|v| *v = v.clamp(-1.0, 1.0));
    }

    /// Writes `seconds` of sound from `time` on as a 16 bit wave file.
    pub fn write_wav(&self, path: &Path, time: f64, seconds: f64) -> std::io::Result<()> {
        self.write(path, time, seconds, Bits::Sixteen, &mut |_| Ok(()))
    }

    /// The same in as many bits as one likes. `step` is told how many seconds
    /// are done, and stops it with an error.
    pub fn write(
        &self,
        path: &Path,
        time: f64,
        seconds: f64,
        bits: Bits,
        step: &mut dyn FnMut(f64) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.prepare();
        let total = (seconds * RATE as f64).round() as usize;
        let mut f = Wave::new(path, total, bits)?;
        let mut engine = Engine::new(self.clone());
        let mut buffer = vec![[0f32; 2]; 1 << 14];
        let mut done = 0;
        while done < total {
            let n = buffer.len().min(total - done);
            engine.render(time + done as f64 / RATE as f64, 1.0 / RATE as f64, RATE, None, &mut buffer[..n]);
            f.write(&buffer[..n])?;
            done += n;
            step(done as f64 / RATE as f64)?;
        }
        f.finish()
    }

    /// The names of the groups that anything goes into, and nothing if there is
    /// more than that.
    pub fn stems(&self) -> Vec<Option<String>> {
        // Whether anything is heard of a node, not only of what it holds.
        let mut filled = vec![false; self.nodes.len()];
        self.parts.iter().for_each(|p| filled[p.node] = true);
        for i in self.plan.order().filter(|_| !self.parts.is_empty()) {
            for w in self.nodes[i].ways.iter().filter(|w| w.is_open()) {
                filled[w.to] |= filled[i];
            }
        }
        let last = |n: &Node| n.ways.iter().any(|w| w.to == 0 && w.is_open());
        let all = self.nodes.iter().zip(filled).filter(|(n, f)| *f && last(n)).map(|(n, _)| n.group.clone());
        let (groups, rest): (Vec<_>, Vec<_>) = all.partition(|n| n.is_some());
        groups.into_iter().chain((!rest.is_empty()).then_some(None)).collect()
    }

    /// Writes groups to files of their own, as they are before the effects of the
    /// master. Together they are what goes into those.
    pub fn write_stems(
        &self,
        stems: &[Stem],
        time: f64,
        seconds: f64,
        bits: Bits,
        step: &mut dyn FnMut(f64) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.prepare();
        let mut mix = self.clone();
        let Some(master) = mix.nodes.first_mut() else { return Ok(()) };
        master.effects.clear();
        let gain = std::mem::replace(&mut master.gain, [1.0; 2]);
        for w in mix.nodes.iter_mut().flat_map(|n| &mut n.ways).filter(|w| w.to == 0) {
            w.gain = [w.gain[0] * gain[0], w.gain[1] * gain[1]];
        }
        mix.plan = Plan::new(&mix.nodes);
        // Sounds that nobody asked for go into one more, which is thrown away.
        let place = |n: &Node| stems.iter().position(|s| s.name == n.group).unwrap_or(stems.len());
        let of: Vec<usize> = mix.nodes.iter().map(place).collect();
        let total = (seconds * RATE as f64).round() as usize;
        let files = stems.iter().map(|s| Wave::new(&s.path, total, bits)).collect::<std::io::Result<Vec<_>>>();
        let (mut files, mut engine) = (files?, Engine::new(mix));
        let mut done = 0;
        while done < total {
            let n = (1 << 14).min(total - done);
            let mut out = vec![vec![[0f32; 2]; n]; stems.len() + 1];
            engine.render_apart(&of, time + done as f64 / RATE as f64, RATE, &mut out);
            files.iter_mut().zip(&out).try_for_each(|(f, o)| f.write(o))?;
            done += n;
            step(done as f64 / RATE as f64)?;
        }
        files.into_iter().try_for_each(Wave::finish)
    }

    /// How loud all of it is, from `time` on. Slow.
    pub fn loudness(
        &self,
        time: f64,
        seconds: f64,
        step: &mut dyn FnMut(f64) -> std::io::Result<()>,
    ) -> std::io::Result<Loudness> {
        self.prepare();
        let mut engine = Engine::new(self.clone());
        let mut all = Loudness::new(RATE);
        let total = (seconds * RATE as f64).round() as usize;
        let mut buffer = vec![[0f32; 2]; 1 << 14];
        let mut done = 0;
        while done < total {
            let n = buffer.len().min(total - done);
            engine.render(time + done as f64 / RATE as f64, 1.0 / RATE as f64, RATE, None, &mut buffer[..n]);
            all.add(&buffer[..n]);
            done += n;
            step(done as f64 / RATE as f64)?;
        }
        Ok(all)
    }
}

/// Of the files that are written.
const RATE: u32 = 48_000;

/// A wave file while it is written.
struct Wave {
    file: std::io::BufWriter<std::fs::File>,
    bits: Bits,
}

impl Wave {
    fn new(path: &Path, samples: usize, bits: Bits) -> std::io::Result<Wave> {
        let size: u32 = if bits == Bits::Sixteen { 2 } else { 3 };
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        let too_long = || std::io::Error::other("this is too long for a wave file");
        let bytes = u32::try_from(samples * 2 * size as usize).ok().filter(|b| *b < u32::MAX - 64);
        let bytes = bytes.ok_or_else(too_long)?;
        f.write_all(b"RIFF")?;
        // An odd number of bytes would have to be filled up, but there are always
        // two sides.
        f.write_all(&(36 + bytes).to_le_bytes())?;
        f.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x02\0")?;
        f.write_all(&RATE.to_le_bytes())?;
        f.write_all(&(RATE * 2 * size).to_le_bytes())?;
        f.write_all(&(2 * size as u16).to_le_bytes())?;
        f.write_all(&(8 * size as u16).to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&bytes.to_le_bytes())?;
        Ok(Wave { file: f, bits })
    }

    fn write(&mut self, sound: &[[f32; 2]]) -> std::io::Result<()> {
        for v in sound.iter().flatten().map(|v| v.clamp(-1.0, 1.0)) {
            match self.bits {
                Bits::Sixteen => self.file.write_all(&((v * 32767.0).round() as i16).to_le_bytes())?,
                Bits::TwentyFour => {
                    self.file.write_all(&((v as f64 * 8_388_607.0).round() as i32).to_le_bytes()[..3])?
                }
            }
        }
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Desk<'_> {
    /// Adds what is heard while a shot is drawn that `place` shows: its own
    /// sounds, and what the sound tracks of the film have to say. The frame 0 of
    /// the shot is at frame `zero`, and only what is `heard` counts.
    fn add_shot(&mut self, shot: &crate::Shot, place: &Strip, zero: i64, heard: Range<f64>) {
        let cut = self.cut();
        // The film may have given the sound a clip of its own.
        let apart = |s: &Strip| s.source == place.source && s.link.is_some() && s.link == place.link;
        let apart = cut.audio.iter().find(|t| place.silent && t.strips.iter().any(|s| apart(s)));
        let track = apart.map(|t| t.id).or_else(|| Some(cut.track(cut.find(place.id)?.0).id));
        // Without a mixer they are always as loud as they are.
        let track = track.filter(|_| cut.is_mixed());
        self.add_own(track, &shot.sounds, zero, heard.start, heard.end);
        let (Some(shift), fps) = (place.shift(), self.fps()) else { return };
        let stretch = Stretch { zero: (shift + zero as f64) / fps, heard };
        let mut scenes = Scenes::default();
        for (n, t) in cut.audio.iter().enumerate() {
            // The sounds of the shot itself are there already.
            let own = |i: &usize| t.strips[*i].source == place.source;
            stretch
                .strips(t, fps)
                .filter(|i| !own(i))
                .for_each(|i| self.add_strip(Place::audio(n), i, &stretch, &mut scenes));
        }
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
        let audio = Audio::new(rate, (0..n).map(|i| [v(i), -v(i)]).collect());
        clip.audio.set(Arc::new(OnceLock::from(Ok(audio)))).unwrap();
        Arc::new(clip)
    }
    /// A mix of nothing but this.
    fn only(clip: Arc<Clip>, at: f64, gain: f32) -> Mix {
        let (gain, curves) = ([gain; 2], Vec::new());
        let part = Part { clip, at, begin: 0.0, speed: 1.0, from: 0.0, to: 9.0, gain, curves, node: 0 };
        Mix { parts: vec![part], ..Mix::default() }
    }
    fn loud(m: &Mix, time: f64) -> bool {
        let mut out = [[0f32; 2]; 480];
        m.render(time, 48_000, &mut out);
        out.iter().any(|v| v[0].abs() > 0.1)
    }

    #[test]
    fn resampling_keeps_the_pitch_and_level() {
        let m = only(tone(22_050, 1.0, 440.0), 0.0, 1.0);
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
        cut.audio[0].sound.volume = 0.5;
        assert!(near(at(&cut, 1.6), full * 0.5));
        cut.audio[0].sound.volume = 1.0;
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
        let m = only(tone(48_000, 1.0, 440.0), 0.5, 0.5);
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
        // The same for a long stretch, however it is worked out.
        let v = |i: i64| ((i * 7919) % 20_011) as i16 - 9000;
        let a = Audio::new(48_000, (0..400_000).map(|i| [v(i), 0]).collect());
        for (from, to) in [(0, 400_000), (70_000, 330_000), (65_536, 131_072), (100, 66_000), (300_000, 999_999)] {
            let (first, last) = (from / PEAK * PEAK, (to / PEAK * PEAK).min(400_000));
            let all = (first..last).map(|i| v(i as i64)).chain([0]);
            let want = (all.clone().min().unwrap() as f32 / 32768.0, all.max().unwrap() as f32 / 32768.0);
            // To the middle of a sample, so that nothing depends on how it is rounded.
            assert_eq!(a.peak((from as f64 + 0.5) / 48_000.0, (to as f64 + 0.5) / 48_000.0), Some(want), "{from}");
        }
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

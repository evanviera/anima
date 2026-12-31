//! The film: shots cut together with sounds, pictures, movies and titles, and
//! with scenes that are projects of their own.
//!
//! A [`Strip`] points at its source and never holds a picture of it, so a
//! change to a shot is in the film at once. A project whose film was never
//! touched has no [`Cut`]: it is worked out from the shots in their order.
//!
//! All times are frames of the film. A position in a source is a number of
//! film frames too, with a fraction, because strips can run at any speed.

mod edit;
pub mod fonts;
pub mod letter;
pub mod linked;
pub mod mixer;
pub mod movie;
pub mod note;
pub mod parcel;
mod part;
mod picture;
#[cfg(test)]
mod tests;
mod title;
pub mod xml;

pub use edit::{Edge, Trim};
pub use letter::{Answer, Draft, Letter, Take};
pub use linked::{Extent, Linked, Loaded};
pub use mixer::{Channel, Feed, Group, MASTER};
pub use movie::Movie;
pub use note::{Note, Pin, Stroke};
pub(crate) use part::key_of;
pub use part::{Apart, Part, Piece, Which};
pub use picture::{final_px, Moment};
pub use title::{Align, Title};

use crate::blend::BlendMode;
use crate::camera::View;
use crate::comp::{File, Looks};
use crate::doc::{new_id, Project, MAX_FRAME};
use crate::keyed::Keyed;
use crate::sound;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a strip shows or plays.
#[derive(Clone, Debug)]
pub enum Source {
    /// By the id of the shot. On a sound track these are the sounds of it.
    Shot(u64),
    Sound(Arc<sound::Clip>),
    Picture(Arc<File>),
    Movie(Arc<Movie>),
    /// The film of another project.
    Linked(Arc<Linked>),
    /// One clip of that.
    Part(Arc<Part>),
    Title(Arc<Title>),
}

impl PartialEq for Source {
    fn eq(&self, o: &Source) -> bool {
        match (self, o) {
            (Source::Shot(a), Source::Shot(b)) => a == b,
            (Source::Sound(a), Source::Sound(b)) => a.id == b.id,
            (Source::Picture(a), Source::Picture(b)) => a.id == b.id,
            (Source::Movie(a), Source::Movie(b)) => a.id == b.id,
            (Source::Linked(a), Source::Linked(b)) => a.id == b.id,
            (Source::Part(a), Source::Part(b)) => a == b,
            (Source::Title(a), Source::Title(b)) => a == b,
            _ => false,
        }
    }
}

impl Source {
    /// The project that this is in, if it is not this one.
    pub fn scene(&self) -> Option<&Arc<Linked>> {
        match self {
            Source::Linked(l) => Some(l),
            Source::Part(p) => Some(&p.scene),
            _ => None,
        }
    }

    /// Reads a movie, a sound, a picture or a project.
    pub fn read(path: &std::path::Path) -> Result<Source, String> {
        let ending = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let sound = || sound::Clip::read(path).map(|c| Source::Sound(Arc::new(c)));
        if ending == crate::file::EXTENSION {
            Linked::open(path).map(|l| Source::Linked(Arc::new(l)))
        } else if movie::EXTENSIONS.contains(&ending.as_str()) {
            // There are such files with nothing but sound in them.
            match Movie::open(path) {
                Ok(m) => Ok(Source::Movie(Arc::new(m))),
                Err(e) if crate::export::ffmpeg().is_err() => Err(e),
                Err(e) => sound().map_err(|_| e),
            }
        } else if sound::EXTENSIONS.contains(&ending.as_str()) {
            sound()
        } else {
            File::read(path).map(|f| Source::Picture(Arc::new(f))).map_err(|e| e.to_string())
        }
    }
}

/// How long pictures and titles are at first.
pub fn still_len(fps: f32) -> u32 {
    (fps * 3.0).round().max(1.0) as u32
}

/// A piece of a source on a track.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    pub id: u64,
    /// Empty to go by the name of its source.
    pub name: String,
    pub source: Source,
    pub start: u32,
    /// Never 0.
    pub len: u32,
    /// Position in the source at the start of the strip.
    pub from: f64,
    /// Frames of the source per frame of the film. Below 0 it runs backwards,
    /// at 0 it stands still.
    pub speed: f64,
    /// Stands for a whole shot or scene and gets longer and shorter with it,
    /// until somebody trims it.
    pub whole: bool,
    pub on: bool,
    /// Strips with the same number are moved and cut together.
    pub link: Option<u64>,
    /// Colour label, 0 for none.
    pub tag: u8,

    /// The part of the picture that fills the frame. Its keys, like all keys
    /// here, count from the start of the strip.
    pub view: View,
    pub opacity: Keyed<f32>,
    pub blend: BlendMode,
    /// Shots and scenes: with the paper, or see-through where nothing is
    /// painted.
    pub paper: bool,
    /// The looks that it is shown with.
    pub looks: Looks,

    /// 1 is as recorded.
    pub volume: Keyed<f32>,
    /// A picture whose sound is not heard, for instance because it has a
    /// strip of its own.
    pub silent: bool,

    /// Frames it takes to appear and to go away.
    pub fade: [u32; 2],
    /// Frames of dissolve from the strip right before it, around the cut.
    pub dissolve: u32,
}

impl Strip {
    pub const MAX_SPEED: f64 = 100.0;

    pub fn new(source: Source, start: u32, len: u32) -> Strip {
        Strip {
            id: new_id(),
            name: String::new(),
            source,
            start,
            len: len.clamp(1, MAX_FRAME),
            from: 0.0,
            speed: 1.0,
            whole: false,
            on: true,
            link: None,
            tag: 0,
            view: View::default(),
            opacity: Keyed::new(1.0),
            blend: BlendMode::Normal,
            paper: true,
            looks: Looks::All,
            volume: Keyed::new(1.0),
            silent: false,
            fade: [0; 2],
            dissolve: 0,
        }
    }

    /// A clip of all there is of a source.
    pub fn all_of(p: &Project, source: &Source) -> Strip {
        let len = match source {
            Source::Shot(id) => match p.shot_by_id(*id) {
                Some(shot) => return Strip::of_shot(shot, 0),
                None => 1,
            },
            Source::Sound(c) => (c.audio().seconds() * p.fps as f64).ceil() as u32,
            Source::Movie(m) => m.frames(p.fps),
            Source::Linked(l) => {
                let (from, len) = l.extent().span(p.fps);
                return Strip { from, whole: true, ..Strip::new(source.clone(), 0, len) };
            }
            Source::Part(o) => match o.scene.extent().part(&o.which, p.fps) {
                Some((from, len, speed)) => {
                    return Strip { from, speed, whole: true, ..Strip::new(source.clone(), 0, len) };
                }
                None => still_len(p.fps),
            },
            Source::Picture(_) | Source::Title(_) => still_len(p.fps),
        };
        Strip::new(source.clone(), 0, len)
    }

    /// The part of its source that a strip has as long as it is whole: from
    /// where on, how long, and how fast.
    pub fn whole_of(&self, p: &Project) -> Option<(f64, u32, f64)> {
        self.whole_in(p, |id| p.shot_by_id(id))
    }

    /// The same, for somebody who has a quicker way to find a shot.
    fn whole_in<'a>(&self, p: &Project, shot: impl Fn(u64) -> Option<&'a Arc<crate::Shot>>) -> Option<(f64, u32, f64)> {
        match &self.source {
            Source::Shot(id) => shot(*id).map(|s| s.range()).map(|r| (r.start as f64, r.end - r.start, 1.0)),
            Source::Linked(l) => Some(l.extent().span(p.fps)).map(|(from, len)| (from, len, 1.0)),
            Source::Part(o) => o.scene.extent().part(&o.piece()?.which, p.fps),
            _ => None,
        }
    }

    /// There is something that it can stand for as a whole.
    pub fn can_be_whole(&self) -> bool {
        matches!(self.source, Source::Shot(_) | Source::Linked(_) | Source::Part(_))
    }

    /// Sets the speed of a strip that is not on a track yet. The part of the
    /// source stays the same, so it gets longer or shorter.
    pub fn run_at(&mut self, speed: f64) {
        self.whole &= speed == 1.0;
        if speed == 0.0 {
            self.speed = 0.0;
            return;
        }
        if speed < 0.0 {
            self.from = self.position(self.len as f64);
        }
        self.len = (self.len as f64 / speed.abs()).round().clamp(1.0, MAX_FRAME as f64) as u32;
        self.speed = speed;
    }

    /// The whole of a shot.
    pub fn of_shot(shot: &crate::Shot, start: u32) -> Strip {
        let r = shot.range();
        Strip { from: r.start as f64, whole: true, ..Strip::new(Source::Shot(shot.id), start, r.end - r.start) }
    }

    pub fn end(&self) -> u32 {
        self.start + self.len
    }
    pub fn range(&self) -> Range<u32> {
        self.start..self.end()
    }
    pub fn contains(&self, frame: u32) -> bool {
        self.range().contains(&frame)
    }

    /// Position in the source, `n` frames after the start of the strip.
    pub fn position(&self, n: f64) -> f64 {
        self.from + n * self.speed
    }

    /// The frame of the source that is seen during the `n`th frame. May lie
    /// outside of what there is.
    pub fn source_frame(&self, n: i64) -> i64 {
        let p = self.position(n as f64);
        if self.speed < 0.0 {
            (p - 1e-4).ceil() as i64 - 1
        } else {
            (p + 1e-4).floor() as i64
        }
    }

    /// The frames of the source that are seen from the `a`th to before the `b`th.
    fn frames_between(&self, a: i64, b: i64) -> Range<u32> {
        let (x, y) = (self.source_frame(a), self.source_frame(b - 1));
        let start = x.min(y).max(0) as u32;
        start..(x.max(y).max(0) as u32).max(start) + 1
    }

    /// Frames of the source minus frames of the film, if it plays as it is.
    pub fn shift(&self) -> Option<f64> {
        (self.speed == 1.0).then_some(self.from - self.start as f64)
    }

    /// Film frame at which a frame of the source is seen first, counted from
    /// the start of the strip.
    pub fn when(&self, source_frame: f64) -> Option<f64> {
        let edge = if self.speed < 0.0 { source_frame + 1.0 } else { source_frame };
        (self.speed != 0.0).then_some((edge - self.from) / self.speed)
    }

    /// The part of the source that is used.
    pub fn used(&self) -> Range<f64> {
        let (a, b) = (self.from, self.position(self.len as f64));
        a.min(b)..a.max(b)
    }

    /// How much there is of the source. `None` if there is always more, as of
    /// a picture.
    pub fn available(&self, p: &Project) -> Option<Range<f64>> {
        match &self.source {
            // Also what its marks leave out.
            Source::Shot(id) => Some(0.0..p.shot_by_id(*id)?.len() as f64),
            Source::Sound(c) => {
                // Until it has been read nobody knows how long it is.
                Some(0.0..c.ready()?.seconds() * p.fps as f64)
            }
            Source::Movie(m) => Some(0.0..m.frames(p.fps) as f64),
            Source::Linked(l) => Some(0.0..l.extent().frames(p.fps)),
            Source::Part(o) => Some(0.0..o.available()? / o.scene.extent().rate(p.fps)),
            Source::Picture(_) | Source::Title(_) => None,
        }
    }

    /// It can go on for longer than there is of the source: the last picture
    /// stays.
    pub fn holds(&self) -> bool {
        !matches!(self.source, Source::Sound(_))
    }

    /// Its keys, as many as there are.
    fn shift_keys(&mut self, by: i32) {
        self.view.shift(by);
        self.opacity.shift(by);
        self.volume.shift(by);
    }

    pub fn has_keys(&self) -> bool {
        self.view.is_keyed() || self.opacity.is_keyed() || self.volume.is_keyed()
    }

    /// What it is called.
    pub fn title<'a>(&'a self, p: &'a Project) -> &'a str {
        if !self.name.is_empty() {
            return &self.name;
        }
        match &self.source {
            Source::Shot(id) => p.shot_by_id(*id).map_or("Missing shot", |s| &s.name),
            Source::Sound(c) => &c.name,
            Source::Picture(f) => &f.name,
            Source::Movie(m) => &m.name,
            Source::Linked(l) => &l.name,
            Source::Part(o) => &o.label,
            Source::Title(t) => t.first_line(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: u64,
    pub name: String,
    /// In order of time, never overlapping.
    pub strips: Vec<Arc<Strip>>,
    /// Seen, or heard.
    pub on: bool,
    pub locked: bool,
    pub solo: bool,
    /// What the mixer does with its sound.
    pub sound: Channel,
}

impl Track {
    pub const MAX_VOLUME: f32 = sound::Sound::MAX_VOLUME;

    pub fn new(name: impl Into<String>) -> Track {
        let name = name.into();
        Track {
            id: new_id(),
            name,
            strips: Vec::new(),
            on: true,
            locked: false,
            solo: false,
            sound: Channel::default(),
        }
    }

    pub fn end(&self) -> u32 {
        self.strips.last().map_or(0, |s| s.end())
    }

    /// The strip at a frame.
    pub fn at(&self, frame: u32) -> Option<&Arc<Strip>> {
        let i = self.strips.partition_point(|s| s.end() <= frame);
        self.strips.get(i).filter(|s| s.start <= frame)
    }

    /// The gap around a frame, if there is no strip. The last one never ends.
    pub fn gap(&self, frame: u32) -> Option<Range<u32>> {
        let i = self.strips.partition_point(|s| s.end() <= frame);
        let end = self.strips.get(i).map_or(u32::MAX, |s| s.start);
        let start = i.checked_sub(1).map_or(0, |i| self.strips[i].end());
        (frame < end).then_some(start..end)
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.strips.iter().position(|s| s.id == id)
    }

    fn is_free(&self, r: &Range<u32>) -> bool {
        self.strips.iter().all(|s| s.end() <= r.start || s.start >= r.end)
    }

    /// The dissolve into strip `i`: its first frame and its length.
    pub fn dissolve(&self, i: usize) -> Option<(u32, u32)> {
        let (b, a) = (&self.strips[i], &self.strips[i.checked_sub(1)?]);
        if b.dissolve == 0 || a.end() != b.start {
            return None;
        }
        // Never past the middle of the strips on both sides.
        let len = b.dissolve.min(a.len.min(b.len).max(1));
        Some((b.start - len / 2, len))
    }

    /// How long strip `i` really takes to appear and to go away: never longer
    /// than it is there, and not at all where it dissolves instead.
    pub fn fades(&self, i: usize) -> [u32; 2] {
        let s = &self.strips[i];
        let next = (i + 1 < self.strips.len()).then(|| self.dissolve(i + 1)).flatten();
        let turns = [self.dissolve(i), next];
        [0, 1].map(|e| if turns[e].is_some() { 0 } else { s.fade[e].min(s.len) })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub frame: u32,
    pub name: String,
    pub tag: u8,
}

/// Which track.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Place {
    pub video: bool,
    pub track: usize,
}

impl Place {
    pub const fn video(track: usize) -> Place {
        Place { video: true, track }
    }
    pub const fn audio(track: usize) -> Place {
        Place { video: false, track }
    }
}

/// One version of the film.
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub id: u64,
    pub name: String,
    /// The lowest first. Never empty.
    pub video: Vec<Track>,
    pub audio: Vec<Track>,
    /// In order of time, one per frame at most.
    pub markers: Vec<Marker>,
    /// First and last frame that are played and exported, if not everything.
    pub marks: Option<(u32, u32)>,
    /// Scenes that were broken up.
    pub apart: Vec<Apart>,
    /// The looks that all shots and scenes are shown with at most. A clip can
    /// leave out more.
    pub looks: Looks,
    /// Of the mixer, in the order in which it shows them.
    pub groups: Vec<Group>,
    /// Where all sound ends.
    pub master: Channel,
}

/// What a clip shows of its shot, in frames of the shot.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub strip: u64,
    /// From its in to its out point.
    pub range: Range<u32>,
    /// Together with what is seen during a dissolve.
    pub seen: Range<u32>,
}

impl Cut {
    pub fn new(name: impl Into<String>) -> Cut {
        Cut {
            id: new_id(),
            name: name.into(),
            video: vec![Track::new("V1")],
            audio: vec![Track::new("A1")],
            markers: Vec::new(),
            marks: None,
            apart: Vec::new(),
            looks: Looks::All,
            groups: Vec::new(),
            master: Channel::default(),
        }
    }

    /// All shots in their order with the sounds of the project: what the film
    /// is before anybody edits it. The ids are the same each time.
    pub fn from_shots(p: &Project) -> Cut {
        let mut cut = Cut { id: 0, ..Cut::new("Edit 1") };
        let mut at = 0;
        for shot in &p.shots {
            let strip = Strip { id: shot.id, ..Strip::of_shot(shot, at) };
            at = strip.end();
            cut.video[0].strips.push(Arc::new(strip));
        }
        for s in &p.sounds {
            let start = s.start.max(0) as u32;
            let from = (start as i64 - s.start) as f64;
            let whole = s.clip.ready().map_or(f64::MAX, |a| (a.seconds() * p.fps as f64).ceil());
            let len = ((whole - from).max(0.0) as u32).min(at.saturating_sub(start));
            if len == 0 {
                continue;
            }
            let mut strip = Strip { id: s.id | 1 << 63, from, ..Strip::new(Source::Sound(s.clip.clone()), start, len) };
            strip.volume.value = s.volume;
            strip.on = !s.muted;
            let track = cut.free_audio(&strip.range(), 0);
            cut.audio[track].strips.push(Arc::new(strip));
            cut.audio[track].strips.sort_by_key(|s| s.start);
        }
        cut
    }

    pub fn duplicate(&self, name: impl Into<String>) -> Cut {
        let mut out = Cut { id: new_id(), name: name.into(), ..self.clone() };
        let mut ids = HashMap::new();
        for t in out.video.iter_mut().chain(&mut out.audio) {
            ids.insert(std::mem::replace(&mut t.id, new_id()), t.id);
            t.strips.iter_mut().for_each(|s| Arc::make_mut(s).id = new_id());
        }
        out.renew_mixer(ids);
        out
    }

    /// Frames until nothing more comes.
    pub fn len(&self) -> u32 {
        self.tracks().map(|(_, t)| t.end()).max().unwrap_or(0)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The frames that are played and exported. Never empty.
    pub fn range(&self) -> Range<u32> {
        match self.marks {
            Some((a, b)) => a..b.max(a) + 1,
            None => 0..self.len().max(1),
        }
    }

    pub fn tracks(&self) -> impl Iterator<Item = (Place, &Track)> {
        let video = self.video.iter().enumerate().map(|(i, t)| (Place::video(i), t));
        video.chain(self.audio.iter().enumerate().map(|(i, t)| (Place::audio(i), t)))
    }
    fn tracks_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        self.video.iter_mut().chain(&mut self.audio)
    }
    pub fn track(&self, at: Place) -> &Track {
        &(if at.video { &self.video } else { &self.audio })[at.track]
    }
    pub fn track_mut(&mut self, at: Place) -> &mut Track {
        &mut (if at.video { &mut self.video } else { &mut self.audio })[at.track]
    }

    pub fn strips(&self) -> impl Iterator<Item = (Place, &Arc<Strip>)> {
        self.tracks().flat_map(|(p, t)| t.strips.iter().map(move |s| (p, s)))
    }

    /// Where a strip is: its track and its place on it.
    pub fn find(&self, id: u64) -> Option<(Place, usize)> {
        self.tracks().find_map(|(p, t)| Some((p, t.index(id)?)))
    }
    pub fn strip(&self, id: u64) -> Option<&Arc<Strip>> {
        let (at, i) = self.find(id)?;
        Some(&self.track(at).strips[i])
    }
    pub fn strip_mut(&mut self, id: u64) -> Option<&mut Strip> {
        let (at, i) = self.find(id)?;
        Some(Arc::make_mut(&mut self.track_mut(at).strips[i]))
    }

    /// The same, but nothing that is on a locked track.
    pub fn free_mut(&mut self, id: u64) -> Option<&mut Strip> {
        self.is_free(id).then(|| self.strip_mut(id))?
    }

    /// Those of these strips that there are, in the order of the tracks.
    pub fn picked(&self, ids: &[u64]) -> impl Iterator<Item = (Place, &Arc<Strip>)> {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        self.strips().filter(move |(_, s)| ids.contains(&s.id))
    }

    /// Changes each of these strips that is not on a locked track.
    pub fn change_all(&mut self, ids: &[u64], mut f: impl FnMut(&mut Strip)) {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        let open = self.tracks_mut().filter(|t| !t.locked).flat_map(|t| &mut t.strips);
        open.filter(|s| ids.contains(&s.id)).for_each(|s| f(Arc::make_mut(s)));
    }

    pub fn has_track(&self, at: Place) -> bool {
        at.track < if at.video { self.video.len() } else { self.audio.len() }
    }

    /// These strips and all that are linked to them.
    pub fn linked(&self, ids: &[u64]) -> Vec<u64> {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        let own = self.strips().filter(|(_, s)| ids.contains(&s.id));
        let links: HashSet<u64> = own.filter_map(|(_, s)| s.link).collect();
        let with = |s: &Strip| ids.contains(&s.id) || s.link.is_some_and(|l| links.contains(&l));
        self.strips().filter(|(_, s)| with(s)).map(|(_, s)| s.id).collect()
    }

    /// The video tracks that are seen, or the sound tracks that are heard.
    pub fn active(&self, video: bool) -> impl Iterator<Item = &Track> {
        let list = if video { &self.video } else { &self.audio };
        let solo = list.iter().any(|t| t.solo);
        list.iter().filter(move |t| t.on && (!solo || t.solo))
    }

    /// Every frame where something begins or ends, in order.
    pub fn edges(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self.strips().flat_map(|(_, s)| [s.start, s.end()]).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The first sound track from `from` on with room there, which may have to
    /// be made.
    pub fn free_audio(&mut self, r: &Range<u32>, from: usize) -> usize {
        let free = |t: &Track| !t.locked && t.is_free(r);
        match (from..self.audio.len()).find(|i| free(&self.audio[*i])) {
            Some(i) => i,
            None => {
                self.add_track(false);
                self.audio.len() - 1
            }
        }
    }

    /// The lowest video track with room there and nothing above it that would
    /// hide it. If there is none, it is the next one to be made.
    pub fn free_video(&self, r: &Range<u32>) -> usize {
        let top = self.video.iter().rposition(|t| !t.is_free(r)).map_or(0, |i| i + 1);
        (top..self.video.len()).find(|i| !self.video[*i].locked).unwrap_or(self.video.len())
    }

    /// Adds a track on top of the others, or below the other sound tracks.
    pub fn add_track(&mut self, video: bool) {
        let list = if video { &mut self.video } else { &mut self.audio };
        let letter = if video { 'V' } else { 'A' };
        let name = (1..).map(|i| format!("{letter}{i}")).find(|n| list.iter().all(|t| t.name != *n)).unwrap();
        list.push(Track::new(name));
    }

    /// Which frames of a shot the film shows, clip by clip.
    pub fn uses(&self, shot: u64) -> Vec<Use> {
        let mut out = Vec::new();
        for t in self.active(true) {
            for (i, s) in t.strips.iter().enumerate().filter(|(_, s)| s.on && s.source == Source::Shot(shot)) {
                let frames = |a: i64, b: i64| s.frames_between(a, b);
                let (start, len) = (s.start as i64, s.len as i64);
                let before = t.dissolve(i).map_or(0, |(f, _)| f as i64 - start);
                let next = Some(i + 1).filter(|n| *n < t.strips.len()).and_then(|n| t.dissolve(n));
                let after = next.map_or(len, |(f, n)| (f + n) as i64 - start);
                out.push(Use { strip: s.id, range: frames(0, len), seen: frames(before, after) });
            }
        }
        out
    }

    /// The frames of a shot that are used, from the ins to the outs of its
    /// clips. In order, and each frame only once.
    pub fn parts_of(&self, shot: &crate::Shot) -> Vec<Range<u32>> {
        Cut::joined(self.uses(shot.id).into_iter().map(|u| u.range), shot.len())
    }

    /// The same for every shot that is used, all in one go.
    pub fn parts(&self, p: &Project) -> HashMap<u64, Vec<Range<u32>>> {
        let mut all: HashMap<u64, Vec<Range<u32>>> = HashMap::new();
        for s in self.active(true).flat_map(|t| &t.strips).filter(|s| s.on) {
            if let Source::Shot(id) = s.source {
                all.entry(id).or_default().push(s.frames_between(0, s.len as i64));
            }
        }
        let shots = p.shots.iter().filter_map(|s| Some((s.id, Cut::joined(all.remove(&s.id)?.into_iter(), s.len()))));
        shots.collect()
    }

    fn joined(uses: impl Iterator<Item = Range<u32>>, len: u32) -> Vec<Range<u32>> {
        let mut all: Vec<Range<u32>> = uses.map(|r| r.start..r.end.min(len)).filter(|r| !r.is_empty()).collect();
        all.sort_by_key(|r| r.start);
        let mut out: Vec<Range<u32>> = Vec::new();
        for r in all {
            match out.last_mut().filter(|o| r.start <= o.end) {
                Some(o) => o.end = o.end.max(r.end),
                None => out.push(r),
            }
        }
        out
    }

    /// The clip that a stretch of a shot is seen in: the one `wanted`, or else
    /// the first.
    pub fn strip_with(&self, shot: u64, frames: &Range<u32>, wanted: Option<u64>) -> Option<&Arc<Strip>> {
        let uses = self.uses(shot).into_iter();
        let there = uses.filter(|u| u.range.start < frames.end && frames.start < u.range.end);
        let strips = there.filter_map(|u| self.strip(u.strip));
        strips.min_by_key(|s| (Some(s.id) != wanted, s.start))
    }

    /// Where a shot is seen first.
    pub fn first_of(&self, shot: u64) -> Option<&Arc<Strip>> {
        let all = self.video.iter().flat_map(|t| &t.strips);
        all.filter(|s| s.source == Source::Shot(shot)).min_by_key(|s| s.start)
    }
}

impl Project {
    pub fn shot_by_id(&self, id: u64) -> Option<&Arc<crate::Shot>> {
        self.shots.iter().find(|s| s.id == id)
    }

    /// The version of the film that is being worked on, once there is one.
    pub fn cut(&self) -> Option<&Arc<Cut>> {
        self.cuts.get(self.cut).or(self.cuts.first())
    }

    /// The film as it is: edited, or just all shots in a row.
    pub fn film(&self) -> Arc<Cut> {
        self.cut().cloned().unwrap_or_else(|| Arc::new(Cut::from_shots(self)))
    }

    /// The film, to be changed. From now on the sounds of the project are part
    /// of it.
    pub fn film_mut(&mut self) -> &mut Cut {
        if self.cuts.is_empty() {
            let mut cut = Cut::from_shots(self);
            cut.id = new_id();
            self.cuts.push(Arc::new(cut));
            for s in std::mem::take(&mut self.sounds) {
                self.add_media(Source::Sound(s.clip));
            }
        }
        self.cut = self.cut.min(self.cuts.len() - 1);
        Arc::make_mut(&mut self.cuts[self.cut])
    }

    /// Brings strips that stand for whole shots and scenes up to date with
    /// them. What comes after them moves along. True if anything had to change.
    pub fn follow_shots(&mut self) -> bool {
        let (given, mut any) = (self.given(), false);
        let shots: HashMap<u64, Arc<crate::Shot>> = self.shots.iter().map(|s| (s.id, s.clone())).collect();
        for i in 0..self.cuts.len() {
            // This is asked for after every edit, and mostly there is nothing to
            // do.
            if self.cuts[i].is_up_to_date(self, &shots, &given) {
                continue;
            }
            let mut cut = (*self.cuts[i]).clone();
            cut.give(self, &given);
            cut.follow(self);
            if cut != *self.cuts[i] {
                self.cuts[i] = Arc::new(cut);
                any = true;
            }
        }
        self.give_notes(&given) | self.follow_notes() | any
    }

    /// A note that its scene has already moves along with its shot there, and
    /// becomes larger with the paper.
    fn follow_notes(&mut self) -> bool {
        let mut any = false;
        for n in &mut self.notes {
            let Some(there) = n.scene.as_ref().and_then(|l| l.loaded()) else { continue };
            let same = |o: &&Arc<Note>| o.key == n.key && o.time == n.time && o.text == n.text;
            let Some(o) = there.project.notes.iter().find(same) else { continue };
            let new = Note { shot: o.shot.clone(), frame: o.frame, strokes: o.strokes.clone(), ..(**n).clone() };
            if !new.says(n) {
                *n = Arc::new(new);
                any = true;
            }
        }
        any
    }

    /// Remembers a file that was imported for the film, whether it is in use
    /// or not. If it is there already, returns that one. A movie or a scene that
    /// was read again takes the place of the old one everywhere, as its file has.
    pub fn add_media(&mut self, source: Source) -> Source {
        let source = match source {
            Source::Shot(_) | Source::Title(_) | Source::Part(_) => return source,
            Source::Sound(s) => Source::Sound(self.known_clip(s)),
            Source::Picture(f) => {
                let film = self.cuts.iter().flat_map(|c| c.strips()).map(|(_, s)| &s.source);
                let same = film.chain(&self.media).find_map(|s| match s {
                    Source::Picture(o) if o.name == f.name && o.bytes == f.bytes => Some(o.clone()),
                    _ => None,
                });
                Source::Picture(same.unwrap_or(f))
            }
            Source::Movie(m) => {
                let old: Vec<_> = self.movies().into_iter().filter(|o| o.path == m.path).cloned().collect();
                let new = Source::Movie(m);
                old.into_iter().for_each(|o| self.replace_media(&Source::Movie(o), &new));
                new
            }
            Source::Linked(l) => {
                // Notes and what is known of it may be all that is left of it.
                let notes = self.notes.iter().filter_map(|n| n.scene.as_ref());
                let apart = self.cuts.iter().flat_map(|c| c.apart.iter().map(|a| &a.scene));
                let known = self.scenes().into_iter().chain(notes).chain(apart).filter(|o| o.path == l.path);
                let mut old: Vec<_> = known.cloned().collect();
                old.sort_by_key(|o| o.id);
                old.dedup_by_key(|o| o.id);
                let new = Source::Linked(l);
                old.into_iter().for_each(|o| self.replace_media(&Source::Linked(o), &new));
                new
            }
        };
        if !self.media.contains(&source) {
            self.media.push(source.clone());
        }
        source
    }

    /// The sound of the project that is the same as this one, if there is one. A
    /// file that was read again takes the place of the old one everywhere, and
    /// also of a copy of it that is part of the project.
    pub fn known_clip(&mut self, new: Arc<sound::Clip>) -> Arc<sound::Clip> {
        let clips = self.clips();
        if clips.iter().any(|c| c.id == new.id) {
            return new;
        }
        let Some(path) = new.path() else {
            let same = clips.into_iter().find(|c| c.name == new.name && c.inside() == new.inside());
            return same.cloned().unwrap_or(new);
        };
        let same = |c: &&&Arc<sound::Clip>| c.path() == Some(path) || (c.name == new.name && c.is_copy_of(path));
        let old: Vec<_> = clips.iter().filter(same).map(|c| Source::Sound((*c).clone())).collect();
        let to = Source::Sound(new.clone());
        old.iter().for_each(|o| self.replace_media(o, &to));
        new
    }

    /// Sounds, movies and scenes whose file is not where it was. Looks on the
    /// disk.
    pub fn missing_files(&self) -> Vec<PathBuf> {
        let sounds = self.clips().into_iter().filter_map(|c| c.path());
        let movies = self.movies().into_iter().map(|m| &*m.path);
        let all = sounds.chain(movies).chain(self.scenes().into_iter().map(|l| &*l.path));
        let mut gone: Vec<PathBuf> = all.filter(|p| !p.is_file()).map(Path::to_owned).collect();
        gone.sort();
        gone.dedup();
        gone
    }

    /// Puts a sound, picture, movie or scene in the place of another one,
    /// wherever that is used.
    pub fn replace_media(&mut self, old: &Source, new: &Source) {
        if old == new {
            return;
        }
        if let (Source::Sound(a), Source::Sound(b)) = (old, new) {
            let swap = |list: &mut Vec<sound::Sound>| {
                list.iter_mut().filter(|s| s.clip.id == a.id).for_each(|s| s.clip = b.clone());
            };
            swap(&mut self.sounds);
            for shot in self.shots.iter_mut().filter(|s| s.sounds.iter().any(|s| s.clip.id == a.id)) {
                swap(&mut Arc::make_mut(shot).sounds);
            }
        }
        for cut in self.cuts.iter_mut().filter(|c| c.strips().any(|(_, s)| s.source == *old)) {
            let cut = Arc::make_mut(cut);
            for t in cut.video.iter_mut().chain(&mut cut.audio) {
                for s in t.strips.iter_mut().filter(|s| s.source == *old) {
                    Arc::make_mut(s).source = new.clone();
                }
            }
        }
        if let (Source::Linked(a), Source::Linked(b)) = (old, new) {
            self.replace_scene(a, b);
        }
        self.media.iter_mut().filter(|m| *m == old).for_each(|m| *m = new.clone());
        let mut seen = false;
        self.media.retain(|m| m != new || !std::mem::replace(&mut seen, true));
    }

    /// All sound files of the project, each of them once.
    pub fn clips(&self) -> Vec<&Arc<sound::Clip>> {
        fn of(s: &Source) -> Option<&Arc<sound::Clip>> {
            match s {
                Source::Sound(c) => Some(c),
                Source::Movie(m) => m.sound.as_ref(),
                _ => None,
            }
        }
        let shots = self.sounds.iter().chain(self.shots.iter().flat_map(|s| &s.sounds)).map(|s| &s.clip);
        let film = self.cuts.iter().flat_map(|c| c.strips()).map(|(_, s)| &s.source);
        let mut out: Vec<&Arc<sound::Clip>> = shots.chain(film.chain(&self.media).filter_map(of)).collect();
        let mut seen = std::collections::HashSet::new();
        out.retain(|c| seen.insert(c.id));
        out
    }

    /// All movies of the project, each of them once.
    pub fn movies(&self) -> Vec<&Arc<Movie>> {
        let film = self.cuts.iter().flat_map(|c| c.strips()).map(|(_, s)| &s.source);
        let of = |s: &'_ Source| matches!(s, Source::Movie(_));
        let mut out: Vec<&Arc<Movie>> = Vec::new();
        for s in film.chain(&self.media).filter(|s| of(s)) {
            if let Source::Movie(m) = s {
                if out.iter().all(|o| o.id != m.id) {
                    out.push(m);
                }
            }
        }
        out
    }

    /// Name for a new version of the film that is not in use yet.
    pub fn free_cut_name(&self) -> String {
        (1..).map(|i| format!("Edit {i}")).find(|n| self.cuts.iter().all(|c| c.name != *n)).unwrap()
    }
}

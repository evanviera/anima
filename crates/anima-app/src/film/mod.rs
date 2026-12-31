//! Edit mode: cutting the film together from the shots of the project.
//!
//! Nothing here holds pictures of the shots. The film points at them, so what
//! is drawn or painted is in the film at once.

mod bin;
mod commands;
mod drag;
mod inspector;
mod letters;
mod mixer;
mod monitor;
pub mod notes;
mod record;
mod scenes;
mod stills;
mod timeline;
#[cfg(test)]
mod trial;

pub use timeline::{peak, wave_of, SOUND, WAVE};

pub use bin::is_media;
pub use commands::{Do, Speed};
pub use inspector::speed_dialog;
pub use letters::{letter_dialog, tell_dialog, Reading, Sending};
pub use scenes::{open_dialog as open_scene_dialog, trouble as trouble_of_scene};

use crate::app::App;
use crate::audio;
use crate::dialogs::Dialog;
use crate::files::{Pick, PickKind};
use crate::keys::Keymap;
use crate::theme::Icon;
use crate::{panels, prefs};
use anima_core::comp::Looks;
use anima_core::doc::MAX_FRAME;
use anima_core::export::Progress;
use anima_core::film::{linked, movie, Cut, Edge, Place, Source, Strip, Track, Use};
use anima_core::sound::Mix;
use anima_core::{Project, Shot};
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Weak};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum Tool {
    #[default]
    Select,
    After,
    Ripple,
    Roll,
    Stretch,
    Razor,
    Slip,
    Slide,
    Punch,
    Hand,
    Zoom,
}

impl Tool {
    pub const ALL: [(Tool, Icon); 11] = [
        (Tool::Select, Icon::Arrow),
        (Tool::After, Icon::After),
        (Tool::Ripple, Icon::Ripple),
        (Tool::Roll, Icon::Roll),
        (Tool::Stretch, Icon::Stretch),
        (Tool::Razor, Icon::Razor),
        (Tool::Slip, Icon::Slip),
        (Tool::Slide, Icon::Slide),
        (Tool::Punch, Icon::Punch),
        (Tool::Hand, Icon::Hand),
        (Tool::Zoom, Icon::Magnifier),
    ];

    /// What to do with it, in a few words.
    fn hint(self) -> &'static str {
        match self {
            Tool::Select => "Drag clips to move them, their edges to trim. Ctrl makes room, Alt on the way copies",
            Tool::After => "Click to select everything from here on. Shift: only on this track",
            Tool::Ripple => "Drag an edge: everything after it moves along",
            Tool::Roll => "Drag a cut: one clip gets longer, the other shorter",
            Tool::Stretch => "Drag an edge: the clip runs slower or faster",
            Tool::Razor => "Click to cut a clip in two. Shift: all tracks",
            Tool::Slip => "Drag a clip: another part of it is seen, in the same place",
            Tool::Slide => "Drag a clip: its neighbours make room",
            Tool::Punch => "Draw a frame on the picture: the clip zooms to it",
            Tool::Hand => "Drag to move the timeline",
            Tool::Zoom => "Click to zoom in, Alt + click to zoom out, or drag across a part",
        }
    }
}

/// What people set up once.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FilmPrefs {
    pub snap: bool,
    /// Clips that are linked are selected together.
    pub linked: bool,
    pub looped: bool,
    /// The sound of the film is heard while its shots are drawn.
    pub under: bool,
    /// The film is heard while a voice is recorded.
    pub hear: bool,
    /// Heights of the tracks.
    pub video: f32,
    pub audio: f32,
    /// The names of the parts of the bin that are folded away.
    pub folded: Vec<String>,
}

impl Default for FilmPrefs {
    fn default() -> Self {
        FilmPrefs {
            snap: true,
            linked: true,
            looped: false,
            hear: true,
            under: true,
            video: 52.0,
            audio: 44.0,
            folded: Vec::new(),
        }
    }
}

/// Playback of the film, or of a source that is looked at.
pub struct Play {
    source: bool,
    /// Frames, with a fraction.
    from: f64,
    started: f64,
    /// Below 0 for backwards.
    pub speed: f64,
    range: Range<u32>,
    /// It is all there is, and not the part between the marks.
    whole: bool,
}

impl Play {
    /// The frame that is on, or None once it is over.
    fn at(&self, now: f64, fps: f32, looped: bool) -> Option<u32> {
        let t = self.from + (now - self.started).max(0.0) * fps as f64 * self.speed;
        let (a, b) = (self.range.start as f64, self.range.end as f64);
        if looped {
            return Some((a + (t - a).rem_euclid((b - a).max(1.0))) as u32);
        }
        (t >= a && t < b).then_some(t as u32)
    }

    /// The next `n` frames.
    fn ahead(&self, now: f64, fps: f32, looped: bool, n: usize) -> Vec<u32> {
        let step = 1.0 / (fps as f64 * self.speed.abs().max(0.01));
        let mut out: Vec<u32> = (1..=n).map_while(|i| self.at(now + i as f64 * step, fps, looped)).collect();
        out.dedup();
        out
    }
}

/// A shot, sound or file that is looked at on its own, to choose a part of it.
pub struct SourceView {
    pub source: Source,
    /// It alone, as if it were a film.
    pub cut: Arc<Cut>,
    of: Weak<Project>,
    pub frame: u32,
    pub marks: Option<(u32, u32)>,
}

pub struct Film {
    /// The film is being edited, instead of a shot being drawn.
    pub on: bool,
    /// Where the playhead is.
    pub frame: u32,
    pub selected: Vec<u64>,
    /// An edge that was clicked, for trimming by key.
    pub edge: Option<(u64, Edge)>,
    /// A gap that was clicked: its track and a frame in it.
    pub gap: Option<(Place, u32)>,
    /// A dissolve that was clicked, by the clip it leads to.
    pub joint: Option<u64>,
    pub tool: Tool,
    /// The tracks that new clips go to, for pictures and for sounds.
    pub targets: [usize; 2],
    pub play: Option<Play>,
    pub record: Option<record::Recording>,
    pub source: Option<SourceView>,
    /// Keys go to the source view.
    pub on_source: bool,
    pub bin: bin::Bin,
    pub view: timeline::View,
    pub mixer: mixer::Mixer,
    pub monitor: monitor::Monitor,
    pub stills: stills::Stills,
    pub watch: scenes::Watch,
    pub inspector: inspector::State,
    /// What films have sent to this project.
    pub inbox: letters::Inbox,
    /// The new shots of the letter that is being read.
    pub unpacked: Option<letters::Unpacked>,
    /// The note that is being written.
    pub writing: Option<notes::Writing>,
    pub notes: notes::View,
    talks: letters::Cache,
    /// Copied clips with their tracks.
    clip: Vec<(Place, Strip)>,
    cache: RefCell<Cache>,
    /// The clip one went to draw on.
    pub drawn: Option<u64>,
    /// Files that were just dropped on the window, and when. Where that was is
    /// known only once the pointer moves again.
    drop: Option<(Vec<std::path::PathBuf>, f64)>,
}

/// What is asked for again and again as long as the project stays the same.
#[derive(Default)]
struct Cache {
    of: Weak<Project>,
    cut: Option<Arc<Cut>>,
    /// Where each shot is in the list.
    shots: OnceCell<HashMap<u64, usize>>,
}

impl Default for Film {
    fn default() -> Self {
        Film {
            on: false,
            frame: 0,
            selected: Vec::new(),
            edge: None,
            gap: None,
            joint: None,
            tool: Tool::Select,
            targets: [0; 2],
            play: None,
            record: None,
            source: None,
            on_source: false,
            bin: Default::default(),
            view: Default::default(),
            mixer: Default::default(),
            monitor: Default::default(),
            stills: Default::default(),
            watch: Default::default(),
            inspector: Default::default(),
            inbox: Default::default(),
            unpacked: None,
            writing: None,
            notes: Default::default(),
            talks: Default::default(),
            clip: Vec::new(),
            cache: Default::default(),
            drawn: None,
            drop: None,
        }
    }
}

impl Film {
    /// Selects these clips and nothing else: no edge, gap or dissolve either.
    pub fn select(&mut self, ids: Vec<u64>) {
        self.selected = ids;
        (self.edge, self.gap, self.joint) = (None, None, None);
    }

    pub fn can_paste(&self) -> bool {
        !self.clip.is_empty()
    }

    /// Copied clips show the same as those in the film after files were replaced.
    pub fn replace_copied(&mut self, list: &[(Source, Source)]) {
        for (_, s) in &mut self.clip {
            if let Some((_, new)) = list.iter().find(|(old, _)| *old == s.source) {
                s.source = new.clone();
            }
        }
    }

    pub fn dropped(&mut self, paths: Vec<std::path::PathBuf>, now: f64) {
        if !paths.is_empty() {
            // Those from just before may still be waiting.
            let mut all = self.drop.take().map_or(Vec::new(), |(paths, _)| paths);
            all.extend(paths);
            self.drop = Some((all, now));
        }
    }
}

/// Minutes, seconds and frames.
pub fn timecode(frame: u32, fps: f32) -> String {
    let fps = fps.round().max(1.0) as u32;
    let s = frame / fps;
    format!("{}:{:02}:{:02}", s / 60, s % 60, frame % fps)
}

/// The other way round. A number without colons counts frames.
pub fn from_timecode(text: &str, fps: f32) -> Option<u32> {
    let part = |p: &str| p.trim().parse::<u32>().ok().map(u64::from);
    let parts: Vec<u64> = text.trim().split([':', '.', ';']).map(part).collect::<Option<_>>()?;
    let fps = fps.round().max(1.0) as u64;
    let (seconds, frames) = match parts[..] {
        [f] => (0, f),
        [s, f] => (s, f),
        [m, s, f] => (m * 60 + s, f),
        [h, m, s, f] => (h * 3600 + m * 60 + s, f),
        _ => return None,
    };
    Some(seconds * fps + frames).filter(|f| *f <= MAX_FRAME as u64).map(|f| f as u32)
}

/// Half a second, for fades and dissolves.
pub fn short(fps: f32) -> u32 {
    (fps / 2.0).round().max(1.0) as u32
}

/// One source on a track of its own.
fn alone(p: &Project, source: &Source, looks: Looks) -> Cut {
    let mut cut = Cut { id: 1, ..Cut::new("") };
    let strip = Strip { id: 1, looks, ..Strip::all_of(p, source) };
    let len = match source {
        // Also what the marks leave out.
        Source::Shot(id) => p.shot_by_id(*id).map_or(1, |s| s.len()),
        Source::Linked(l) => l.extent().frames(p.fps).round().max(1.0) as u32,
        Source::Part(_) => strip.available(p).map_or(strip.len, |r| r.end.round().max(1.0) as u32),
        _ => strip.len,
    };
    let track = if matches!(source, Source::Sound(_)) { &mut cut.audio } else { &mut cut.video };
    track[0].strips.push(Arc::new(Strip { from: 0.0, speed: 1.0, len, whole: false, ..strip }));
    cut
}

impl App {
    /// The film as it is now.
    pub fn cut(&self) -> Arc<Cut> {
        self.cached(|c| c.cut.get_or_insert_with(|| self.project.film()).clone())
    }

    /// The same as [`Project::shot_by_id`], but quick with thousands of them.
    pub fn shot_of(&self, id: u64) -> Option<&Arc<Shot>> {
        let all = &self.project.shots;
        let index = || all.iter().enumerate().rev().map(|(i, s)| (s.id, i)).collect();
        all.get(self.cached(|c| c.shots.get_or_init(index).get(&id).copied())?)
    }

    fn cached<R>(&self, f: impl FnOnce(&mut Cache) -> R) -> R {
        let mut c = self.film.cache.borrow_mut();
        if c.of.as_ptr() != Arc::as_ptr(&self.project) {
            *c = Cache { of: Arc::downgrade(&self.project), ..Cache::default() };
        }
        f(&mut c)
    }

    /// Changes the film as one undo step. Steps with the same key merge.
    pub fn edit_cut<R>(&mut self, label: &str, key: u64, f: impl FnOnce(&Project, &mut Cut) -> R) -> R {
        self.edit_keyed(label, key, |p, _| {
            p.film_mut();
            let i = p.cut;
            let mut cut = (*p.cuts[i]).clone();
            let r = f(p, &mut cut);
            p.cuts[i] = Arc::new(cut);
            r
        })
    }

    /// Like [`App::edit_cut`], but without a step if nothing changes. True if
    /// something did.
    pub fn try_cut(&mut self, label: &str, key: u64, f: impl FnOnce(&Project, &mut Cut)) -> bool {
        let old = self.cut();
        let mut cut = (*old).clone();
        f(&self.project, &mut cut);
        if cut == *old {
            return false;
        }
        self.edit_cut(label, key, |_, c| *c = Cut { id: c.id, ..cut });
        true
    }

    /// Changes one clip.
    pub fn edit_strip(&mut self, label: &str, key: u64, id: u64, f: impl FnOnce(&mut Strip)) {
        if self.is_held(&[id]) {
            return;
        }
        self.try_cut(label, key, |_, c| {
            if let Some(s) = c.free_mut(id) {
                f(s);
            }
        });
    }

    /// Changes each of these clips that is not on a locked track.
    pub fn edit_strips(&mut self, label: &str, key: u64, ids: &[u64], f: impl Fn(&mut Strip)) {
        if self.is_held(ids) {
            return;
        }
        self.try_cut(label, key, |_, c| c.change_all(ids, f));
    }

    /// Whether all of these are on locked tracks, and says so.
    pub fn is_held(&mut self, ids: &[u64]) -> bool {
        let cut = self.cut();
        let held = !ids.is_empty() && cut.picked(ids).all(|(at, _)| cut.track(at).locked);
        if held {
            self.toast("This track is locked");
        }
        held
    }

    /// The film may have become shorter, or have lost clips.
    pub fn film_changed(&mut self) {
        if !self.film.on {
            return;
        }
        let cut = self.cut();
        let f = &mut self.film;
        f.mixer.tidy(&cut);
        let all: HashSet<u64> = cut.strips().map(|(_, s)| s.id).collect();
        let there = |id: &u64| all.contains(id);
        f.selected.retain(there);
        f.edge = f.edge.filter(|e| there(&e.0));
        f.joint = f.joint.filter(|id| cut.strip(*id).is_some_and(|s| s.dissolve > 0));
        f.gap = f.gap.filter(|(at, frame)| {
            let track = if at.video { &cut.video } else { &cut.audio }.get(at.track);
            track.is_some_and(|t| t.gap(*frame).is_some_and(|g| g.end != u32::MAX))
        });
        f.targets = [f.targets[0].min(cut.video.len() - 1), f.targets[1].min(cut.audio.len().max(1) - 1)];
        // What was chosen in the list on the left may be gone.
        f.bin.tidy(&self.project);
        // A shot that is looked at may be gone.
        if let Some(Source::Shot(id)) = f.source.as_ref().map(|s| &s.source) {
            if self.project.shot_by_id(*id).is_none() {
                self.close_source();
            }
        }
    }

    // ---- From drawing to editing and back -------------------------------------

    pub fn set_editing(&mut self, on: bool) {
        if on == self.film.on {
            return;
        }
        self.commit_float();
        self.stop();
        self.drop_drag();
        self.finish_note();
        self.film.on = on;
        Keymap::get(&self.files.ctx).set_mode(self.now());
        if on {
            if let Some((id, f)) = self.drawing_in_film() {
                self.film.frame = f;
                self.film.view.reveal = true;
                self.film.drawn = Some(id);
            }
            self.film_changed();
            self.prepare_film();
        } else if let Some((id, shot, frame)) = self.shot_at(self.film.frame) {
            self.film.drawn = Some(id);
            self.go_to_shot(shot);
            self.go_to_frame(frame);
        }
    }

    /// Where the frame that is drawn on is seen in the film: in the clip one
    /// came from, in the one at the playhead, or else where it comes first.
    fn drawing_in_film(&self) -> Option<(u64, u32)> {
        let (cut, shot, c) = (self.cut(), self.shot().id, self.cursor);
        let near = self.shot_at(self.film.frame).map(|s| s.0);
        let shows = |s: &&Arc<Strip>| s.source == Source::Shot(shot);
        let found = [self.film.drawn, near].into_iter().flatten().filter_map(|id| cut.strip(id)).find(shows);
        let s = found.or_else(|| cut.first_of(shot))?;
        let n = s.when(c.frame as f64).unwrap_or(0.0).ceil().clamp(0.0, s.len as f64 - 1.0);
        Some((s.id, s.start + n as u32))
    }

    /// New shots go into the film by themselves, unless their track is locked.
    pub fn say_if_not_in_film(&mut self, in_film: bool) {
        if !in_film {
            self.toast("The track is locked, so the film does not have this shot yet. Add it in Edit");
        }
    }

    /// Where the film shows the shot that is drawn on, for the sound there: in
    /// the clip one came from, or else where it comes first.
    pub fn film_under(&self) -> Option<Arc<Strip>> {
        let (cut, id) = (self.project.cut()?, self.shot().id);
        let from = self.film.drawn.and_then(|id| cut.strip(id)).filter(|s| s.source == Source::Shot(id));
        from.or_else(|| cut.first_of(id)).filter(|s| s.shift().is_some()).cloned()
    }

    /// The parts of the shot that is drawn on that the film uses, unless that
    /// is simply all of it. The clip one came from is the first.
    pub fn used_in_film(&self) -> Vec<Use> {
        let Some(cut) = self.project.cut() else { return Vec::new() };
        let (shot, mut uses) = (self.shot(), cut.uses(self.shot().id));
        let all = shot.range();
        if uses.iter().all(|u| u.range == all) {
            return Vec::new();
        }
        uses.sort_by_key(|u| Some(u.strip) != self.film.drawn);
        uses
    }

    /// The topmost shot that is seen at a frame of the film: the clip, the
    /// shot and the frame of it.
    pub fn shot_at(&self, frame: u32) -> Option<(u64, usize, u32)> {
        let cut = self.cut();
        let tracks: Vec<&Track> = cut.active(true).collect();
        tracks.into_iter().rev().filter_map(|t| t.at(frame)).filter(|s| s.on).find_map(|s| self.shot_in(s, frame))
    }

    /// The shot and the frame of it that a clip shows.
    pub fn shot_in(&self, s: &Strip, frame: u32) -> Option<(u64, usize, u32)> {
        let Source::Shot(id) = s.source else { return None };
        let i = self.project.shots.iter().position(|s| s.id == id)?;
        let n = s.source_frame(frame as i64 - s.start as i64);
        Some((s.id, i, n.clamp(0, self.project.shots[i].len() as i64 - 1) as u32))
    }

    /// Opens the shot of a clip for drawing, at the frame that is seen. If
    /// that is of another clip, the one that was pointed at.
    pub fn draw_on(&mut self, id: u64, pointed: Option<u32>) {
        let cut = self.cut();
        let Some(s) = cut.strip(id) else { return };
        let seen = Some(self.film.frame).filter(|f| s.range().contains(f));
        let frame = seen.or(pointed).unwrap_or(s.start).clamp(s.start, s.end() - 1);
        let Some((_, shot, frame)) = self.shot_in(s, frame) else {
            return self.toast(match s.source.scene() {
                Some(l) => format!("“{}” is a project of its own. Right-click it to open that", l.name),
                None => "Only shots can be drawn on".into(),
            });
        };
        self.set_editing(false);
        self.film.drawn = Some(id);
        self.go_to_shot(shot);
        self.go_to_frame(frame);
    }

    /// Gets sounds and movies ready to be played.
    pub fn prepare_film(&mut self) {
        self.prepare_sounds();
        let cache = movie_cache();
        let prepare = |p: &Project| {
            for m in p.movies() {
                let ctx = self.files.ctx.clone();
                m.prepare(p.fps, &cache, move || ctx.request_repaint());
            }
        };
        prepare(&self.project);
        self.project.loaded_scenes().iter().for_each(|l| prepare(&l.project));
    }

    // ---- Playing --------------------------------------------------------------

    /// The frame that is on, in the film or in the source view.
    pub fn film_head(&self) -> u32 {
        match &self.film.source {
            Some(s) if self.film.on_source => s.frame,
            _ => self.film.frame,
        }
    }

    /// Moves the playhead.
    pub fn go_to(&mut self, frame: u32) {
        let frame = frame.min(MAX_FRAME);
        match &mut self.film.source {
            Some(s) if self.film.on_source => s.frame = frame.min(s.cut.len().max(1) - 1),
            _ => {
                self.film.frame = frame;
                self.film.view.reveal = true;
            }
        }
    }

    /// Moves the playhead of the film, whatever keys go to.
    pub fn scrub_film(&mut self, frame: u32) {
        self.film.on_source = false;
        if frame != self.film.frame {
            self.film.frame = frame;
            let (cut, p) = (self.cut(), self.project.clone());
            self.scrub(|part| Mix::film_during(&p, &cut, part), frame);
        }
    }

    /// What plays: the film, or the source that is looked at.
    fn reel(&self) -> (Arc<Cut>, Range<u32>) {
        if let Some(s) = self.film.source.as_ref().filter(|_| self.film.on_source) {
            let all = 0..s.cut.len().max(1);
            let part = s.marks.map(|(a, b)| a..b + 1).filter(|r| r.contains(&s.frame));
            return (s.cut.clone(), part.unwrap_or(all));
        }
        let cut = self.cut();
        let all = 0..cut.len().max(1);
        // Marks count as long as the playhead is between them.
        let range = Some(cut.range()).filter(|r| r.contains(&self.film.frame)).unwrap_or(all);
        (cut, range)
    }

    pub fn play_film(&mut self, speed: f64) {
        if self.film.recording() {
            return self.stop_film();
        }
        self.start_film(speed, None, true);
    }

    /// Returns when it really begins.
    fn start_film(&mut self, speed: f64, range: Option<Range<u32>>, sound: bool) -> Instant {
        let (cut, all) = self.reel();
        let looped = self.prefs.film.looped && range.is_none();
        let whole = range.is_none() && all == (0..cut.len().max(1));
        let range = range.unwrap_or(all);
        let mut at = self.film_head();
        // From the end, start over.
        if speed > 0.0 && at + 1 >= range.end {
            at = range.start;
        } else if speed < 0.0 && (at <= range.start || at >= range.end) {
            at = range.end - 1;
        }
        let now = self.files.ctx.input(|i| i.time);
        let from = if speed < 0.0 { at as f64 + 0.999 } else { at as f64 };
        let fps = self.project.fps.max(1.0) as f64;
        let part = range.start as f64 / fps..range.end as f64 / fps;
        let mut play = Play { source: self.film.on_source, from, started: now, speed, range, whole };
        let mut began = self.frame_began;
        if sound {
            // Also if there is none, as somebody may turn it on.
            began = self.speaker.play(Mix::film(&self.project, &cut), from / fps, part, looped, speed);
        } else {
            self.speaker.stop();
        }
        play.started += self.until(began);
        self.film.play = Some(play);
        self.files.ctx.request_repaint();
        began
    }

    pub fn stop_film(&mut self) {
        if self.film.play.take().is_some() {
            self.speaker.stop();
        }
        self.finish_recording();
    }

    /// Other sounds while it plays.
    pub fn refresh_film_sound(&mut self) {
        let Some(p) = &self.film.play else { return };
        if self.film.recording() && !self.prefs.film.hear {
            return;
        }
        let cut = match &self.film.source {
            Some(s) if p.source => s.cut.clone(),
            _ => self.cut(),
        };
        self.speaker.change(Mix::film(&self.project, &cut));
    }

    fn advance_film(&mut self, ctx: &egui::Context) {
        // The film may have got longer or shorter meanwhile.
        if let Some(p) = self.film.play.as_ref().filter(|p| p.whole && !p.source) {
            let (speed, end) = (p.speed, self.cut().len().max(1));
            if end != p.range.end {
                if self.film.frame >= end && !self.prefs.film.looped {
                    return self.stop_film();
                }
                self.start_film(speed, None, true);
            }
        }
        let Some(p) = &self.film.play else { return };
        let now = ctx.input(|i| i.time);
        let (source, forward, last) = (p.source, p.speed > 0.0, p.range.end - 1);
        let first = p.range.start;
        let looped = self.prefs.film.looped && !self.film.recording();
        let at = p.at(now, self.project.fps, looped);
        if at.is_none() {
            self.stop_film();
        }
        let frame = at.unwrap_or(if forward { last } else { first });
        match &mut self.film.source {
            Some(s) if source => s.frame = frame,
            _ if source => self.stop_film(),
            _ => {
                self.film.view.reveal |= frame != self.film.frame;
                self.film.frame = frame;
            }
        }
        ctx.request_repaint();
    }

    // ---- The source view --------------------------------------------------------

    pub fn open_source(&mut self, source: Source, frame: u32) {
        self.stop();
        let cut = Arc::new(alone(&self.project, &source, self.looks_of(&source)));
        let of = Arc::downgrade(&self.project);
        let marks = match &source {
            Source::Shot(id) => self.project.shot_by_id(*id).and_then(|s| s.marks),
            Source::Linked(_) | Source::Part(_) => {
                let r = Strip::all_of(&self.project, &source).used();
                let (a, b) = (r.start.round() as u32, r.end.round() as u32);
                Some((a, b.max(a + 1) - 1)).filter(|m| *m != (0, cut.len().max(1) - 1))
            }
            _ => None,
        };
        let frame = frame.min(cut.len().max(1) - 1);
        self.film.source = Some(SourceView { source, cut, of, frame, marks });
        self.film.on_source = true;
    }

    pub fn close_source(&mut self) {
        if self.film.play.as_ref().is_some_and(|p| p.source) {
            self.stop_film();
        }
        self.film.source = None;
        self.film.on_source = false;
    }

    /// Follows changes to the shot that is looked at.
    fn update_source(&mut self) {
        let old = |s: &&SourceView| s.of.as_ptr() != Arc::as_ptr(&self.project);
        let Some(source) = self.film.source.as_ref().filter(old).map(|s| s.source.clone()) else { return };
        let looks = self.looks_of(&source);
        if let Some(s) = &mut self.film.source {
            s.of = Arc::downgrade(&self.project);
            s.cut = Arc::new(alone(&self.project, &s.source, looks));
            let last = s.cut.len().max(1) - 1;
            s.frame = s.frame.min(last);
            s.marks = s.marks.filter(|m| m.0 <= last).map(|(a, b)| (a, b.min(last)));
        }
    }

    /// The clips to put into the film: the part chosen in the source view, or
    /// what is selected in the bin.
    pub fn picked_strips(&self) -> Vec<Strip> {
        if let Some(v) = &self.film.source {
            let mut s = self.clip_of(&v.source);
            if let Some((a, b)) = v.marks {
                let used = s.used();
                let (start, end) = (a as f64, b as f64 + 1.0);
                if (used.start.round(), used.end.round()) != (start, end) {
                    s.from = if s.speed < 0.0 { end } else { start };
                    s.len = ((end - start) / s.speed.abs().max(1e-3)).round().max(1.0) as u32;
                    s.whole = false;
                }
            }
            return vec![s];
        }
        self.film.bin.picked.iter().map(|s| self.clip_of(s)).collect()
    }

    /// The track that something new goes to.
    pub fn track_for(&self, source: &Source) -> Place {
        match source {
            Source::Sound(_) => Place::audio(self.film.targets[1]),
            _ => Place::video(self.film.targets[0]),
        }
    }

    /// Puts clips one after the other from a frame on, and selects them.
    /// Returns where they end, or None if they could not be put there.
    pub fn put_strips(&mut self, label: &str, strips: Vec<Strip>, at: u32, insert: bool) -> Option<u32> {
        self.put_after(label, strips, [at; 2], insert)
    }

    /// The same, with a frame of its own for sounds, the first, and for pictures.
    fn put_after(&mut self, label: &str, strips: Vec<Strip>, mut ends: [u32; 2], insert: bool) -> Option<u32> {
        let mut last = 0;
        let mut list = Vec::new();
        for mut s in strips {
            let place = self.track_for(&s.source);
            let end = &mut ends[place.video as usize];
            s.start = *end;
            *end = s.end();
            last = last.max(*end);
            list.push((place, s));
        }
        self.put_at(label, list, insert).then_some(last)
    }

    /// False if there is nothing to put there, or it is not possible.
    pub fn put_at(&mut self, label: &str, list: Vec<(Place, Strip)>, insert: bool) -> bool {
        if list.is_empty() {
            return false;
        }
        let cut = self.cut();
        let track = |at: &Place| if at.video { &cut.video } else { &cut.audio }.get(at.track);
        if let Some(t) = list.iter().filter_map(|(at, _)| track(at)).find(|t| t.locked) {
            let text = format!("Track {} is locked", t.name);
            self.toast(text);
            return false;
        }
        let ids: Vec<u64> = list.iter().map(|(_, s)| s.id).collect();
        self.edit_cut(label, 0, |_, c| c.place(list, insert));
        self.film.select(ids);
        if self.film.tool == Tool::Punch {
            self.film.tool = Tool::Select;
        }
        self.prepare_film();
        true
    }

    /// Selects a clip with those that are linked to it.
    pub fn select_strip(&mut self, id: u64, alone: bool) {
        self.film.select(if alone || !self.prefs.film.linked { vec![id] } else { self.cut().linked(&[id]) });
    }
}

/// Where the small copies of movies are kept.
pub fn movie_cache() -> std::path::PathBuf {
    prefs::dir().join("movies")
}

/// Removes copies nobody has needed for a long time.
pub fn tidy_cache() {
    linked::keep_copies_in(scenes::copies());
    std::thread::spawn(|| {
        movie::tidy(&movie_cache());
        linked::tidy();
    });
}

/// All of Edit mode. Returns where messages go.
pub fn show(app: &mut App, ui: &mut egui::Ui) -> egui::Rect {
    let ctx = ui.ctx().clone();
    app.work_recording();
    app.advance_film(&ctx);
    app.update_source();
    app.film.monitor.begin(&ctx);
    app.film.stills.begin(&ctx);
    if app.hide_panels || app.film.mixer.open {
        // There are no tracks to drop anything on.
        let files = app.film.drop.take().map(|(paths, _)| paths);
        app.import_media(files.unwrap_or_default(), None);
    }
    if app.hide_panels {
        // Nobody would notice where it is let go.
        app.drop_drag();
    } else {
        panels::menu_bar(app, ui);
        if app.film.mixer.open {
            mixer::show(app, ui);
        } else {
            timeline::show(app, ui);
        }
        bin::show(app, ui);
        inspector::show(app, ui);
    }
    let area = monitor::show(app, ui);
    bin::carry(app, &ctx);
    app.film.monitor.work(&ctx);
    area
}

impl App {
    /// Lets one hear a frame that the playhead was dragged to.
    fn scrub(&mut self, mix: impl FnOnce(Range<f64>) -> Mix, frame: u32) {
        if !self.prefs.scrub_sound || self.film.play.is_some() {
            return;
        }
        let fps = self.project.fps.max(1.0) as f64;
        let from = frame as f64 / fps;
        let part = from..from + (1.0 / fps).max(0.07);
        // A little more, for effects that look ahead or go on for a while.
        let mix = mix(from - 1.0..part.end + 1.0);
        if !mix.is_empty() {
            self.speaker.play(mix, from, part, false, 1.0);
        }
    }

    /// Writes the film for other editing programs.
    fn send_film(&mut self) {
        let base = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned());
        let base = base.unwrap_or_else(|| self.project.name.clone());
        self.pick(Pick {
            title: "Folder for the film and its files".into(),
            kind: PickKind::Folder,
            filters: Vec::new(),
            then: Box::new(move |app, mut paths| {
                let (p, own) = (app.project.clone(), app.path.clone());
                let name = if p.cuts.len() > 1 { format!("{base} {}", app.cut().name) } else { base };
                let dir = paths.remove(0);
                let progress = Arc::new(Progress::default());
                app.files.task("Getting the film ready".into(), Some(progress.clone()), move || {
                    let r = p.to_export(own.as_deref()).and_then(|(p, notes)| {
                        let mut sent = anima_core::film::xml::send(&p, &p.film(), &dir, &name, &progress)?;
                        sent.notes.splice(0..0, notes);
                        Ok(sent)
                    });
                    Box::new(move |app| match r {
                        Ok(sent) => {
                            app.dialog = Some(Dialog::Notes { title: "Ready to import".into(), lines: said(sent) })
                        }
                        Err(e) => app.error(e),
                    })
                });
            }),
        });
    }

    /// Sounds that were just added to the project.
    pub fn prepare_clip(&self, clip: Arc<anima_core::sound::Clip>) {
        audio::prepare(vec![clip], &self.files.ctx);
    }
}

/// How to go on in the other program.
fn said(sent: anima_core::film::xml::Sent) -> Vec<String> {
    let mut lines = vec![
        format!("The film is in {}.", sent.file.display()),
        "Premiere: File, Import. Resolve: File, Import, Timeline. Choose the file that ends in .xml.".into(),
        "Keep the folder together. The pictures and sounds of the film are in it.".into(),
    ];
    lines.extend(sent.notes);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_can_be_read_and_written() {
        assert_eq!((timecode(0, 24.0), timecode(24 * 61 + 5, 24.0)), ("0:00:00".into(), "1:01:05".into()));
        let read = |t: &str| from_timecode(t, 24.0);
        assert_eq!((read("1:01:05"), read("2:00"), read(" 90 ")), (Some(24 * 61 + 5), Some(48), Some(90)));
        assert_eq!((read("x"), read("1:2:3:4:5"), read("")), (None, None, None));
    }

    #[test]
    fn playing_ends_or_goes_round() {
        let play =
            |from: f64, speed: f64| Play { source: false, from, started: 10.0, speed, range: 5..15, whole: false };
        let p = play(5.0, 1.0);
        assert_eq!((p.at(9.0, 10.0, false), p.at(10.25, 10.0, false)), (Some(5), Some(7)));
        assert_eq!((p.at(11.5, 10.0, false), p.at(11.25, 10.0, true)), (None, Some(7)));
        assert_eq!(p.ahead(10.75, 10.0, false, 5), [13, 14]);
        let back = play(8.999, -2.0);
        assert_eq!((back.at(10.0, 10.0, false), back.at(10.1, 10.0, false)), (Some(8), Some(6)));
        assert_eq!((back.at(10.3, 10.0, false), back.at(10.25, 10.0, true)), (None, Some(13)));
    }
}

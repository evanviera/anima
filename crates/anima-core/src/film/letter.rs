//! What goes back from a film to the people who draw its scenes. The film never
//! changes a scene. It writes a letter, a small file beside that of the scene:
//! how the scene is cut now, and what there is to say about it. Whoever works on
//! the scene sees it there and decides. What they decide is kept in the scene,
//! where the film finds it.
//!
//! So each file is only ever written by one side, and nobody gets in anybody's
//! way in a shared folder.

use super::note::now;
use super::part::{parts_of, Alone, Part, BLACK};
use super::{Cut, Linked, Note, Piece, Place, Source, Strip, Track, Which};
use crate::doc::{new_id, new_key, Project, MAX_FRAME};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EXTENSION: &str = "animacut";
/// 2: with new shots. Those are in a file like that of a project.
const VERSION: u32 = 2;
/// What it is without them.
const PLAIN: u32 = 1;

/// A clip of a scene as a film shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub which: Which,
    /// The frame of its shot that it begins with, and how many of those go by
    /// in each frame of the scene.
    pub from: f64,
    pub speed: f64,
    /// In frames of the scene.
    pub len: u32,
    /// A shot that the scene does not have. It comes with the letter.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
    /// All that there is of a new shot, so it goes along with that from then on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Letter {
    pub version: u32,
    /// Another one each time that something is sent.
    pub key: u64,
    /// The film that it comes from: what its file is called, and what stays the
    /// same if that is changed.
    pub film: String,
    #[serde(default)]
    pub film_key: u64,
    /// What the file of the scene is called.
    #[serde(default)]
    pub scene: String,
    /// In seconds since 1970.
    pub time: u64,
    #[serde(default)]
    pub text: String,
    /// The scene as it was for whoever edited it.
    pub was: Vec<Piece>,
    /// What became of it, or nothing if that is the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takes: Option<Vec<Take>>,
    #[serde(default)]
    pub notes: Vec<Note>,
    /// The keys of the shots that come with it, and what they look like, see
    /// [`Project::print`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new: Vec<(u64, u64)>,
}

/// A film keeps this number when it is saved under another name. One that was
/// saved without it gets the same one each time that it is opened.
pub fn film_key(path: Option<&Path>) -> u64 {
    path.map_or_else(new_key, |p| super::part::key_of("film", &p.to_string_lossy()))
}

fn stem_of(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// What a scene says to a letter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// The key of the letter.
    pub letter: u64,
    pub taken: bool,
    /// A question, or what was not taken.
    #[serde(default)]
    pub text: String,
    pub time: u64,
}

impl Take {
    fn end(&self) -> f64 {
        self.from + self.len as f64 * self.speed
    }

    fn of(p: &Piece) -> Take {
        Take { which: p.which.clone(), from: p.from, speed: p.speed, len: p.len, new: false, whole: false }
    }
}

/// Two positions in a shot that runs at this speed are the same frame of a film.
fn near(a: f64, b: f64, speed: f64) -> bool {
    (a - b).abs() < 0.5 * speed.abs()
}
fn alike(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

/// The name of a version that a letter has made.
fn made_by(film: &str) -> String {
    format!("From {film}")
}

fn same_piece(a: &Piece, b: &Piece) -> bool {
    a.which == b.which && a.len == b.len && alike(a.from, b.from) && alike(a.speed, b.speed)
}

/// All of these clips are the same in another version.
fn as_known(was: &[Piece], now: &[Piece]) -> bool {
    was.iter().all(|w| now.iter().any(|n| same_piece(w, n)))
}

fn frames(n: i64) -> String {
    let n = n.abs();
    if n == 1 {
        "1 frame".into()
    } else {
        format!("{n} frames")
    }
}

fn list(all: &[String]) -> String {
    match all {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// What is different about a clip.
fn change(p: &Piece, t: &Take) -> Option<String> {
    let mut what = Vec::new();
    if !alike(t.speed, p.speed) {
        what.push(match t.speed / p.speed {
            0.0 => "stands still".to_owned(),
            k if alike(k, -1.0) => "runs backwards".to_owned(),
            k => format!("runs at {} %", (k * 100.0).round()),
        });
    } else {
        let end = p.from + p.len as f64 * p.speed;
        let begin = ((t.from - p.from) / p.speed).round() as i64;
        let more = ((t.end() - end) / p.speed).round() as i64;
        match begin {
            0 => {}
            1.. => what.push(format!("begins {} later", frames(begin))),
            _ => what.push(format!("begins {} earlier", frames(begin))),
        }
        if more < 0 {
            what.push(format!("ends {} earlier", frames(more)));
        } else if more > 0 {
            let missing = p.all.filter(|_| p.speed > 0.0).map_or(0, |all| ((t.end() - all) / p.speed).round() as i64);
            what.push(match missing.min(more) {
                ..=0 => format!("goes on for {} more", frames(more)),
                m if m == more => format!("has to be {} longer than what is drawn", frames(more)),
                m => format!("goes on for {} more, {} of them not drawn yet", frames(more), m),
            });
        }
    }
    if what.is_empty() && t.len == p.len {
        return None;
    }
    if what.is_empty() {
        what.push("has another length".into());
    }
    let len = match (t.len, p.len) {
        (a, b) if a == b => frames(a as i64),
        (a, b) => format!("{} instead of {b}", frames(a as i64)),
    };
    Some(format!("“{}” {} ({len}).", p.which.name, list(&what)))
}

/// What a film does with a scene in another way than the scene itself, in
/// words. Empty if it does not.
pub fn changes(was: &[Piece], takes: &[Take]) -> Vec<String> {
    let mut out = Vec::new();
    let of = |w: &Which| takes.iter().filter(|t| t.which == *w && !t.new).collect::<Vec<_>>();
    let mut gone = Vec::new();
    for p in was {
        match of(&p.which)[..] {
            [] => gone.push(format!("“{}”", p.which.name)),
            [t] => out.extend(change(p, t)),
            ref all => {
                let part = |t: &&Take| {
                    let (a, b) = (t.from.min(t.end()) + 0.05, t.from.max(t.end()) - 0.05);
                    let (a, b) = (a.floor() as i64, b.ceil() as i64);
                    format!("{}–{}", a + 1, b)
                };
                let parts: Vec<String> = all.iter().map(part).collect();
                out.push(format!("“{}” is seen {} times: frames {}.", p.which.name, all.len(), list(&parts)));
            }
        }
    }
    if !gone.is_empty() {
        out.push(format!("{} {} out.", list(&gone), if gone.len() == 1 { "is" } else { "are" }));
    }
    let mut more: Vec<String> = Vec::new();
    for t in takes.iter().filter(|t| !t.new && was.iter().all(|p| p.which != t.which)) {
        let name = format!("“{}”", t.which.name);
        if !more.contains(&name) {
            more.push(name);
        }
    }
    if !more.is_empty() {
        out.push(format!("{} {} still in.", list(&more), if more.len() == 1 { "is" } else { "are" }));
    }
    for (i, t) in takes.iter().enumerate().filter(|(_, t)| t.new) {
        if takes[..i].iter().any(|o| o.new && o.which == t.which) {
            continue;
        }
        let place = match i.checked_sub(1).map(|i| &takes[i].which.name) {
            Some(name) => format!("after “{name}”"),
            None => "at the start".into(),
        };
        out.push(format!("“{}” is new, {place} ({}).", t.which.name, frames(t.len as i64)));
    }
    // Where each of them is seen first.
    let mut order: Vec<usize> = Vec::new();
    for t in takes.iter().filter(|t| !t.new) {
        order.extend(was.iter().position(|p| p.which == t.which).filter(|i| !order.contains(i)));
    }
    if !order.is_sorted() {
        let names: Vec<&str> = order.iter().map(|i| was[*i].which.name.as_str()).collect();
        out.push(match names.len() {
            ..=12 => format!("The order is {}.", names.join(", ")),
            _ => "The order is another one.".into(),
        });
    }
    out
}

/// What a film has to say to one of its scenes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub was: Vec<Piece>,
    pub takes: Vec<Take>,
    /// Only those that the scene does not have yet.
    pub notes: Vec<Note>,
    /// The keys of those that it has.
    pub given: Vec<u64>,
    /// See [`Letter::new`].
    pub new: Vec<(u64, u64)>,
}

impl Draft {
    pub fn changes(&self) -> Vec<String> {
        changes(&self.was, &self.takes)
    }

    /// There is something to be sent.
    pub fn is_news(&self) -> bool {
        !self.notes.is_empty() || !self.changes().is_empty()
    }

    pub fn letter(self, film: &str, text: String) -> Letter {
        let takes = (!self.changes().is_empty()).then_some(self.takes);
        let notes = self.notes.into_iter().map(|n| Note { scene: None, from: film.to_owned(), ..n }).collect();
        let new = if takes.is_some() { self.new } else { Vec::new() };
        Letter {
            version: if new.is_empty() { PLAIN } else { VERSION },
            key: new_key(),
            film: film.to_owned(),
            film_key: 0,
            scene: String::new(),
            time: now(),
            text,
            was: self.was,
            takes,
            notes,
            new,
        }
    }
}

impl Letter {
    /// It says the same as what there would be to say now.
    pub fn says(&self, d: &Draft) -> bool {
        // A number may be off by a hair after it was read from the file.
        let same = |a: &Take, b: &Take| {
            let rest = (&a.which, a.len, a.new, a.whole) == (&b.which, b.len, b.new, b.whole);
            rest && alike(a.from, b.from) && alike(a.speed, b.speed)
        };
        let cut = match &self.takes {
            Some(own) => own.len() == d.takes.len() && own.iter().zip(&d.takes).all(|(a, b)| same(a, b)),
            None => false,
        };
        let cut = if d.changes().is_empty() { self.takes.is_none() } else { cut };
        let told = d.notes.iter().all(|n| self.notes.iter().any(|o| o.says(n)));
        let wanted = |n: &Note| d.given.contains(&n.key) || d.notes.iter().any(|o| o.key == n.key);
        cut && self.new == d.new && told && self.notes.iter().all(wanted)
    }

    pub fn changes(&self) -> Vec<String> {
        self.takes.as_ref().map(|t| changes(&self.was, t)).unwrap_or_default()
    }

    /// Without the cut or without the notes. New shots belong to the cut, and
    /// notes about them go with it.
    pub fn only(mut self, cut: bool, notes: bool) -> Letter {
        if !cut {
            let new = std::mem::take(&mut self.new);
            self.notes.retain(|n| new.iter().all(|s| s.0 != n.shot.key));
            (self.takes, self.version) = (None, PLAIN);
        }
        self.notes.retain(|_| notes);
        self
    }

    /// Whether this film has sent it.
    pub fn is_by(&self, film: &str, key: u64) -> bool {
        if self.film_key == 0 || key == 0 {
            self.film == film
        } else {
            self.film_key == key
        }
    }

    /// Whether it was sent to this scene. The name of the file may look like it
    /// for "SC010" if the scene is "SC010 from above".
    pub fn is_for(&self, scene: &Path) -> bool {
        self.scene.is_empty() || self.scene == stem_of(scene)
    }

    /// Where a letter to a scene is written. Other films may have the same name.
    fn place(&self, scene: &Path) -> PathBuf {
        let start = format!("{} from {}", stem_of(scene), super::xml::file_name(&self.film));
        let name = |n: u32| match n {
            1 => format!("{start}.{EXTENSION}"),
            n => format!("{start} ({n}).{EXTENSION}"),
        };
        let free = |p: &PathBuf| !p.exists() || Letter::read(p).is_ok_and(|l| l.is_by(&self.film, self.film_key));
        let mut all = (1..100).map(|n| scene.with_file_name(name(n)));
        all.find(free).unwrap_or_else(|| scene.with_file_name(name(1)))
    }

    /// All files beside a scene that look like letters to it.
    pub fn files(scene: &Path) -> Vec<PathBuf> {
        let mut out = Self::all_in(scene.parent().unwrap_or(Path::new("")));
        out.retain(|p| Self::looks_like(p, scene));
        out
    }

    /// All letters in a folder.
    pub fn all_in(dir: &Path) -> Vec<PathBuf> {
        let names = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
        let mut out: Vec<PathBuf> = names.filter(|p| p.extension().is_some_and(|e| e == EXTENSION)).collect();
        out.sort();
        out
    }

    /// Whether a file beside a scene looks like a letter to it.
    pub fn looks_like(path: &Path, scene: &Path) -> bool {
        let rest = path.file_name().map(|n| n.to_string_lossy().into_owned());
        rest.is_some_and(|n| n.strip_prefix(&stem_of(scene)).is_some_and(|n| n.starts_with(" from ")))
    }

    /// Deletes what a film has sent to a scene, all of it or but for one file.
    pub fn take_back(scene: &Path, film: &str, key: u64, but: Option<&Path>) -> std::io::Result<()> {
        let ours = |p: &PathBuf| Letter::read(p).is_ok_and(|l| l.is_by(film, key) && l.is_for(scene));
        let mut old = Self::files(scene);
        old.retain(|p| but != Some(p) && ours(p));
        old.iter().try_for_each(std::fs::remove_file)
    }

    /// Writes it, in place of the last one that the film sent, which is the
    /// project with the shots that go along. Slow if there are any.
    pub fn send(&self, film: &Project, scene: &Path) -> Result<PathBuf, String> {
        let path = self.place(scene);
        let error = |e: std::io::Error| format!("{}: {e}", path.display());
        if !scene.parent().is_some_and(|d| d.is_dir()) {
            return Err("the folder of the scene was not found".into());
        }
        let letter = Letter { scene: stem_of(scene), ..self.clone() };
        // Somebody may be reading the last one.
        let tmp = path.with_extension("tmp");
        let written = if letter.new.is_empty() {
            serde_json::to_vec(&letter).map_err(|e| e.to_string()).and_then(|j| std::fs::write(&tmp, j).map_err(error))
        } else {
            let keys: Vec<u64> = letter.new.iter().map(|n| n.0).collect();
            crate::file::save_letter(&film.parcel(&keys), &letter, &tmp).map_err(|e| e.to_string())
        };
        written.and_then(|()| std::fs::rename(&tmp, &path).map_err(error)).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        // The film may have been called something else then.
        let _ = Self::take_back(scene, &self.film, self.film_key, Some(&path));
        Ok(path)
    }

    pub fn read(path: &Path) -> Result<Letter, String> {
        #[derive(Deserialize)]
        struct Start {
            version: u32,
        }
        if let Some(l) = crate::file::read_letter(path) {
            return l.map(Letter::sane).map_err(|e| e.to_string());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let start: Start = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if start.version > VERSION {
            return Err("it was sent with a newer version of Anima".into());
        }
        serde_json::from_slice(&bytes).map(Letter::sane).map_err(|e| e.to_string())
    }

    /// Without what makes no sense.
    fn sane(mut self) -> Letter {
        let l = &mut self;
        let real = |v: &f64| v.is_finite() && v.abs() <= MAX_FRAME as f64;
        l.was.retain(|p| p.len > 0 && p.len <= MAX_FRAME && p.at < MAX_FRAME && p.speed != 0.0 && real(&p.from));
        if let Some(t) = &mut l.takes {
            t.retain(|t| t.len > 0 && t.len <= MAX_FRAME && real(&t.from) && t.speed.abs() <= Strip::MAX_SPEED);
        }
        self
    }
}

/// A clip on its way into a new version of the film of a scene.
struct Cue {
    /// Which of the pieces it is. If it is none of them, the strip to show.
    piece: Result<usize, Box<Strip>>,
    from: f64,
    speed: f64,
    len: u32,
}

impl Cut {
    /// What the film shows of a scene, in the order in which it does.
    pub fn takes(&self, p: &Project, scene: &Arc<Linked>) -> Vec<Take> {
        let (extent, fps) = (scene.extent(), p.fps);
        let rate = extent.rate(fps);
        // Our own shots that were drawn for it.
        let mine: HashMap<u64, &crate::Shot> =
            p.shots.iter().filter(|s| s.home == Some(scene.id)).map(|s| (s.id, &**s)).collect();
        let own = |s: &Strip| if let Source::Shot(id) = s.source { mine.get(&id).copied() } else { None };
        // One on top of another hides it. A scene has them in a row.
        let mut row = Track::new("");
        let part = |s: &Strip| s.source.scene().is_some_and(|l| l.id == scene.id);
        let ours = |s: &&Arc<Strip>| s.on && (part(s) || own(s).is_some());
        for t in self.active(true) {
            row.put_all(t.strips.iter().filter(ours).map(|s| (**s).clone()).collect(), &mut Default::default());
        }
        // The whole scene once more says nothing about how it should be cut.
        let mut seen = Vec::new();
        row.strips.retain(|s| {
            let new = !seen.contains(&(s.from, s.len, s.speed));
            seen.extend(matches!(s.source, Source::Linked(_)).then_some((s.from, s.len, s.speed)));
            new || !matches!(s.source, Source::Linked(_))
        });
        let mut out: Vec<(Take, f64)> = Vec::new();
        let mut parts: Vec<Strip> = Vec::new();
        for s in &row.strips {
            match &s.source {
                // Nothing was done to it, even if a short clip has no frame here.
                Source::Linked(l) if s.whole => {
                    let part = |p: &Piece| Source::Part(Arc::new(Part::new(l.clone(), p.which.clone())));
                    parts
                        .extend(extent.pieces.iter().map(|p| Strip { whole: true, ..Strip::new(part(p), s.start, 1) }));
                }
                Source::Linked(l) => parts.extend(parts_of(s, l, fps).into_iter().map(|p| p.1)),
                _ => parts.push((**s).clone()),
            }
        }
        for s in &parts {
            let (which, piece) = match (&s.source, own(s)) {
                (Source::Part(o), _) => (o.which.clone(), o.piece().filter(|_| s.whole)),
                (_, Some(shot)) => (Which { key: shot.key, nth: 0, name: shot.name.clone() }, None),
                _ => continue,
            };
            let (from, len, speed) = match piece {
                Some(p) => (p.from, p.len as f64, p.speed),
                None => (s.from * rate, s.len as f64 * rate, s.speed),
            };
            let new = matches!(s.source, Source::Shot(_)) && extent.pieces.iter().all(|p| p.which != which);
            // Cut in two, but it goes on as if it was not.
            let on = |(t, len): &(Take, f64)| {
                t.which == which && alike(t.speed, speed) && near(t.from + len * t.speed, from, speed)
            };
            match out.last_mut().filter(|l| on(l)) {
                Some(l) => l.1 += len,
                None => out.push((Take { which, from, speed, len: 1, new, whole: false }, len)),
            }
        }
        // A frame of the film may be more than one of the scene, or less.
        let snap = |v: f64, to: f64, speed: f64| if (v - to).abs() < 0.6 * rate * speed.abs() { to } else { v };
        let take = |(t, len): (Take, f64)| {
            let mut t = Take { len: len.round().clamp(1.0, MAX_FRAME as f64) as u32, ..t };
            if t.new {
                let r = mine.values().find(|s| s.key == t.which.key).map_or(0..0, |s| s.range());
                let all = near(t.from, r.start as f64 * rate, rate) && near(len, r.len() as f64 * rate, rate);
                t.whole = all && t.speed == 1.0;
            } else if let Some(p) = Piece::find(&extent.pieces, &t.which).filter(|p| alike(p.speed, t.speed)) {
                let end = snap(t.from + len * t.speed, p.from + p.len as f64 * p.speed, p.speed);
                t.from = snap(t.from, p.from, p.speed);
                t.len = ((end - t.from) / t.speed).round().clamp(1.0, MAX_FRAME as f64) as u32;
            }
            t
        };
        let mut out: Vec<Take> = out.into_iter().map(take).collect();
        // Nor does all of it once more after it was broken up.
        let again = |k: &usize| out.len().is_multiple_of(*k) && out.chunks(*k).all(|c| *c == out[..*k]);
        if let Some(k) = (extent.pieces.len().clamp(1, 2)..=out.len() / 2).find(again) {
            out.truncate(k);
        }
        out
    }

    /// What there is to say to a scene.
    pub fn draft(&self, p: &Project, scene: &Arc<Linked>) -> Draft {
        let mut takes = self.takes(p, scene);
        let mut was = scene.extent().pieces.to_vec();
        if let Some(apart) = self.apart(scene.id) {
            // Nobody has decided anything yet about what is new.
            was.retain(|p| apart.known.contains(&p.which) || takes.iter().any(|t| t.which == p.which));
        }
        let there = scene.loaded().map(|l| l.project);
        let has = |n: &Note| {
            let there = there.iter().flat_map(|p| &p.notes).find(|o| o.key == n.key);
            // It may have moved along with its shot there, see `follow_notes`.
            there.is_some_and(|o| o.says(n) || o.time == n.time && o.text == n.text)
        };
        let mut new: Vec<(u64, u64)> = Vec::new();
        for t in takes.iter().filter(|t| t.new) {
            let shot = p.shots.iter().find(|s| s.key == t.which.key && new.iter().all(|n| n.0 != s.key));
            new.extend(shot.map(|s| (s.key, p.print(s))));
        }
        let open = |n: &&Arc<Note>| !n.done && !n.is_empty();
        let (old, rest): (Vec<_>, Vec<_>) =
            p.notes.iter().filter(open).filter(|n| n.is_about(scene)).partition(|n| has(n));
        let given = old.iter().map(|n| n.key).collect();
        // What there is to say about new shots goes along with them.
        let goes = |n: &&Arc<Note>| n.scene.is_none() && new.iter().any(|s| s.0 == n.shot.key);
        let notes = rest.into_iter().map(|n| (**n).clone());
        let notes = notes.chain(p.notes.iter().filter(open).filter(goes).map(|n| p.note_for(scene, n))).collect();
        // A scene that the film does not show was not changed by it. New shots
        // come after what there is, unless all the others were thrown out.
        if takes.is_empty() || takes.iter().all(|t| t.new) && self.apart(scene.id).is_none() {
            takes.splice(0..0, was.iter().map(Take::of));
        }
        Draft { was, takes, notes, given, new }
    }

    /// A stretch of the film on its own, with its start at `to`.
    fn slice(&self, r: Range<u32>, to: u32) -> Vec<(Place, Strip)> {
        let mut out = Vec::new();
        let mut links = HashMap::new();
        for (at, t) in self.tracks() {
            let mut t = t.clone();
            t.clear(&(r.end..u32::MAX), &mut Default::default());
            t.clear(&(0..r.start), &mut Default::default());
            for s in t.strips {
                let mut s = Arc::unwrap_or_clone(s);
                if s.start == r.start && r.start > 0 {
                    s.dissolve = 0;
                }
                s.start = s.start - r.start + to;
                s.link = s.link.map(|l| *links.entry(l).or_insert_with(new_id));
                out.push((at, s));
            }
        }
        out
    }

    /// The film with its clips as somebody else has cut them. What they did not
    /// know of stays where it is, and so does what they left as it was. `was` is
    /// the film as they knew it. Also returns what could not be done.
    pub fn retake(&self, p: &Project, was: &[Piece], takes: &[Take], name: String) -> (Cut, Vec<String>) {
        let (now, alone): (Vec<Piece>, Vec<Alone>) = self.pieces(p).into_iter().unzip();
        let mut lost = Vec::new();
        let mut cues: Vec<Cue> = Vec::new();
        for t in takes {
            // Others may be called the same as a new one.
            let same = || now.iter().position(|p| p.which == t.which);
            let Some(i) = (if t.new { same() } else { Piece::index(&now, &t.which) }) else {
                let Some(shot) = p.shots.iter().find(|s| s.key == t.which.key) else {
                    if t.which.name != BLACK && !t.new {
                        lost.push(format!("“{}” is not in the scene any more.", t.which.name));
                    }
                    continue;
                };
                let strip = match t.whole {
                    true => Strip::of_shot(shot, 0),
                    false => Strip { from: t.from, speed: t.speed, ..Strip::new(Source::Shot(shot.id), 0, t.len) },
                };
                cues.push(Cue { from: strip.from, speed: strip.speed, len: strip.len, piece: Err(Box::new(strip)) });
                continue;
            };
            let mut cue = Cue { piece: Ok(i), from: t.from, speed: t.speed, len: t.len };
            if let Some(w) = Piece::find(was, &t.which).filter(|_| t.speed != 0.0) {
                // An end that they left alone may be somewhere else by now.
                let n = &now[i];
                let end = |p: &Piece| p.from + p.len as f64 * p.speed;
                let to = if near(t.end(), end(w), w.speed) { end(n) } else { t.end() };
                cue.from = if near(t.from, w.from, w.speed) { n.from } else { t.from };
                cue.speed = if alike(t.speed, w.speed) { n.speed } else { t.speed };
                cue.len = ((to - cue.from) / cue.speed).round().clamp(1.0, MAX_FRAME as f64) as u32;
            }
            cues.push(cue);
        }
        for (i, n) in now.iter().enumerate() {
            let known = was.iter().any(|w| w.which == n.which) || takes.iter().any(|t| t.which == n.which);
            if !known {
                let before = cues.iter().rposition(|c| c.piece.as_ref().is_ok_and(|o| *o < i && (*o + 1 == i)));
                let near = || cues.iter().rposition(|c| c.piece.as_ref().is_ok_and(|o| *o < i));
                let at = before.or_else(near).map_or(0, |b| b + 1);
                cues.insert(at, Cue { piece: Ok(i), from: n.from, speed: n.speed, len: n.len });
            }
        }

        let mut out = Cut { id: new_id(), name, markers: Vec::new(), marks: None, ..self.clone() };
        out.tracks_mut().for_each(|t| t.strips.clear());
        let mut at = 0;
        let mut i = 0;
        // Where a cue is in the film as it is: from which frame to which, and
        // how many frames more there are before and after that.
        let place = |c: &Cue| {
            let n = &now[*c.piece.as_ref().ok()?];
            let start = n.place(c.from).round() as i64;
            let end = start + c.len as i64;
            let (a, b) = (start.max(n.at as i64), end.min(n.end() as i64));
            (alike(c.speed, n.speed) && a < b).then(|| (a as u32..b as u32, (a - start) as u32, (end - b) as u32))
        };
        while let Some(cue) = cues.get(i) {
            i += 1;
            let mut strips = match (place(cue), &cue.piece) {
                (Some((mut r, before, mut after)), Ok(first)) => {
                    // As much as possible at once, so that nothing is cut that
                    // does not have to be.
                    let mut last = *first;
                    while let Some((next, 0, more)) = cues.get(i).filter(|_| after == 0).and_then(place) {
                        if next.start != r.end {
                            break;
                        }
                        (r.end, after) = (next.end, more);
                        last = *cues[i].piece.as_ref().unwrap_or(first);
                        i += 1;
                    }
                    let markers = self.markers.iter().filter(|m| r.contains(&m.frame));
                    let moved =
                        |m: &super::Marker| super::Marker { frame: m.frame - r.start + at + before, ..m.clone() };
                    out.markers.extend(markers.map(moved));
                    let mut strips = self.slice(r.clone(), at + before);
                    let end = at + before + (r.end - r.start);
                    let main = |i: usize| alone[i].strip.and_then(|id| self.find(id)).map(|f| f.0);
                    if let Some(place) = main(*first).filter(|_| before > 0) {
                        let s = strips.iter_mut().find(|(p, s)| *p == place && s.start == at + before);
                        s.into_iter().for_each(|(_, s)| s.move_start(-(before as i64)));
                    }
                    if let Some(place) = main(last).filter(|_| after > 0) {
                        let s = strips.iter_mut().find(|(p, s)| *p == place && s.end() == end);
                        s.into_iter().for_each(|(_, s)| s.move_end(after as i64));
                    }
                    at = end + after;
                    strips
                }
                (_, Ok(i)) => {
                    let strips = self.other_speed(&now[*i], &alone[*i], cue, at);
                    at += cue.len;
                    strips
                }
                (_, Err(strip)) => {
                    let strip = Strip { start: at, from: cue.from, speed: cue.speed, ..(**strip).clone() };
                    at += cue.len;
                    vec![(Place::video(0), strip)]
                }
            };
            for (place, mut s) in strips.drain(..) {
                s.id = new_id();
                out.track_mut(place).strips.push(Arc::new(s));
            }
        }
        (out, lost)
    }

    /// A clip that runs at another speed than it did, or that shows nothing of
    /// what the film has of it.
    fn other_speed(&self, n: &Piece, alone: &Alone, cue: &Cue, at: u32) -> Vec<(Place, Strip)> {
        let place = |f: f64| n.place(f).round().clamp(n.at as f64, n.end() as f64) as u32;
        let (a, b) = (place(cue.from), place(cue.from + cue.len as f64 * cue.speed));
        let (r, k) = (a.min(b)..a.max(b), cue.speed / n.speed);
        // Frames at the start that lie outside of what the film has of it.
        let before = ((n.place(cue.from) - a as f64) / k).abs().round() as u32;
        let track = alone.strip.and_then(|id| self.find(id)).map_or(Place::video(0), |f| f.0);
        if r.is_empty() || k == 0.0 {
            // Only the clip itself, without what lies on top of it.
            let Some(s) = alone.cut.video[0].strips.first() else { return Vec::new() };
            let s = Strip { start: at, len: cue.len, from: cue.from, speed: cue.speed, silent: true, ..(**s).clone() };
            return vec![(track, s)];
        }
        let all = (r.end - r.start) as f64;
        let mut out = self.slice(r, 0);
        for (_, s) in &mut out {
            let ends = [s.start, s.end()].map(|f| if k < 0.0 { all - f as f64 } else { f as f64 } / k.abs());
            let start = ends[0].min(ends[1]).round() as u32;
            let end = (ends[0].max(ends[1]).round() as u32).max(start + 1);
            let (from, speed) = (if k < 0.0 { s.position(s.len as f64) } else { s.from }, s.speed * k);
            s.pace(end - start);
            (s.start, s.from, s.speed) = (at + before + start, from, speed);
        }
        // The clip itself goes on to both sides.
        if let Some(first) = out.iter_mut().filter(|s| s.0 == track).min_by_key(|s| s.1.start) {
            first.1.move_start(at as i64 - first.1.start as i64);
        }
        if let Some(last) = out.iter_mut().filter(|s| s.0 == track).max_by_key(|s| s.1.start) {
            last.1.move_end((at + cue.len) as i64 - last.1.end() as i64);
        }
        // It begins with exactly the frame that they have chosen, also if that
        // is between two frames at the speed that it had.
        let main = alone.strip.and_then(|id| self.strip(id)).filter(|_| n.all.is_some());
        for (_, s) in out.iter_mut().filter(|(_, s)| main.is_some_and(|m| m.source == s.source) && s.speed == cue.speed)
        {
            let from = cue.from + (s.start as f64 - at as f64) * cue.speed;
            if (s.from - from).abs() < 2.0 * cue.speed.abs().max(n.speed.abs()) {
                s.from = from;
            }
        }
        out
    }
}

impl Project {
    /// What was said to a letter.
    pub fn answer_to(&self, letter: u64) -> Option<&Answer> {
        self.answers.iter().find(|a| a.letter == letter)
    }

    pub fn answer(&mut self, letter: u64, taken: bool, text: String) {
        self.answers.retain(|a| a.letter != letter);
        self.answers.push(Answer { letter, taken, text, time: now() });
    }

    /// The version that the changes in a letter are for. That is the one that is
    /// shown, unless it was made by a letter of the same film which did not know
    /// of it yet.
    fn known_to(&self, l: &Letter) -> Arc<Cut> {
        let now = self.film();
        if !now.name.starts_with(&made_by(&l.film)) {
            return now;
        }
        let shown = |c: &Cut| c.pieces(self).into_iter().map(|p| p.0).collect::<Vec<_>>();
        // What is there now may be all that the film knew and what the last
        // letter has added to that.
        let exact = |c: &&Arc<Cut>| {
            let list = shown(c);
            list.len() == l.was.len() && list.iter().zip(&l.was).all(|(a, b)| same_piece(a, b))
        };
        let knows = |c: &&Arc<Cut>| as_known(&l.was, &shown(c));
        let all = || std::iter::once(&now).chain(self.cuts.iter().rev());
        all().find(exact).or_else(|| all().find(knows)).unwrap_or(&now).clone()
    }

    /// Does what a letter says: the film gets a new version, and the old one
    /// stays. New shots come from the `parcel`, see [`Project::fitted`]. Those
    /// that are here are never changed. Returns what could not be done.
    pub fn take_letter(&mut self, l: &Letter, parcel: Option<&Project>, cut: bool, notes: bool) -> Vec<String> {
        let mut lost = Vec::new();
        if let Some(takes) = l.takes.as_ref().filter(|_| cut) {
            self.film_mut();
            let name = made_by(&l.film);
            let more = (2..).map(|i| format!("{name} {i}"));
            let free = |n: &String| self.cuts.iter().all(|c| c.name != *n);
            let name = [name.clone()].into_iter().chain(more).find(free).unwrap_or_default();
            lost = self.unpack(parcel, takes);
            let base = self.known_to(l);
            let (new, problems) = base.retake(self, &l.was, takes, name);
            lost.extend(problems);
            let now = self.film();
            let shows = |c: &Cut| c.pieces(self).into_iter().map(|p| p.0).collect::<Vec<_>>();
            if base.id != now.id && !as_known(&shows(&now), &shows(&new)) {
                let text =
                    "This is made from “{a}”, which is what the film knew. What was changed after that is in “{b}”.";
                lost.push(text.replace("{a}", &base.name).replace("{b}", &now.name));
            }
            self.cuts.push(Arc::new(new));
            self.cut = self.cuts.len() - 1;
        }
        for n in l.notes.iter().filter(|_| notes) {
            let n = Note { scene: None, done: false, ..n.clone() };
            match self.notes.iter_mut().find(|o| o.key == n.key) {
                Some(o) if o.says(&n) => {}
                Some(o) => *o = Arc::new(n),
                None => self.notes.push(Arc::new(n)),
            }
        }
        let left = match (l.takes.is_some() && !cut, !l.notes.is_empty() && !notes) {
            (true, _) => "Only the notes were taken.",
            (_, true) => "The notes were not taken.",
            _ => "",
        };
        self.answer(l.key, true, left.into());
        lost
    }
}

#[cfg(test)]
mod tests {
    use super::super::linked::tests::*;
    use super::super::{Edge, Stroke, Trim};
    use super::*;
    use crate::doc::Shot;
    use crate::file;
    use crate::sound::{Audio, Clip};

    /// A film with one scene in pieces.
    fn broken(l: &Arc<Linked>) -> Project {
        let mut p = film(&[l]);
        let (id, fps) = (p.film().video[0].strips[0].id, p.fps);
        p.film_mut().break_up(&[id], fps);
        p.follow_shots();
        p
    }

    fn open(path: &Path) -> Arc<Linked> {
        Arc::new(Linked::open(path).unwrap())
    }

    /// A film that has no shots to send.
    fn none() -> Project {
        scene(1, 1)
    }

    fn id(p: &Project, i: usize) -> u64 {
        p.film().video[0].strips[i].id
    }

    /// The film writes, and whoever has the scene open takes it.
    fn send(film: &Project, l: &Arc<Linked>, scene: &mut Project) -> Vec<String> {
        let letter = film.film().draft(film, l).letter("Feature", String::new());
        scene.take_letter(&letter, None, true, true)
    }

    fn same_film(a: &Project, b: &Project) {
        assert_eq!(a.film().len(), b.film().len());
        (0..a.film().len()).for_each(|f| assert!(px(a, f) == px(b, f), "{f}"));
    }

    #[test]
    fn what_was_cut_in_the_film_is_cut_the_same_way_in_the_scene() {
        let dir = Folder::new("letter");
        let path = dir.at("SC010.anima");
        let mut s = scene(6, 7);
        s.shots.push(shot("c", 13, 4));
        s.shots.push(shot("d", 17, 5));
        save(&s, &path);
        let l = open(&path);
        let mut p = broken(&l);
        assert!(!p.film().draft(&p, &l).is_news(), "nothing was changed yet");
        let q = p.clone();
        // The second one is shorter at both ends, the third one gone, and the
        // last one comes first and is held.
        let ids = [0, 1, 2, 3].map(|i| id(&p, i));
        let cut = p.film_mut();
        cut.trim(&q, ids[1], Edge::Start, 1, Trim::Ripple);
        cut.trim(&q, ids[1], Edge::End, -2, Trim::Ripple);
        cut.trim(&q, ids[3], Edge::End, 3, Trim::Ripple);
        cut.remove(&[ids[2]], true);
        cut.shift(&[ids[3]], -10, (0, 0), true);
        assert_eq!(lengths(&p), [(0, 8), (8, 6), (14, 4)]);
        let d = p.film().draft(&p, &l);
        assert_eq!(
            d.changes(),
            [
                "“b” begins 1 frame later and ends 2 frames earlier (4 frames instead of 7).",
                "“d” has to be 3 frames longer than what is drawn (8 frames instead of 5).",
                "“c” is out.",
                "The order is d, a, b.",
            ]
        );
        // It goes from one to the other as a file, and the scene stays as it is.
        let before = std::fs::read(&path).unwrap();
        let letter = d.clone().letter("Feature: cut 3", "Faster!".into());
        let sent = letter.send(&p, &path).unwrap();
        assert_eq!(sent, dir.at("SC010 from Feature- cut 3.animacut"));
        assert!(
            letter.send(&p, &path).is_ok()
                && Letter::files(&path) == [&*sent]
                && Letter::files(&dir.at("SC01.anima")).is_empty()
        );
        let got = Letter::read(&sent).unwrap();
        assert!(
            got == Letter { scene: stem_of(&path), ..letter.clone() }
                && got.says(&d)
                && got.changes() == d.changes()
                && before == std::fs::read(&path).unwrap()
        );
        assert!(s.take_letter(&got, None, true, true).is_empty());
        assert_eq!((s.cuts.len(), &*s.film().name, s.shots.len()), (2, "From Feature: cut 3", 4));
        same_film(&p, &s);
        assert_eq!(s.answer_to(letter.key).map(|a| (a.taken, &*a.text)), Some((true, "")));
        // The film sees that both are the same, and goes along again.
        save(&s, &path);
        p.refresh_scenes(None);
        p.follow_shots();
        same_film(&p, &s);
        let d = p.film().draft(&p, &l);
        assert!(!d.is_news() && p.film().strips().all(|(_, s)| s.whole) && p.film().new_parts(&l).is_empty());
        assert!(!letter.says(&d) && l.loaded().unwrap().project.answer_to(letter.key).is_some());
        // Then the last one is drawn as long as it was asked for.
        s.shot_mut(3).layers = shot("", 40, 8).layers.clone();
        save(&s, &path);
        p.refresh_scenes(None);
        p.follow_shots();
        assert!(!p.film().draft(&p, &l).is_news());
        same_film(&p, &s);
    }

    #[test]
    fn whatever_is_done_to_a_scene_can_be_sent_back() {
        let dir = Folder::new("many");
        let path = dir.at("a.anima");
        let mut n = 7u64;
        let mut random = |most: usize| {
            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (n >> 33) as usize % most
        };
        for round in 0..120 {
            let mut s = scene(5, 6);
            s.shots.push(shot("c", 11, 3));
            s.shots.push(shot("d", 14, 6));
            // The scene has been edited before.
            if round % 3 > 0 {
                let (r, ids) = (s.clone(), [0, 1, 2, 3].map(|i| s.film().video[0].strips[i].id));
                let cut = s.film_mut();
                let strips: Vec<u64> = cut.strips().map(|(_, s)| s.id).collect();
                assert_eq!(strips.len(), 4, "{ids:?}");
                cut.trim(&r, strips[random(4)], Edge::Start, random(3) as i64, Trim::Ripple);
                cut.trim(&r, strips[random(4)], Edge::End, -(random(3) as i64), Trim::Ripple);
                if round % 3 == 2 {
                    cut.set_speed(&[strips[random(4)]], [0.5, 2.0, -1.0][random(3)], true);
                }
            }
            save(&s, &path);
            let l = open(&path);
            let mut p = broken(&l);
            for _ in 0..1 + random(5) {
                let (q, count) = (p.clone(), p.film().video[0].strips.len());
                let one = id(&p, random(count));
                let start = p.film().strip(one).unwrap().start;
                let cut = p.film_mut();
                match random(7) {
                    0 => _ = cut.trim(&q, one, Edge::Start, random(5) as i64 - 2, Trim::Ripple),
                    1 | 2 => _ = cut.trim(&q, one, Edge::End, random(7) as i64 - 4, Trim::Ripple),
                    3 if count > 1 => _ = cut.remove(&[one], true),
                    4 => cut.set_speed(&[one], [0.5, 2.0, -1.0][random(3)], true),
                    5 => _ = cut.split_at(None, start + 2),
                    _ => cut.shift(&[one], random(20) as i64 - 10, (0, 0), true),
                }
            }
            // Gaps are nothing that a scene has to know of.
            while let Some(gap) = (0..p.film().len()).find(|f| p.film().video[0].at(*f).is_none()) {
                p.film_mut().remove_gap(Place::video(0), gap);
            }
            let words = p.film().draft(&p, &l).changes();
            let mut to = s.clone();
            assert!(send(&p, &l, &mut to).is_empty());
            let what: Vec<_> =
                p.film().takes(&p, &l).iter().map(|t| (t.which.name.clone(), t.from, t.speed, t.len)).collect();
            assert_eq!(p.film().len(), to.film().len(), "{round}: {what:?}");
            for f in 0..p.film().len() {
                assert!(px(&p, f) == px(&to, f), "{round}: frame {f} of {what:?} {words:?}");
            }
            assert_eq!(to.cuts.len() > s.cuts.len(), !words.is_empty(), "{what:?}");
        }
    }

    #[test]
    fn both_sides_can_go_on_working() {
        let dir = Folder::new("meanwhile");
        let path = dir.at("a.anima");
        let mut s = scene(6, 6);
        s.shots.push(shot("c", 12, 4));
        save(&s, &path);
        let l = open(&path);
        let mut p = broken(&l);
        let q = p.clone();
        let (b, c) = (id(&p, 1), id(&p, 2));
        p.film_mut().trim(&q, b, Edge::End, -2, Trim::Ripple);
        p.film_mut().remove(&[c], true);
        // Meanwhile the first shot has got longer, there is a new one after it,
        // and the one that was thrown away here is gone there too.
        let key = s.shots[0].key;
        s.shots[0] = Arc::new(Shot { key, ..(*shot("a", 30, 9)).clone() });
        s.shots.insert(1, shot("new", 50, 2));
        s.shots.pop();
        let mut all = s.clone();
        assert!(send(&p, &l, &mut s).is_empty());
        let got: Vec<_> = s.film().video[0].strips.iter().map(|x| (x.title(&s).to_owned(), x.start, x.len)).collect();
        assert_eq!(got, [("a".into(), 0, 9), ("new".into(), 9, 2), ("b".into(), 11, 4)]);
        // What the film still has although the scene does not is said.
        all.shots.remove(2);
        let lost = send(&p, &l, &mut all);
        assert_eq!(lost, ["“b” is not in the scene any more."]);
        // A question is an answer too, and can be taken back.
        let letter = p.film().draft(&p, &l).letter("Feature", String::new());
        s.answer(letter.key, false, "Really?".into());
        save(&s, &path);
        let read = file::load(&path).unwrap();
        assert_eq!(read.answer_to(letter.key).unwrap().text, "Really?");
        s.take_letter(&letter, None, true, true);
        assert_eq!(s.answers.len(), 2);
        assert_eq!(s.cuts.last().unwrap().name, "From Feature 2");
    }

    #[test]
    fn a_letter_can_be_taken_twice() {
        let dir = Folder::new("letter-twice");
        let path = dir.at("a.anima");
        let mut s = scene(6, 6);
        save(&s, &path);
        let l = open(&path);
        let mut p = broken(&l);
        // The first one is there once more at the end.
        let (at, again) = (p.film().len(), (*p.film().video[0].strips[0]).clone());
        p.film_mut().place(vec![(Place::video(0), Strip { id: crate::doc::new_id(), start: at, ..again })], false);
        for _ in 0..3 {
            assert!(send(&p, &l, &mut s).is_empty());
            let got: Vec<_> = s.film().video[0].strips.iter().map(|x| (x.title(&s).to_owned(), x.start)).collect();
            assert_eq!(got, [("a".into(), 0), ("b".into(), 6), ("a".into(), 12)]);
        }
        // One that takes back what the one before it has changed.
        let mut s = file::load(&path).unwrap();
        let mut p = broken(&l);
        let (q, b) = (p.clone(), id(&p, 1));
        p.film_mut().trim(&q, b, Edge::End, -2, Trim::Ripple);
        assert!(send(&p, &l, &mut s).is_empty());
        assert_eq!(s.film().len(), 10);
        p.film_mut().trim(&q, b, Edge::End, 1, Trim::Ripple);
        send(&p, &l, &mut s);
        assert_eq!(s.film().len(), 11);
        assert!(send(&p, &l, &mut s).is_empty(), "it is the same once more");
        // What was done to the scene in between is not lost without a word.
        s.shots.push(shot("new", 20, 3));
        let (at, new) = (s.film().len(), s.shots[2].clone());
        s.film_mut().place(vec![(Place::video(0), Strip::of_shot(&new, at))], false);
        let before = s.film().name.clone();
        let said = send(&p, &l, &mut s);
        assert!(said.len() == 1 && said[0].contains(&before), "{said:?}");
        assert!(s.film().len() == 11 && s.cuts.iter().any(|c| c.name == before && c.len() == 14));
    }

    #[test]
    fn numbers_that_were_written_to_a_file_are_still_the_same() {
        let dir = Folder::new("numbers");
        let path = dir.at("a.anima");
        save(&scene(6, 9), &path);
        let l = open(&path);
        let mut p = broken(&l);
        let b = id(&p, 1);
        let s = p.film_mut().strip_mut(b).unwrap();
        (s.speed, s.from, s.len, s.whole) = (1.0 / 3.0, 0.7, 11, false);
        let d = || p.film().draft(&p, &l);
        let mut letter = d().letter("Feature", String::new());
        assert!(letter.says(&d()));
        let b = letter.takes.as_mut().unwrap().last_mut().unwrap();
        (b.from, b.speed) = (b.from + 1e-9, b.speed - 1e-9);
        assert!(letter.says(&d()));
        letter.takes.as_mut().unwrap().last_mut().unwrap().from += 0.5;
        assert!(!letter.says(&d()));
    }

    #[test]
    fn music_is_only_cut_where_it_has_to_be() {
        let dir = Folder::new("music");
        let path = dir.at("a.anima");
        let mut s = scene(6, 6);
        s.shots.push(shot("c", 12, 4));
        let clip = Arc::new(Clip::from_audio("m", Audio::new(4800, vec![[9; 2]; 4800])));
        s.film_mut().place(vec![(Place::audio(0), Strip::new(Source::Sound(clip), 0, 16))], false);
        s.film_mut().markers = vec![super::super::Marker { frame: 13, name: "Bang".into(), tag: 1 }];
        save(&s, &path);
        let l = open(&path);
        let mut p = broken(&l);
        let (q, b) = (p.clone(), id(&p, 1));
        p.film_mut().trim(&q, b, Edge::End, -2, Trim::Ripple);
        send(&p, &l, &mut s);
        let cut = s.film();
        let sound: Vec<_> = cut.audio[0].strips.iter().map(|s| (s.start, s.len, s.from)).collect();
        assert_eq!(sound, [(0, 10, 0.0), (10, 4, 12.0)]);
        assert_eq!(
            (cut.markers[0].frame, cut.video[0].strips[0].whole, cut.video[0].strips[1].whole),
            (11, true, false)
        );
    }

    #[test]
    fn a_scene_that_is_only_trimmed_can_be_sent_back_too() {
        let dir = Folder::new("trim-whole");
        let path = dir.at("a.anima");
        let mut s = scene(6, 6);
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        assert!(!p.film().draft(&p, &l).is_news());
        let (q, a) = (p.clone(), id(&p, 0));
        p.film_mut().trim(&q, a, Edge::Start, 8, Trim::Ripple);
        assert_eq!(
            p.film().draft(&p, &l).changes(),
            ["“b” begins 2 frames later (4 frames instead of 6).", "“a” is out."]
        );
        send(&p, &l, &mut s);
        same_film(&p, &s);
        // Not in the film at all, it was not changed.
        p.film_mut().remove(&[a], true);
        assert!(!p.film().draft(&p, &l).is_news());
    }

    #[test]
    fn a_clip_that_lies_on_another_one_hides_it_in_the_letter_too() {
        let dir = Folder::new("over");
        let path = dir.at("a.anima");
        let mut s = scene(6, 7);
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        let (a, fps) = (id(&p, 0), p.fps);
        p.film_mut().break_up(&[a], fps);
        let b = id(&p, 1);
        p.film_mut().add_track(true);
        // The second one comes sooner, on top of the end of the first.
        p.film_mut().shift(&[b], -2, (1, 0), false);
        assert_eq!((p.film().len(), p.film().video[1].strips.len()), (11, 1));
        assert_eq!(p.film().takes(&p, &l).iter().map(|t| t.len).collect::<Vec<_>>(), [4, 7]);
        send(&p, &l, &mut s);
        same_film(&p, &s);
    }

    #[test]
    fn notes_are_where_their_drawing_is_seen_first() {
        let dir = Folder::new("first");
        for (round, fps) in [24.0, 12.0, 30.0].into_iter().enumerate() {
            let path = dir.at(&format!("{round}.anima"));
            let mut s = Project { fps, ..scene(9, 8) };
            let ids: Vec<u64> = s.film_mut().strips().map(|s| s.1.id).collect();
            s.film_mut().set_speed(&[ids[0]], [-1.0, 0.5, 2.0][round], true);
            save(&s, &path);
            let l = open(&path);
            for (speed, apart, trim) in [
                (1.0, false, 0),
                (-1.0, false, 2),
                (0.5, false, 3),
                (2.0, false, 1),
                (1.0, true, 1),
                (-0.5, true, 1),
                (0.0, true, 0),
            ] {
                let mut p = film(&[&l]);
                let one = id(&p, 0);
                p.film_mut().set_speed(&[one], speed, true);
                if apart {
                    p.film_mut().break_up(&[one], 24.0);
                }
                let (q, one) = (p.clone(), id(&p, 0));
                p.film_mut().trim(&q, one, Edge::Start, trim, Trim::Plain);
                let cut = p.film();
                let seen: Vec<_> = (0..cut.len()).map(|f| cut.pin(&p, f).map(|p| (p.strip, p.shot, p.frame))).collect();
                for (f, pin) in seen.iter().enumerate() {
                    let Some(pin) = pin else { continue };
                    let first = seen.iter().position(|o| o.as_ref() == Some(pin)).unwrap() as u32;
                    let note = Note::new(cut.pin(&p, f as u32).unwrap());
                    let places = cut.places_of(&p, &note);
                    assert!(places.contains(&(pin.0, first)), "{fps} {speed} {apart} {f}: {places:?}, not {first}");
                }
            }
        }
    }

    #[test]
    fn letters_that_are_no_good_are_not_read() {
        let dir = Folder::new("letters");
        let scene = dir.at("a.anima");
        let mut letter = Draft::default().letter("My: Film?", "Hello".into());
        let which = Which { key: 1, nth: 0, name: "a".into() };
        let take = |from: f64| Take { which: which.clone(), from, speed: 1.0, len: 4, new: false, whole: false };
        letter.takes = Some(vec![take(1e300), take(0.0)]);
        let path = letter.send(&none(), &scene).unwrap();
        assert_eq!(Letter::files(&scene), std::slice::from_ref(&path));
        let read = Letter::read(&path).unwrap();
        assert_eq!((&*read.text, read.key, read.takes.unwrap().len()), ("Hello", letter.key, 1));
        let json = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, &json[..json.len() / 2]).unwrap();
        assert!(Letter::read(&path).is_err());
        std::fs::write(&path, r#"{"version":99,"what":"else"}"#).unwrap();
        assert!(Letter::read(&path).unwrap_err().contains("newer version"));
        // Those to other scenes with a longer name are not for this one.
        letter.send(&none(), &dir.at("a b.anima")).unwrap();
        assert_eq!(Letter::files(&scene).len(), 1);
    }

    #[test]
    fn notes_are_in_no_picture() {
        let mut p = scene(6, 6);
        let look = |p: &Project| crate::film::Moment::new(p, &p.film(), 2).picture().unwrap().to_px();
        let before = look(&p);
        let mut note = Note::new(p.film().pin(&p, 2).unwrap());
        note.strokes = vec![Stroke { colour: [255, 0, 0], points: vec![[1.0, 2.0, 9.0], [40.0, 30.0, 9.0]] }];
        p.notes.push(Arc::new(note));
        assert_eq!(look(&p), before);
    }

    #[test]
    fn notes_stay_with_their_drawing() {
        let dir = Folder::new("notes");
        let (path, main) = (dir.at("a.anima"), dir.at("film.anima"));
        let mut s = scene(6, 6);
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        let pin = p.film().pin(&p, 8).unwrap();
        assert_eq!((&*pin.shot.name, pin.frame), ("b", 2));
        let mut note = Note::new(pin);
        assert!(note.is_empty() && note.title() == "A drawing");
        note.text = " Higher!\nThe jump is too low.".into();
        note.strokes = vec![Stroke { colour: [255, 0, 0], points: vec![[1.0, 2.0, 3.0], [4.5, 5.5, 2.0]] }];
        p.notes.push(Arc::new(note.clone()));
        let at = |p: &Project| p.film().places_of(p, &note).iter().map(|p| p.1).collect::<Vec<_>>();
        assert_eq!(at(&p), [8]);
        // Broken up and moved, it moves along. Trimmed away it is not seen.
        let (a, fps) = (id(&p, 0), p.fps);
        p.film_mut().break_up(&[a], fps);
        assert_eq!((at(&p), p.film().pin(&p, 8).unwrap().frame), (vec![8], 2));
        let (q, ids) = (p.clone(), [id(&p, 0), id(&p, 1)]);
        p.film_mut().trim(&q, ids[0], Edge::End, -4, Trim::Ripple);
        assert_eq!(at(&p), [4]);
        p.film_mut().trim(&q, ids[1], Edge::Start, 3, Trim::Ripple);
        assert!(at(&p).is_empty());
        p.film_mut().trim(&q, ids[1], Edge::Start, -3, Trim::Ripple);
        // It is kept with the film, and gets to the scene once.
        file::save(&p, &main).unwrap();
        let read = file::load(&main).unwrap();
        assert!(read.notes[0].is_about(read.scenes()[0]) && read.notes[0].strokes == note.strokes);
        let letter = p.film().draft(&p, &l).letter("Feature", String::new());
        assert_eq!((letter.notes.len(), letter.changes().len()), (1, 1));
        s.take_letter(&letter, None, false, true);
        assert!(s.cuts.is_empty() && s.answer_to(letter.key).unwrap().text.contains("Only the notes"));
        assert_eq!((s.notes_at(1, 2).count(), s.notes_at(1, 3).count(), s.notes_at(0, 2).count()), (1, 0, 0));
        assert_eq!(s.notes[0].from, "Feature");
        // Once it is done there, it is not brought up again.
        Arc::make_mut(&mut s.notes[0]).done = true;
        s.take_letter(&letter, None, false, true);
        assert!(s.notes.len() == 1 && s.notes[0].done);
        let before = p.film().draft(&p, &l);
        assert!(before.is_news() && letter.says(&before));
        save(&s, &path);
        assert!(file::load(&path).unwrap().notes[0].done);
        // And the film knows that they have it.
        p.refresh_scenes(None);
        p.follow_shots();
        let d = p.film().draft(&p, &l);
        assert_eq!((d.notes.len(), &d.given[..], letter.says(&d)), (0, &[note.key][..], true));
        // Another word in it is news again, and so is a note that is taken back
        // before anybody has read it.
        let mut q = p.clone();
        Arc::make_mut(&mut q.notes[0]).text = "Lower!".into();
        assert!(!letter.says(&q.film().draft(&q, &l)));
        q.notes.clear();
        assert!(!letter.says(&q.film().draft(&q, &l)));
        // In the scene it is seen in its own film.
        assert_eq!(s.film().places_of(&s, &s.notes[0]).iter().map(|p| p.1).collect::<Vec<_>>(), [8]);
    }

    #[test]
    fn letters_are_known_by_their_film_and_their_scene() {
        let dir = Folder::new("films");
        let (scene, other) = (dir.at("SC010.anima"), dir.at("SC010 from X.anima"));
        let letter = |film: &str, key: u64| Letter { film_key: key, ..Draft::default().letter(film, String::new()) };
        // Two films of the same name, in different folders.
        let one = letter("Feature", 1).send(&none(), &scene).unwrap();
        let two = letter("Feature", 2).send(&none(), &scene).unwrap();
        assert_eq!(Letter::files(&scene), [&*two, &*one]);
        // A film that has another name now has only one letter there.
        let new = letter("Feature v2", 1).send(&none(), &scene).unwrap();
        assert!(!one.exists() && two.exists() && new.exists());
        // This one goes to a scene whose name begins like a letter to the first.
        let far = letter("Feature", 1).send(&none(), &other).unwrap();
        let ours: Vec<_> =
            Letter::files(&scene).into_iter().filter(|f| Letter::read(f).unwrap().is_for(&scene)).collect();
        assert!(ours.len() == 2 && !ours.contains(&far) && Letter::read(&far).unwrap().is_for(&other));
        Letter::take_back(&scene, "Feature v2", 1, None).unwrap();
        assert!(!new.exists() && two.exists() && far.exists());
        // Those from before films had a key go by the name.
        assert!(letter("Feature", 0).is_by("Feature", 1) && !letter("Feature", 0).is_by("Feature v2", 1));
        assert_ne!(film_key(None), film_key(None));
        assert_eq!(film_key(Some(&scene)), film_key(Some(&scene)));
    }

    #[test]
    fn a_scene_that_the_film_shows_twice_has_nothing_new() {
        let dir = Folder::new("twice");
        let path = dir.at("a.anima");
        save(&scene(3, 4), &path);
        let l = open(&path);
        let mut p = film(&[&l, &l]);
        assert!(!p.film().draft(&p, &l).is_news());
        // The other one is still there if the first is cut.
        let first = id(&p, 0);
        p.film_mut().break_up(&[first], 24.0);
        assert!(!p.film().draft(&p, &l).is_news());
        let last = id(&p, 2);
        p.film_mut().break_up(&[last], 24.0);
        assert!(p.film().video[0].strips.len() == 4 && !p.film().draft(&p, &l).is_news());
        // What is done to one of them is news.
        let a = id(&p, 0);
        p.film_mut().remove(&[a], true);
        assert!(p.film().draft(&p, &l).is_news());
    }

    #[test]
    fn notes_are_only_about_shots() {
        let dir = Folder::new("titles");
        let path = dir.at("a.anima");
        let mut s = scene(3, 4);
        let title = Source::Title(Arc::new(crate::film::Title { text: "The end".into(), ..Default::default() }));
        s.film_mut().video[0].strips.push(Arc::new(Strip::new(title, 7, 5)));
        save(&s, &path);
        let p = film(&[&open(&path)]);
        assert_eq!(p.film().pin(&p, 5).map(|n| (n.shot.name, n.frame)), Some(("b".into(), 2)));
        assert_eq!(p.film().pin(&p, 8), None);
    }

    #[test]
    fn notes_stay_with_a_drawing_whose_shot_is_cut_in_two() {
        let mut p = scene(6, 4);
        p.film_mut();
        for frame in [1, 4] {
            p.notes.push(Arc::new(Note::new(p.film().pin(&p, frame).unwrap())));
        }
        assert!(p.split_shot(0, 2));
        let at = |n: &Note| p.film().places_of(&p, n).iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!((at(&p.notes[0]), at(&p.notes[1])), (vec![1], vec![4]));
        assert_eq!((p.notes[1].shot.key, p.notes[1].frame), (p.shots[1].key, 2));
    }
}

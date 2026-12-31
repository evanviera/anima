//! What a film and its scenes have to say to each other.
//!
//! Whoever edits the film sends its cut and notes to the scenes: a file beside
//! each of them. Whoever draws a scene sees that there is something, and takes
//! it, asks, or leaves it. The answer is in the scene, where the film reads it.
//! So nobody ever writes into the file of somebody else.

use super::notes::Flag;
use crate::app::App;
use crate::dialogs::{self, Dialog, Outcome};
use crate::files::stem;
use crate::theme;
use anima_core::export::Progress;
use anima_core::film::{linked, parcel, Answer, Draft, Letter, Linked, Note, Which};
use anima_core::{render, Project, Shot};
use egui::{vec2, Color32, RichText, TextureHandle, Ui};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

/// How long to wait before looking for letters again.
const PAUSE: Duration = Duration::from_secs(8);

/// Changes whenever a file does.
type Stamp = (SystemTime, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let m = path.metadata().ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// How long ago that was, in words.
pub fn ago(time: u64) -> String {
    let s = anima_core::film::note::now().saturating_sub(time);
    let of = |n: u64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match s {
        ..60 => "just now".into(),
        60..3600 => of(s / 60, "minute"),
        3600..86_400 => of(s / 3600, "hour"),
        _ => of(s / 86_400, "day"),
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

// ---- The film ------------------------------------------------------------------

/// The files beside a scene that look like letters to it, and the newest one
/// that this film has sent.
#[derive(Clone, Default)]
struct Letters {
    files: Vec<(PathBuf, Option<Stamp>)>,
    own: Option<Arc<Letter>>,
}

/// What a film has sent.
#[derive(Clone, Default)]
pub struct Sent {
    list: HashMap<u64, Letters>,
    /// Another number whenever there is something else in it, and what that was
    /// when somebody went to look at the files.
    count: u64,
    base: u64,
    /// Answers that were already told.
    heard: HashSet<(u64, u64)>,
}

impl Sent {
    /// What lies beside the scenes now.
    pub fn look(&self, film: &str, key: u64, scenes: &[&Arc<Linked>]) -> Sent {
        let mut out = Sent { base: self.count, count: self.count, ..Sent::default() };
        let mut folders: HashMap<&Path, Vec<PathBuf>> = HashMap::new();
        for l in scenes {
            let dir = l.path.parent().unwrap_or(Path::new(""));
            let all = folders.entry(dir).or_insert_with(|| Letter::all_in(dir));
            let files = all.iter().filter(|f| Letter::looks_like(f, &l.path)).map(|f| (f.clone(), stamp(f)));
            let (files, old) = (files.collect::<Vec<_>>(), self.list.get(&l.id));
            // A folder that is not there right now says nothing.
            let away = files.is_empty() && !l.path.is_file();
            if let Some(old) = old.filter(|o| away || o.files == files) {
                out.list.insert(l.id, old.clone());
                continue;
            }
            let read = files.iter().filter_map(|f| Letter::read(&f.0).ok());
            let own = read.filter(|n| n.is_by(film, key) && n.is_for(&l.path)).max_by_key(|n| (n.time, n.key));
            let before = old.and_then(|o| o.own.as_ref());
            out.count += (own.as_ref() != before.map(|b| &**b)) as u64;
            out.list.insert(l.id, Letters { files, own: own.map(Arc::new) });
        }
        out
    }
}

/// What there is between the film and one of its scenes.
pub struct Talk {
    pub scene: Arc<Linked>,
    pub draft: Draft,
    /// What is cut in another way than in the scene, in words.
    pub lines: Vec<String>,
    /// Shots that are new in the scene.
    pub new: Vec<Which>,
    last: Option<Arc<Letter>>,
    /// The last letter says all that there is to say.
    same: bool,
    answer: Option<Answer>,
}

impl Talk {
    /// The film has something to say.
    pub fn is_news(&self) -> bool {
        !self.lines.is_empty() || !self.draft.notes.is_empty()
    }

    /// And has not said it yet.
    pub fn is_unsent(&self) -> bool {
        self.is_news() && !self.same || self.is_outdated()
    }

    /// What was sent is not wanted any more, and nobody has taken it yet.
    fn is_outdated(&self) -> bool {
        let taken = self.answer.as_ref().is_some_and(|a| a.taken);
        !self.is_news() && !self.same && !taken && self.last.is_some()
    }

    /// What the scene wants to know.
    pub fn asks(&self) -> Option<&str> {
        self.answer.as_ref().filter(|a| !a.taken).map(|a| a.text.as_str())
    }

    /// How things stand, in a few words.
    pub fn status(&self) -> Option<(String, Color32)> {
        if let Some(q) = self.asks() {
            return Some((format!("They ask: “{q}”"), theme::ACCENT));
        }
        let taken = self.answer.as_ref();
        Some(match (&self.last, taken) {
            (Some(_), Some(a)) if !self.is_news() || self.same => {
                (format!("Taken {}. {}", ago(a.time), a.text).trim_end().into(), theme::USED)
            }
            _ if self.is_outdated() => ("Changed back since it was sent".into(), theme::ACCENT),
            _ if !self.is_news() => return None,
            (Some(l), _) if self.same => (format!("Sent {}, not taken yet", ago(l.time)), theme::DIM),
            (Some(_), _) => ("Changed since it was sent".into(), theme::ACCENT),
            _ => ("Not sent yet".into(), theme::ACCENT),
        })
    }
}

/// That for all scenes, and where the notes are in the film.
#[derive(Default)]
pub struct Talks {
    of: Weak<Project>,
    seen: Option<(u64, u64, u64)>,
    /// The list is from before what is being dragged was moved.
    old: bool,
    pub list: Rc<Vec<Talk>>,
    pub flags: Vec<Flag>,
    /// Notes about what is not in the film any more. They are still sent.
    pub away: Vec<Arc<Note>>,
}

impl Talks {
    pub fn with(&self, scene: &Linked) -> Option<&Talk> {
        self.list.iter().find(|t| t.scene.id == scene.id)
    }
}

pub type Cache = RefCell<Rc<Talks>>;

/// The settings of the dialog for sending.
pub struct Sending {
    /// The ids of the scenes that get something.
    to: HashSet<u64>,
    cut: bool,
    notes: bool,
    text: String,
}

impl App {
    /// What there is to say to the scenes.
    pub fn talks(&self) -> Rc<Talks> {
        self.talk(false)
    }

    /// The same for showing it. To find it out takes a while with a hundred scenes,
    /// so as long as somebody drags something, only the flags are up to date.
    pub fn talks_seen(&self) -> Rc<Talks> {
        self.talk(self.files.ctx.input(|i| i.pointer.any_down()))
    }

    fn talk(&self, held: bool) -> Rc<Talks> {
        let mut cache = self.film.talks.borrow_mut();
        let seen = (linked::changes(), self.film.watch.sent.count, self.files.opened);
        let held = held && cache.seen == Some(seen);
        let same = cache.of.as_ptr() == Arc::as_ptr(&self.project) && cache.seen == Some(seen);
        if same && (held || !cache.old) {
            return cache.clone();
        }
        let (p, cut) = (&self.project, self.cut());
        let talk = |l: &Arc<Linked>| {
            let draft = cut.draft(p, l);
            let last = self.film.watch.sent.list.get(&l.id).and_then(|s| s.own.clone());
            let answer = last.as_ref().and_then(|s| l.loaded()?.project.answer_to(s.key).cloned());
            let same = last.as_ref().is_some_and(|l| l.says(&draft));
            Talk { scene: l.clone(), lines: draft.changes(), new: cut.new_parts(l), draft, last, same, answer }
        };
        let list = if held {
            cache.list.clone()
        } else {
            let mut list: Vec<Talk> = p.scenes().into_iter().map(talk).collect();
            list.sort_by_cached_key(|t| anima_core::export::natural_key(&t.scene.name));
            Rc::new(list)
        };
        let (flags, away) = super::notes::flags(p, &cut);
        *cache = Rc::new(Talks { of: Arc::downgrade(p), seen: Some(seen), old: held, list, flags, away });
        cache.clone()
    }

    /// What to say about a scene in a small place.
    pub fn badge_of(&self, l: &Linked) -> Option<(String, Color32)> {
        let talks = self.talks_seen();
        let t = talks.with(l)?;
        Some(match t.new.len() {
            _ if t.asks().is_some() => ("has a question".into(), theme::ACCENT),
            0 if t.is_unsent() => ("not sent".into(), theme::ACCENT),
            0 if t.is_news() && t.answer.is_none() => ("sent".into(), Color32::WHITE),
            0 => return None,
            n => (count(n, "new shot"), theme::ACCENT),
        })
    }

    /// Says so if scenes have answered.
    pub fn hear_from_scenes(&mut self, sent: Sent) {
        if sent.base != self.film.watch.sent.count {
            return; // something was sent in the meantime
        }
        let heard = std::mem::take(&mut self.film.watch.sent.heard);
        let before = std::mem::replace(&mut self.film.watch.sent, Sent { heard, ..sent });
        for t in self.talks().list.iter() {
            let (Some(last), Some(a)) = (&t.last, &t.answer) else { continue };
            let fresh = self.film.watch.sent.heard.insert((last.key, a.time));
            // What was there from the start is nothing new.
            let known = before.list.get(&t.scene.id).and_then(|b| b.own.as_ref());
            if fresh && known.is_some_and(|b| b.key == last.key) {
                self.toast(match a.taken {
                    true => format!("“{}” has taken what you sent", t.scene.name),
                    false => format!("“{}” asks: {}", t.scene.name, a.text),
                });
            }
        }
    }

    /// Whether one of our own shots looks different than when it was sent.
    pub(super) fn was_drawn_on_since(&self, shot: &Shot) -> bool {
        let sent = shot.home.and_then(|id| self.film.watch.sent.list.get(&id)?.own.as_ref());
        let print = sent.and_then(|l| l.new.iter().find(|n| n.0 == shot.key));
        print.is_some_and(|n| n.1 != self.project.print(shot))
    }

    pub(super) fn tell_scenes(&mut self) {
        if self.path.is_none() {
            return self.toast("Save the film first. Its name tells the scenes who is writing");
        }
        let talks = self.talks();
        if !talks.list.iter().any(|t| t.is_news() || t.is_outdated()) {
            return self.toast("The film shows every scene as it is cut there. There is nothing to send");
        }
        let to = talks.list.iter().filter(|t| t.is_unsent() || t.is_news() && t.asks().is_some());
        let to = to.filter(|t| t.scene.trouble().is_none()).map(|t| t.scene.id);
        self.dialog = Some(Dialog::Tell(Sending { to: to.collect(), cut: true, notes: true, text: String::new() }));
    }

    pub(super) fn send_letters(&mut self, s: Sending) {
        let Some(own) = self.path.clone() else { return };
        let (film, key) = (stem(&own), self.project.film_key);
        // Without a letter, the last one is taken back.
        let letter = |t: &Talk| {
            if t.is_outdated() {
                return Some((t.scene.clone(), None));
            }
            let l = Letter { film_key: key, ..t.draft.clone().letter(&film, s.text.trim().to_owned()) };
            let l = l.only(s.cut, s.notes);
            (l.takes.is_some() || !l.notes.is_empty()).then(|| (t.scene.clone(), Some(l)))
        };
        let list: Vec<_> = self.talks().list.iter().filter(|t| s.to.contains(&t.scene.id)).filter_map(letter).collect();
        let cut = |l: &(Arc<Linked>, Option<Letter>)| l.1.as_ref().is_some_and(|l| l.takes.is_some());
        self.open_up(list.iter().filter(|l| cut(l)).map(|l| &l.0));
        let project = self.project.clone();
        self.files.task("Sending".into(), None, move || {
            let send = |(l, letter): (Arc<Linked>, Option<Letter>)| {
                match &letter {
                    Some(n) => {
                        n.send(&project, &l.path).map_err(|e| format!("Could not send to “{}”: {e}", l.name))?;
                    }
                    None => Letter::take_back(&l.path, &film, key, None)
                        .map_err(|e| format!("Could not take back what was sent to “{}”: {e}", l.name))?,
                }
                let files = Letter::files(&l.path).into_iter().map(|f| (f.clone(), stamp(&f))).collect();
                Ok((l, Letters { files, own: letter.map(Arc::new) }))
            };
            let done: Vec<Result<_, String>> = list.into_iter().map(send).collect();
            Box::new(move |app| {
                let (mut sent, mut back) = (Vec::new(), Vec::new());
                for d in done {
                    match d {
                        Err(e) => app.error(e),
                        Ok((l, letters)) if app.path.as_ref() == Some(&own) => {
                            if letters.own.is_some() { &mut sent } else { &mut back }.push(l.name.clone());
                            app.film.watch.sent.list.insert(l.id, letters);
                            app.film.watch.sent.count += 1;
                        }
                        Ok(_) => {}
                    }
                }
                for (what, names) in [("Sent to", sent), ("Took back what was sent to", back)] {
                    match &names[..] {
                        [] => {}
                        [one] => app.toast(format!("{what} “{one}”")),
                        all => app.toast(format!("{what} {} scenes", all.len())),
                    }
                }
            })
        });
    }

    // ---- Breaking up ------------------------------------------------------------

    /// Scenes that get a new cut are in their shots from then on. One clip of all
    /// of it would show something else once they have taken it.
    fn open_up<'a>(&mut self, scenes: impl Iterator<Item = &'a Arc<Linked>>) {
        let mut p = (*self.project).clone();
        let names: Vec<&str> = scenes.filter(|l| p.open_up(l)).map(|l| l.name.as_str()).collect();
        if names.is_empty() {
            return;
        }
        self.edit("Break up", |old, _| *old = p);
        self.film.select(Vec::new());
        self.toast(match names[..] {
            [one] => format!("“{one}” is in its shots now, so that the film stays as it is when they take this"),
            _ => format!("{} scenes are in their shots now, so that the film stays as it is", names.len()),
        });
    }

    pub(super) fn break_up(&mut self) {
        let (ids, fps) = (self.subjects(), self.project.fps);
        let mut made = Vec::new();
        if self.try_cut("Break up", 0, |_, c| made = c.break_up(&ids, fps)) {
            let cut = self.cut();
            let n = made.iter().filter(|id| cut.find(**id).is_some_and(|f| f.0.video)).count();
            self.film.select(Vec::new());
            self.toast(match n {
                1 => "The scene has only one shot".to_owned(),
                n => format!("{n} clips now. They go on showing what is drawn in the scene"),
            });
        }
    }

    pub(super) fn put_together(&mut self) {
        let cut = self.cut();
        let mut scenes: Vec<Arc<Linked>> = Vec::new();
        let ids = self.subjects();
        for (_, s) in cut.picked(&ids) {
            let new = |l: &&Arc<Linked>| scenes.iter().all(|o| o.id != l.id);
            scenes.extend(s.source.scene().filter(new).cloned());
        }
        let mut made = Vec::new();
        self.try_cut("Put back as one clip", 0, |p, c| {
            made = scenes.iter().flat_map(|l| c.put_together(p, l, &ids)).collect();
        });
        if made.is_empty() {
            return self.toast("A track that a part of the scene is on is locked");
        }
        self.film.select(made);
        self.toast("The scene is one clip again, cut the way it is there");
    }

    /// Puts what is new in the scenes into the film, or only what is in one.
    pub(super) fn add_new_parts(&mut self, only: Option<u64>) {
        let talks = self.talks();
        let mut made = Vec::new();
        self.try_cut("Add new shots", 0, |p, c| {
            for t in talks.list.iter().filter(|t| !t.new.is_empty() && only.is_none_or(|id| t.scene.id == id)) {
                made.extend(c.add_new_parts(p, &t.scene));
            }
        });
        if self.talks().list.iter().any(|t| !t.new.is_empty() && only.is_none_or(|id| t.scene.id == id)) {
            self.toast("The rest belongs on a track that is locked");
        }
        if let Some(start) = self.cut().picked(&made).map(|(_, s)| s.start).min() {
            self.film.on_source = false;
            self.go_to(start);
        }
        self.film.select(made);
    }
}

pub fn tell_dialog(ui: &mut Ui, s: &mut Sending, app: &App) -> Outcome {
    ui.set_width(480.0);
    ui.heading("Send to the scenes");
    ui.label(
        "Whoever draws a scene sees this when it is open, and decides what to take. The scenes themselves are not \
         changed.",
    );
    let talks = app.talks();
    let news: Vec<&Talk> = talks.list.iter().filter(|t| t.is_news() || t.is_outdated()).collect();
    if let Some((name, q)) = news.iter().find_map(|t| Some((&t.scene.name, t.asks()?))) {
        ui.colored_label(theme::ACCENT, format!("“{name}” asks: “{q}” You can answer below."));
    }
    let height = (ui.ctx().content_rect().height() - 360.0).max(140.0);
    egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
        ui.set_width(470.0);
        for t in &news {
            let id = t.scene.id;
            let trouble = t.scene.trouble();
            let mut on = s.to.contains(&id);
            ui.horizontal(|ui| {
                let name = RichText::new(&t.scene.name).strong();
                if ui.add_enabled(trouble.is_none(), egui::Checkbox::new(&mut on, name)).changed() {
                    _ = if on { s.to.insert(id) } else { s.to.remove(&id) };
                }
                let status = trouble.map(|w| (w, theme::DANGER)).or_else(|| t.status());
                if let Some((text, color)) = status {
                    ui.add(egui::Label::new(RichText::new(text).small().color(color)).truncate());
                }
            });
            ui.indent(id, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                if t.is_outdated() {
                    ui.label("The film shows it as it is cut there again. What you sent before is taken back.");
                }
                let notes = t.draft.notes.iter().map(|n| format!("A note on “{}”: {}", n.shot.name, n.title()));
                for (line, on) in t.lines.iter().map(|l| (l.clone(), s.cut)).chain(notes.map(|n| (n, s.notes))) {
                    let color = if on { theme::TEXT } else { theme::DIM.gamma_multiply(0.6) };
                    ui.add(egui::Label::new(RichText::new(line).color(color)).wrap());
                }
            });
        }
    });
    if news.iter().any(|t| !t.lines.is_empty()) && news.iter().any(|t| !t.draft.notes.is_empty()) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.cut, "The cut");
            ui.checkbox(&mut s.notes, "The notes");
        });
    }
    let hint = "A few words to go with it, if you like";
    ui.add(egui::TextEdit::multiline(&mut s.text).desired_rows(2).desired_width(f32::INFINITY).hint_text(hint));
    let gets = |t: &&&Talk| {
        let news = s.cut && !t.lines.is_empty() || s.notes && !t.draft.notes.is_empty();
        s.to.contains(&t.scene.id) && (news || t.is_outdated())
    };
    let n = news.iter().filter(gets).count();
    let ok = if n < 2 { "Send".to_owned() } else { format!("Send to {n} scenes") };
    match dialogs::buttons(ui, &ok, n > 0) {
        Some(true) => {
            let s = Sending { to: std::mem::take(&mut s.to), text: std::mem::take(&mut s.text), ..*s };
            Outcome::Do(Box::new(move |app| app.send_letters(s)))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

// ---- The scene -----------------------------------------------------------------

#[derive(Clone)]
struct Got {
    path: PathBuf,
    stamp: Option<Stamp>,
    letter: Result<Arc<Letter>, String>,
}

/// What films have sent to the project that is open.
#[derive(Default)]
pub struct Inbox {
    /// Somebody is looking at the files.
    busy: bool,
    next: Option<Instant>,
    list: Vec<Got>,
}

/// Reads what is new beside a project.
fn collect(own: &Path, known: Vec<Got>) -> Vec<Got> {
    let read = |path: PathBuf| {
        let stamp = stamp(&path);
        // One that could not be read may only have been half there.
        let same = |g: &&Got| g.path == path && g.stamp == stamp && stamp.is_some() && g.letter.is_ok();
        match known.iter().find(same) {
            Some(g) => g.clone(),
            None => Got { letter: Letter::read(&path).map(Arc::new), path, stamp },
        }
    };
    let mut all: Vec<Got> = Letter::files(own).into_iter().map(read).collect();
    all.retain(|g| g.letter.as_ref().is_ok_and(|l| l.is_for(own)) || g.letter.is_err());
    // A film has only one letter to say. If there are more, whatever keeps the
    // folder the same everywhere has made a copy of an old one.
    let from: Vec<_> = all.iter().map(|g| g.letter.as_ref().ok().cloned()).collect();
    let newer = |a: &Letter, b: &Letter| a.is_by(&b.film, b.film_key) && (a.time, a.key) > (b.time, b.key);
    let mut twice = HashSet::new();
    all.retain(|g| match &g.letter {
        Ok(l) => twice.insert(l.key) && !from.iter().flatten().any(|o| newer(o, l)),
        Err(_) => true,
    });
    all
}

/// New shots that came with a letter, for somebody who reads it.
pub struct Unpacked {
    path: PathBuf,
    stamp: Option<Stamp>,
    /// What they were made to fit.
    size: (u32, u32),
    fps: f32,
    progress: Arc<Progress>,
    /// Nothing while it goes on.
    pub got: Option<Result<New, String>>,
}

pub struct New {
    pub shots: Arc<Project>,
    /// Their names, how long they are, and what they look like.
    pictures: Vec<(String, u32, TextureHandle)>,
    /// The size and speed of the film that they are from.
    size: (u32, u32),
    fps: f32,
}

impl New {
    /// Reads them and makes them fit into this project. Slow.
    fn read(path: &Path, into: &Project, progress: &Progress, ctx: &egui::Context) -> Result<New, String> {
        let theirs = parcel::read(path)?;
        let shots = theirs.fitted(into, progress)?;
        let k = 2.0 * PICTURE / into.width.max(1) as f32;
        let size = [into.width, into.height].map(|v| ((v as f32 * k) as usize).max(1));
        let picture = |s: &Arc<Shot>| {
            let px = render::shot_thumbnail(&shots, s, crate::thumbs::middle(s), size[0], size[1]);
            let px = px.iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
            let t = ctx.load_texture("new-shot", egui::ColorImage::new(size, px), egui::TextureOptions::LINEAR);
            (s.name.clone(), s.range().len() as u32, t)
        };
        let pictures = shots.shots.iter().map(picture).collect();
        Ok(New { pictures, size: (theirs.width, theirs.height), fps: theirs.fps, shots: Arc::new(shots) })
    }
}

/// How wide the pictures of new shots are.
const PICTURE: f32 = 136.0;

/// The dialog about a letter.
pub struct Reading {
    path: PathBuf,
    cut: bool,
    notes: bool,
    /// The question that is being written.
    ask: Option<String>,
}

impl App {
    /// Gets new shots ready while somebody reads the letter that they came with.
    fn unpack_letter(&mut self) {
        let reads = if let Some(Dialog::Letter(r)) = &self.dialog { Some(&r.path) } else { None };
        let new = |g: &&Got| Some(&g.path) == reads && g.letter.as_ref().is_ok_and(|l| !l.new.is_empty());
        let (p, got) = (&self.project, self.film.inbox.list.iter().find(new));
        let (size, fps) = ((p.width, p.height), p.fps);
        let is = |u: &Unpacked, g: &Got| u.path == g.path && u.stamp == g.stamp && (u.size, u.fps) == (size, fps);
        if got.is_some_and(|g| self.film.unpacked.as_ref().is_some_and(|u| is(u, g))) {
            return;
        }
        let (progress, project) = (Arc::new(Progress::default()), self.project.clone());
        let (path, stamp) = got.map(|g| (g.path.clone(), g.stamp)).unzip();
        if let Some(old) = self.film.unpacked.take() {
            old.progress.cancel.store(true, Ordering::Relaxed);
        }
        let (Some(path), Some(stamp)) = (path, stamp) else { return };
        let now = Unpacked { path: path.clone(), stamp, size, fps, progress: progress.clone(), got: None };
        self.film.unpacked = Some(now);
        let ctx = self.files.ctx.clone();
        self.files.background(move || {
            let got = New::read(&path, &project, &progress, &ctx);
            Box::new(move |app| {
                // Nobody may be waiting for it any more.
                if let Some(u) = app.film.unpacked.as_mut().filter(|u| Arc::ptr_eq(&u.progress, &progress)) {
                    u.got = Some(got);
                }
            })
        });
    }

    /// Looks every now and then whether a film has sent something.
    pub fn watch_letters(&mut self) {
        self.unpack_letter();
        let Some(own) = self.path.clone() else { return };
        let (b, now) = (&self.film.inbox, Instant::now());
        if b.busy || self.player.is_some() || self.film.play.is_some() {
            return;
        }
        if let Some(next) = b.next.filter(|n| now < *n) {
            return self.files.ctx.request_repaint_after(next - now);
        }
        self.film.inbox.busy = true;
        let (known, opened) = (self.film.inbox.list.clone(), self.files.opened);
        self.files.aside(move || {
            let start = Instant::now();
            let list = collect(&own, known);
            // A slow disk is not asked all the time.
            let next = Some(Instant::now() + PAUSE.max(start.elapsed() * 5).min(PAUSE * 10));
            Box::new(move |app| {
                if app.files.opened != opened {
                    return;
                }
                app.film.inbox.busy = false;
                if app.path.as_ref() == Some(&own) {
                    app.film.inbox = Inbox { busy: false, next, list };
                }
            })
        });
    }

    fn letters(&self) -> impl Iterator<Item = (&Got, &Arc<Letter>)> {
        self.film.inbox.list.iter().filter_map(|g| Some((g, g.letter.as_ref().ok()?)))
    }

    /// Those that nobody has answered.
    fn unread(&self) -> Vec<(&Got, &Arc<Letter>)> {
        self.letters().filter(|(_, l)| self.project.answer_to(l.key).is_none()).collect()
    }

    /// Something was sent to this project at some time.
    pub fn has_letters(&self) -> bool {
        !self.film.inbox.list.is_empty()
    }

    /// What to say in the bar at the top.
    pub fn letter_news(&self) -> Option<String> {
        match &self.unread()[..] {
            [] => None,
            [(_, l)] => {
                let what = match (l.takes.is_some(), l.notes.len()) {
                    (true, _) if !l.new.is_empty() => format!("has {} for this scene", count(l.new.len(), "new shot")),
                    (true, 0) => "has a new cut for this scene".to_owned(),
                    (true, _) => "has a new cut and notes for this scene".to_owned(),
                    (_, 1) => "has a note for this scene".to_owned(),
                    (_, _) => "has notes for this scene".to_owned(),
                };
                Some(format!("“{}” {what}", l.film))
            }
            all => Some(format!("{} films have something for this scene", all.len())),
        }
    }

    pub fn show_letters(&mut self) {
        let first = self.unread().first().map(|g| g.0.path.clone());
        let Some(path) = first.or_else(|| self.film.inbox.list.first().map(|g| g.path.clone())) else {
            return self.toast("No film has sent anything to this project");
        };
        self.dialog = Some(Dialog::Letter(Reading { path, cut: true, notes: true, ask: None }));
    }

    pub(super) fn take_letter(&mut self, l: &Letter, new: Option<&Project>, cut: bool, notes: bool) {
        let (cut, notes) = (cut && l.takes.is_some(), notes && !l.notes.is_empty());
        let label = match cut {
            true => format!("Take the cut of “{}”", l.film),
            false => format!("Take the notes of “{}”", l.film),
        };
        let (lost, n) = self.edit(&label, |p, c| {
            let (at, before) = (p.shots[c.shot].id, p.shots.len());
            let lost = p.take_letter(l, new, cut, notes);
            // New shots may have come before the one that is open.
            c.shot = p.shots.iter().position(|s| s.id == at).unwrap_or(0);
            (lost, p.shots.len() - before)
        });
        self.film.view.fit = true;
        self.film.notes.open |= notes;
        self.prepare_film();
        self.toast(match cut {
            true if n > 0 => {
                format!("{} from “{}”. Save the scene, and they see that you took it", count(n, "new shot"), l.film)
            }
            true => format!("This scene is cut as in “{}” now. Save it, and they see that you took it", l.film),
            false => format!("Save the scene, and “{}” sees that you have the notes", l.film),
        });
        if !lost.is_empty() {
            self.dialog = Some(Dialog::Notes { title: "Not everything could be taken".into(), lines: lost });
        }
    }
}

pub fn letter_dialog(ui: &mut Ui, r: &mut Reading, app: &App) -> Outcome {
    ui.set_width(460.0);
    let list = &app.film.inbox.list;
    if list.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for g in list {
                let name = g.letter.as_ref().map_or_else(|_| stem(&g.path), |l| l.film.clone());
                if ui.selectable_label(g.path == r.path, name).clicked() {
                    *r = Reading { path: g.path.clone(), cut: true, notes: true, ask: None };
                }
            }
        });
    }
    let Some(got) = list.iter().find(|g| g.path == r.path) else {
        ui.label("It is not there any more.");
        return dialogs::buttons(ui, "OK", true).map_or(Outcome::Stay, |_| Outcome::Close);
    };
    let l = match &got.letter {
        Ok(l) => l.clone(),
        Err(e) => {
            ui.heading("This cannot be read");
            ui.label(format!("{}: {e}", got.path.display()));
            return dialogs::buttons(ui, "OK", true).map_or(Outcome::Stay, |_| Outcome::Close);
        }
    };
    ui.heading(format!("From “{}”", l.film));
    let answer = app.project.answer_to(l.key);
    let state = match answer {
        Some(a) if a.taken => format!(". You took it {}", ago(a.time)),
        Some(a) => format!(". You asked: “{}”", a.text),
        None => String::new(),
    };
    ui.weak(format!("Sent {}{state}", ago(l.time)));
    if !l.text.trim().is_empty() {
        egui::Frame::NONE.fill(theme::SUNKEN).corner_radius(4).inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(l.text.trim());
        });
    }
    // The new shots, once they are there.
    let mut ready: Option<Arc<Project>> = None;
    let height = (ui.ctx().content_rect().height() - 360.0).max(120.0);
    egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
        ui.set_width(450.0);
        if l.takes.is_some() {
            ui.checkbox(&mut r.cut, RichText::new("The cut").strong());
            ui.indent("cut", |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                l.changes().into_iter().for_each(|c| _ = ui.add(egui::Label::new(c).wrap()));
                if !l.new.is_empty() {
                    ready = new_shots(ui, app, &l);
                }
                ui.weak(match l.new.is_empty() {
                    true => "The film of this scene gets a new version. Yours stays, and no drawing is changed.",
                    false => {
                        "The film of this scene gets a new version, and yours stays. New shots are added to those of \
                         the scene. Nothing that is drawn here is changed."
                    }
                });
            });
        }
        if !l.notes.is_empty() {
            ui.checkbox(&mut r.notes, RichText::new(count(l.notes.len(), "note")).strong());
            ui.indent("notes", |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for n in &l.notes {
                    let text = format!("“{}”, frame {}: {}", n.shot.name, n.frame + 1, n.title());
                    ui.add(egui::Label::new(text).wrap());
                }
            });
        }
    });
    if let Some(text) = &mut r.ask {
        ui.label("What do you want to know? They see it once you have saved the scene.");
        let field = egui::TextEdit::multiline(text).desired_rows(2).desired_width(f32::INFINITY);
        let e = ui.add(field.id_salt("ask"));
        if text.is_empty() && !e.has_focus() {
            e.request_focus();
        }
        return match dialogs::buttons(ui, "Ask", !text.trim().is_empty()) {
            Some(true) => {
                let text = text.trim().to_owned();
                Outcome::Do(Box::new(move |app| {
                    app.edit("Ask", |p, _| p.answer(l.key, false, text));
                    app.toast(format!("Save the scene, and “{}” sees your question", l.film));
                }))
            }
            Some(false) => {
                r.ask = None;
                Outcome::Stay
            }
            None => Outcome::Stay,
        };
    }
    let mut out = Outcome::Stay;
    let (cut, notes) = (r.cut && l.takes.is_some(), r.notes && !l.notes.is_empty());
    ui.add_space(4.0);
    dialogs::button_row(ui, |ui| {
        let text = if answer.is_some_and(|a| a.taken) { "Take it again" } else { "Take it" };
        let main = egui::Button::new(RichText::new(text).color(Color32::BLACK)).fill(theme::ACCENT);
        let waits = cut && !l.new.is_empty() && ready.is_none();
        if ui.add_enabled((cut || notes) && !waits, main).clicked() {
            let (l, new) = (l.clone(), ready.clone());
            out = Outcome::Do(Box::new(move |app| app.take_letter(&l, new.as_deref(), cut, notes)));
        }
        if ui.button("Ask something…").clicked() {
            r.ask = Some(String::new());
        }
        if ui.button("Later").clicked() {
            out = Outcome::Close;
        }
    });
    out
}

/// What the new shots look like that come with a letter. Returns them once they
/// are ready to be taken.
fn new_shots(ui: &mut Ui, app: &App, l: &Letter) -> Option<Arc<Project>> {
    let got = app.film.unpacked.as_ref().and_then(|u| u.got.as_ref());
    let new = match got {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(format!("Getting {} ready", count(l.new.len(), "new shot")));
            });
            return None;
        }
        Some(Err(e)) => {
            ui.colored_label(theme::DANGER, format!("The new shots cannot be read: {e}"));
            return None;
        }
        Some(Ok(new)) => new,
    };
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        for (name, len, picture) in &new.pictures {
            ui.vertical(|ui| {
                let [w, h] = picture.resolution();
                let size = vec2(PICTURE, PICTURE * h as f32 / w.max(1) as f32);
                ui.set_width(PICTURE);
                ui.add(egui::Image::new((picture.id(), size)).corner_radius(3));
                ui.add(egui::Label::new(RichText::new(format!("{name}, {len} frames")).small()).truncate());
            });
        }
    });
    ui.add_space(4.0);
    let p = &app.project;
    if new.size != (p.width, p.height) {
        let ((w, h), (to_w, to_h)) = (new.size, (p.width, p.height));
        ui.weak(format!("Drawn on {w} × {h}, and made to fit {to_w} × {to_h} here."));
    }
    if new.fps != p.fps {
        ui.weak(format!("Drawn for {} pictures a second. Here are {}, so their timing was adapted.", new.fps, p.fps));
    }
    Some(new.shots.clone())
}

/// What is known of a scene, for the inspector.
pub fn about(app: &mut App, ui: &mut Ui, l: &Arc<Linked>) {
    let talks = app.talks();
    let Some(t) = talks.with(l) else { return };
    if !t.new.is_empty() {
        ui.horizontal_wrapped(|ui| {
            let names: Vec<String> = t.new.iter().map(|w| format!("“{}”", w.name)).collect();
            ui.label(format!("New in the scene: {}", names.join(", ")));
            if ui.button("Add").on_hover_text("Where it is in the scene. The rest moves along").clicked() {
                app.add_new_parts(Some(l.id));
            }
        });
    }
    if t.is_news() {
        if !t.lines.is_empty() {
            ui.label("Not as in the scene:");
        }
        ui.spacing_mut().item_spacing.y = 3.0;
        for line in &t.lines {
            ui.add(egui::Label::new(RichText::new(line).small()).wrap());
        }
        for n in &t.draft.notes {
            let line = format!("A note on “{}”: {}", n.shot.name, n.title());
            ui.add(egui::Label::new(RichText::new(line).small()).wrap());
        }
    }
    if let Some((text, color)) = t.status() {
        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_told_in_words() {
        let now = anima_core::film::note::now();
        let of = |s: u64| ago(now - s);
        assert_eq!((of(3), of(70), of(7300)), ("just now".into(), "1 minute ago".into(), "2 hours ago".into()));
        assert_eq!((of(86_400 * 3 + 5), ago(now + 500)), ("3 days ago".into(), "just now".into()));
    }

    #[test]
    fn letters_are_found_and_read_once() {
        let dir = std::env::temp_dir().join(format!("anima-letters-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene = dir.join("SC010.anima");
        let letter = Draft::default().letter("Feature", "Hello".into());
        let path = letter.send(&Project::new("film", 8, 8, 24.0), &scene).unwrap();
        std::fs::write(dir.join("SC010 from Broken.animacut"), "{").unwrap();
        let got = collect(&scene, Vec::new());
        assert_eq!(got.iter().map(|g| g.letter.is_ok()).collect::<Vec<_>>(), [false, true]);
        let again = collect(&scene, got.clone());
        let same = |a: &Got, b: &Got| matches!((&a.letter, &b.letter), (Ok(a), Ok(b)) if Arc::ptr_eq(a, b));
        assert!(same(&got[1], &again[1]));
        // An old one that came back under another name says nothing any more.
        let old = Letter { time: letter.time - 9, key: 5, ..letter.clone() };
        std::fs::write(dir.join("SC010 from Feature (1).animacut"), serde_json::to_vec(&old).unwrap()).unwrap();
        std::fs::copy(&path, dir.join("SC010 from Feature (2).animacut")).unwrap();
        let got: Vec<u64> =
            collect(&scene, again.clone()).iter().filter_map(|g| Some(g.letter.as_ref().ok()?.key)).collect();
        assert_eq!(got, [letter.key]);
        for n in 1..3 {
            std::fs::remove_file(dir.join(format!("SC010 from Feature ({n}).animacut"))).unwrap();
        }
        std::fs::remove_file(path).unwrap();
        assert_eq!(collect(&scene, again).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

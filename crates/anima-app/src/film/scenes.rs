//! Scenes: other projects that the film is linked to.
//!
//! Whoever draws a scene saves it, and a moment later the film shows the new
//! version. The film never writes into the file of a scene.

use super::letters::Sent;
use crate::app::App;
use crate::dialogs::{self, After, Outcome};
use crate::prefs;
use anima_core::comp::Looks;
use anima_core::film::linked::{self, same_file};
use anima_core::film::{Linked, Source, Strip};
use anima_core::sound::Mix;
use anima_core::{Project, Shot};
use egui::Ui;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// How long to wait before looking at the files again.
const PAUSE: Duration = Duration::from_secs(2);

pub struct Watch {
    /// Somebody is looking at the files.
    busy: bool,
    next: Instant,
    /// What of [`linked::changes`] is in the film already.
    seen: u64,
    /// What is heard of each scene, to paint it.
    mixes: RefCell<HashMap<u64, Arc<Mix>>>,
    /// What this film has sent to its scenes, by their ids.
    pub sent: Sent,
}

impl Default for Watch {
    fn default() -> Self {
        Watch {
            busy: false,
            next: Instant::now(),
            seen: linked::changes(),
            mixes: RefCell::default(),
            sent: Sent::default(),
        }
    }
}

/// Where the copies are that the film works with.
pub fn copies() -> PathBuf {
    prefs::dir().join("scenes")
}

/// What to say when somebody has saved these.
fn news(names: &[String]) -> Option<String> {
    match names {
        [] => None,
        [one] => Some(format!("The film has the new version of “{one}”")),
        [a, b] => Some(format!("The film has the new versions of “{a}” and “{b}”")),
        all => Some(format!("The film has new versions of {} scenes", all.len())),
    }
}

/// Why a scene is not seen as it is, in a few words. For small places.
pub fn trouble(l: &Linked) -> Option<&'static str> {
    l.trouble()?;
    Some(if l.loaded().is_some() { "not up to date" } else { "not found" })
}

impl App {
    /// Looks every now and then whether a scene was saved again.
    pub fn watch_scenes(&mut self) {
        if self.film.watch.seen != linked::changes() && !self.film_in_hand() {
            self.scenes_changed();
        }
        let (w, now) = (&self.film.watch, Instant::now());
        if !w.busy && now < w.next {
            return self.files.ctx.request_repaint_after(w.next - now);
        }
        let scenes = self.project.scenes();
        let waiting = scenes.iter().any(|l| l.is_waiting());
        // While somebody draws, the film does not have to be the latest.
        if scenes.is_empty() || !(self.film.on || waiting) {
            return;
        }
        if waiting {
            // Each of them is shown as soon as it is there.
            self.files.ctx.request_repaint_after(Duration::from_millis(200));
        }
        if self.film.watch.busy {
            return;
        }
        self.film.watch.busy = true;
        let (project, own, sent) = (self.project.clone(), self.path.clone(), self.film.watch.sent.clone());
        let opened = self.files.opened;
        self.files.aside(move || {
            let (start, scenes) = (Instant::now(), project.scenes());
            let before: Vec<_> = scenes.iter().map(|l| l.loaded()).collect();
            project.refresh_scenes(own.as_deref());
            // Whether they were drawn on since they were sent is asked for all
            // the time, and takes long only the first time.
            project.shots.iter().filter(|s| s.home.is_some()).for_each(|s| _ = project.print(s));
            let other = |(l, old): (&&Arc<Linked>, Option<linked::Loaded>)| {
                let (old, new) = (old?, l.loaded()?);
                (!Arc::ptr_eq(&old.project, &new.project)).then(|| l.name.clone())
            };
            let names: Vec<String> = scenes.iter().zip(before).filter_map(other).collect();
            let sent = own.as_ref().map(|own| sent.look(&crate::files::stem(own), project.film_key, &scenes));
            // A slow disk is not asked all the time.
            let pause = PAUSE.max(start.elapsed() * 5).min(PAUSE * 30);
            Box::new(move |app| {
                if app.files.opened != opened {
                    return;
                }
                (app.film.watch.busy, app.film.watch.next) = (false, Instant::now() + pause);
                if let Some(text) = news(&names) {
                    app.toast(text);
                }
                if let Some(sent) = sent.filter(|_| app.path == own) {
                    app.hear_from_scenes(sent);
                }
            })
        });
    }

    /// Something in the film is being dragged or heard, and must not move.
    fn film_in_hand(&self) -> bool {
        self.film.view.live.is_some() || self.film.play.is_some() || self.film.recording()
    }

    /// Shows what is new in the scenes.
    fn scenes_changed(&mut self) {
        self.film.watch.seen = linked::changes();
        self.film.watch.mixes.borrow_mut().clear();
        self.film.monitor.forget();
        self.film.stills.forget();
        if let Some(s) = &mut self.film.source {
            s.of = Weak::new();
        }
        let taken = self.follow_scenes();
        self.film_changed();
        self.say_what_was_taken(&taken);
        self.prepare_film();
    }

    /// Clips that stand for whole scenes get as long as those are now. Nobody
    /// did that here, so it is no step to undo, and nothing that has to be
    /// saved. Returns our own shots whose clips show a scene from now on, because
    /// that has them now.
    pub fn follow_scenes(&mut self) -> Vec<Arc<Shot>> {
        if self.project.cuts.is_empty() || self.project.scenes().is_empty() {
            return Vec::new();
        }
        let shown = |p: &Project| -> HashSet<u64> {
            let of = |s: &Arc<Strip>| if let Source::Shot(id) = s.source { Some(id) } else { None };
            p.cuts.iter().flat_map(|c| c.strips()).filter_map(|(_, s)| of(s)).collect()
        };
        let (clean, mut p) = (!self.dirty(), (*self.project).clone());
        if !p.follow_shots() {
            return Vec::new();
        }
        let (before, now) = (shown(&self.project), shown(&p));
        let taken = p.shots.iter().filter(|s| before.contains(&s.id) && !now.contains(&s.id)).cloned().collect();
        self.project = Arc::new(p);
        if clean {
            self.saved = self.project.clone();
        }
        taken
    }

    fn say_what_was_taken(&mut self, taken: &[Arc<Shot>]) {
        let name = |s: &Shot| self.project.home_of(s).map_or(String::new(), |l| l.name.clone());
        let what = match taken {
            [] => return,
            [one] => format!("“{}” is a shot of “{}” now", one.name, name(one)),
            all => format!("{} of your new shots are in their scenes now", all.len()),
        };
        let late = taken.iter().find(|s| self.was_drawn_on_since(s)).map(|s| (&s.name, name(s)));
        let late = late.map(|(shot, scene)| {
            format!("You have drawn on “{shot}” after it was sent. That is only in your own copy, not in “{scene}”")
        });
        self.toast(what);
        late.into_iter().for_each(|l| self.toast(l));
    }

    /// What is heard of a scene, once it was read.
    pub fn scene_mix(&self, s: &Source) -> Option<Arc<Mix>> {
        let (l, name) = (s.scene()?, super::stills::name(s));
        if let Some(m) = self.film.watch.mixes.borrow().get(&name) {
            return Some(m.clone());
        }
        let now = l.loaded()?;
        let mix = Arc::new(match s {
            Source::Part(_) => Mix::film(&self.project, &super::alone(&self.project, s, Looks::All)),
            _ => Mix::film(&now.project, &now.cut),
        });
        self.film.watch.mixes.borrow_mut().insert(name, mix.clone());
        Some(mix)
    }

    /// Whether a file is this project itself.
    pub fn is_own_file(&self, path: &Path) -> bool {
        self.path.as_ref().is_some_and(|own| same_file(own, path))
    }

    /// Scenes that are in the bin but not in the film.
    pub fn missing_scenes(&self) -> Vec<Source> {
        let cut = self.cut();
        // Also if it was broken up, and nothing is left of it on purpose.
        let shown = |l: &Linked| cut.strips().any(|(_, o)| o.source.scene().is_some_and(|s| s.id == l.id));
        let used = |s: &Source| s.scene().is_some_and(|l| shown(l) || cut.apart(l.id).is_some());
        self.scenes_by_name().into_iter().filter(|s| !used(s)).collect()
    }

    pub fn scenes_by_name(&self) -> Vec<Source> {
        let mut all: Vec<&Arc<Linked>> = self.project.scenes();
        all.sort_by_cached_key(|l| anima_core::export::natural_key(&l.name));
        all.into_iter().cloned().map(Source::Linked).collect()
    }

    /// The looks that a source is seen with in the film.
    pub fn looks_of(&self, s: &Source) -> Looks {
        let cut = self.cut();
        cut.looks_for(s).max(cut.looks)
    }

    /// Whether anything can have a look here. What scenes have is up to them.
    pub fn has_looks(&self) -> bool {
        let p = &self.project;
        p.look_of_film().is_some() || p.shots.iter().any(|s| p.look_of(s).is_some()) || !p.scenes().is_empty()
    }

    /// Something in the film is not shown with all looks it has.
    pub fn leaves_out_looks(&self) -> bool {
        let cut = self.cut();
        let less = |s: &Strip| s.can_be_whole() && s.looks.max(cut.looks) != Looks::All;
        let some = cut.active(true).flat_map(|t| &t.strips).any(|s| s.on && less(s));
        some && self.has_looks()
    }

    /// What everything in the film is shown with, shots and scenes.
    pub fn set_film_looks(&mut self, looks: Looks) {
        self.edit_cut("Final look", 0, |_, c| c.looks = looks);
        self.toast(match looks {
            Looks::All => "The film is shown with its final look",
            Looks::Shot => "The film is shown with the looks of the shots only, also when you export",
            Looks::None => "The film is shown without its final look, also when you export",
        });
    }

    /// A new clip of all there is of a source. A shot that its scene has taken
    /// is shown as it is there.
    pub fn clip_of(&self, s: &Source) -> Strip {
        let shot = if let Source::Shot(id) = s { self.project.shot_by_id(*id) } else { None };
        let given = shot.and_then(|s| self.project.given_source(s));
        let s = given.as_ref().unwrap_or(s);
        Strip { looks: self.cut().looks_for(s), ..Strip::all_of(&self.project, s) }
    }

    pub fn add_missing_scenes(&mut self) {
        let strips = self.missing_scenes().iter().map(|s| self.clip_of(s)).collect();
        self.append(strips);
    }

    /// Says so if a scene was made for another kind of film.
    pub fn compare_scenes(&mut self, list: &[Source]) {
        let p = &self.project;
        let other = list.iter().find_map(|s| match s {
            Source::Linked(l) => Some((l.name.clone(), l.extent()))
                .filter(|(_, e)| e.fps != p.fps || e.size.0 * p.height != p.width * e.size.1),
            _ => None,
        });
        if let Some((name, e)) = other {
            let (w, h) = e.size;
            let theirs = format!("“{name}” is {w} × {h} with {} frames per second", e.fps);
            self.toast(format!("{theirs}, the film {} × {} with {}", p.width, p.height, p.fps));
        }
    }
}

/// The looks that something comes with. Those that are left out by `most`
/// already cannot be chosen.
pub fn choose_looks(ui: &mut Ui, id: &str, now: Looks, most: Looks) -> Option<Looks> {
    let name = |l: Looks| match l {
        Looks::All => "All",
        Looks::Shot => "Only of the shots",
        Looks::None => "None",
    };
    let tip = |l: Looks| match l {
        Looks::All => "Shots with their own looks, and the look for the whole film on top",
        Looks::Shot => "Shots keep their own looks. The look for the whole film, like a grade or grain, is left out",
        Looks::None => "Only what is drawn, the way the camera sees it. The fastest to play",
    };
    let mut new = None;
    let combo = egui::ComboBox::from_id_salt(id).selected_text(name(now.max(most))).width(150.0);
    combo.show_ui(ui, |ui| {
        for l in [Looks::All, Looks::Shot, Looks::None] {
            let button = egui::Button::selectable(l == now.max(most), name(l));
            let r = ui.add_enabled(l >= most, button).on_hover_text(tip(l));
            if r.on_disabled_hover_text("Left out for the whole film").clicked() && l != now {
                new = Some(l);
            }
        }
    });
    new
}

/// For the menus: to work on the scene itself.
pub fn open_item(app: &mut App, ui: &mut Ui, s: &Source) {
    let Some(l) = s.scene() else { return };
    let r = ui.button("Open the scene itself…").on_hover_text(l.path.display().to_string());
    if r.clicked() {
        app.dialog = Some(dialogs::Dialog::OpenScene(l.path.clone()));
        ui.close();
    }
}

pub fn open_dialog(ui: &mut Ui, path: &Path) -> Outcome {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    ui.heading(format!("Open “{name}” itself?"));
    ui.label("This opens the project of the scene in place of the film.");
    ui.label("What you save there is the scene from then on, for everybody. Make sure that nobody else has it open.");
    match dialogs::buttons(ui, "Open the scene", true) {
        Some(true) => {
            let path = path.to_owned();
            Outcome::Do(Box::new(move |app| app.ask_then(After::Open(vec![path]))))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_is_short() {
        let of = |n: usize| news(&(0..n).map(|i| format!("SC0{i}")).collect::<Vec<_>>());
        assert_eq!((of(0), of(1).unwrap().contains("“SC00”")), (None, true));
        assert!(of(2).unwrap().contains("“SC01”") && of(30).unwrap().contains("30 scenes"));
    }
}

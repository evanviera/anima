//! Tests that do what somebody in front of the screen does. All of the program
//! runs, only without a window.

use super::*;
use crate::commands::{Cmd, TABLE};
use crate::dialogs::{After, Dialog};
use anima_core::film::{letter::Letter, Linked, Note, Title};
use anima_core::sound::Clip;
use anima_core::{file, Instance, Layer, Shot};
use egui::{pos2, vec2, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};
use std::path::PathBuf;
use std::time::Duration;

const LEFT: PointerButton = PointerButton::Primary;

struct Trial {
    app: App,
    ctx: egui::Context,
    frame: eframe::Frame,
    time: f64,
    keys: Modifiers,
    /// All that is written on the screen, and where.
    texts: Vec<(String, Rect)>,
}

fn texts_in(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.visual_bounding_rect())),
        egui::Shape::Vec(list) => list.iter().for_each(|s| texts_in(s, out)),
        _ => {}
    }
}

impl Trial {
    fn new(project: Project) -> Trial {
        let ctx = egui::Context::default();
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), Vec::new());
        app.prefs = Default::default();
        app.prefs.updates.on = false;
        app.project = Arc::new(project);
        app.saved = app.project.clone();
        app.dialog = None;
        app.go(crate::app::Mode::Edit);
        let (frame, keys) = (eframe::Frame::_new_kittest(), Modifiers::NONE);
        let mut t = Trial { app, ctx, frame, time: 1.0, keys, texts: Vec::new() };
        (0..4).for_each(|_| t.wait());
        t
    }

    fn step(&mut self, events: Vec<Event>) {
        self.time += 1.0 / 60.0;
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
            time: Some(self.time),
            focused: true,
            events: [vec![Event::ModifiersChanged(self.keys)], events].concat(),
            ..Default::default()
        };
        // Dialogs of the system would wait for somebody.
        self.app.files.no_picking();
        let (app, frame) = (&mut self.app, &mut self.frame);
        eframe::App::raw_input_hook(app, &self.ctx, &mut raw);
        let out = self.ctx.run_ui(raw, |ui| {
            let ctx = ui.ctx().clone();
            eframe::App::logic(app, &ctx, frame);
            eframe::App::ui(app, ui, frame);
        });
        self.texts.clear();
        out.shapes.iter().for_each(|s| texts_in(&s.shape, &mut self.texts));
        out.drop_without_applying_deltas();
    }

    fn wait(&mut self) {
        self.step(Vec::new());
    }

    /// Until something that goes on in the background is done.
    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..500 {
            self.wait();
            if done(&self.app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{what} takes too long");
    }

    fn to(&mut self, p: Pos2) {
        self.step(vec![Event::PointerMoved(p)]);
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        self.step(vec![Event::PointerButton { pos, button, pressed, modifiers: self.keys }]);
    }

    fn key(&mut self, key: Key) {
        let modifiers = self.keys;
        self.step(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        self.step(vec![Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }]);
    }

    fn run(&mut self, d: Do) {
        let ctx = self.ctx.clone();
        self.app.run(Cmd::Film(d), &ctx);
        self.wait();
    }

    /// What is written to the right of a label in the settings.
    fn beside(&self, label: &str) -> (String, Pos2) {
        let settings = self.texts.iter().filter(|t| t.1.left() > 1200.0);
        let at = settings.clone().find(|t| t.0 == label).unwrap_or_else(|| panic!("no {label}")).1;
        let row = settings.filter(|t| t.1.left() > at.right() && t.1.y_range().contains(at.center().y));
        let (text, r) = row.min_by(|a, b| a.1.left().total_cmp(&b.1.left())).expect("something is beside it");
        (text.clone(), r.center())
    }

    fn write(&mut self, text: &str) {
        text.chars().for_each(|c| self.step(vec![Event::Text(c.into())]));
    }

    /// Where a frame of a track is on the screen.
    fn at(&self, at: Place, frame: f32) -> Pos2 {
        let v = &self.app.film.view;
        let row = timeline::rows(&self.app, v.body).into_iter().find(|r| r.at == at).expect("its track is there");
        pos2(v.body.left() - v.scroll.x + frame * v.cell, row.top + row.height * 0.25)
    }

    fn says(&self) -> Vec<String> {
        self.app.said()
    }

    fn starts(&self) -> Vec<u32> {
        self.app.cut().video[0].strips.iter().map(|s| s.start).collect()
    }

    /// Everything on the tracks is in order, and nothing is selected that is
    /// gone.
    fn check(&self, after: &str) {
        let cut = self.app.cut();
        for (_, t) in cut.tracks() {
            assert!(t.strips.iter().all(|s| s.len > 0), "{after}");
            assert!(t.strips.windows(2).all(|w| w[0].end() <= w[1].start), "{after}: clips lie over each other");
        }
        assert!(self.app.film.selected.iter().all(|id| cut.strip(*id).is_some()), "{after}");
    }
}

fn shots(n: usize, len: u32) -> Project {
    let mut p = Project::new("film", 320, 180, 24.0);
    let shot = |i: usize| {
        let mut s = Shot::new(format!("Shot {}", i + 1));
        s.layers = vec![Arc::new(Layer::with_instances("a", 0, vec![Instance::blank(len)]))];
        Arc::new(s)
    };
    p.shots = (0..n).map(shot).collect();
    p.film_mut();
    p
}

fn wav(seconds: f64) -> Vec<u8> {
    let n = (seconds * 48_000.0) as u32;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + n * 2).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(48_000u32.to_le_bytes());
    wav.extend((48_000u32 * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((n * 2).to_le_bytes());
    wav.extend((0..n).flat_map(|i| (((i % 200) as i16 - 100) * 100).to_le_bytes()));
    wav
}

/// A folder that is gone after the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("anima-trial-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A film of some scenes, each a clip of three shots of a second with a voice.
fn scenes(dir: &Folder, n: usize) -> Project {
    let mut film = Project::new("Feature", 320, 180, 24.0);
    film.shots.truncate(1);
    film.film_mut().video[0].strips.clear();
    for i in 0..n {
        let mut p = shots(3, 24);
        let voice = p.add_media(Source::Sound(Arc::new(Clip::new("voice.wav", wav(2.0)))));
        p.film_mut().audio[0].strips.push(Arc::new(Strip::new(voice, 0, 48)));
        let path = dir.0.join(format!("SC{i:02}.anima"));
        file::save(&p, &path).unwrap();
        let source = film.add_media(Source::Linked(Arc::new(Linked::open(&path).unwrap())));
        let strip = Strip { start: i as u32 * 72, ..Strip::all_of(&film, &source) };
        film.film_mut().video[0].strips.push(Arc::new(strip));
    }
    film
}

#[test]
fn a_clip_can_go_to_a_new_track_and_back() {
    let mut p = shots(3, 48);
    let sound = p.add_media(Source::Sound(Arc::new(Clip::new("a.wav", wav(1.0)))));
    p.film_mut().audio[0].strips.push(Arc::new(Strip::new(sound, 0, 24)));
    let mut t = Trial::new(p);
    for (at, up) in [(Place::video(0), -1.0), (Place::audio(0), 1.0)] {
        let tracks = |t: &Trial| t.app.cut().tracks().count();
        let (from, few) = (t.at(at, 10.0), tracks(&t));
        t.to(from);
        t.button(from, LEFT, true);
        let away = from + vec2(0.0, 200.0 * up);
        (0..=40).for_each(|i| t.to(from + (away - from) * (i as f32 / 40.0)));
        assert_eq!(tracks(&t), few + 1);
        // The new track may have moved the others.
        let back = t.at(at, 10.0);
        (0..=40).for_each(|i| t.to(away + (back - away) * (i as f32 / 40.0)));
        assert_eq!(tracks(&t), few);
        t.button(back, LEFT, false);
    }
    assert_eq!(t.starts(), [0, 48, 96]);
}

#[test]
fn a_command_ends_a_drag() {
    let mut t = Trial::new(shots(3, 48));
    let from = t.at(Place::video(0), 110.0);
    let ctx = t.ctx.clone();
    let name = t.app.cut().name.clone();
    for cmd in [Cmd::Undo, Cmd::Film(Do::Version)] {
        t.to(from);
        t.button(from, LEFT, true);
        t.to(from + vec2(100.0, 0.0));
        let dragged = t.starts();
        assert_ne!(dragged, [0, 48, 96]);
        t.app.run(cmd, &ctx);
        let after = t.starts();
        assert_eq!(after, if cmd == Cmd::Undo { vec![0, 48, 96] } else { dragged });
        t.to(from + vec2(300.0, 0.0));
        t.button(from + vec2(300.0, 0.0), LEFT, false);
        assert_eq!(t.starts(), after, "it does not go on");
    }
    let ids: Vec<u64> = t.app.project.cuts.iter().map(|c| c.id).collect();
    assert!(ids.len() == 2 && ids[0] != ids[1] && t.app.cut().name != name);
}

#[test]
fn a_drag_ends_when_the_panels_are_hidden() {
    let mut t = Trial::new(shots(3, 48));
    let from = t.at(Place::video(0), 110.0);
    t.to(from);
    t.button(from, LEFT, true);
    t.to(from + vec2(200.0, 0.0));
    let dragged = t.starts();
    assert_ne!(dragged, [0, 48, 96]);
    t.key(Key::Tab);
    assert!(t.app.hide_panels && t.app.film.view.live.is_none());
    t.button(from, LEFT, false);
    t.to(from + vec2(350.0, 0.0));
    t.key(Key::Tab);
    t.to(from + vec2(360.0, 0.0));
    assert_eq!(t.starts(), dragged);
}

#[test]
fn nothing_changes_what_is_locked() {
    let mut t = Trial::new(shots(3, 48));
    let id = t.app.cut().video[0].strips[1].id;
    t.app.edit_strip("Trimmed", 0, id, |s| (s.dissolve, s.whole) = (12, false));
    t.app.edit_cut("Lock", 0, |_, c| c.video[0].locked = true);
    let before = t.app.cut();
    let ways = [Do::Enable, Do::Louder, Do::Quieter, Do::Dissolve, Do::Whole, Do::Link, Do::ResetZoom];
    for d in ways.into_iter().chain([Do::Reverse, Do::Freeze, Do::Split, Do::Delete, Do::RippleDelete, Do::Right]) {
        (t.app.film.selected, t.app.film.frame) = (vec![id], 60);
        t.run(d);
        assert_eq!(*t.app.cut(), *before, "{d:?}");
    }
    // Nor does it say that it did.
    t.app.go_to(10);
    let of = |i: usize| Strip::all_of(&t.app.project, &Source::Shot(t.app.project.shots[i].id));
    let list = vec![of(0), of(1)];
    t.app.append(list);
    assert_eq!((t.app.film.frame, t.says().last().unwrap().as_str()), (10, "Track V1 is locked"));
}

#[test]
fn a_sound_on_a_locked_track_stays_as_it_is() {
    let mut p = shots(1, 48);
    let sound = p.add_media(Source::Sound(Arc::new(Clip::new("a.wav", wav(1.0)))));
    let cut = p.film_mut();
    cut.audio[0].strips.push(Arc::new(Strip { link: Some(5), ..Strip::new(sound, 0, 24) }));
    cut.audio[0].locked = true;
    Arc::make_mut(&mut cut.video[0].strips[0]).link = Some(5);
    let mut t = Trial::new(p);
    let (picture, sound) = (t.app.cut().video[0].strips[0].id, t.app.cut().audio[0].strips[0].clone());
    t.app.select_strip(picture, false);
    assert_eq!(t.app.film.selected.len(), 2);
    t.run(Do::Louder);
    let cut = t.app.cut();
    assert!(cut.strip(picture).unwrap().volume.at(0) > 1.0 && cut.audio[0].strips[0] == sound);
}

#[test]
fn what_was_deleted_cannot_come_back_from_the_clipboard() {
    let mut t = Trial::new(shots(3, 48));
    let ctx = t.ctx.clone();
    let gone = t.app.project.shots[1].id;
    t.app.film.selected = vec![t.app.cut().video[0].strips[1].id];
    t.app.film.bin.picked = vec![Source::Shot(gone)];
    t.app.run(Cmd::Copy, &ctx);
    t.app.edit("Delete shot", |p, _| {
        p.shots.remove(1);
        p.cuts.iter_mut().for_each(|c| Arc::make_mut(c).forget_shot(gone));
    });
    t.app.go_to(130);
    let before = t.app.cut();
    t.app.run(Cmd::Paste, &ctx);
    assert_eq!((t.app.film.frame, t.app.cut()), (130, before));
    assert!(t.app.film.bin.picked.is_empty());
}

#[test]
fn playback_can_be_told_to_go_round_on_the_way() {
    let mut t = Trial::new(shots(2, 24));
    t.app.prefs.film.looped = true;
    t.run(Do::Play);
    // It is a bit into the second round.
    (0..130).for_each(|_| t.wait());
    assert!(t.app.film.play.is_some() && t.app.film.frame < 10);
    t.run(Do::Loop);
    assert!(t.app.film.play.is_some() && t.app.film.frame < 10, "it goes on from where it is");
    (0..130).for_each(|_| t.wait());
    assert_eq!((t.app.film.play.is_some(), t.app.film.frame), (false, 47));
}

#[test]
fn only_the_left_button_moves_titles() {
    let mut t = Trial::new(shots(2, 48));
    t.app.add_title(Title { text: "Title".into(), ..Default::default() });
    (0..3).for_each(|_| t.wait());
    let id = t.app.film.selected[0];
    let place = |t: &Trial| match &t.app.cut().strip(id).unwrap().source {
        Source::Title(t) => (t.x, t.y),
        _ => unreachable!(),
    };
    let drag = |t: &mut Trial, from: Pos2, b: PointerButton| {
        t.to(from);
        t.button(from, b, true);
        (1..8).for_each(|i| t.to(from + i as f32 * vec2(9.0, 5.0)));
        t.button(from + vec2(63.0, 35.0), b, false);
    };
    let middle = pos2(800.0, (60.0 + t.app.film.view.body.top() - 80.0) / 2.0);
    let first = place(&t);
    drag(&mut t, middle, LEFT);
    let second = place(&t);
    assert_ne!(first, second);
    drag(&mut t, middle - vec2(0.0, 120.0), PointerButton::Middle);
    assert_eq!(second, place(&t));
}

#[test]
fn what_is_imported_during_a_drag_stays() {
    let dir = Folder::new("import");
    let path = dir.0.join("late.wav");
    std::fs::write(&path, wav(1.0)).unwrap();
    let mut t = Trial::new(shots(3, 48));
    let from = t.at(Place::video(0), 110.0);
    t.to(from);
    t.button(from, LEFT, true);
    t.to(from + vec2(40.0, 0.0));
    t.app.import_media(vec![path], Some((None, 0)));
    for i in 0..20 {
        t.to(from + vec2(41.0 + i as f32, 0.0));
        std::thread::sleep(Duration::from_millis(5));
    }
    t.button(from + vec2(60.0, 0.0), LEFT, false);
    t.until("The import", |a| !a.cut().audio[0].strips.is_empty());
    assert_ne!(t.starts(), [0, 48, 96], "the drag counts as well");
}

#[test]
fn imports_do_not_get_into_another_project() {
    let dir = Folder::new("other");
    let path = dir.0.join("late.wav");
    std::fs::write(&path, wav(1.0)).unwrap();
    let mut t = Trial::new(shots(1, 48));
    t.app.import_media(vec![path], Some((None, 0)));
    t.app.show_project(shots(2, 24), None);
    t.until("The import", |a| a.said().iter().any(|s| s.contains("another project")));
    assert!(t.app.project.clips().is_empty() && !t.app.dirty());
}

#[test]
fn work_during_opening_is_not_thrown_away() {
    let dir = Folder::new("open");
    let path = dir.0.join("next.anima");
    file::save(&Project { name: "next".into(), ..shots(5, 24) }, &path).unwrap();
    let mut t = Trial::new(shots(2, 48));
    t.app.ask_then(After::Open(vec![path.clone()]));
    let id = t.app.cut().video[0].strips[0].id;
    t.app.edit_strip("Work", 0, id, |s| s.tag = 3);
    t.until("Opening", |a| a.dialog.is_some());
    assert!(matches!(&t.app.dialog, Some(Dialog::Unsaved(After::Open(p))) if *p == [path.clone()]));
    assert_eq!(t.app.cut().video[0].strips[0].tag, 3);
    // Without anything to lose it is simply opened.
    t.app.dialog = None;
    t.app.saved = t.app.project.clone();
    t.app.ask_then(After::Open(vec![path]));
    t.until("Opening", |a| a.project.shots.len() == 5);
}

#[test]
fn a_note_is_kept_when_another_project_is_opened() {
    let mut t = Trial::new(shots(2, 48));
    t.run(Do::Note);
    t.step(vec![Event::Text("Slower!".into())]);
    assert!(t.app.film.is_in_the_middle() && t.app.project.notes.is_empty());
    t.app.ask_then(After::Open(Vec::new()));
    assert!(matches!(t.app.dialog, Some(Dialog::Unsaved(_))));
    assert_eq!(t.app.project.notes[0].text, "Slower!");
}

#[test]
fn notes_about_what_was_cut_out_can_still_be_found() {
    let mut t = Trial::new(shots(2, 48));
    let pin = t.app.cut().pin(&t.app.project, 60).unwrap();
    t.app.edit("Note", |p, _| p.notes.push(Arc::new(Note { text: "Slower!".into(), ..Note::new(pin) })));
    assert_eq!((t.app.talks().flags.len(), t.app.talks().away.len()), (1, 0));
    t.app.film.selected = vec![t.app.cut().video[0].strips[1].id];
    t.run(Do::Delete);
    assert_eq!((t.app.talks().flags.len(), t.app.talks().away.len()), (0, 1));
}

#[test]
fn the_final_look_can_be_turned_off_for_everything() {
    let dir = Folder::new("looks");
    let mut t = Trial::new(scenes(&dir, 2));
    let looks = |t: &Trial| (t.app.cut().looks, t.app.leaves_out_looks());
    assert!(t.app.can(Cmd::Film(Do::Looks)) && looks(&t) == (Looks::All, false));
    t.run(Do::Looks);
    assert_eq!(looks(&t), (Looks::None, true));
    t.run(Do::Looks);
    assert_eq!(looks(&t), (Looks::All, false));
    // The same for a film without scenes, as soon as there is a look.
    let mut t = Trial::new(shots(2, 24));
    assert!(!t.app.can(Cmd::Film(Do::Looks)) && !t.app.leaves_out_looks(), "there is no look");
    t.app.edit("Look", |p, _| {
        let look = Arc::new(anima_core::comp::Look::new("Grade"));
        p.film_look = Some(look.id);
        p.looks.push(look);
    });
    assert!(t.app.can(Cmd::Film(Do::Looks)) && looks(&t) == (Looks::All, false));
    t.run(Do::Looks);
    let source = t.app.cut().video[0].strips[0].source.clone();
    assert_eq!((looks(&t), t.app.looks_of(&source)), ((Looks::None, true), Looks::None));
    t.run(Do::Looks);
    assert_eq!((looks(&t), t.app.looks_of(&source)), ((Looks::All, false), Looks::All));
}

#[test]
fn what_was_sent_can_be_taken_back() {
    let dir = Folder::new("back");
    let mut film = scenes(&dir, 2);
    film.film_key = 7;
    let mut t = Trial::new(film);
    t.app.path = Some(dir.0.join("Feature.anima"));
    let scene = dir.0.join("SC00.anima");
    let status = |t: &Trial| t.app.talks().list.iter().map(|t| t.is_unsent()).collect::<Vec<_>>();
    let send = |t: &mut Trial, there: usize| {
        t.run(Do::Tell);
        let Some(Dialog::Tell(s)) = t.app.dialog.take() else { panic!("it asks before it sends: {:?}", t.says()) };
        t.app.send_letters(s);
        t.until("sending", |_| Letter::files(&scene).len() == there);
        t.until("hearing of it", |app| !app.talks().list[0].is_unsent());
    };
    // One of its shots is taken out.
    let first = t.app.cut().video[0].strips[0].id;
    t.app.film.selected = vec![first];
    t.run(Do::BreakUp);
    let one = t.app.cut().video[0].strips[1].id;
    t.app.film.selected = vec![one];
    t.run(Do::Delete);
    assert_eq!(status(&t), [true, false], "{:?}", t.says());
    send(&mut t, 1);
    assert_eq!((status(&t), Letter::files(&scene).len()), (vec![false, false], 1));
    // And put back: then the scene should not follow what was sent.
    t.app.run(Cmd::Undo, &t.ctx.clone());
    t.wait();
    assert_eq!(status(&t), [true, false]);
    send(&mut t, 0);
    assert_eq!(status(&t), [false, false]);
}

#[test]
fn a_shot_that_is_drawn_in_the_film_gets_into_its_scene() {
    let dir = Folder::new("new-shot");
    let mut film = scenes(&dir, 2);
    film.film_key = 7;
    let mut t = Trial::new(film);
    t.app.path = Some(dir.0.join("Feature.anima"));
    let path = dir.0.join("SC00.anima");
    // In the middle of a scene that is one clip: after the shot that is there.
    t.app.go_to(30);
    t.run(Do::NewShot);
    assert_eq!(t.starts(), [0, 24, 48, 72, 96], "{:?}", t.says());
    let i = t.app.project.shots.iter().position(|s| s.home.is_some()).unwrap();
    let own = t.app.project.shots[i].clone();
    assert_eq!(t.app.project.home_of(&own).unwrap().name, "SC00");
    assert!(t.says().iter().any(|s| s.contains("new shot for “SC00”")), "{:?}", t.says());
    let draw = |t: &mut Trial, color: u8| {
        t.app.edit("Draw", |p, _| {
            let r = anima_core::IRect::new(20, 20, 120, 90);
            let image = anima_core::Image::from_pixels(r, &vec![[color, 60, 9, 255]; r.area()]);
            let lines = Layer::with_instances("Lines", 0, vec![anima_core::Instance::new(Arc::new(image), 24)]);
            p.shot_mut(i).layers = vec![Arc::new(lines)];
        });
        t.wait();
    };
    draw(&mut t, 200);
    let sent = |app: &App| !app.talks().list[0].is_unsent();
    assert!(!sent(&t.app));
    t.run(Do::Tell);
    let Some(Dialog::Tell(s)) = t.app.dialog.take() else { panic!("it asks before it sends: {:?}", t.says()) };
    t.app.send_letters(s);
    t.until("sending", sent);
    // What is drawn later has to be sent again.
    draw(&mut t, 90);
    assert!(!sent(&t.app));

    // Whoever works on the scene opens it, and looks at what there is.
    let mut s = Trial::new(file::load(&path).unwrap());
    s.app.path = Some(path.clone());
    s.until("finding the letter", |app| app.letter_news().is_some());
    assert_eq!(s.app.letter_news().unwrap(), "“Feature” has 1 new shot for this scene");
    s.app.show_letters();
    let new = |app: &App| Some(app.film.unpacked.as_ref()?.got.as_ref()?.as_ref().ok()?.shots.clone());
    s.until("getting the shot", |app| new(app).is_some());
    let new = new(&s.app);
    let letter = Letter::read(&Letter::files(&path)[0]).unwrap();
    s.app.dialog = None;
    s.app.take_letter(&letter, new.as_deref(), true, true);
    s.wait();
    assert!(s.app.dialog.is_none() && s.app.film.unpacked.is_none(), "{:?}", s.says());
    let keys: Vec<bool> = s.app.project.shots.iter().map(|s| s.key == own.key).collect();
    assert_eq!((keys, s.starts()), (vec![false, false, true, false], vec![0, 24, 48, 72]));
    file::save(&s.app.project, &path).unwrap();

    // From then on the film shows that.
    let theirs = |app: &App| {
        let of = |s: &Arc<Strip>| matches!(&s.source, Source::Part(p) if p.which.key == own.key);
        app.cut().video[0].strips.iter().position(of)
    };
    t.until("following", |app| theirs(app) == Some(2));
    let says = t.says();
    assert!(says.iter().any(|s| s.contains("is a shot of “SC00” now")), "{says:?}");
    assert!(says.iter().any(|s| s.contains("only in your own copy")), "{says:?}");
    assert_eq!((t.starts(), t.app.missing_shots().contains(&own.id)), (vec![0, 24, 48, 72, 96], false));
    assert!(sent(&t.app) && !t.app.talks().list[0].is_news());
    // Also if one goes back to a time when it was not.
    t.app.run(Cmd::Undo, &t.ctx.clone());
    t.wait();
    assert_eq!(theirs(&t.app), Some(2));
    // And its own copy leads there.
    let clip = t.app.clip_of(&Source::Shot(own.id));
    assert!(matches!(&clip.source, Source::Part(p) if p.which.key == own.key));
}

#[test]
fn new_shots_belong_to_what_is_next_to_them() {
    let dir = Folder::new("belongs");
    let mut film = scenes(&dir, 2);
    // Two shots of the film itself at the end.
    film.shots = shots(2, 24).shots;
    let more: Vec<_> = film.shots.iter().zip([144, 168]).map(|(s, at)| Arc::new(Strip::of_shot(s, at))).collect();
    film.film_mut().video[0].strips.extend(more);
    let mut t = Trial::new(film);
    let home = |t: &mut Trial, at: u32| {
        t.app.film.gap = None;
        t.app.go_to(at);
        t.run(Do::NewShot);
        let id = t.app.film.selected[0];
        let Source::Shot(shot) = t.app.cut().strip(id).unwrap().source else { panic!("it is a shot") };
        let p = &t.app.project;
        let name = p.home_of(p.shot_by_id(shot).unwrap()).map(|l| l.name.clone());
        (t.app.cut().strip(id).unwrap().start, name, shot)
    };
    // At the end of the second scene that stays one clip.
    let (at, name, shot) = home(&mut t, 140);
    assert_eq!((at, name.as_deref(), t.starts().len()), (144, Some("SC01"), 5));
    let (at, name, _) = home(&mut t, 200);
    assert_eq!((at, name), (216, None), "after a shot of the film");
    // Anybody can say something else.
    let scenes = t.app.project.scenes().into_iter().cloned().collect::<Vec<_>>();
    t.app.set_home(&[shot], Some(&scenes[0]));
    t.wait();
    let belongs = |t: &Trial| t.app.project.shot_by_id(shot).unwrap().home;
    assert_eq!(belongs(&t), Some(scenes[0].id));
    t.app.set_home(&[shot], None);
    assert_eq!((belongs(&t), t.app.talks().list.iter().any(|t| t.is_news())), (None, false));
}

#[test]
fn a_film_is_not_saved_over_its_scenes() {
    let dir = Folder::new("over");
    let mut t = Trial::new(scenes(&dir, 1));
    let scene = dir.0.join("SC00.anima");
    let before = std::fs::read(&scene).unwrap();
    t.app.save_to(scene.clone(), None);
    (0..20).for_each(|_| t.wait());
    assert!(t.app.path.is_none() && std::fs::read(&scene).unwrap() == before);
    assert!(t.says().iter().any(|s| s.contains("is a scene of this film")), "{:?}", t.says());
    t.app.dialog = None;
    let film = dir.0.join("Feature.anima");
    t.app.save_to(film.clone(), None);
    t.until("saving", |app| app.path.as_ref() == Some(&film));
}

/// Two shots, and two sound tracks with a clip each.
fn with_sounds() -> Project {
    let mut p = shots(2, 24);
    let c = p.film_mut();
    c.add_track(false);
    for (i, t) in c.audio.iter_mut().enumerate() {
        let clip = Arc::new(Clip::new(format!("sound {i}"), wav(1.0)));
        t.strips = vec![Arc::new(Strip::new(Source::Sound(clip), 0, 24))];
    }
    p
}

impl Trial {
    /// Where something of the mixer is on the screen.
    fn of_mixer(&self, what: &'static str, id: u64) -> Rect {
        self.ctx.read_response(egui::Id::unique((what, id))).expect("it is on the screen").rect
    }

    fn drag(&mut self, from: Pos2, by: egui::Vec2) {
        self.to(from);
        self.button(from, LEFT, true);
        (1..=8).for_each(|i| self.to(from + by * (i as f32 / 8.0)));
        self.button(from + by, LEFT, false);
        self.wait();
    }

    fn click(&mut self, p: Pos2) {
        self.to(p);
        self.button(p, LEFT, true);
        self.button(p, LEFT, false);
        self.wait();
        // The next one is no double click.
        self.time += 1.0;
    }
}

#[test]
fn faders_move_and_are_one_step_to_undo() {
    let mut t = Trial::new(with_sounds());
    t.key(Key::G);
    assert!(t.app.film.mixer.open);
    t.wait();
    let ids: Vec<u64> = t.app.cut().audio.iter().map(|a| a.id).collect();
    let r = t.of_mixer("mix-fader", ids[1]);
    let clean = t.app.project.clone();
    t.drag(r.center(), vec2(0.0, -30.0));
    let louder = t.app.cut().audio[1].sound.volume;
    assert!(louder > 1.2 && t.app.cut().audio[0].sound.volume == 1.0, "{louder}");
    assert_eq!(t.app.film.mixer.picked, None, "a drag is no click");
    t.app.undo_step().expect("one step");
    assert_eq!(t.app.cut().audio[1].sound.volume, 1.0);
    assert!(t.app.project.film() == clean.film());
    // Mute and solo, and left and right.
    t.click(t.of_mixer("mix-mute", ids[0]).center());
    assert!(!t.app.cut().audio[0].on, "as with the button on the track");
    t.click(t.of_mixer("mix-solo", ids[1]).center());
    assert!(t.app.cut().audio[1].solo);
    t.drag(t.of_mixer("mix-pan", ids[1]).center(), vec2(-20.0, 0.0));
    assert!(t.app.cut().audio[1].sound.pan < -0.2);
    let pan = t.of_mixer("mix-pan", ids[1]).center();
    for _ in 0..2 {
        t.button(pan, LEFT, true);
        t.button(pan, LEFT, false);
    }
    t.wait();
    assert_eq!(t.app.cut().audio[1].sound.pan, 0.0);
    // The first track of pictures is silent, so it has no fader.
    let video = t.app.cut().video[0].id;
    assert!(t.ctx.read_response(egui::Id::unique(("mix-fader", video))).is_none());
}

#[test]
fn nothing_happens_to_clips_that_are_not_seen() {
    let mut t = Trial::new(with_sounds());
    t.app.film.selected = vec![t.app.cut().audio[0].strips[0].id];
    t.run(Do::Mixer);
    let before = t.app.cut();
    assert!(t.app.film.selected.is_empty());
    for k in [Key::Delete, Key::Backspace] {
        t.key(k);
    }
    assert!(*t.app.cut() == *before && t.app.film.mixer.open);
    // Playing and moving about do not need the tracks, all else shows them.
    t.key(Key::End);
    assert!(t.app.film.mixer.open && t.app.film.frame > 0);
    t.key(Key::V);
    assert!(!t.app.film.mixer.open && t.app.film.tool == Tool::Select);
    t.run(Do::Mixer);
    t.keys = Modifiers::COMMAND;
    t.key(Key::A);
    t.keys = Modifiers::NONE;
    assert!(!t.app.film.mixer.open && t.app.film.selected.len() == 4);
}

#[test]
fn effects_and_groups_can_be_clicked_together() {
    use anima_core::film::MASTER;
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    t.app.edit_cut("Set up groups", 0, |_, c| c.set_up_groups());
    (0..3).for_each(|_| t.wait());
    let cut = t.app.cut();
    let limiter = cut.master.effects[0].id;
    // A click on an effect shows its settings, and Delete takes it away.
    t.click(t.of_mixer("mix-chip", limiter).center());
    assert_eq!((t.app.film.mixer.picked, t.app.film.mixer.effect), (Some(MASTER), Some(limiter)));
    t.keys = Modifiers::ALT;
    t.click(t.of_mixer("mix-chip", limiter).center());
    t.keys = Modifiers::NONE;
    assert!(!t.app.cut().master.effects[0].on);
    t.key(Key::Delete);
    assert!(t.app.cut().master.effects.is_empty() && t.app.film.mixer.effect.is_none());
    // The points of an EQ can be dragged.
    let music = t.app.cut().group_called("Music").unwrap().id;
    let eq = anima_core::sound::effects::Effect::new(anima_core::sound::effects::Kind::Eq);
    let id = eq.id;
    t.app.edit_cut("Add effect", 0, |_, c| c.channel_mut(music).unwrap().effects.push(eq));
    t.wait();
    t.click(t.of_mixer("mix-chip", id).center());
    let mid = t.ctx.read_response(egui::Id::unique(("eq", id, "mid_at"))).expect("it is shown").rect.center();
    t.drag(mid, vec2(30.0, 20.0));
    let e = t.app.cut().channel(music).unwrap().effects[0].clone();
    assert!(e.value("mid") < -3.0 && e.value("mid_at") > 1800.0, "{} {}", e.value("mid"), e.value("mid_at"));
    // What was undone is not shown any more.
    while t.app.cut().group(music).is_some() {
        t.app.undo_step().expect("there is more");
    }
    (0..3).for_each(|_| t.wait());
    assert_eq!(t.app.film.mixer.picked, None);
    assert!(t.app.cut().groups.is_empty());
}

#[test]
fn numbers_can_be_typed() {
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    let id = t.app.cut().audio[0].id;
    t.click(t.of_mixer("mix-fader", id).center_bottom() + vec2(0.0, 9.0));
    let sound = |t: &Trial| t.app.cut().audio[0].sound.clone();
    let steps = |t: &Trial| t.app.history.last();
    // Letter by letter, as somebody types.
    "-12.5".chars().for_each(|c| t.step(vec![Event::Text(c.into())]));
    t.key(Key::Enter);
    t.wait();
    assert!((20.0 * sound(&t).volume.log10() + 12.5).abs() < 0.01, "{}", sound(&t).volume);
    assert!(t.app.film.mixer.open, "letters and digits were for the field");
    // Clicking it and going on leaves it as exact as it was.
    t.app.edit_cut("Volume", 0, |_, c| c.audio[0].sound.volume = 0.123);
    t.wait();
    let before = steps(&t);
    t.click(t.of_mixer("mix-fader", id).center_bottom() + vec2(0.0, 9.0));
    t.key(Key::Enter);
    t.wait();
    assert_eq!((sound(&t).volume, steps(&t)), (0.123, before));
}

#[test]
fn a_new_group_for_a_track_is_one_step() {
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    let id = t.app.cut().audio[0].id;
    super::mixer::new_group(&mut t.app, None);
    super::mixer::new_group(&mut t.app, Some(id));
    let cut = t.app.cut();
    assert_eq!(cut.audio[0].sound.to, Some(cut.groups[1].id));
    // Its name is asked for, and that it is the second one is no trouble.
    t.wait();
    t.key(Key::Enter);
    t.wait();
    assert_eq!(t.app.cut().groups[1].name, "Group 2");
    assert!(!t.says().iter().any(|s| s.contains("already")), "{:?}", t.says());
    t.app.undo_step().expect("one step");
    assert_eq!((t.app.cut().groups.len(), t.app.cut().audio[0].sound.to), (1, None));
}

#[test]
fn files_dropped_on_the_mixer_only_go_into_the_bin() {
    let dir = Folder::new("dropped-on-mixer");
    let file = dir.0.join("door.wav");
    std::fs::write(&file, wav(0.5)).unwrap();
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    let before = t.app.cut();
    t.app.film.dropped(vec![file], t.time);
    t.wait();
    t.until("importing", |app| !app.files.is_busy());
    assert!(t.app.film.drop.is_none() && *t.app.cut() == *before);
    t.run(Do::Mixer);
    t.wait();
    assert!(*t.app.cut() == *before, "nothing comes afterwards");
}

#[test]
fn a_film_can_be_measured() {
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    t.app.measure();
    t.until("measuring", |app| !app.film.mixer.is_measuring());
    t.wait();
    assert!(!t.says().iter().any(|s| s.contains("measure")), "{:?}", t.says());
    let whole = t.app.film.mixer.whole().flatten().expect("a loudness");
    assert!((-12.0..0.0).contains(&whole), "{whole}");
    assert!(t.app.is_measured());
    // Other sounds in a shot, and it is not true any more.
    let shot = t.app.project.shots[0].id;
    t.app.edit("Sound", |p, _| {
        let clip = Arc::new(Clip::new("more", wav(1.0)));
        p.shot_mut(0).sounds.push(anima_core::sound::Sound::new(clip, 0));
        assert_eq!(p.shots[0].id, shot);
    });
    assert!(!t.app.is_measured());
    // And that of one film is not that of the next one.
    t.app.measure();
    t.app.show_project(with_sounds(), None);
    t.until("measuring", |app| !app.files.is_busy());
    assert_eq!(t.app.film.mixer.whole(), None);
}

/// Numbers that look random and are the same every time.
struct Dice(u64);

impl Dice {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
}

/// Somebody who clicks, drags and types without knowing what for.
fn play_around(t: &mut Trial, dir: &Folder, seed: u64, steps: usize) {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut all: Vec<Cmd> = TABLE.iter().flat_map(|(_, l)| l.iter()).map(|c| c.0).collect();
    // The microphone, and what would only wait for an answer.
    all.retain(|c| matches!(c, Cmd::Film(d) if ![Do::Record, Do::Send].contains(d)));
    all.extend([Cmd::Undo, Cmd::Undo, Cmd::Redo, Cmd::Cut, Cmd::Copy, Cmd::Paste, Cmd::SelectAll, Cmd::Cancel]);
    let keys = [Key::Tab, Key::Escape, Key::Space, Key::Enter, Key::ArrowLeft, Key::ArrowDown, Key::Delete, Key::A];
    let ctx = t.ctx.clone();
    let mut last = String::new();
    for i in 0..steps {
        // In the mixer there are none, and it is as wide as the window.
        let mixer = Rect::from_min_max(pos2(0.0, 640.0), pos2(1600.0, 1000.0));
        let body = if t.app.film.mixer.open { mixer } else { t.app.film.view.body };
        // Mostly where the clips are.
        let area = if dice.next(4) > 0 { body } else { Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)) };
        let part = |dice: &mut Dice| dice.next(1000) as f32 / 1000.0;
        let any = |d: &mut Dice| area.min + vec2(part(d) * area.width(), part(d) * area.height());
        let mods = [Modifiers::NONE, Modifiers::NONE, Modifiers::NONE, Modifiers::SHIFT, Modifiers::ALT];
        t.keys = *mods.iter().chain(&[Modifiers::COMMAND]).nth(dice.next(6)).unwrap();
        let what = match dice.next(12) {
            0..=4 => {
                let (a, b) = (any(&mut dice), any(&mut dice));
                // Not all the way through the film every time.
                let b = if dice.next(2) == 0 { a + (b - a) * 0.1 } else { b };
                let button = if dice.next(9) == 0 { PointerButton::Middle } else { LEFT };
                t.to(a);
                t.button(a, button, true);
                (1..=5).for_each(|i| t.to(a + (b - a) * (i as f32 / 5.0)));
                if dice.next(8) == 0 {
                    let c = all[dice.next(all.len())];
                    t.app.run(c, &ctx);
                    last += &format!(" (with {c:?})");
                }
                (0..3).for_each(|i| t.to(b + (a - b) * (i as f32 / 4.0)));
                t.button(b, button, false);
                format!("dragged from {a:?} to {b:?}")
            }
            5 => {
                let (a, right) = (any(&mut dice), dice.next(3) == 0);
                let button = if right { PointerButton::Secondary } else { LEFT };
                t.to(a);
                for _ in 0..1 + dice.next(2) {
                    t.button(a, button, true);
                    t.button(a, button, false);
                }
                format!("clicked at {a:?} with {button:?}")
            }
            6 => {
                let k = keys[dice.next(keys.len())];
                t.key(k);
                format!("pressed {k:?}")
            }
            7 if dice.next(3) == 0 => {
                // Somebody works on one of the scenes.
                let path = dir.0.join(format!("SC{:02}.anima", dice.next(3)));
                if let Ok(mut p) = file::load(&path) {
                    let i = dice.next(p.shots.len());
                    match dice.next(4) {
                        0 if p.shots.len() > 1 => {
                            let id = p.shots.remove(i).id;
                            p.film_mut().forget_shot(id);
                        }
                        1 => {
                            let shot = Shot::empty("New", 5 + dice.next(40) as u32);
                            let end = p.film_mut().len();
                            p.film_mut().video[0].strips.push(Arc::new(Strip::of_shot(&shot, end)));
                            p.shots.push(Arc::new(shot));
                        }
                        _ => {
                            let s = p.shot_mut(i);
                            s.layers[0] = Arc::new(Layer::with_instances(
                                "a",
                                0,
                                vec![Instance::blank(1 + dice.next(60) as u32)],
                            ));
                        }
                    }
                    p.follow_shots();
                    file::save(&p, &path).unwrap();
                }
                "changed a scene".into()
            }
            _ => {
                let c = all[dice.next(all.len())];
                t.app.run(c, &ctx);
                format!("chose {c:?}")
            }
        };
        t.wait();
        if dice.next(20) == 0 {
            t.app.dialog = None;
            t.app.hide_panels = false;
        }
        if !t.app.film.on {
            t.app.go(crate::app::Mode::Edit);
        }
        t.check(&format!("{what} after{last} (seed {seed}, step {i})"));
        last = format!(" {what}");
    }
    t.keys = Modifiers::NONE;
    t.app.film.view.live = None;
}

/// `ANIMA_TRIALS=1000..1010` tries others than usual.
#[test]
fn whatever_one_does_the_film_stays_in_order() {
    let usual = std::env::var("ANIMA_TRIALS").ok();
    let range = usual.as_ref().and_then(|v| v.split_once("..")).map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap()));
    let (range, steps) = range.map_or((1..3u64, 120), |(a, b)| (a..b, 1000));
    for seed in range {
        let dir = Folder::new(&format!("around-{seed}"));
        let mut t = Trial::new(scenes(&dir, 3));
        play_around(&mut t, &dir, seed, steps);
        // It can be saved, and is the same when it is opened again.
        let path = dir.0.join("Film.anima");
        file::save(&t.app.project, &path).unwrap();
        let read = file::load(&path).unwrap();
        assert_eq!(read.film().strips().count(), t.app.cut().strips().count(), "seed {seed}");
        // And be sent to the scenes.
        for l in t.app.project.scenes() {
            let _: Option<Letter> = Some(t.app.cut().draft(&t.app.project, l).letter("Film", String::new()));
        }
    }
}

/// A clip on the first track that can be clicked in its middle.
fn middle(t: &Trial, i: usize) -> Pos2 {
    let s = t.app.cut().video[0].strips[i].clone();
    t.at(Place::video(0), s.start as f32 + s.len as f32 / 2.0)
}

#[test]
fn a_typed_time_is_for_the_clip_it_was_typed_for() {
    let mut t = Trial::new(shots(3, 48));
    let ids: Vec<u64> = t.app.cut().video[0].strips.iter().map(|s| s.id).collect();
    t.click(middle(&t, 0));
    assert_eq!((&t.app.film.selected[..], t.beside("Starts at").0.as_str()), (&ids[..1], "0:00:00"));
    // Only looked at: nothing happens to the other one.
    for label in ["Starts at", "Length", "Fade in"] {
        let before = t.app.cut();
        t.click(middle(&t, 0));
        t.click(t.beside(label).1);
        t.click(middle(&t, 2));
        assert_eq!((&t.app.film.selected[..], &*t.app.cut()), (&ids[2..], &*before), "{label}");
    }
    // Typed, and then on to the next one without Enter.
    t.click(middle(&t, 1));
    t.click(t.beside("Length").1);
    t.write("20");
    t.click(middle(&t, 2));
    let lens = |t: &Trial| t.app.cut().video[0].strips.iter().map(|s| s.len).collect::<Vec<_>>();
    assert_eq!((lens(&t), &t.app.film.selected[..]), (vec![48, 20, 48], &ids[2..]));
    // It is a step of its own, and what is dragged at once goes on from it.
    t.click(middle(&t, 1));
    t.click(t.beside("Fade in").1);
    t.write("5");
    t.drag(middle(&t, 2), vec2(200.0, 0.0));
    let cut = t.app.cut();
    let (one, two) = (&cut.video[0].strips[1], &cut.video[0].strips[2]);
    assert!(one.fade[0] == 5 && two.start > 96, "{} {}", one.fade[0], two.start);
    t.app.undo_step().expect("the drag");
    assert_eq!((t.app.cut().video[0].strips[1].fade[0], t.starts()), (5, vec![0, 48, 96]));
    // An empty place ends it as well.
    t.click(middle(&t, 1));
    t.click(t.beside("Fade in").1);
    t.click(t.at(Place::video(0), 400.0));
    t.click(middle(&t, 0));
    assert_eq!(t.beside("Fade in").0, "0:00:00");
}

#[test]
fn numbers_that_are_only_looked_at_stay_exact() {
    let mut t = Trial::new(shots(2, 48));
    let ids: Vec<u64> = t.app.cut().video[0].strips.iter().map(|s| s.id).collect();
    t.app.edit_strip("", 0, ids[0], |s| {
        s.volume = anima_core::keyed::Keyed::new(1.1223);
        s.opacity = anima_core::keyed::Keyed::new(0.3333);
        s.view = anima_core::keyed::Keyed::new(anima_core::camera::Pose { zoom: 1.2345, ..Default::default() });
    });
    t.app.film.selected = ids.clone();
    (0..2).for_each(|_| t.wait());
    let before = (t.app.cut(), t.app.history.last());
    for (label, text) in [("Punch in", "123"), ("Opacity", "33")] {
        let (shown, at) = t.beside(label);
        assert_eq!(shown, text, "{label}");
        t.click(at);
        t.key(Key::Enter);
        t.wait();
        assert_eq!((&*t.app.cut(), t.app.history.last()), (&*before.0, before.1), "{label}");
    }
    // Typing it does something, for all that are selected.
    t.click(t.beside("Opacity").1);
    t.write("50");
    t.key(Key::Enter);
    t.wait();
    assert!(t.app.cut().video[0].strips.iter().all(|s| s.opacity.at(0) == 0.5));
}

#[test]
fn a_sound_may_be_very_loud() {
    let mut p = with_sounds();
    Arc::make_mut(&mut p.film_mut().audio[0].strips[0]).volume = anima_core::keyed::Keyed::new(3.0);
    let mut t = Trial::new(p);
    let before = (t.app.cut(), t.app.history.last());
    let volume = |t: &Trial| t.app.cut().audio[0].strips[0].volume.at(0);
    t.click(t.at(Place::audio(0), 6.0));
    (0..3).for_each(|_| t.wait());
    assert_eq!((&*t.app.cut(), t.app.history.last()), (&*before.0, before.1));
    assert_eq!(t.beside("Volume").0, "300");
    t.click(t.beside("Volume").1);
    t.write("350");
    t.key(Key::Enter);
    t.wait();
    assert_eq!(volume(&t), 3.5);
}

#[test]
fn a_clip_does_not_wipe_out_what_it_passes_by() {
    let mut t = Trial::new(shots(3, 48));
    t.click(middle(&t, 0));
    let at = t.beside("Starts at").1;
    // Past both of the others, a bit at a time.
    t.to(at);
    t.button(at, LEFT, true);
    (1..=60).for_each(|i| t.to(at + vec2(i as f32 * 10.0, 0.0)));
    let far = t.starts();
    assert!(far.len() == 3 && far[2] >= 144, "{far:?}");
    (0..=60).rev().for_each(|i| t.to(at + vec2(i as f32 * 10.0, 0.0)));
    t.button(at, LEFT, false);
    assert_eq!(t.starts(), [0, 48, 96]);
}

#[test]
fn a_typed_volume_is_for_the_channel_it_was_typed_for() {
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    let ids: Vec<u64> = t.app.cut().audio.iter().map(|a| a.id).collect();
    let sound = |t: &Trial, i: usize| t.app.cut().audio[i].sound.clone();
    let name = |t: &Trial, i: usize| {
        let (r, name) = (t.of_mixer("mix-fader", ids[i]), t.app.cut().audio[i].name.clone());
        let mut names = t.texts.iter().filter(|x| r.x_range().contains(x.1.center().x) && x.1.bottom() < r.top());
        names.find(|x| x.0 == name).expect("it has a name").1.center()
    };
    t.click(name(&t, 0));
    assert_eq!(t.app.film.mixer.picked, Some(ids[0]));
    assert_eq!(t.beside("Volume").0, "0.0 dB");
    t.click(t.beside("Volume").1);
    t.write("-12");
    // Both are at 0 dB, so that it would look right for either.
    t.click(name(&t, 1));
    t.wait();
    assert_eq!(t.app.film.mixer.picked, Some(ids[1]));
    assert!((sound(&t, 0).volume - 0.251).abs() < 1e-3, "{}", sound(&t, 0).volume);
    assert_eq!(sound(&t, 1).volume, 1.0);
    // And left and right can be written the way they are shown.
    t.click(t.beside("Pan").1);
    t.write("Left 30");
    t.key(Key::Enter);
    t.wait();
    assert_eq!((sound(&t, 1).pan, t.beside("Pan").0.as_str()), (-0.3, "Left 30"));
}

#[test]
fn what_is_typed_in_an_effect_is_not_lost_by_opening_another() {
    use anima_core::sound::effects::{Effect, Kind};
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    let id = t.app.cut().audio[0].id;
    let list = [Kind::Eq, Kind::Delay].map(Effect::new);
    let ids = [list[0].id, list[1].id];
    t.app.edit_cut("Effects", 0, |_, c| c.audio[0].sound.effects = list.into());
    t.app.film.mixer.pick(id, Some(ids[1]));
    (0..2).for_each(|_| t.wait());
    let knob = Kind::Delay.knobs().iter().find(|k| k.key == "time").expect("it has one");
    t.click(t.beside(knob.label).1);
    t.write("0.7 s");
    let title = t.texts.iter().find(|x| x.0 == Kind::Eq.label() && x.1.left() > 1200.0).expect("its name").1.center();
    t.click(title);
    assert_eq!(t.app.film.mixer.effect, Some(ids[0]));
    let e = t.app.cut().audio[0].sound.effects[1].clone();
    assert!((e.value("time") - 700.0).abs() < 1.0, "{}", e.value("time"));
}

#[test]
fn an_eq_stays_off_where_it_is_off() {
    use anima_core::sound::effects::{Effect, Kind};
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    let eq = Effect::new(Kind::Eq);
    let (channel, id) = (t.app.cut().audio[0].id, eq.id);
    t.app.edit_cut("Effects", 0, |_, c| c.audio[0].sound.effects = vec![eq]);
    t.app.film.mixer.pick(channel, Some(id));
    (0..2).for_each(|_| t.wait());
    let now = |t: &Trial| t.app.cut().audio[0].sound.effects[0].clone();
    let before = now(&t);
    for key in ["low_cut", "high_cut"] {
        let at = t.ctx.read_response(egui::Id::unique(("eq", id, key))).expect("it is shown").rect.center();
        t.drag(at, vec2(0.0, 30.0));
        assert_eq!(now(&t), before, "{key}");
        t.drag(at, vec2(if key == "low_cut" { 60.0 } else { -60.0 }, 0.0));
        assert_ne!(now(&t).value(key), before.value(key), "{key}");
        t.app.undo_step().expect("one step");
        t.wait();
    }
}

#[test]
fn a_track_does_not_go_to_a_group_twice() {
    let mut t = Trial::new(with_sounds());
    t.run(Do::Mixer);
    let track = t.app.cut().audio[0].id;
    t.app.edit_cut("Groups", 0, |_, c| {
        let music = c.add_group("Music");
        c.audio[0].sound.send(music, Some(0.5));
    });
    t.app.film.mixer.pick(track, None);
    (0..2).for_each(|_| t.wait());
    let (now, at) = t.beside("Goes to");
    assert_eq!(now, "Master");
    t.click(at);
    let item = t.texts.iter().filter(|x| x.0 == "Music" && x.1.top() > at.y).map(|x| x.1.center());
    let item = item.min_by(|a, b| a.distance(at).total_cmp(&b.distance(at))).expect("it is in the menu");
    t.click(item);
    let c = t.app.cut().audio[0].sound.clone();
    assert!(c.to.is_some() && c.sends.is_empty(), "{:?} {:?}", c.to, c.sends);
}

#[test]
fn delete_is_for_what_was_selected_last() {
    let mut t = Trial::new(shots(3, 48));
    let id = t.app.cut().video[0].strips[1].id;
    t.app.edit_strip("Dissolve", 0, id, |s| s.dissolve = 12);
    t.wait();
    // A click on the dissolve, and then everything.
    let ctx = t.ctx.clone();
    t.click(t.at(Place::video(0), 49.0) + vec2(0.0, t.app.prefs.film.video * 0.5));
    assert_eq!(t.app.film.joint, Some(id));
    t.app.run(Cmd::SelectAll, &ctx);
    t.run(Do::Delete);
    assert!(t.app.cut().is_empty(), "{:?}", t.starts());
}

#[test]
fn copies_stay_on_their_tracks() {
    let mut p = shots(2, 48);
    let cut = p.film_mut();
    cut.add_track(true);
    let top = cut.video[0].strips.remove(1);
    cut.video[1].strips.push(Arc::new(Strip { start: 0, ..(*top).clone() }));
    let mut t = Trial::new(p);
    let ctx = t.ctx.clone();
    t.app.run(Cmd::SelectAll, &ctx);
    t.wait();
    // The upper one is taken hold of, and goes one down. The other cannot.
    let (from, to) = (t.at(Place::video(1), 20.0), t.at(Place::video(0), 120.0));
    t.to(from);
    t.button(from, LEFT, true);
    t.keys = Modifiers::ALT;
    (1..=10).for_each(|i| t.to(from + (to - from) * (i as f32 / 10.0)));
    let on = |t: &Trial| t.app.cut().video.iter().map(|t| t.strips.len()).collect::<Vec<_>>();
    assert_eq!((on(&t), t.app.film.selected.len()), (vec![2, 2], 2));
    // Escape brings back what was selected.
    t.keys = Modifiers::NONE;
    t.key(Key::Escape);
    t.button(to, LEFT, false);
    let ids: Vec<u64> = t.app.cut().strips().map(|(_, s)| s.id).collect();
    assert_eq!((on(&t), &t.app.film.selected), (vec![1, 1], &ids));
}

#[test]
fn what_is_added_at_the_end_is_after_everything_of_its_kind() {
    let mut p = shots(2, 48);
    let long = p.add_media(Source::Sound(Arc::new(Clip::new("music.wav", wav(20.0)))));
    p.film_mut().audio[0].strips.push(Arc::new(Strip::new(long.clone(), 0, 480)));
    let mut t = Trial::new(p);
    let music = t.app.cut().audio[0].strips[0].clone();
    let shot = Source::Shot(t.app.project.shots[0].id);
    let list = [shot, long].map(|s| Strip::all_of(&t.app.project, &s)).to_vec();
    t.app.append(list);
    let cut = t.app.cut();
    assert_eq!((t.starts(), cut.audio[0].strips[1].start), (vec![0, 48, 96], 480));
    assert_eq!(cut.audio[0].strips[0], music, "nothing is written over");
}

#[test]
fn cutting_a_clip_does_not_select_it() {
    let mut t = Trial::new(shots(2, 48));
    let ids: Vec<u64> = t.app.cut().video[0].strips.iter().map(|s| s.id).collect();
    t.app.film.selected = vec![ids[0]];
    t.app.split(Some(vec![ids[1]]), 60);
    assert_eq!((t.starts(), &t.app.film.selected[..]), (vec![0, 48, 60], &ids[..1]));
    t.app.split(Some(vec![ids[0]]), 20);
    assert_eq!((t.starts(), t.app.film.selected.len()), (vec![0, 20, 48, 60], 2));
}

#[test]
fn a_locked_track_gets_no_new_shot() {
    let mut t = Trial::new(shots(2, 48));
    t.app.edit_cut("Lock", 0, |_, c| c.video[0].locked = true);
    let before = t.app.project.clone();
    t.app.new_shot_here();
    t.wait();
    assert!(Arc::ptr_eq(&t.app.project, &before) && t.app.film.selected.is_empty());
    assert_eq!(t.says(), ["Track V1 is locked"]);
}

#[test]
fn it_plays_backwards_from_the_end() {
    let mut t = Trial::new(shots(2, 48));
    t.run(Do::End);
    assert_eq!(t.app.film.frame, 96);
    t.run(Do::Back);
    (0..30).for_each(|_| t.wait());
    assert!(t.app.film.play.is_some() && (50..95).contains(&t.app.film.frame), "{}", t.app.film.frame);
}

#[test]
fn files_are_taken_while_the_panels_are_hidden() {
    let dir = Folder::new("dropped-hidden");
    let files = ["a.wav", "b.wav"].map(|n| dir.0.join(n));
    files.iter().for_each(|f| std::fs::write(f, wav(0.5)).unwrap());
    let mut t = Trial::new(shots(1, 48));
    let before = t.app.cut();
    t.key(Key::Tab);
    assert!(t.app.hide_panels);
    for f in files {
        t.app.film.dropped(vec![f], t.time);
    }
    t.until("importing", |app| app.project.media.len() == 2);
    t.key(Key::Tab);
    (0..60).for_each(|_| t.wait());
    assert!(t.app.film.drop.is_none() && *t.app.cut() == *before);
}

#[test]
fn a_key_on_the_volume_line_is_one_step_with_its_drag() {
    let mut t = Trial::new(with_sounds());
    let s = t.app.cut().audio[0].strips[0].clone();
    t.app.prefs.film.audio = 80.0;
    (0..2).for_each(|_| t.wait());
    let v = &t.app.film.view;
    let rows = timeline::rows(&t.app, v.body);
    let r = *rows.iter().find(|r| r.at == Place::audio(0)).expect("it is there");
    let g = timeline::Grid { rect: v.body, cell: v.cell, scroll: v.scroll.x, rows };
    let x = t.at(Place::audio(0), 12.0).x;
    let line = (0..r.height as i32)
        .map(|i| pos2(x, r.top + i as f32))
        .find(|p| matches!(drag::hit(Tool::Select, &g, &t.app.cut(), *p), drag::Hit::Volume(..)));
    let line = line.expect("there is a line") + vec2(0.0, 2.0);
    let (keys, steps) = (|t: &Trial| t.app.cut().strip(s.id).unwrap().volume.keys().len(), t.app.history.last());
    for escape in [true, false] {
        t.keys = Modifiers::COMMAND;
        t.to(line);
        t.button(line, LEFT, true);
        (1..=5).for_each(|i| t.to(line + vec2(0.0, i as f32 * 3.0)));
        assert_eq!(keys(&t), 1);
        t.keys = Modifiers::NONE;
        if escape {
            t.key(Key::Escape);
        }
        t.button(line + vec2(0.0, 15.0), LEFT, false);
        if escape {
            assert_eq!((keys(&t), t.app.history.last()), (0, steps));
        }
    }
    assert_eq!(keys(&t), 1);
    t.app.undo_step().expect("one step");
    assert_eq!((keys(&t), t.app.history.last()), (0, steps));
}

#[test]
fn two_clicks_with_the_magnifier_only_look_closer() {
    let mut t = Trial::new(shots(2, 48));
    for tool in [Tool::Zoom, Tool::Hand, Tool::Razor] {
        t.app.film.tool = tool;
        let at = t.at(Place::video(0), 20.0);
        t.to(at);
        for _ in 0..2 {
            t.button(at, LEFT, true);
            t.button(at, LEFT, false);
        }
        t.wait();
        assert!(t.app.film.on, "{tool:?}");
        t.time += 1.0;
    }
}

#[test]
fn another_button_does_not_end_the_step_of_a_drag() {
    let mut t = Trial::new(shots(3, 48));
    let steps = t.app.history.last();
    let from = t.at(Place::video(0), 110.0);
    t.to(from);
    t.button(from, LEFT, true);
    t.to(from + vec2(100.0, 0.0));
    t.button(from + vec2(100.0, 0.0), PointerButton::Middle, true);
    t.button(from + vec2(100.0, 0.0), PointerButton::Middle, false);
    t.to(from + vec2(200.0, 0.0));
    t.button(from + vec2(200.0, 0.0), LEFT, false);
    assert_ne!(t.starts(), [0, 48, 96]);
    t.app.undo_step().expect("one step");
    assert_eq!((t.starts(), t.app.history.last()), (vec![0, 48, 96], steps));
}

#[test]
fn numbers_that_are_too_large_are_no_times() {
    assert_eq!((from_timecode("1:2:03", 24.0), from_timecode("50", 24.0)), (Some(62 * 24 + 3), Some(50)));
    for text in ["178956971:0", "99999999:0:0", "4294967295:4294967295:4294967295:4294967295", "1000001", "x"] {
        assert_eq!(from_timecode(text, 24.0), None, "{text}");
    }
}

#[test]
fn alt_on_the_way_trims_one_clip_alone() {
    let mut p = shots(1, 48);
    let sound = p.add_media(Source::Sound(Arc::new(Clip::new("a.wav", wav(4.0)))));
    let cut = p.film_mut();
    cut.audio[0].strips.push(Arc::new(Strip { link: Some(5), ..Strip::new(sound, 0, 48) }));
    Arc::make_mut(&mut cut.video[0].strips[0]).link = Some(5);
    let mut t = Trial::new(p);
    let from = t.at(Place::video(0), 48.0) - vec2(2.0, 0.0);
    let lens = |t: &Trial| t.app.cut().strips().map(|(_, s)| s.len).collect::<Vec<_>>();
    t.app.prefs.film.snap = false;
    t.to(from);
    t.button(from, LEFT, true);
    t.to(from - vec2(100.0, 0.0));
    let both = lens(&t);
    assert!(both[0] < 48 && both[0] == both[1], "{both:?}");
    t.keys = Modifiers::ALT;
    t.to(from - vec2(101.0, 0.0));
    assert_eq!(lens(&t)[1], 48, "only the picture");
    t.keys = Modifiers::NONE;
    t.to(from - vec2(102.0, 0.0));
    t.button(from - vec2(102.0, 0.0), LEFT, false);
    let both = lens(&t);
    assert!(both[0] < 48 && both[0] == both[1], "{both:?}");
}

#[test]
fn what_is_not_in_the_project_any_more_cannot_be_inserted() {
    let mut t = Trial::new(shots(1, 48));
    let source = t.app.edit("Import", |p, _| p.add_media(Source::Sound(Arc::new(Clip::new("a.wav", wav(1.0))))));
    t.app.film.bin.picked = vec![source];
    t.wait();
    assert!(t.app.can_film(Do::Insert));
    t.app.undo_step().expect("the import");
    assert!(t.app.film.bin.picked.is_empty() && !t.app.can_film(Do::Insert));
}

#[test]
fn escape_puts_a_marker_back() {
    let mut p = shots(2, 48);
    p.film_mut().markers.push(anima_core::film::Marker { frame: 20, name: String::new(), tag: 0 });
    let id = p.film().video[0].strips[0].id;
    let mut t = Trial::new(p);
    t.app.film.select(vec![id]);
    let steps = t.app.history.last();
    let frame = |t: &Trial| t.app.cut().markers[0].frame;
    // On the ruler, right above the tracks.
    let (at, body) = (t.at(Place::video(0), 20.0), t.app.film.view.body);
    let from = pos2(at.x, body.top() - 18.0);
    for escape in [true, false] {
        t.to(from);
        t.button(from, LEFT, true);
        (1..=5).for_each(|i| t.to(from + vec2(i as f32 * 20.0, 0.0)));
        assert!(frame(&t) > 20, "it is dragged");
        if escape {
            t.key(Key::Escape);
            t.to(from + vec2(200.0, 0.0));
        }
        t.button(from + vec2(100.0, 0.0), LEFT, false);
        if escape {
            assert_eq!((frame(&t), t.app.history.last(), &t.app.film.selected), (20, steps, &vec![id]));
        }
        t.time += 1.0;
    }
    assert!(frame(&t) > 20);
    t.app.undo_step().expect("one step");
    assert_eq!((frame(&t), t.app.history.last()), (20, steps));
}

#[test]
fn what_is_added_while_it_plays_is_played_too() {
    let mut p = shots(3, 48);
    let last = p.film_mut().video[0].strips.pop().unwrap();
    let mut t = Trial::new(p);
    t.app.play_film(1.0);
    for _ in 0..30 {
        t.wait();
    }
    assert!((1..40).contains(&t.app.film.frame));
    t.app.edit_cut("Add", 0, |_, c| c.place(vec![(Place::video(0), (*last).clone())], false));
    t.wait();
    let mut seen = 0;
    while t.app.film.play.is_some() {
        t.wait();
        assert!(t.app.film.frame >= seen, "it goes on from there");
        seen = t.app.film.frame;
    }
    assert_eq!(seen, 143);
    // It is over at once if nothing is left where it is.
    t.app.go_to(100);
    t.app.play_film(1.0);
    t.wait();
    t.app.edit_cut("Remove", 0, |_, c| _ = c.remove(&[last.id], false));
    t.wait();
    assert!(t.app.film.play.is_none());
}

#[test]
fn a_film_that_begins_muted_is_heard_once_it_is_not() {
    let mut t = Trial::new(with_sounds());
    let tracks: Vec<u64> = t.app.cut().audio.iter().map(|t| t.id).collect();
    t.app.edit_cut("Mute", 0, |_, c| tracks.iter().for_each(|id| c.set_muted(*id, true)));
    t.app.play_film(1.0);
    t.wait();
    assert!(t.app.film.play.is_some() && t.app.speaker.listen() == 0.0);
    t.app.edit_cut("Hear", 0, |_, c| c.set_muted(tracks[0], false));
    t.wait();
    assert!(t.app.film.play.is_some() && t.app.speaker.listen() > 0.1);
}

#[test]
fn what_was_copied_goes_along_to_another_file() {
    let mut t = Trial::new(with_sounds());
    let old = t.app.cut().audio[0].strips[0].clone();
    let ctx = t.ctx.clone();
    t.app.film.select(vec![old.id]);
    t.app.run(Cmd::Copy, &ctx);
    // Its sound was moved out of the project.
    let new = Source::Sound(Arc::new(Clip::new("outside.wav", wav(3.0))));
    t.app.edit("Move sound out", |p, _| p.replace_media(&old.source, &new));
    t.app.film.replace_copied(&[(old.source.clone(), new.clone())]);
    t.app.go_to(500);
    t.app.run(Cmd::Paste, &ctx);
    t.wait();
    let cut = t.app.cut();
    let pasted = cut.audio.iter().flat_map(|t| &t.strips).find(|s| s.start == 500).expect("it is pasted");
    assert!(pasted.source == new && cut.strips().all(|(_, s)| s.source != old.source));
}

#[test]
fn a_range_in_the_bin_begins_at_something_that_is_seen() {
    let mut p = shots(1, 48);
    let add = |p: &mut Project, n: &str| p.add_media(Source::Sound(Arc::new(Clip::new(n, wav(0.2)))));
    let [a, b, c] = ["alpha.wav", "beta.wav", "blue.wav"].map(|n| add(&mut p, n));
    let mut t = Trial::new(p);
    let click = |t: &mut Trial, name: &str| {
        let r = t.texts.iter().find(|x| x.0 == name && x.1.left() < 500.0).unwrap_or_else(|| panic!("{name}")).1;
        t.click(r.center());
        t.time += 1.0;
    };
    click(&mut t, "alpha.wav");
    assert_eq!(t.app.film.bin.picked, std::slice::from_ref(&a));
    // The search hides where it would begin.
    t.app.film.bin.search = "b".into();
    t.wait();
    t.keys = Modifiers::SHIFT;
    click(&mut t, "beta.wav");
    assert_eq!(t.app.film.bin.picked, std::slice::from_ref(&b));
    click(&mut t, "blue.wav");
    assert_eq!(t.app.film.bin.picked, [b, c]);
}

#[test]
fn what_there_is_to_say_waits_until_a_drag_is_over() {
    let dir = Folder::new("held");
    let mut t = Trial::new(scenes(&dir, 2));
    let ctx = t.ctx.clone();
    t.app.run(Cmd::SelectAll, &ctx);
    t.run(Do::BreakUp);
    let news = |t: &Trial| t.app.talks_seen().list.iter().filter(|t| t.is_news()).count();
    assert_eq!(news(&t), 0);
    // The end of the last clip is moved.
    t.app.prefs.film.snap = false;
    let from = t.at(Place::video(0), 144.0) - vec2(2.0, 0.0);
    t.to(from);
    let changes = linked::changes();
    t.button(from, LEFT, true);
    (1..=4).for_each(|i| t.to(from - vec2(i as f32 * 10.0, 0.0)));
    assert!(t.app.cut().len() < 144);
    // Another test may have read a scene meanwhile.
    let old = news(&t);
    assert!(old == 0 || linked::changes() != changes, "nobody reads it now");
    assert_eq!(t.app.talks().list.iter().filter(|t| t.is_news()).count(), 1, "but it is known if it has to be");
    t.to(from - vec2(50.0, 0.0));
    t.button(from - vec2(50.0, 0.0), LEFT, false);
    t.wait();
    assert_eq!(news(&t), 1);
}

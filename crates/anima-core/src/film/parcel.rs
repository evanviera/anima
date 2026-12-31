//! Shots that are drawn in a film but belong to one of its scenes. Somebody who
//! edits the film misses one, puts it where it should be, draws it, and sends
//! it to the scene with the rest of the cut. As soon as whoever works on the
//! scene has taken it, it is one of theirs: the clip in the film shows the shot
//! in the scene, and changes with it like all the others.
//!
//! They travel in the file of the letter, as a small project of their own.

use super::letter::Take;
use super::part::Part;
use super::{Cut, Linked, Note, Source, Strip, Track, Which};
use crate::comp::plain;
use crate::doc::{new_id, Coloring, Group, Layer, Project, Shot, MAX_FRAME};
use crate::export::Progress;
use crate::image::Image;
use crate::resize::{Fit, Method, Resize};
use crate::sound::{Clip, Sound};
use crate::timing::Timing;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fmt::Write;
use std::hash::{DefaultHasher, Hasher};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};

/// A number for what is painted on a drawing, the same whenever and wherever
/// it is asked for.
fn print_of(image: &Image) -> u64 {
    static KNOWN: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Default::default);
    if let Some(p) = KNOWN.lock().unwrap().get(&image.rev()) {
        return *p;
    }
    let mut h = DefaultHasher::new();
    for ((x, y), t) in image.tiles().filter(|(_, t)| !t.is_blank()) {
        h.write_i32(x);
        h.write_i32(y);
        t.with(|px| h.write(px.as_flattened()));
    }
    let print = h.finish();
    KNOWN.lock().unwrap().insert(image.rev(), print);
    print
}

/// How everything gets onto paper of another size.
fn onto(size: (u32, u32)) -> Resize {
    Resize { width: size.0, height: size.1, fit: Fit::Whole, method: Method::Sharp }
}

impl Shot {
    /// The same for a film with `k` times as many pictures in a second.
    fn stretch(&mut self, k: f64) {
        let at = |f: u32| ((f as f64 * k).round() as u32).min(MAX_FRAME);
        for l in &mut self.layers {
            let l = Arc::make_mut(l);
            let (start, mut f) = (at(l.start), l.start);
            let mut end = start;
            // The changes from one drawing to the next stay where they are in
            // time. What is too short to be seen now goes.
            let mut list = Vec::new();
            for mut i in std::mem::take(&mut l.instances) {
                f = f.saturating_add(i.len);
                let next = at(f);
                if next > end || list.is_empty() {
                    i.len = next.max(end + 1) - end;
                    end += i.len;
                    list.push(i);
                }
            }
            (l.start, l.instances) = (start, list);
            l.motion.stretch(k);
        }
        self.marks = self.marks.map(|(a, b)| (at(a), at(b + 1).max(at(a) + 1) - 1));
        self.camera.stretch(k);
        self.sounds.iter_mut().for_each(|s| s.start = (s.start as f64 * k).round() as i64);
    }
}

impl Project {
    /// The scene that a shot was drawn for.
    pub fn home_of(&self, shot: &Shot) -> Option<&Arc<Linked>> {
        let home = shot.home?;
        let film = self.cuts.iter().flat_map(|c| c.strips()).map(|(_, s)| &s.source);
        // Most are in the list, which is a lot shorter than the film.
        self.media.iter().chain(film).filter_map(Source::scene).find(|l| l.id == home)
    }

    /// A number for all that can be seen and heard of a shot. Two that are the
    /// same have the same one, also in another project. The first time takes a
    /// moment.
    pub fn print(&self, shot: &Shot) -> u64 {
        let mut s = format!("{} {:?} {:?} {:?}", shot.name, shot.marks, shot.camera, shot.guide);
        // Layers are known by their place, and everything else by its name.
        let at = |id: &u64| shot.layers.iter().position(|l| l.id == *id).map(|i| i as u64);
        for l in &shot.layers {
            let lines = |c: &Coloring| Coloring { lines: c.lines.iter().filter_map(at).collect(), ..c.clone() };
            let own = Layer {
                id: 0,
                instances: Vec::new(),
                coloring: l.coloring.as_ref().map(lines),
                timing: match l.timing {
                    Timing::Follows(id) => Timing::Follows(at(&id).unwrap_or(0)),
                    t => t,
                },
                group: None,
                open: true,
                light_table: false,
                ..Layer::clone(l)
            };
            let group = l.group.and_then(|g| self.group(g)).map(|g| (&g.name, g.depth));
            let _ = write!(s, "{own:?} {group:?}");
            let images: Vec<u64> = l.instances.par_iter().map(|i| print_of(&i.image)).collect();
            for (i, print) in l.instances.iter().zip(images) {
                let _ = write!(s, " {print} {} {:?}", i.len, i.mark);
            }
        }
        for Sound { clip, start, volume, muted, .. } in &shot.sounds {
            let _ = write!(s, " {} {start} {volume} {muted}", clip.name);
        }
        if let Some(look) = self.look_of(shot) {
            let _ = write!(s, " {:?}", plain(look, self, 0));
        }
        super::part::key_of("shot", &s)
    }

    /// A shot of another project the way it has to be to be one of this one:
    /// with the groups and the look that it has there. It keeps its key.
    fn bring(&mut self, from: &Project, shot: &Shot) -> Shot {
        let mut shot = Shot { id: new_id(), home: None, ..shot.clone() };
        for l in shot.layers.iter_mut().filter(|l| l.group.is_some()) {
            let there = l.group.and_then(|g| from.group(g));
            Arc::make_mut(l).group = there.map(|g| match self.groups.iter().find(|o| o.name == g.name) {
                Some(o) => o.id,
                None => {
                    self.groups.push(Group { id: new_id(), ..g.clone() });
                    self.groups[self.groups.len() - 1].id
                }
            });
        }
        shot.look = from.look_of(&shot).and_then(|look| {
            let own = plain(look, from, 0);
            let same = self.looks.iter().find(|o| plain(o, self, 0) == own).map(|o| o.id);
            same.or_else(|| self.adopt_look(from, look.id))
        });
        shot
    }

    /// The shots with these keys as a project of their own, with all that they
    /// need. Slow if they have sounds.
    pub fn parcel(&self, keys: &[u64]) -> Project {
        let mut out =
            Project { background: self.background, ..Project::new(&self.name, self.width, self.height, 24.0) };
        out.fps = self.fps;
        let mut clips: HashMap<u64, Arc<Clip>> = HashMap::new();
        // Nobody else has our disk.
        let inside = |c: &Arc<Clip>| match c.path().map(std::fs::read) {
            Some(Ok(bytes)) => Arc::new(Clip::new(&c.name, bytes)),
            _ => c.clone(),
        };
        let mut shots = Vec::new();
        for shot in keys.iter().filter_map(|k| self.shots.iter().find(|s| s.key == *k)) {
            let mut shot = out.bring(self, shot);
            for s in &mut shot.sounds {
                s.clip = clips.entry(s.clip.id).or_insert_with(|| inside(&s.clip)).clone();
            }
            shots.push(Arc::new(shot));
        }
        if !shots.is_empty() {
            out.shots = shots;
        }
        out
    }

    /// The same shots for a project of another size and speed. Slow if the size
    /// is another one. An error only if it was cancelled.
    pub fn fitted(&self, to: &Project, progress: &Progress) -> Result<Project, String> {
        let size = (to.width, to.height);
        let same = (self.width, self.height) == size;
        let mut out = if same { self.clone() } else { onto(size).run(self, progress)?.0 };
        if self.fps != to.fps {
            let k = to.fps as f64 / self.fps as f64;
            out.shots.iter_mut().for_each(|s| Arc::make_mut(s).stretch(k));
            for l in out.looks.iter_mut().chain(&mut out.node_groups) {
                Arc::make_mut(l).stretch_keys(k);
            }
            out.fps = to.fps;
        }
        Ok(out)
    }

    /// Takes new shots over from a parcel that was [`Project::fitted`]. Each
    /// comes after the one that it is after in the film. Returns what there is
    /// to say about it.
    pub(super) fn unpack(&mut self, parcel: Option<&Project>, takes: &[Take]) -> Vec<String> {
        let mut say = Vec::new();
        let mut done: Vec<u64> = Vec::new();
        for (i, t) in takes.iter().enumerate().filter(|(_, t)| t.new) {
            let key = t.which.key;
            if done.contains(&key) {
                continue;
            }
            done.push(key);
            let place = |p: &Project, t: &Take| p.shots.iter().position(|s| s.key == t.which.key);
            if place(self, t).is_some() {
                say.push(format!("“{}” is in the scene already. It was left as it is.", t.which.name));
                continue;
            }
            let Some((from, shot)) = parcel.and_then(|p| Some((p, p.shots.iter().find(|s| s.key == key)?))) else {
                say.push(format!("“{}” did not come along.", t.which.name));
                continue;
            };
            let before = takes[..i].iter().rev().find_map(|o| place(self, o)).map(|i| i + 1);
            let after = || takes[i + 1..].iter().find_map(|o| place(self, o));
            let at = before.or_else(after).unwrap_or(self.shots.len());
            let mut shot = self.bring(from, shot);
            if self.shots.iter().any(|s| s.name.trim().eq_ignore_ascii_case(shot.name.trim())) {
                shot.name = self.copy_name_at(&shot.name, at);
            }
            self.shots.insert(at, Arc::new(shot));
        }
        say
    }

    /// The shots of this film that their scenes have by now, by their ids, with
    /// the clips that they are there.
    pub(super) fn given(&self) -> HashMap<u64, (Arc<Linked>, Vec<Which>)> {
        let mine = self.shots.iter().filter(|s| s.home.is_some());
        mine.filter_map(|s| Some((s.id, self.given_as(s)?))).collect()
    }

    fn given_as(&self, shot: &Shot) -> Option<(Arc<Linked>, Vec<Which>)> {
        let home = self.home_of(shot)?;
        let pieces = home.extent().pieces;
        let mut list: Vec<Which> = pieces.iter().map(|p| &p.which).filter(|w| w.key == shot.key).cloned().collect();
        // It is still drawn there, even if it is not in the film of the scene.
        if list.is_empty() && home.loaded()?.spare.contains_key(&shot.key) {
            list.push(Which { key: shot.key, nth: 0, name: shot.name.clone() });
        }
        (!list.is_empty()).then(|| (home.clone(), list))
    }

    /// A name for a new shot of a scene that is put on a track of the film at a
    /// frame: a number between those that are around it in the scene.
    pub fn name_for(&self, scene: &Linked, track: &Track, at: u32) -> Option<String> {
        let mut there = Project::clone(&scene.loaded()?.project);
        let mut last = None;
        for s in &track.strips {
            // Others that are new belong there as well.
            let own = match s.source {
                Source::Shot(id) => self.shot_by_id(id).filter(|s| s.home == Some(scene.id)),
                _ => None,
            };
            let key = match &s.source {
                Source::Part(o) if o.scene.id == scene.id => Some(o.which.key),
                Source::Linked(l) if l.id == scene.id => l.extent().pieces.last().map(|p| p.which.key),
                _ => own.map(|s| s.key),
            };
            let place = |there: &Project, key| there.shots.iter().position(|s| Some(s.key) == key);
            if let Some(own) = own.filter(|_| place(&there, key).is_none()) {
                let i = place(&there, last).map_or(0, |i| i + 1);
                there.shots.insert(i, own.clone());
            }
            if s.end() <= at {
                last = key.filter(|_| place(&there, key).is_some()).or(last);
            }
        }
        let i = there.shots.iter().position(|s| Some(s.key) == last).map_or(0, |i| i + 1);
        // Those that are somewhere else have their names as well.
        let away = |s: &&Arc<Shot>| s.home == Some(scene.id) && there.shots.iter().all(|o| o.key != s.key);
        let away: Vec<Arc<Shot>> = self.shots.iter().filter(away).cloned().collect();
        there.shots.extend(away);
        Some(there.shot_name_at(i))
    }

    /// A name for a shot that gets this place in the list and comes after
    /// another one. If that was drawn for a scene, it is one of the scene.
    pub fn name_after(&self, shot: &Shot, at: usize, near: Option<u64>) -> String {
        let of_scene = || {
            let (home, cut) = (self.home_of(shot)?, self.cut()?);
            let (place, start) = cut.end_of_shot(shot.id, near)?;
            self.name_for(home, cut.track(place), start)
        };
        of_scene().unwrap_or_else(|| self.shot_name_at(at))
    }

    /// What the film shows instead of a shot that its scene has taken.
    pub fn given_source(&self, shot: &Shot) -> Option<Source> {
        let (scene, list) = self.given_as(shot)?;
        Some(Source::Part(Arc::new(Part::new(scene, list[0].clone()))))
    }

    /// Whether the scene that a shot was drawn for has taken it. What there is
    /// of it here is a copy that nothing happens to any more.
    pub fn is_given(&self, shot: &Shot) -> bool {
        shot.home.is_some() && self.given_as(shot).is_some()
    }

    /// Notes about shots that a scene has taken are about that from then on.
    pub(super) fn give_notes(&mut self, given: &HashMap<u64, (Arc<Linked>, Vec<Which>)>) -> bool {
        let mut any = false;
        for (id, (scene, list)) in given {
            let Some(shot) = self.shot_by_id(*id).cloned() else { continue };
            for i in 0..self.notes.len() {
                let n = &self.notes[i];
                if n.scene.is_none() && n.shot.key == shot.key {
                    let shot = list[0].clone();
                    self.notes[i] = Arc::new(Note { shot, ..self.note_for(scene, n) });
                    any = true;
                }
            }
        }
        any
    }

    /// A note about one of our own shots as one for the scene that gets it.
    pub(super) fn note_for(&self, scene: &Arc<Linked>, n: &Note) -> Note {
        let e = scene.extent();
        let (k, to) = (onto(e.size).factor(self), onto(e.size).way(self));
        let mut n = Note { scene: Some(scene.clone()), ..n.clone() };
        n.frame = (n.frame as f64 * e.rate(self.fps)).round() as u32;
        for [x, y, w] in n.strokes.iter_mut().flat_map(|s| &mut s.points) {
            ((*x, *y), *w) = (to.apply(*x, *y), *w * k);
        }
        n
    }

    /// Before the cut of a scene is sent: where the film shows the scene as one
    /// clip, it is broken up. That clip would show something else once the scene
    /// has the new cut. True if there was something to do.
    pub fn open_up(&mut self, scene: &Arc<Linked>) -> bool {
        let own: Vec<u64> = self.shots.iter().filter(|s| s.home == Some(scene.id)).map(|s| s.id).collect();
        let (now, fps) = (self.cut, self.fps);
        let mut any = false;
        for (i, cut) in self.cuts.iter_mut().enumerate() {
            let has = |c: &Cut| c.strips().any(|(_, s)| matches!(s.source, Source::Shot(id) if own.contains(&id)));
            let one = |s: &Strip| matches!(&s.source, Source::Linked(l) if l.id == scene.id);
            let ids: Vec<u64> = cut.strips().filter(|(_, s)| one(s)).map(|(_, s)| s.id).collect();
            if ids.is_empty() || !(i == now || has(cut)) {
                continue;
            }
            let cut = Arc::make_mut(cut);
            // Nothing that can be seen changes, so it is all the same if a track
            // is locked.
            let locked: Vec<bool> = cut.tracks_mut().map(|t| std::mem::take(&mut t.locked)).collect();
            any |= !cut.break_up(&ids, fps).is_empty();
            cut.tracks_mut().zip(locked).for_each(|(t, l)| t.locked = l);
        }
        any
    }
}

impl Cut {
    /// Clips of our own shots become clips of the scenes that have them now.
    pub(super) fn give(&mut self, p: &Project, given: &HashMap<u64, (Arc<Linked>, Vec<Which>)>) {
        // The film shows the same as before, so it is all the same if a track is
        // locked.
        let locked: Vec<bool> = self.tracks_mut().map(|t| std::mem::take(&mut t.locked)).collect();
        for (id, (scene, list)) in given {
            let ours: Vec<u64> =
                self.strips().filter(|(_, s)| s.source == Source::Shot(*id)).map(|(_, s)| s.id).collect();
            if ours.is_empty() {
                continue;
            }
            // A clip of the whole scene shows it already.
            let extent = scene.extent();
            let piece = extent.pieces.iter().find(|p| p.which == list[0]);
            let covers = |s: &Strip| {
                let (used, rate) = (s.used(), extent.rate(p.fps));
                let there = |p: &super::Piece| used.start * rate < p.end() as f64 && used.end * rate > p.at as f64;
                matches!(&s.source, Source::Linked(l) if l.id == scene.id) && piece.is_some_and(there)
            };
            if self.strips().any(|(_, s)| covers(s)) {
                self.remove(&ours, true);
                continue;
            }
            let looks = self.looks_for(&Source::Linked(scene.clone()));
            let mut nth = HashMap::new();
            for id in ours {
                let video = self.find(id).is_some_and(|f| f.0.video);
                let n = nth.entry(video).or_insert(0);
                let which = list[(*n).min(list.len() - 1)].clone();
                *n += 1;
                let Some(s) = self.strip_mut(id) else { continue };
                s.source = Source::Part(Arc::new(Part::new(scene.clone(), which)));
                s.looks = looks;
            }
            self.know(scene, list.iter().cloned());
        }
        self.tracks_mut().zip(locked).for_each(|(t, l)| t.locked = l);
    }
}

/// Reads the shots that come with a letter. Slow.
pub fn read(path: &Path) -> Result<Project, String> {
    crate::file::load_letter(path).map(|l| l.1).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::linked::tests::*;
    use super::super::{Edge, Letter, Place, Stroke, Trim};
    use super::*;
    use crate::comp::{Looks, Source as Of, Value};
    use crate::file;
    use crate::geom::IRect;

    fn open(path: &Path) -> Arc<Linked> {
        Arc::new(Linked::open(path).unwrap())
    }

    fn id(p: &Project, i: usize) -> u64 {
        p.film().video[0].strips[i].id
    }

    /// Draws a shot for a scene and puts it into the film.
    fn add(p: &mut Project, l: &Linked, shot: Arc<Shot>, at: u32) {
        let shot = Arc::new(Shot { home: Some(l.id), ..(*shot).clone() });
        let strip = Strip::of_shot(&shot, at);
        p.film_mut();
        p.shots.push(shot);
        p.film_mut().place(vec![(Place::video(0), strip)], true);
    }

    fn break_up(p: &mut Project, i: usize) {
        let (one, fps) = (id(p, i), p.fps);
        p.film_mut().break_up(&[one], fps);
        p.follow_shots();
    }

    /// All of the way: the film writes a file, and the scene takes what is in it
    /// and is saved.
    fn send(p: &mut Project, l: &Arc<Linked>, scene: &mut Project, path: &Path) -> Vec<String> {
        let letter = p.film().draft(p, l).letter("Feature", String::new());
        p.open_up(l);
        let sent = letter.send(p, path).unwrap();
        let got = Letter::read(&sent).unwrap();
        assert!(got.says(&p.film().draft(p, l)), "{got:?}");
        let parcel = (!got.new.is_empty()).then(|| read(&sent).unwrap().fitted(scene, &Progress::default()).unwrap());
        assert_eq!(got.new.len(), parcel.as_ref().map_or(0, |p| p.shots.len()));
        assert!(got.clone().only(false, true).new.is_empty());
        let say = scene.take_letter(&got, parcel.as_ref(), true, true);
        save(scene, path);
        say
    }

    fn follow(p: &mut Project) {
        p.refresh_scenes(None);
        p.follow_shots();
    }

    fn same_film(a: &Project, b: &Project) {
        assert_eq!(a.film().len(), b.film().len());
        (0..a.film().len()).for_each(|f| assert!(px(a, f) == px(b, f), "{f}"));
    }

    fn frames(p: &Project) -> Vec<Vec<crate::image::Px>> {
        (0..p.film().len()).map(|f| px(p, f)).collect()
    }

    fn names(p: &Project) -> Vec<&str> {
        p.shots.iter().map(|s| &*s.name).collect()
    }

    #[test]
    fn a_shot_that_is_drawn_in_the_film_becomes_one_of_the_scene() {
        let dir = Folder::new("parcel");
        let path = dir.at("SC010.anima");
        let mut s = scene(6, 7);
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        p.shots.clear();
        break_up(&mut p, 0);
        add(&mut p, &l, shot("new", 40, 4), 6);
        // A locked track is no reason to go on showing the old one.
        p.film_mut().video[0].locked = true;
        let before = p.clone();
        let d = p.film().draft(&p, &l);
        assert_eq!(d.changes(), ["“new” is new, after “a” (4 frames)."]);
        assert!(send(&mut p, &l, &mut s, &path).is_empty());
        assert_eq!((names(&s), s.cuts.len(), s.film().len()), (vec!["a", "new", "b"], 2, 17));
        same_film(&before, &s);
        // The film finds it there. Its own one stays, but it is not shown.
        follow(&mut p);
        same_film(&before, &p);
        let shown: Vec<_> = p.film().strips().map(|(_, s)| (s.title(&p).to_owned(), s.whole)).collect();
        assert_eq!(shown, ["a", "new", "b"].map(|n| (format!("SC010 · {n}"), true)));
        assert!(p.is_given(&p.shots[0]) && p.film().new_parts(&l).is_empty());
        assert!(!p.film().draft(&p, &l).is_news() && !p.follow_shots());
        assert!(p.film().video[0].locked, "it is still locked");
        // From now on it changes with the scene, and has the length it has there.
        s.shot_mut(1).layers = shot("", 80, 5).layers.clone();
        s.follow_shots();
        save(&s, &path);
        follow(&mut p);
        assert_eq!(p.film().len(), 18);
        same_film(&p, &s);
        // Still drawn there but not in its film any more, it is still ours.
        let gone = s.shots[1].id;
        s.film_mut().forget_shot(gone);
        save(&s, &path);
        let mut q = before;
        follow(&mut q);
        assert!(q.is_given(&q.shots[0]) && q.film().strips().all(|(_, s)| s.source.scene().is_some()));
        assert_eq!(q.film().draft(&q, &l).changes(), ["“new” is still in."]);
    }

    #[test]
    fn a_scene_that_was_one_clip_stays_in_step_with_what_was_sent() {
        let dir = Folder::new("one-clip");
        let path = dir.at("a.anima");
        for round in 0..3 {
            let mut s = scene(6, 7);
            save(&s, &path);
            let l = open(&path);
            let mut p = film(&[&l]);
            let (q, one) = (p.clone(), id(&p, 0));
            if round != 1 {
                p.film_mut().trim(&q, one, Edge::Start, 8, Trim::Ripple);
            }
            if round > 0 {
                let end = p.film().len();
                add(&mut p, &l, shot("new", 40, 4), end);
            }
            let (before, seen) = (p.clone(), frames(&p));
            send(&mut p, &l, &mut s, &path);
            follow(&mut p);
            assert!(seen == frames(&p) && seen == frames(&s), "{round}");
            assert!(!p.film().draft(&p, &l).is_news() && p.film().new_parts(&l).is_empty());
            // Somebody has put the scene together again before it was taken: no
            // shot is there twice.
            let mut q = before;
            q.open_up(&l);
            let part = q.film().strips().map(|(_, s)| s.clone()).find(|s| s.source.scene().is_some()).unwrap();
            let c = q.clone();
            q.film_mut().put_together(&c, &l, &[part.id]);
            follow(&mut q);
            same_film(&q, &s);
        }
    }

    #[test]
    fn whatever_is_cut_and_drawn_in_the_film_is_the_same_in_the_scene() {
        let dir = Folder::new("new-many");
        let path = dir.at("a.anima");
        let mut n = 11u64;
        let mut random = |most: usize| {
            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (n >> 33) as usize % most
        };
        for round in 0..100 {
            let mut s = scene(5, 6);
            s.shots.push(shot("c", 11, 3));
            save(&s, &path);
            let l = open(&path);
            let mut p = film(&[&l]);
            p.media.push(Source::Linked(l.clone()));
            if round % 4 > 0 {
                break_up(&mut p, 0);
            }
            for time in 0..2 {
                for step in 0..2 + random(5) {
                    let (q, count) = (p.clone(), p.film().video[0].strips.len());
                    let one = id(&p, random(count));
                    let start = p.film().strip(one).unwrap().start;
                    // See `new_shots_for_a_scene_that_is_not_in_the_film`.
                    let linked = |s: &Strip| s.id != one && matches!(s.source, Source::Linked(_));
                    let stays = p.film().apart(l.id).is_some() || p.film().strips().any(|(_, s)| linked(s));
                    let cut = p.film_mut();
                    match random(8) {
                        0 => _ = cut.trim(&q, one, Edge::Start, random(5) as i64 - 2, Trim::Ripple),
                        1 => _ = cut.trim(&q, one, Edge::End, random(7) as i64 - 4, Trim::Ripple),
                        2 if count > 1 && stays => _ = cut.remove(&[one], true),
                        // A clip that the scene plays faster has no more frames for
                        // the film than those that are seen there.
                        3 if time > 0 => cut.set_speed(&[one], 2.0, true),
                        3 => cut.set_speed(&[one], [0.5, 2.0, -1.0][random(3)], true),
                        4 => _ = cut.split_at(None, start + 2),
                        5 => cut.shift(&[one], random(20) as i64 - 10, (0, 0), true),
                        _ => {
                            let name = ["a", "x", "y"][random(3)];
                            let first = 100 + (round * 40 + time * 20 + step) as u32 % 100;
                            add(&mut p, &l, shot(name, first, 2 + random(4) as u32), start);
                        }
                    }
                }
                while let Some(gap) = (0..p.film().len()).find(|f| p.film().video[0].at(*f).is_none()) {
                    p.film_mut().remove_gap(Place::video(0), gap);
                }
                let draft = p.film().draft(&p, &l);
                let what = draft.changes();
                let seen = frames(&p);
                let strips = |p: &Project| {
                    let one = |s: &Strip| {
                        format!("{} {}+{} from {} x{} {}", s.title(p), s.start, s.len, s.from, s.speed, s.whole)
                    };
                    p.film().strips().map(|(_, s)| one(s)).collect::<Vec<_>>()
                };
                let old = strips(&p);
                assert!(send(&mut p, &l, &mut s, &path).is_empty(), "{round}: {what:?}");
                let there = frames(&s);
                let other: Vec<usize> = (0..seen.len()).filter(|f| there.get(*f) != Some(&seen[*f])).collect();
                assert!(
                    seen == there,
                    "{round}: {other:?} of the scene after {what:?} {old:#?} {:#?} {:#?} {:#?}",
                    strips(&s),
                    draft.was,
                    draft.takes
                );
                follow(&mut p);
                assert!(
                    seen == frames(&p),
                    "{round}: the film after {what:?} {old:#?} {:#?} {:#?}",
                    strips(&p),
                    strips(&s)
                );
                let now = p.film().draft(&p, &l);
                let (here, there) = (strips(&p), strips(&s));
                assert!(!now.is_news(), "{round}: {:?} after {what:?} {old:#?} {here:#?} {there:#?}", now.changes());
                assert!(p.film().new_parts(&l).is_empty() && !p.follow_shots(), "{round}");
            }
        }
    }

    #[test]
    fn new_shots_for_a_scene_that_is_not_in_the_film() {
        let dir = Folder::new("absent");
        let path = dir.at("a.anima");
        let mut s = scene(6, 7);
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        p.media.push(Source::Linked(l.clone()));
        add(&mut p, &l, shot("x", 40, 4), 0);
        let old = p.film().video[0].strips[1].id;
        p.film_mut().remove(&[old], true);
        // They come after what the scene has, which stays as it is.
        assert_eq!(p.film().draft(&p, &l).changes(), ["“x” is new, after “b” (4 frames)."]);
        let seen = frames(&p);
        assert!(send(&mut p, &l, &mut s, &path).is_empty());
        assert_eq!((names(&s), lengths(&s)), (vec!["a", "b", "x"], vec![(0, 6), (6, 7), (13, 4)]));
        follow(&mut p);
        assert!(seen == frames(&p));
        // And nobody has thrown the others out.
        assert!(!p.film().draft(&p, &l).is_news(), "{:?}", p.film().draft(&p, &l).changes());
    }

    #[test]
    fn a_new_shot_gets_the_size_and_the_speed_of_its_scene() {
        let dir = Folder::new("other-kind");
        let path = dir.at("a.anima");
        for (fps, size) in [(12.0, (W, H)), (24.0, (W * 2, H * 2)), (48.0, (W, H))] {
            let mut s = Project { fps, ..scene(6, 8) };
            (s.width, s.height) = size;
            save(&s, &path);
            let l = open(&path);
            let mut p = film(&[&l]);
            break_up(&mut p, 0);
            let mut new = (*shot("new", 40, 8)).clone();
            let rect = IRect::new(0, 0, W as i32, H as i32);
            for (i, image) in new.layer_mut(0).instances.iter_mut().enumerate() {
                // Held for two frames, so that nothing is lost at half the speed.
                image.image = Arc::new(Image::from_pixels(rect, &vec![[i as u8 / 2 * 9, 60, 9, 255]; rect.area()]));
            }
            new.camera.set(0, crate::camera::Pose::default());
            let at = p.film().video[0].strips[0].end();
            add(&mut p, &l, Arc::new(new), at);
            let mut n = Note::new(p.film().pin(&p, at + 4).unwrap());
            (n.text, n.strokes) = ("Here".into(), vec![Stroke { colour: [9; 3], points: vec![[10.0, 6.0, 2.0]] }]);
            assert_eq!((n.scene.is_none(), n.frame), (true, 4));
            p.notes.push(Arc::new(n));
            let before = p.clone();
            assert!(send(&mut p, &l, &mut s, &path).is_empty());
            let rate = fps / 24.0;
            let got = &s.shots[1];
            assert_eq!((names(&s), got.len()), (vec!["a", "new", "b"], (8.0 * rate) as u32), "{fps}");
            assert_eq!(s.film().len(), before.film().len() * fps as u32 / 24);
            // The note is on the same picture, at the same place of it.
            let (note, k) = (&s.notes[0], size.0 as f32 / W as f32);
            assert_eq!((note.shot.key, note.frame), (got.key, (4.0 * rate) as u32));
            assert_eq!(note.strokes[0].points, [[10.0 * k, 6.0 * k, 2.0 * k]]);
            follow(&mut p);
            assert_eq!(lengths(&before), lengths(&p));
            for f in 0..p.film().len() {
                let near = |(a, b): (&crate::image::Px, &crate::image::Px)| (0..4).all(|i| a[i].abs_diff(b[i]) < 2);
                assert!(px(&before, f).iter().zip(&px(&p, f)).all(near), "{fps} {size:?}: {f}");
            }
            assert!(!p.film().draft(&p, &l).is_news() && p.notes[0].is_about(&l));
        }
    }

    /// A shot with a look, a layer in a group, and a sound.
    fn rich(p: &mut Project, sound: &Path) -> Arc<Shot> {
        let mut look = crate::comp::Look::new("Glow");
        let own = Group::new("Lights", 3);
        let node = look.nodes.iter_mut().flat_map(|n| &mut n.values).find(|v| matches!(v, Value::Source(_)));
        node.into_iter().for_each(|v| *v = Value::Source(Of::Group(own.id)));
        let mut s = (*shot("Shot 010", 50, 3)).clone();
        s.look = Some(look.id);
        s.layer_mut(0).group = Some(own.id);
        s.insert_coloring(0, "Colour");
        s.duplicate_structure(1, Timing::Locked, true);
        s.sounds = vec![Sound::new(Arc::new(Clip::at(sound)), 1)];
        p.groups.push(own);
        p.looks.push(Arc::new(look));
        Arc::new(s)
    }

    #[test]
    fn a_new_shot_brings_all_that_it_needs() {
        let dir = Folder::new("needs");
        let (path, sound) = (dir.at("a.anima"), dir.at("bang.wav"));
        std::fs::write(&sound, [1, 2, 3]).unwrap();
        let mut s = scene(6, 7);
        (s.shot_mut(0).name, s.shot_mut(1).name) = ("Shot 010".into(), "Shot 020".into());
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        break_up(&mut p, 0);
        let new = rich(&mut p, &sound);
        let print = p.print(&new);
        add(&mut p, &l, new.clone(), 6);
        // One that is only the film's stays there.
        p.shots.push(shot("mine", 70, 2));
        let letter = p.film().draft(&p, &l).letter("Feature", String::new());
        assert_eq!(letter.new, [(new.key, print)]);
        let sent = letter.send(&p, &path).unwrap();
        // The sound is somewhere else for others.
        std::fs::remove_file(&sound).unwrap();
        let parcel = read(&sent).unwrap();
        assert_eq!((names(&parcel), parcel.print(&parcel.shots[0])), (vec!["Shot 010"], print));
        assert!(s.take_letter(&letter, Some(&parcel), true, true).is_empty());
        assert_eq!(names(&s), ["Shot 010", "Shot 015", "Shot 020"]);
        let got = &s.shots[1];
        let sounds: Vec<_> = got.sounds.iter().map(|s| (&*s.clip.name, s.clip.inside(), s.start)).collect();
        assert_eq!(sounds, [("bang.wav", Some(&[1u8, 2, 3][..]), 1)]);
        let group = s.groups.iter().find(|g| g.name == "Lights").unwrap().id;
        assert!(got.layers.iter().any(|l| l.group == Some(group)) && s.look_of(got).unwrap().name == "Glow");
        // The same once more: nothing that is there is changed, and it does not
        // get a second one.
        let say = s.take_letter(&letter, Some(&parcel), true, true);
        assert_eq!(say, ["“Shot 010” is in the scene already. It was left as it is."]);
        assert_eq!((s.shots.len(), s.looks.len()), (3, 1));
        let mut other = file::load(&path).unwrap();
        assert_eq!(other.take_letter(&letter, None, true, true), ["“Shot 010” did not come along."]);
        assert_eq!((other.shots.len(), other.film().len()), (2, 13));
    }

    #[test]
    fn a_new_shot_gets_a_number_that_fits_into_the_scene() {
        let dir = Folder::new("numbers");
        let path = dir.at("a.anima");
        let mut s = scene(6, 7);
        (s.shot_mut(0).name, s.shot_mut(1).name) = ("Shot 010".into(), "Shot 020".into());
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        let name = |p: &Project, at: u32| p.name_for(&l, &p.film().video[0], at).unwrap();
        assert_eq!((name(&p, 0), name(&p, 13)), ("Shot 005".into(), "Shot 030".into()));
        break_up(&mut p, 0);
        assert_eq!((name(&p, 0), name(&p, 6), name(&p, 13)), ("Shot 005".into(), "Shot 015".into(), "Shot 030".into()));
        add(&mut p, &l, shot("Shot 015", 40, 4), 6);
        assert_eq!((name(&p, 6), name(&p, 10)), ("Shot 012".into(), "Shot 017".into()));
        // The next one that is drawn after it is for the same scene.
        assert_eq!(p.name_after(&p.shots[1], 2, None), "Shot 017");
        let film = Shot { home: None, ..(*p.shots[1]).clone() };
        assert_eq!(p.name_after(&film, 2, None), p.shot_name_at(2));
    }

    #[test]
    fn what_a_shot_looks_like_has_a_number() {
        let dir = Folder::new("print");
        let (path, sound) = (dir.at("p.anima"), dir.at("bang.wav"));
        let mut p = scene(3, 4);
        let new = rich(&mut p, &sound);
        p.shots.push(new);
        file::save(&p, &path).unwrap();
        let q = file::load(&path).unwrap();
        let prints = |p: &Project| p.shots.iter().map(|s| p.print(s)).collect::<Vec<_>>();
        let old = prints(&p);
        assert!(old == prints(&q) && old == prints(&file::open(&path, None).unwrap()));
        assert!(old[0] != old[1] && old[1] != old[2]);
        type Change = fn(&mut Shot);
        let lines = p.shots[2].layers.iter().position(|l| l.instances.len() == 3).unwrap();
        assert_eq!(lines, 1);
        let changes: [Change; 6] = [
            |s| s.name.push('!'),
            |s| s.marks = Some((0, 1)),
            |s| s.layer_mut(0).opacity = 0.5,
            |s| s.layer_mut(1).instances[1].len = 2,
            |s| s.sounds.clear(),
            |s| {
                let mut img = (*s.layers[1].instances[0].image).clone();
                img.update_tiles(IRect::new(1, 1, 2, 2), |_, px| px[0] = [1, 2, 3, 255]);
                s.layer_mut(1).instances[0].image = Arc::new(img);
            },
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut q = p.clone();
            change(q.shot_mut(2));
            assert_ne!(prints(&q)[2], old[2], "{i}");
        }
        let mut q = p.clone();
        let look = p.shots[2].look.unwrap();
        q.look_mut(look).unwrap().nodes.pop();
        assert_ne!(prints(&q)[2], old[2]);
    }

    #[test]
    fn the_scene_that_a_shot_is_for_is_kept() {
        let dir = Folder::new("home");
        let (path, other, film_path) = (dir.at("a.anima"), dir.at("b.anima"), dir.at("film.anima"));
        save(&scene(2, 3), &path);
        save(&scene(3, 3), &other);
        let (a, b) = (open(&path), open(&other));
        let mut p = film(&[&a, &b]);
        let version = |p: &Project| {
            file::save(p, &film_path).unwrap();
            file::load(&film_path).unwrap()
        };
        assert!(version(&p).shots.iter().all(|s| s.home.is_none()));
        add(&mut p, &b, shot("new", 40, 4), 5);
        let q = version(&p);
        let home = |p: &Project| p.home_of(p.shots.last().unwrap()).map(|l| l.name.clone());
        assert_eq!((home(&p), home(&q)), (Some("b".into()), Some("b".into())));
        // It goes along when the scene is somewhere else, and with a copy.
        let l = p.home_of(&p.shots[1]).unwrap().clone();
        p.replace_media(&Source::Linked(l), &Source::Linked(open(&path)));
        assert_eq!(home(&p), Some("a".into()));
        assert_eq!(p.shots[1].duplicate().home, p.shots[1].home);
        // Without the scene it is one of the film.
        let gone = p.shots[1].home;
        p.film_mut()
            .tracks_mut()
            .for_each(|t| t.strips.retain(|s| s.source.scene().is_none_or(|l| Some(l.id) != gone)));
        p.media.clear();
        assert_eq!((home(&p), home(&version(&p))), (None, None));
    }

    #[test]
    fn looks_that_are_left_out_stay_so_when_a_shot_is_given_away() {
        let dir = Folder::new("give-looks");
        let path = dir.at("a.anima");
        let mut s = scene(6, 7);
        save(&s, &path);
        let l = open(&path);
        let mut p = film(&[&l]);
        break_up(&mut p, 0);
        for s in p.film_mut().tracks_mut().flat_map(|t| &mut t.strips) {
            Arc::make_mut(s).looks = Looks::None;
        }
        // Twice in the film, it is two clips there as well.
        add(&mut p, &l, shot("new", 40, 4), 0);
        let again = Strip::of_shot(p.shots.last().unwrap(), 10);
        p.film_mut().place(vec![(Place::video(0), again)], true);
        assert_eq!(p.film().draft(&p, &l).changes()[0], "“new” is new, at the start (4 frames).");
        let before = p.clone();
        send(&mut p, &l, &mut s, &path);
        follow(&mut p);
        same_film(&before, &p);
        assert!(p.film().strips().all(|(_, s)| s.looks == Looks::None && s.source.scene().is_some()));
        assert!(p.film().new_parts(&l).is_empty() && !p.film().draft(&p, &l).is_news());
    }
}

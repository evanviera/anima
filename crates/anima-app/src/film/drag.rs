//! What the pointer does on the tracks.
//!
//! While something is dragged, each step begins again with the film as it was
//! when the button went down. So nothing is lost by dragging too far, and all
//! of it is one step to undo.

use super::timeline::{dissolve_rect, paint_edge, volume_at, volume_y, wave_rect, Grid};
use super::{timecode, Do, Tool};
use crate::app::App;
use crate::commands::{self, Cmd};
use crate::{shots, theme};
use anima_core::doc::new_id;
use anima_core::film::{Cut, Edge, Place, Source, Strip, Trim};
use anima_core::keyed::{Ease, Key};
use anima_core::Project;
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Modifiers, PointerButton, Pos2, Rect, Sense, Stroke};
use egui::{StrokeKind, Ui};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// This close things snap together, in points.
const NEAR: f32 = 9.0;

/// What is under the pointer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    /// A dissolve, by the strip it leads to.
    Joint(u64),
    Edge(u64, Edge),
    /// The handle for the fade at the start or the end.
    Fade(u64, usize),
    /// The line for the volume, or one of its keys.
    Volume(u64, Option<i32>),
    Strip(u64),
    Gap(Place, u32),
    Nothing,
}

enum What {
    /// Only a click so far.
    Click,
    Move {
        ids: Vec<u64>,
        at: Place,
        copies: Vec<(Place, Strip)>,
    },
    Trim {
        id: u64,
        edge: Edge,
        ids: Vec<u64>,
    },
    Stretch {
        id: u64,
        edge: Edge,
        ids: Vec<u64>,
    },
    Slip {
        id: u64,
        ids: Vec<u64>,
    },
    Slide {
        id: u64,
        ids: Vec<u64>,
    },
    Fade {
        id: u64,
        side: usize,
    },
    Volume {
        id: u64,
        key: Option<i32>,
    },
    Joint {
        id: u64,
    },
    Marquee {
        base: Vec<u64>,
    },
    Zoom,
    Pan {
        scroll: f32,
    },
}

pub struct Live {
    what: What,
    hit: Hit,
    from: Pos2,
    /// Where the pointer was last seen. It can be let go outside of the window.
    at: Pos2,
    /// The frame that was pressed on.
    start: f64,
    before: Arc<Cut>,
    /// What there is again after Escape, with what was selected.
    back: Arc<Cut>,
    selected: Vec<u64>,
    pub moved: bool,
    /// The film has been changed.
    applied: bool,
    /// What to write next to the pointer.
    say: String,
    /// Where it has snapped to.
    line: Option<u32>,
}

impl Live {
    /// The film was changed by something else after the button went down.
    pub fn begin_with(&mut self, before: &Arc<Cut>, now: &Arc<Cut>) {
        if !self.applied && Arc::ptr_eq(&self.before, before) {
            (self.before, self.back) = (now.clone(), now.clone());
        }
    }

    /// The frames before and after what is being trimmed.
    pub fn sides(&self, cut: &Cut) -> Option<(Option<u32>, Option<u32>)> {
        let of = |id: u64| {
            let (at, i) = cut.find(id).filter(|(at, _)| at.video)?;
            Some((cut.track(at), i))
        };
        let shows = |t: &anima_core::film::Track, f: Option<u32>| f.filter(|f| t.at(*f).is_some());
        match &self.what {
            What::Trim { id, edge, .. } | What::Stretch { id, edge, .. } => {
                let (t, i) = of(*id)?;
                let s = &t.strips[i];
                let at = if *edge == Edge::Start { s.start } else { s.end() };
                Some((shows(t, at.checked_sub(1)), shows(t, Some(at))))
            }
            What::Slip { ids, .. } => {
                let (t, i) = ids.iter().find_map(|id| of(*id))?;
                let s = &t.strips[i];
                Some((Some(s.start), Some(s.end() - 1)))
            }
            What::Slide { ids, .. } => {
                let (t, i) = ids.iter().find_map(|id| of(*id))?;
                let s = &t.strips[i];
                Some((shows(t, s.start.checked_sub(1)), shows(t, Some(s.end()))))
            }
            _ => None,
        }
    }
}

/// Does something to these strips alone, even if others are linked to them.
pub fn only<R>(cut: &mut Cut, ids: &[u64], f: impl FnOnce(&mut Cut) -> R) -> R {
    let ids: HashSet<u64> = ids.iter().copied().collect();
    let links = |own: bool| -> HashSet<u64> {
        let some = cut.strips().filter(|(_, s)| ids.contains(&s.id) == own);
        some.filter_map(|(_, s)| s.link).collect()
    };
    // Two of three may still belong together: they get a number of their own.
    let (mine, rest) = (links(true), links(false));
    let new: HashMap<u64, u64> = mine.intersection(&rest).map(|l| (*l, new_id())).collect();
    let old: HashMap<u64, u64> = new.iter().map(|(old, new)| (*new, *old)).collect();
    let swap = |cut: &mut Cut, to: &HashMap<u64, u64>, which: &dyn Fn(&Strip) -> bool| {
        if to.is_empty() {
            return;
        }
        for s in cut.video.iter_mut().chain(&mut cut.audio).flat_map(|t| &mut t.strips) {
            if let Some(l) = s.link.and_then(|l| to.get(&l)).filter(|_| which(s)) {
                Arc::make_mut(s).link = Some(*l);
            }
        }
    };
    swap(cut, &new, &|s| ids.contains(&s.id));
    let r = f(cut);
    swap(cut, &old, &|_| true);
    r
}

/// Where a fade ends.
fn handle(g: &Grid, r: Rect, s: &Strip, side: usize) -> Pos2 {
    let w = (s.fade[side] as f32 * g.cell).clamp(9.0, (r.width() - 9.0).max(9.0));
    pos2(if side == 0 { r.left() + w } else { r.right() - w }, r.top() + 6.0)
}

fn has_handles(r: Rect) -> bool {
    r.width() > 44.0 && r.height() > 28.0
}

pub fn hit(tool: Tool, g: &Grid, cut: &Cut, pos: Pos2) -> Hit {
    let Some(row) = g.row_at(pos.y).filter(|r| cut.has_track(r.at)) else { return Hit::Nothing };
    let (track, f) = (cut.track(row.at), g.frame(pos.x));
    if f < 0.0 {
        return Hit::Nothing;
    }
    let trims = matches!(tool, Tool::Ripple | Tool::Roll | Tool::Stretch);
    let simple = tool == Tool::Select || trims;
    if simple {
        for (i, s) in track.strips.iter().enumerate() {
            let Some((from, len)) = track.dissolve(i) else { continue };
            let r = dissolve_rect(&row, g.x(from as f64)..=g.x((from + len) as f64));
            if r.contains(pos) && tool == Tool::Select {
                return Hit::Joint(s.id);
            }
        }
    }
    let rect = |s: &Strip| g.strip(row.at, s).expect("its track is there");
    if let Some(s) = track.at(f as u32) {
        let r = rect(s);
        if tool == Tool::Select && has_handles(r) {
            for side in [0, 1] {
                let h = handle(g, r, s, side);
                if (h - pos).abs().max_elem() < 6.5 {
                    return Hit::Fade(s.id, side);
                }
            }
        }
        let zone = 7.0_f32.min(r.width() / 3.0);
        let edge = if pos.x < r.center().x { Edge::Start } else { Edge::End };
        if trims || (simple && ((pos.x - r.left()).min(r.right() - pos.x) < zone)) {
            return Hit::Edge(s.id, edge);
        }
        let wave = wave_rect(r);
        if tool == Tool::Select && !row.at.video && wave.height() > 22.0 && r.width() > 24.0 {
            let key = |k: &&Key<f32>| {
                let c = pos2(r.left() + (k.frame as f32 + 0.5) * g.cell, volume_y(wave, k.value));
                c.distance(pos) < 7.0
            };
            if let Some(k) = s.volume.keys().iter().find(key) {
                return Hit::Volume(s.id, Some(k.frame));
            }
            let v = s.volume.at((f - s.start as f64) as i32);
            if (volume_y(wave, v) - pos.y).abs() < 4.0 {
                return Hit::Volume(s.id, None);
            }
        }
        return Hit::Strip(s.id);
    }
    if simple {
        // Just outside of a strip is good enough for its edge.
        for s in &track.strips {
            let r = rect(s);
            if (0.0..5.0).contains(&(r.left() - pos.x)) {
                return Hit::Edge(s.id, Edge::Start);
            }
            if (0.0..5.0).contains(&(pos.x - r.right())) {
                return Hit::Edge(s.id, Edge::End);
            }
        }
    }
    match track.gap(f as u32) {
        Some(gap) if gap.end != u32::MAX => Hit::Gap(row.at, f as u32),
        _ => Hit::Nothing,
    }
}

impl App {
    /// The strips that are changed together with one that was taken hold of.
    fn mates(&self, cut: &Cut, id: u64, alone: bool) -> Vec<u64> {
        let all = cut.linked(&[id]);
        if alone || !self.prefs.film.linked {
            vec![id]
        } else if self.film.selected.contains(&id) {
            let picked: HashSet<u64> = self.film.selected.iter().copied().collect();
            all.into_iter().filter(|i| picked.contains(i)).collect()
        } else {
            all
        }
    }

    /// Shifts a move so that something snaps: `frames` are those that move,
    /// `skip` the strips that move with them.
    fn snapped(&self, g: &Grid, cut: &Cut, skip: &[u64], frames: &[u32], by: i64) -> (i64, Option<u32>) {
        if !self.prefs.film.snap {
            return (by, None);
        }
        let mut to = vec![0, self.film.frame];
        to.extend(cut.markers.iter().map(|m| m.frame));
        to.extend(cut.marks.iter().flat_map(|(a, b)| [*a, b + 1]));
        let skip: HashSet<u64> = skip.iter().copied().collect();
        let still = cut.strips().filter(|(_, s)| !skip.contains(&s.id));
        to.extend(still.flat_map(|(_, s)| [s.start, s.end()]));
        let near = |t: &u32| frames.iter().map(|f| *t as i64 - *f as i64 - by).min_by_key(|d| d.abs());
        let best = to.iter().filter_map(|t| Some((near(t)?, *t))).min_by_key(|(d, _)| d.abs());
        match best {
            Some((d, t)) if d.abs() as f32 * g.cell < NEAR => (by + d, Some(t)),
            _ => (by, None),
        }
    }

    /// Changes the film from how it was before the drag.
    fn redo_drag(&mut self, label: &str, f: impl FnOnce(&Project, &mut Cut)) {
        let Some(live) = &self.film.view.live else { return };
        let mut cut = (*live.before).clone();
        f(&self.project, &mut cut);
        if cut != *self.cut() {
            let key = self.film.view.drag_key();
            self.edit_cut(label, key, |_, c| *c = cut);
            if let Some(live) = &mut self.film.view.live {
                live.applied = true;
            }
        }
    }

    /// Everything is as it was before the drag.
    pub fn drop_drag(&mut self) -> bool {
        if self.film.bin.carried.take().is_some() {
            return true;
        }
        if let Some(back) = self.film.view.ruler.take() {
            let key = self.film.view.drag_key();
            if self.history.is_open(key) {
                self.edit_cut("", key, |_, c| *c = (*back).clone());
                self.history.discard_last();
            }
            return true;
        }
        let Some(live) = self.film.view.live.take() else { return false };
        if live.applied {
            let key = self.film.view.drag_key();
            let back = live.back.clone();
            self.edit_cut("", key, |_, c| *c = (*back).clone());
            self.history.discard_last();
        }
        // Copies are gone again.
        if let What::Move { copies, .. } = &live.what {
            if !copies.is_empty() {
                self.film.selected = live.selected;
            }
        }
        true
    }

    pub(super) fn end_drag(&mut self) -> Option<Live> {
        let live = self.film.view.live.take()?;
        if live.applied && *live.back == *self.cut() {
            self.history.discard_last();
        }
        self.film.view.drags += 1;
        self.refresh_film_sound();
        Some(live)
    }
}

fn press(app: &mut App, g: &Grid, pos: Pos2, keys: Modifiers) {
    app.stop_film();
    app.film.on_source = false;
    app.film.view.drags += 1;
    let (cut, tool) = (app.cut(), app.film.tool);
    let on = hit(tool, g, &cut, pos);
    let start = g.frame(pos.x);
    let place = |id: u64| cut.find(id).map(|f| f.0);
    let free = |id: u64| cut.is_free(id);
    let (mut what, mut applied) = (What::Click, false);
    match (tool, on) {
        (Tool::Hand, _) => what = What::Pan { scroll: g.scroll },
        (Tool::Zoom, _) => what = What::Zoom,
        (Tool::Razor, Hit::Strip(id)) => {
            let (by, _) = app.snapped(g, &cut, &[], &[start.round() as u32], 0);
            let at = (start.round() as i64 + by).max(0) as u32;
            let ids = app.mates(&cut, id, keys.alt);
            app.split(if keys.shift { None } else { Some(ids) }, at);
        }
        (Tool::Razor, _) => {}
        (Tool::After, _) => {
            let row = g.row_at(pos.y);
            let from = |(at, s): &(Place, &Arc<Strip>)| {
                s.end() as f64 > start && !cut.track(*at).locked && (!keys.shift || row.is_some_and(|r| r.at == *at))
            };
            app.film.select(cut.strips().filter(from).map(|(_, s)| s.id).collect());
            if let (Some(row), false) = (row, app.film.selected.is_empty()) {
                what = What::Move { ids: app.film.selected.clone(), at: row.at, copies: Vec::new() };
            }
        }
        (Tool::Slip | Tool::Slide, Hit::Strip(id)) if free(id) => {
            if !app.film.selected.contains(&id) {
                app.select_strip(id, keys.alt);
            }
            let ids = app.mates(&cut, id, keys.alt);
            what = if tool == Tool::Slip { What::Slip { id, ids } } else { What::Slide { id, ids } };
        }
        (_, Hit::Joint(id)) => {
            app.film.select(Vec::new());
            app.film.joint = Some(id);
            if free(id) {
                what = What::Joint { id };
            }
        }
        (_, Hit::Edge(id, edge)) if free(id) => {
            let ids = app.mates(&cut, id, keys.alt);
            (app.film.edge, app.film.gap, app.film.joint) = (Some((id, edge)), None, None);
            what = match tool {
                Tool::Stretch => What::Stretch { id, edge, ids },
                _ => What::Trim { id, edge, ids },
            };
        }
        (_, Hit::Fade(id, side)) if free(id) => what = What::Fade { id, side },
        (_, Hit::Volume(id, key)) if free(id) => {
            if !app.film.selected.contains(&id) {
                app.select_strip(id, keys.alt);
            }
            let mut key = key;
            if key.is_none() && keys.command {
                let n = (start - cut.strip(id).map_or(0, |s| s.start) as f64) as i32;
                // One step with what is dragged from here on.
                let step = app.film.view.drag_key();
                applied = app.try_cut("Volume key", step, |_, c| {
                    if let Some(s) = c.free_mut(id) {
                        let v = s.volume.at(n);
                        s.volume.add_key(n, v);
                    }
                });
                key = Some(n);
            }
            what = What::Volume { id, key };
        }
        (_, Hit::Strip(id)) if free(id) => {
            let has = app.film.selected.contains(&id);
            if keys.shift {
                let list = app.mates(&cut, id, keys.alt);
                (app.film.edge, app.film.gap, app.film.joint) = (None, None, None);
                match has {
                    true => app.film.selected.retain(|i| !list.contains(i)),
                    false => app.film.selected.extend(list),
                }
            } else if !has || keys.alt {
                app.select_strip(id, keys.alt);
            } else {
                (app.film.edge, app.film.gap, app.film.joint) = (None, None, None);
            }
            if let (Some(at), Tool::Select, true) = (place(id), tool, app.film.selected.contains(&id)) {
                what = What::Move { ids: app.film.selected.clone(), at, copies: Vec::new() };
            }
        }
        (Tool::Select | Tool::Ripple | Tool::Roll | Tool::Stretch, Hit::Gap(..) | Hit::Nothing) => {
            let base = if keys.shift { app.film.selected.clone() } else { Vec::new() };
            app.film.select(base.clone());
            what = What::Marquee { base };
        }
        _ => {}
    }
    let before = app.cut();
    let (say, line) = (String::new(), None);
    let (selected, moved) = (app.film.selected.clone(), false);
    let (hit, from, at) = (on, pos, pos);
    app.film.view.live =
        Some(Live { what, hit, from, at, start, before, back: cut, selected, moved, applied, say, line });
}

/// More or fewer frames, the way it is written next to the pointer.
fn signed(by: i64, fps: f32) -> String {
    let t = timecode(by.unsigned_abs() as u32, fps);
    format!("{}{t}", if by < 0 { "-" } else { "+" })
}

fn moved(app: &mut App, ui: &Ui, g: &Grid, pos: Pos2, keys: Modifiers) {
    // Taken out for as long as it is worked with.
    let Some(mut live) = app.film.view.live.take() else { return };
    let mut what = std::mem::replace(&mut live.what, What::Click);
    let before = live.before.clone();
    let by = (g.frame(pos.x) - live.start).round() as i64;
    let fps = app.project.fps;
    let start = live.start;
    let from = live.from;
    app.film.view.live = Some(live);
    let (mut say, mut line) = (String::new(), None);
    let trim = app.trim_kind(keys.command);
    // Alt, pressed on the way, leaves out the clips that are linked to it.
    let those = |id: u64, ids: &[u64]| if keys.alt { vec![id] } else { ids.to_vec() };
    match &mut what {
        What::Click => {}
        What::Pan { scroll } => app.film.view.scroll.x = (*scroll - (pos.x - from.x)).max(0.0),
        What::Zoom => {}
        What::Marquee { base } => {
            let r = marquee(g, start, from, pos);
            let hits = |at: Place, s: &Strip| g.strip(at, s).is_some_and(|o| o.intersects(r));
            let hits = before.strips().filter(|(at, s)| hits(*at, s) && !before.track(*at).locked);
            let hits: Vec<u64> = hits.map(|(_, s)| s.id).collect();
            let mut list = base.clone();
            list.extend(if keys.alt || !app.prefs.film.linked { hits } else { before.linked(&hits) });
            list.sort_unstable();
            list.dedup();
            app.film.selected = list;
        }
        What::Move { ids, at, copies } => {
            let of = |s: &Strip| (s.start, s.end());
            let ends = before.picked(ids).map(|(_, s)| of(s)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
            let ends: Vec<u32> = ends.map_or(Vec::new(), |e| vec![e.0, e.1]);
            let copy = keys.alt && app.film.tool == Tool::Select;
            let skip: &[u64] = if copy { &[] } else { ids };
            let (by, l) = app.snapped(g, &before, skip, &ends, by);
            let by = by.max(-(ends.first().copied().unwrap_or(0) as i64));
            line = l;
            let step = steps(g, &before, *at, pos.y);
            let tracks = if at.video { (step, 0) } else { (0, step) };
            say = signed(by, fps);
            if copy {
                if copies.is_empty() {
                    let mut links: HashMap<u64, u64> = HashMap::new();
                    let of = |(at, s): (Place, &Arc<Strip>)| {
                        let link = s.link.map(|l| *links.entry(l).or_insert_with(new_id));
                        (at, Strip { id: new_id(), link, ..(**s).clone() })
                    };
                    *copies = before.picked(ids).map(of).collect();
                }
                say += "  copy";
                let list = copies.clone();
                app.redo_drag("Copy clips", |_, c| c.put_copies(list, by, tracks, keys.command));
                // Those of a locked track are not there.
                let made: HashSet<u64> = app.cut().strips().map(|(_, s)| s.id).collect();
                app.film.selected = copies.iter().map(|(_, s)| s.id).filter(|id| made.contains(id)).collect();
            } else {
                app.film.selected.clone_from(ids);
                if keys.command {
                    say += "  makes room";
                }
                app.redo_drag("Move clips", |_, c| c.shift(ids, by, tracks, keys.command));
            }
        }
        What::Trim { id, edge, ids } => {
            let Some(s) = before.strip(*id) else { return };
            let at = if *edge == Edge::Start { s.start } else { s.end() };
            let ids = &those(*id, ids)[..];
            let (by, l) = app.snapped(g, &before, ids, &[at], by);
            let mut done = 0;
            app.redo_drag("Trim", |p, c| done = only(c, ids, |c| c.trim(p, *id, *edge, by, trim)));
            line = l.filter(|_| done == by);
            let len = app.cut().strip(*id).map_or(0, |s| s.len);
            say = format!("{}   {}", signed(done, fps), timecode(len, fps));
            app.film.edge = Some((*id, *edge));
        }
        What::Stretch { id, edge, ids } => {
            let Some(s) = before.strip(*id) else { return };
            let at = if *edge == Edge::Start { s.start } else { s.end() };
            let ids = &those(*id, ids)[..];
            let (by, l) = app.snapped(g, &before, ids, &[at], by);
            line = l;
            app.redo_drag("Stretch", |_, c| _ = only(c, ids, |c| c.stretch(*id, *edge, by)));
            say = app.cut().strip(*id).map_or(String::new(), |s| format!("{:.0} %", s.speed.abs() * 100.0));
        }
        What::Slip { id, ids } => {
            let mut done = 0;
            let ids = &those(*id, ids)[..];
            app.redo_drag("Slip", |p, c| done = only(c, ids, |c| c.slip(p, ids, by)));
            say = match (done, by.signum()) {
                (0, 1) => "There is nothing before this".into(),
                (0, -1) => "There is nothing after this".into(),
                _ => signed(done, fps),
            };
        }
        What::Slide { id, ids } => {
            let mut done = 0;
            let ids = &those(*id, ids)[..];
            app.redo_drag("Slide", |p, c| done = only(c, ids, |c| c.slide(p, ids, by)));
            say = match done {
                0 if by != 0 => "The clip next to it has nothing to spare".into(),
                _ => signed(done, fps),
            };
        }
        What::Fade { id, side } => {
            let Some(s) = before.strip(*id) else { return };
            let to = g.frame(pos.x).round();
            let len = if *side == 0 { to - s.start as f64 } else { s.end() as f64 - to };
            let len = len.clamp(0.0, (s.len - s.fade[1 - *side].min(s.len)) as f64) as u32;
            app.redo_drag("Fade", |_, c| _ = c.strip_mut(*id).map(|s| s.fade[*side] = len));
            say = format!("Fade {}", timecode(len, fps));
        }
        What::Joint { id } => {
            let Some(s) = before.strip(*id) else { return };
            let len = ((g.frame(pos.x) - s.start as f64).abs() * 2.0).round().max(1.0) as u32;
            app.redo_drag("Dissolve", |_, c| _ = c.strip_mut(*id).map(|s| s.dissolve = len));
            let cut = app.cut();
            let real = cut.find(*id).and_then(|(at, i)| cut.track(at).dissolve(i)).map_or(0, |d| d.1);
            app.redo_drag("Dissolve", |_, c| _ = c.strip_mut(*id).map(|s| s.dissolve = real.max(1)));
            say = format!("Dissolve {}", timecode(real, fps));
        }
        What::Volume { id, key } => {
            let Some((at, i)) = before.find(*id) else { return };
            let s = &before.track(at).strips[i];
            let Some(r) = g.strip(at, s).map(wave_rect) else { return };
            let v = volume_at(r, pos.y);
            let v = if (volume_y(r, 1.0) - pos.y).abs() < 3.5 { 1.0 } else { v };
            match *key {
                Some(old) => {
                    let n = ((g.frame(pos.x) - s.start as f64) as i32).clamp(0, s.len as i32 - 1);
                    let free = |n: i32| n == old || s.volume.key_at(n).is_none();
                    app.redo_drag("Volume key", |_, c| {
                        let Some(s) = c.strip_mut(*id) else { return };
                        if let Some(k) = s.volume.remove_key(old) {
                            s.volume.insert(Key { frame: if free(n) { n } else { old }, value: v, ..k });
                        }
                    });
                }
                None if s.volume.is_keyed() => {
                    let was = s.volume.at((start - s.start as f64) as i32);
                    let d = v - was;
                    app.redo_drag("Volume", |_, c| {
                        let Some(s) = c.strip_mut(*id) else { return };
                        for k in s.volume.keys().to_vec() {
                            // One that is louder than the line can show stays so.
                            s.volume.set(k.frame, (k.value + d).clamp(0.0, k.value.max(2.0)));
                        }
                    });
                }
                None => app.redo_drag("Volume", |_, c| {
                    if let Some(s) = c.strip_mut(*id) {
                        s.volume = anima_core::keyed::Keyed::new(v);
                    }
                }),
            }
            say = format!("{:.0} %", v * 100.0);
        }
    }
    // At the border the film goes on scrolling by.
    if !matches!(what, What::Pan { .. } | What::Click | What::Zoom) {
        let over = (pos.x - g.rect.right() + 12.0).max(0.0) + (pos.x - g.rect.left() - 12.0).min(0.0);
        if over != 0.0 && (over > 0.0 || app.film.view.scroll.x > 0.0) {
            // Up to a thousand points a second.
            let step = over.clamp(-50.0, 50.0) * 20.0 * ui.input(|i| i.stable_dt).min(0.05);
            app.film.view.scroll.x = (app.film.view.scroll.x + step).max(0.0);
            ui.ctx().request_repaint();
        }
    }
    if let Some(l) = &mut app.film.view.live {
        (l.what, l.say, l.line) = (what, say, line);
    }
}

/// How many tracks up, or down for sounds, from the one that was grabbed.
fn steps(g: &Grid, cut: &Cut, at: Place, y: f32) -> i32 {
    let have = if at.video { cut.video.len() } else { cut.audio.len() } as i32;
    let of_kind = || g.rows.iter().filter(|r| r.at.video == at.video);
    let to = of_kind().find(|r| (r.top..r.top + r.height).contains(&y)).map(|r| r.at.track as i32);
    let first = of_kind().map(|r| r.top).fold(f32::MAX, f32::min);
    let last = of_kind().map(|r| r.top + r.height).fold(f32::MIN, f32::max);
    // Past the outermost track there is room for another one.
    let to = to.unwrap_or(match at.video {
        true if y < first => have,
        true => 0,
        false if y > last => have,
        false => 0,
    });
    to - at.track as i32
}

fn marquee(g: &Grid, start: f64, from: Pos2, to: Pos2) -> Rect {
    Rect::from_two_pos(pos2(g.x(start), from.y), to)
}

fn released(app: &mut App, g: &Grid, pos: Pos2, keys: Modifiers) {
    let Some(live) = app.end_drag() else { return };
    let cut = app.cut();
    match (live.what, live.moved) {
        (What::Zoom, false) => app.film.view.zoom_at(pos.x, if keys.alt { 1.0 / 1.6 } else { 1.6 }),
        (What::Zoom, true) => {
            let (a, b) = (g.frame(live.from.x.min(pos.x)), g.frame(live.from.x.max(pos.x)));
            app.film.view.zoom_to(a as f32, b as f32);
        }
        // One of several that were selected.
        (What::Move { at, .. }, false) if !keys.shift && !keys.alt && app.film.tool == Tool::Select => {
            if let Some(s) = g.row_at(pos.y).filter(|r| r.at == at).and_then(|r| cut.track(r.at).at(live.start as u32))
            {
                app.select_strip(s.id, false);
            }
        }
        (What::Marquee { .. }, false) => {
            if let Hit::Gap(at, frame) = live.hit {
                if !cut.track(at).locked {
                    app.film.gap = Some((at, frame));
                }
            }
        }
        _ => {}
    }
}

/// Files from outside of the program: into the tracks if they were dropped
/// there, or else only into the bin.
fn dropped(app: &mut App, ui: &Ui, g: &Grid) {
    let Some((paths, when)) = app.film.drop.take() else { return };
    let (now, moves, pos) = ui.input(|i| (i.time, i.pointer.delta() != egui::Vec2::ZERO, i.pointer.latest_pos()));
    if !moves && now < when + 0.4 {
        app.film.drop = Some((paths, when));
        return ui.ctx().request_repaint();
    }
    let at = pos.filter(|p| g.rect.contains(*p)).map(|p| {
        let frame = g.frame(p.x).round().max(0.0) as u32;
        let (by, _) = app.snapped(g, &app.cut(), &[], &[frame], 0);
        (g.row_at(p.y).map(|r| r.at), (frame as i64 + by).max(0) as u32)
    });
    app.import_media(paths, at);
}

pub fn input(app: &mut App, ui: &mut Ui, g: &Grid) {
    dropped(app, ui, g);
    let r = ui.interact(g.rect.with_max_y(g.rect.bottom() - 9.0), Id::unique("film-tracks"), Sense::click_and_drag());
    let keys = ui.input(|i| i.modifiers);
    // The middle button moves the view, whatever tool there is.
    if r.dragged_by(PointerButton::Middle) {
        let v = &mut app.film.view;
        v.scroll = (v.scroll - r.drag_delta()).max(egui::Vec2::ZERO);
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    let pointer = ui.input(|i| i.pointer.latest_pos());
    if carried(app, ui, g, pointer, keys) {
        return;
    }
    let down = ui.input(|i| i.pointer.primary_down());
    // A quick tap goes down and up again within one frame.
    let held = r.is_pointer_button_down_on() || r.clicked();
    if held && ui.input(|i| i.pointer.primary_pressed()) && app.film.view.live.is_none() {
        if let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos()) {
            press(app, g, pos, keys);
        }
    }
    if let Some(live) = &mut app.film.view.live {
        let pos = pointer.unwrap_or(live.at);
        live.at = pos;
        live.moved |= live.from.distance(pos) > 4.0;
        if live.moved {
            moved(app, ui, g, pos, keys);
        }
        if !down {
            released(app, g, pos, keys);
        }
    }

    if r.double_clicked() && !matches!(app.film.tool, Tool::Hand | Tool::Zoom | Tool::Razor) {
        if let Some(p) = r.interact_pointer_pos() {
            if let Hit::Strip(id) = hit(Tool::Slip, g, &app.cut(), p) {
                open(app, id, g.frame(p.x).max(0.0) as u32);
            }
        }
    }
    if r.secondary_clicked() {
        app.stop_film();
        let cut = app.cut();
        let on = r.interact_pointer_pos().map_or(Hit::Nothing, |p| hit(Tool::Select, g, &cut, p));
        app.film.view.under = Some(on);
        match on {
            Hit::Edge(id, _) | Hit::Fade(id, _) | Hit::Strip(id) | Hit::Volume(id, _) => {
                if !app.film.selected.contains(&id) {
                    app.select_strip(id, false);
                }
            }
            Hit::Joint(id) => {
                app.film.select(Vec::new());
                app.film.joint = Some(id);
            }
            Hit::Gap(at, f) => {
                app.film.select(Vec::new());
                app.film.gap = Some((at, f));
            }
            Hit::Nothing => {}
        }
    }
    r.context_menu(|ui| menu(app, ui));
    if let (Some(pos), None) = (r.hover_pos(), &app.film.view.live) {
        cursor(app, ui, g, pos, keys);
    } else if app.film.view.live.is_some() {
        cursor_while(app, ui);
    }
}

/// What a double-click does: shots are drawn on, titles written, and the rest
/// is opened as a source.
fn open(app: &mut App, id: u64, frame: u32) {
    let cut = app.cut();
    let Some(s) = cut.strip(id) else { return };
    match &s.source {
        Source::Shot(_) if cut.find(id).is_some_and(|f| f.0.video) => app.draw_on(id, Some(frame)),
        Source::Title(_) => {
            app.film.select(vec![id]);
            app.film.inspector.type_title = true;
        }
        source => app.open_source(source.clone(), s.source_frame(0).max(0) as u32),
    }
}

fn cursor(app: &App, ui: &Ui, g: &Grid, pos: Pos2, keys: Modifiers) {
    let on = hit(app.film.tool, g, &app.cut(), pos);
    let icon = match (app.film.tool, on) {
        (Tool::Hand, _) => CursorIcon::Grab,
        (Tool::Zoom, _) => {
            if keys.alt {
                CursorIcon::ZoomOut
            } else {
                CursorIcon::ZoomIn
            }
        }
        (Tool::Razor, Hit::Strip(_)) => CursorIcon::Crosshair,
        (Tool::Slip, Hit::Strip(_)) => CursorIcon::ResizeHorizontal,
        (Tool::Slide, Hit::Strip(_)) => CursorIcon::Move,
        (_, Hit::Edge(..)) => CursorIcon::ResizeHorizontal,
        (_, Hit::Fade(..)) => CursorIcon::PointingHand,
        (_, Hit::Volume(..)) => CursorIcon::ResizeVertical,
        (_, Hit::Joint(_)) => CursorIcon::ResizeColumn,
        _ => CursorIcon::Default,
    };
    ui.ctx().set_cursor_icon(icon);
}

fn cursor_while(app: &App, ui: &Ui) {
    let icon = match &app.film.view.live.as_ref().expect("just looked").what {
        What::Pan { .. } => CursorIcon::Grabbing,
        What::Trim { .. } | What::Stretch { .. } | What::Slip { .. } | What::Joint { .. } => {
            CursorIcon::ResizeHorizontal
        }
        What::Volume { .. } => CursorIcon::ResizeVertical,
        _ => CursorIcon::Default,
    };
    ui.ctx().set_cursor_icon(icon);
}

/// Handles, highlights and whatever belongs to the drag.
pub fn paint(app: &App, ui: &Ui, g: &Grid, cut: &Cut) {
    let p = ui.painter_at(g.rect);
    let live = app.film.view.live.as_ref();
    let keys = ui.input(|i| i.modifiers);
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|p| g.rect.contains(*p) && live.is_none());
    let hover = hover.filter(|_| !egui::Popup::is_any_open(ui.ctx()) && app.film.bin.carried.is_none());
    let on = hover.map_or(Hit::Nothing, |pos| hit(app.film.tool, g, cut, pos));
    let strip = |id: u64| {
        let (at, i) = cut.find(id)?;
        let t = cut.track(at);
        Some((at, t, i, g.strip(at, &t.strips[i])?))
    };
    let edge = |id: u64, edge: Edge, trim: Trim| {
        let Some((_, t, i, r)) = strip(id) else { return };
        let s = &t.strips[i];
        let touching = match edge {
            Edge::Start => i > 0 && t.strips[i - 1].end() == s.start,
            Edge::End => t.strips.get(i + 1).is_some_and(|n| n.start == s.end()),
        };
        paint_edge(&p, r, edge, trim, touching);
    };
    if let Some((id, e)) = app.film.edge {
        edge(id, e, app.trim_kind(keys.command));
    }
    let tool = app.film.tool;
    match on {
        Hit::Edge(id, e) if cut.is_free(id) => edge(id, e, app.trim_kind(keys.command)),
        Hit::Strip(id) | Hit::Fade(id, _) | Hit::Volume(id, _) if tool == Tool::Select && cut.is_free(id) => {
            if let Some((_, t, i, r)) = strip(id).filter(|s| has_handles(s.3)) {
                for side in [0, 1] {
                    let c = handle(g, r, &t.strips[i], side);
                    let fill = if on == Hit::Fade(id, side) { theme::ACCENT } else { Color32::WHITE };
                    let r = Rect::from_center_size(c, vec2(7.0, 7.0));
                    p.rect(r, 1.0, fill, Stroke::new(1.0, theme::LINE), StrokeKind::Outside);
                }
            }
        }
        Hit::Strip(_) if tool == Tool::Razor => {
            let f = g.frame(hover.expect("it is on something").x).round() as i64;
            let (by, _) = app.snapped(g, cut, &[], &[f.max(0) as u32], 0);
            let x = g.x((f + by) as f64);
            let row = g.row_at(hover.expect("the same").y);
            let y = match row {
                Some(r) if !keys.shift => r.top..=r.top + r.height,
                _ => g.rect.y_range().into(),
            };
            p.vline(x, y, Stroke::new(1.5, Color32::from_rgb(255, 96, 80)));
        }
        _ => {}
    }
    let Some(live) = live.filter(|l| l.moved) else { return };
    let pointer = ui.input(|i| i.pointer.latest_pos()).unwrap_or(live.from);
    match &live.what {
        What::Marquee { .. } | What::Zoom => {
            let r = marquee(g, live.start, live.from, pointer);
            let r =
                if matches!(live.what, What::Zoom) { Rect::from_x_y_ranges(r.x_range(), g.rect.y_range()) } else { r };
            p.rect_filled(r, 1.0, theme::ACCENT.gamma_multiply(0.12));
            p.rect_stroke(r, 1.0, Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
        }
        _ => {}
    }
    if let Some(f) = live.line {
        snap_line(&p, g, f);
    }
    if !live.say.is_empty() {
        label(ui, pointer, &live.say);
    }
}

fn snap_line(p: &egui::Painter, g: &Grid, f: u32) {
    let x = g.x(f as f64);
    p.vline(x, g.rect.y_range(), Stroke::new(1.0, Color32::WHITE));
    for y in [g.rect.top() + 3.0, g.rect.bottom() - 12.0] {
        crate::keyrows::diamond(p, pos2(x, y), 3.0, Color32::WHITE, Stroke::NONE);
    }
}

fn label(ui: &Ui, at: Pos2, text: &str) {
    let layer = egui::LayerId::new(egui::Order::Tooltip, Id::unique("film-label"));
    let p = ui.ctx().layer_painter(layer);
    let g = p.layout_no_wrap(text.into(), FontId::proportional(11.5), Color32::WHITE);
    let r = Rect::from_min_size(at + vec2(14.0, -26.0), g.size() + vec2(12.0, 6.0));
    p.rect_filled(r, 4.0, Color32::from_black_alpha(215));
    p.galley(r.min + vec2(6.0, 3.0), g, Color32::WHITE);
}

// ---- From the bin ------------------------------------------------------------------

/// Where strips land that are dropped here. The rows below each other are for
/// pictures and for sounds.
fn landing(app: &App, g: &Grid, cut: &Cut, pos: Pos2, strips: &[Strip]) -> (Vec<(Place, Strip)>, Option<u32>) {
    let row = g.row_at(pos.y);
    let below = g.rows.last().is_some_and(|r| pos.y > r.top + r.height);
    let above = g.rows.first().is_some_and(|r| pos.y < r.top);
    let place = |s: &Strip| {
        let to = app.track_for(&s.source);
        match row {
            Some(r) if r.at.video == to.video => r.at,
            None if to.video && above => Place::video(cut.video.len()),
            None if !to.video && below => Place::audio(cut.audio.len()),
            _ => to,
        }
    };
    let total: u32 = strips.iter().map(|s| s.len).sum();
    let at = g.frame(pos.x).round().max(0.0) as u32;
    let (by, line) = app.snapped(g, cut, &[], &[at, at + total], 0);
    let at = (at as i64 + by).max(0) as u32;
    let mut ends = [at; 2];
    let list = strips.iter().map(|s| {
        let to = place(s);
        let end = &mut ends[to.video as usize];
        let start = *end;
        *end += s.len;
        (to, Strip { start, ..s.clone() })
    });
    (list.collect(), line)
}

/// Something from the bin or the source view is held over the tracks.
fn carried(app: &mut App, ui: &Ui, g: &Grid, pointer: Option<Pos2>, keys: Modifiers) -> bool {
    let Some(c) = &app.film.bin.carried else { return false };
    let Some(pos) = pointer.filter(|p| g.rect.contains(*p) && c.moved) else { return true };
    let cut = app.cut();
    let (list, line) = landing(app, g, &cut, pos, &c.strips);
    if ui.input(|i| i.pointer.any_released()) {
        app.film.bin.carried = None;
        app.film.on_source = false;
        app.put_at(if keys.command { "Insert" } else { "Add to the film" }, list, keys.command);
        return true;
    }
    let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("film-landing")));
    let p = p.with_clip_rect(g.rect);
    for (at, s) in &list {
        let r = g.strip(*at, s).unwrap_or_else(|| {
            // On a track that is still to be made.
            let edge = if at.video { g.rows.first() } else { g.rows.last() };
            let y = edge.map_or(g.rect.top(), |r| if at.video { r.top - 14.0 } else { r.top + r.height });
            Rect::from_x_y_ranges(g.x(s.start as f64)..=g.x(s.end() as f64), y..=y + 14.0)
        });
        p.rect_filled(r, 3.0, theme::ACCENT.gamma_multiply(0.35));
        p.rect_stroke(r, 3.0, Stroke::new(1.5, theme::ACCENT), StrokeKind::Inside);
        p.with_clip_rect(r.intersect(g.rect)).text(
            r.left_top() + vec2(5.0, 2.0),
            Align2::LEFT_TOP,
            s.title(&app.project),
            FontId::proportional(10.5),
            Color32::WHITE,
        );
    }
    if keys.command {
        if let Some((_, s)) = list.first() {
            p.vline(g.x(s.start as f64), g.rect.y_range(), Stroke::new(2.0, Color32::from_rgb(250, 220, 90)));
        }
    }
    if let Some(f) = line {
        snap_line(&p, g, f);
    }
    true
}

// ---- Menus ---------------------------------------------------------------------------

fn shot_of(s: &Strip) -> Option<u64> {
    match s.source {
        Source::Shot(id) => Some(id),
        _ => None,
    }
}

fn menu(app: &mut App, ui: &mut Ui) {
    let Some(on) = app.film.view.under else { return };
    let item = |app: &mut App, ui: &mut Ui, d: Do| commands::item(app, ui, Cmd::Film(d));
    let id = match on {
        Hit::Gap(..) => {
            if ui.button("Close the gap").clicked() {
                app.run(Cmd::Film(Do::RippleDelete), ui.ctx());
                return ui.close();
            }
            return item(app, ui, Do::NewShot);
        }
        Hit::Joint(id) => {
            let cut = app.cut();
            let Some((at, i)) = cut.find(id) else { return };
            let now = cut.track(at).dissolve(i).map_or(0, |d| d.1);
            for (name, k) in
                [("A quarter of a second", 0.25), ("Half a second", 0.5), ("One second", 1.0), ("Two seconds", 2.0)]
            {
                let len = (app.project.fps * k).round().max(1.0) as u32;
                if ui.selectable_label(now == len, name).clicked() {
                    app.edit_strip("Dissolve", 0, id, |s| s.dissolve = len);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Remove dissolve").clicked() {
                app.edit_strip("Remove dissolve", 0, id, |s| s.dissolve = 0);
                ui.close();
            }
            return;
        }
        Hit::Volume(id, Some(key)) => {
            let cut = app.cut();
            let now = cut.strip(id).and_then(|s| s.volume.key_at(key)).map(|k| k.ease);
            for e in Ease::ALL {
                if ui.selectable_label(now == Some(e), e.label()).clicked() {
                    app.edit_strip("Easing", 0, id, |s| s.volume.set_ease(key, e));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Remove key").clicked() {
                app.edit_strip("Remove key", 0, id, |s| _ = s.volume.remove_key(key));
                ui.close();
            }
            return;
        }
        Hit::Edge(id, _) | Hit::Fade(id, _) | Hit::Volume(id, None) | Hit::Strip(id) => id,
        Hit::Nothing => {
            for d in [Do::NewShot, Do::Title, Do::AddMissing, Do::Import] {
                item(app, ui, d);
            }
            ui.separator();
            for d in [Do::AddVideo, Do::AddAudio, Do::ZoomFit] {
                item(app, ui, d);
            }
            return;
        }
    };
    if let Some(source) = app.cut().strip(id).map(|s| s.source.clone()) {
        app.file_items(ui, &source);
        super::scenes::open_item(app, ui, &source);
    }
    let cut = app.cut();
    let Some((at, _)) = cut.find(id) else { return };
    let s = cut.strip(id).expect("just found").clone();
    let shot = matches!(s.source, Source::Shot(_));
    if shot {
        item(app, ui, Do::Draw);
        // Of all selected clips, for each shot once.
        let ids: Vec<u64> = app.film.selected.iter().filter_map(|id| shot_of(cut.strip(*id)?)).collect();
        let all = app.project.shots.iter().enumerate();
        let list: Vec<usize> = all.filter(|(_, s)| ids.contains(&s.id)).map(|(i, _)| i).collect();
        if !list.is_empty() {
            shots::look_menu(app, ui, &list);
        }
    }
    item(app, ui, Do::Match);
    match &s.source {
        Source::Linked(_) => item(app, ui, Do::BreakUp),
        Source::Part(_) => item(app, ui, Do::Together),
        _ => {}
    }
    let own = shot_of(&s).and_then(|id| app.project.shot_by_id(id)).is_some_and(|s| app.project.home_of(s).is_some());
    if s.source.scene().is_some() || own {
        item(app, ui, Do::Tell);
    }
    if at.video {
        item(app, ui, Do::Note);
    }
    ui.separator();
    commands::item(app, ui, Cmd::Cut);
    commands::item(app, ui, Cmd::Copy);
    item(app, ui, Do::Delete);
    item(app, ui, Do::RippleDelete);
    ui.separator();
    item(app, ui, Do::Split);
    item(app, ui, Do::Speed);
    if at.video {
        item(app, ui, Do::Reverse);
        item(app, ui, Do::Freeze);
        item(app, ui, Do::ResetZoom);
    }
    if s.can_be_whole() && at.video {
        item(app, ui, Do::Whole);
    }
    item(app, ui, Do::Dissolve);
    ui.separator();
    item(app, ui, Do::Link);
    if at.video {
        item(app, ui, Do::Detach);
    }
    item(app, ui, Do::Enable);
    ui.separator();
    ui.horizontal(|ui| {
        for (i, c) in theme::TAGS.iter().enumerate() {
            let (rect, b) = ui.allocate_exact_size(egui::Vec2::splat(18.0), Sense::click());
            ui.painter().rect_filled(rect.shrink(1.5), 3.0, *c);
            if s.tag as usize == i {
                ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Inside);
            }
            if b.on_hover_text(theme::TAG_NAMES[i]).clicked() {
                let ids = app.film.selected.clone();
                app.try_cut("Colour label", 0, |_, c| {
                    c.change_all(&ids, |s| s.tag = i as u8);
                });
                ui.close();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::timeline::Row;
    use super::*;
    use anima_core::film::Trim;

    fn film() -> (Project, Cut, Grid) {
        let p = Project::new("p", 192, 108, 24.0);
        let mut cut = Cut::new("Edit");
        let title =
            |name: &str| Source::Title(Arc::new(anima_core::film::Title { text: name.into(), ..Default::default() }));
        for (i, (start, len)) in [(0, 20), (20, 30), (60, 10)].into_iter().enumerate() {
            cut.video[0].strips.push(Arc::new(Strip { id: i as u64 + 1, ..Strip::new(title("a"), start, len) }));
        }
        cut.video[0].strips.iter_mut().take(1).for_each(|s| Arc::make_mut(s).link = Some(7));
        cut.audio[0].strips.push(Arc::new(Strip { id: 9, link: Some(7), ..Strip::new(title("s"), 0, 20) }));
        let rows = vec![
            Row { at: Place::video(0), top: 100.0, height: 50.0 },
            Row { at: Place::audio(0), top: 160.0, height: 40.0 },
        ];
        let rect = Rect::from_min_size(pos2(50.0, 80.0), vec2(800.0, 200.0));
        (p, cut, Grid { rect, cell: 10.0, scroll: 0.0, rows })
    }

    #[test]
    fn what_is_under_the_pointer() {
        let (_, mut cut, g) = film();
        let on = |t: Tool, x: f32, y: f32| hit(t, &g, &cut, pos2(x, y));
        assert_eq!(on(Tool::Select, 120.0, 130.0), Hit::Strip(1));
        assert_eq!(on(Tool::Select, 248.0, 130.0), Hit::Edge(1, Edge::End));
        assert_eq!(on(Tool::Select, 252.0, 130.0), Hit::Edge(2, Edge::Start), "the other side of the cut");
        assert_eq!(on(Tool::Select, 59.0, 107.0), Hit::Fade(1, 0));
        assert_eq!(on(Tool::Select, 600.0, 130.0), Hit::Gap(Place::video(0), 55));
        assert_eq!(on(Tool::Select, 553.0, 130.0), Hit::Edge(2, Edge::End), "a little outside");
        assert_eq!(on(Tool::Select, 700.0, 130.0), Hit::Strip(3));
        assert_eq!(on(Tool::Ripple, 700.0, 130.0), Hit::Edge(3, Edge::End), "the edge that is closer");
        assert_eq!((on(Tool::Select, 800.0, 130.0), on(Tool::Select, 120.0, 90.0)), (Hit::Nothing, Hit::Nothing));
        assert_eq!(on(Tool::Razor, 249.0, 130.0), Hit::Strip(1), "not only in the middle");
        assert_eq!(
            on(
                Tool::Select,
                120.0,
                volume_y(wave_rect(g.strip(Place::audio(0), &cut.audio[0].strips[0]).unwrap()), 1.0)
            ),
            Hit::Volume(9, None)
        );
        cut.strip_mut(2).unwrap().dissolve = 6;
        assert_eq!(hit(Tool::Select, &g, &cut, pos2(260.0, 145.0)), Hit::Joint(2));
        assert_eq!(hit(Tool::Select, &g, &cut, pos2(253.0, 115.0)), Hit::Edge(2, Edge::Start), "above it");
    }

    #[test]
    fn one_of_two_linked_clips_can_be_changed_alone() {
        let (p, cut, _) = film();
        let mut both = cut.clone();
        only(&mut both, &[1, 9], |c| c.trim(&p, 1, Edge::End, -5, Trim::Plain));
        assert_eq!((both.strip(1).unwrap().len, both.strip(9).unwrap().len), (15, 15));
        let mut one = cut.clone();
        only(&mut one, &[1], |c| c.trim(&p, 1, Edge::End, -5, Trim::Plain));
        assert_eq!((one.strip(1).unwrap().len, one.strip(9).unwrap().len), (15, 20));
        assert_eq!((one.strip(1).unwrap().link, one.strip(9).unwrap().link), (Some(7), Some(7)), "still linked");
    }

    #[test]
    fn tracks_above_and_below() {
        let (_, cut, g) = film();
        let step = |at: Place, y: f32| steps(&g, &cut, at, y);
        assert_eq!((step(Place::video(0), 120.0), step(Place::video(0), 90.0)), (0, 1), "a new one on top");
        assert_eq!((step(Place::video(0), 190.0), step(Place::audio(0), 230.0)), (0, 1));
    }
}

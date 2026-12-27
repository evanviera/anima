//! Moving whole layers: a box around what is selected, the way it takes, and
//! the commands about its keys. The curves are in `graph.rs`.

use crate::app::{App, Tool};
use crate::commands::{self, Cmd};
use crate::dialogs::{self, Dialog, Outcome};
use crate::graph::curve_choices;
use crate::record;
use crate::theme::{self, Icon};
use crate::timing::plural;
use crate::transform_tool::{self, Placement, Rig};
use anima_core::geom::{Affine, IRect};
use anima_core::keyed::Ease;
use anima_core::motion::{self, Beyond, Channel, Curve, Motion, Pose};
use anima_core::Baking;
use egui::{pos2, Color32, CursorIcon, Painter, Pos2, Shape, Stroke, Ui};
use std::cell::RefCell;
use std::collections::HashMap;

/// Steps of one drag are one step to undo.
const DRAG: u64 = 0x4D_0000_0001;
const FIELD: u64 = 0x4D_0000_0002;
/// How close to a key on the way the pointer has to be, in points.
const NEAR: f32 = 7.0;

pub struct Moving {
    /// Width and height change together.
    linked: bool,
    copied: Option<Motion>,
    /// The box around several layers while it is being dragged.
    held: Option<Rig>,
    /// Bounds of pictures by their revision.
    bounds: RefCell<HashMap<u64, IRect>>,
    /// What was chosen the last time.
    bake: Bake,
}

impl Default for Moving {
    fn default() -> Moving {
        let bake = Bake { step: 1, fades: false, keep: false };
        Moving { linked: true, copied: None, held: None, bounds: RefCell::default(), bake }
    }
}

/// A layer the way it was when a drag began.
#[derive(Clone)]
struct Start {
    layer: usize,
    motion: Motion,
    pose: Pose,
    pivot: (f32, f32),
    /// Where its folders take it.
    around: Affine,
}

#[derive(Clone)]
pub struct Grab {
    /// None for the pivot.
    part: Option<transform_tool::Grab>,
    rig: Rig,
    /// Where the box lies on the paper.
    lies: Affine,
    start: Vec<Start>,
}

/// Something that can be moved, and the box around it.
struct Boxed {
    rig: Rig,
    lies: Affine,
}

fn round(v: f32, steps: f32) -> f32 {
    (v * steps).round() / steps
}

/// The pose that puts the pivot of a drawing where the box says.
fn posed(old: &Pose, pivot: (f32, f32), p: &Placement) -> Pose {
    Pose {
        x: round(p.pos.0 - pivot.0, 100.0),
        y: round(p.pos.1 - pivot.1, 100.0),
        scale_x: round(p.scale.0, 1000.0),
        scale_y: round(p.scale.1, 1000.0),
        turn: round(p.rot.to_degrees(), 10.0),
        opacity: old.opacity,
    }
}

/// The motion from before a drag, for a layer that has a pivot by now.
fn as_before(before: &Motion, now: &Motion) -> Motion {
    let mut out = before.clone();
    out.pivot = now.pivot;
    out
}

impl Start {
    fn placement(&self) -> Placement {
        let p = &self.pose;
        Placement {
            pos: (self.pivot.0 + p.x, self.pivot.1 + p.y),
            scale: (p.scale_x, p.scale_y),
            rot: p.turn.to_radians(),
        }
    }

    /// The pose after something was done to all of the paper: `m`, which turns
    /// and scales as `by` says.
    fn along(&self, m: &Affine, by: &Placement) -> Option<Pose> {
        let (back, now) = (self.around.invert()?, self.placement());
        let p = self.around.apply(now.pos.0, now.pos.1);
        let p = m.apply(p.0, p.1);
        // In a mirrored folder things turn the other way.
        let turn = by.rot.copysign(by.rot * self.around.det());
        let scale = (now.scale.0 * by.scale.0, now.scale.1 * by.scale.1);
        Some(posed(&self.pose, self.pivot, &Placement { pos: back.apply(p.0, p.1), scale, rot: now.rot + turn }))
    }
}

/// The same angle, but not more than half a turn away from another one.
fn near_turn(rot: f32, last: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    last + (rot - last + PI).rem_euclid(TAU) - PI
}

impl App {
    /// The selected layers and folders that motion is about. A colour layer
    /// goes where its lines go.
    pub fn movers(&self) -> Vec<usize> {
        let s = self.shot();
        let mut out = Vec::new();
        for i in s.roots(&self.picked()) {
            let l = &s.layers[i];
            let lines = l.coloring.as_ref().filter(|_| l.motion.is_still()).map(|c| &c.lines);
            let list = (0..s.layers.len()).filter(|k| lines.is_some_and(|c| c.contains(&s.layers[*k].id)));
            let before = out.len();
            out.extend(list);
            if out.len() == before {
                out.push(i);
            }
        }
        s.roots(&out)
    }

    /// The layer whose values are shown when several are selected.
    pub fn lead_mover(&self) -> usize {
        let list = self.movers();
        list.iter().copied().find(|i| *i == self.cursor.layer).unwrap_or(list[list.len() - 1])
    }

    /// Tells about it if one of these layers is locked.
    pub fn refuse_locked(&mut self, list: &[usize]) -> bool {
        let locked = list.iter().find(|i| self.shot().layers[**i].locked);
        let note = locked.map(|i| format!("“{}” is locked", self.shot().layers[*i].name));
        note.map(|n| self.toast(n)).is_some()
    }

    /// Changes the motion of layers. Those that never moved get a pivot in the
    /// middle of what is drawn on them.
    pub fn edit_motion(&mut self, label: &str, key: u64, list: &[usize], f: impl Fn(usize, &mut Motion)) {
        let free = |i: &&usize| !self.shot().layers[**i].locked;
        let pivots: Vec<_> = list.iter().filter(free).map(|i| (*i, self.pivot_of(*i))).collect();
        self.refuse_locked(list);
        if pivots.is_empty() {
            return;
        }
        self.edit_keyed(label, key, |p, c| {
            for (i, pivot) in pivots {
                let m = &mut p.shot_mut(c.shot).layer_mut(i).motion;
                m.pivot = Some(pivot);
                f(i, m);
            }
        });
    }

    fn pivot_of(&self, idx: usize) -> (f32, f32) {
        let m = &self.shot().layers[idx].motion;
        let middle = || {
            let r = self.drawn_bounds(idx);
            ((r.x0 + r.x1) as f32 / 2.0, (r.y0 + r.y1) as f32 / 2.0)
        };
        m.pivot.unwrap_or_else(|| if m.is_still() { middle() } else { (0.0, 0.0) })
    }

    /// Around what is seen on a layer or in a folder now, as it was drawn. All
    /// of the canvas if there is nothing.
    fn drawn_bounds(&self, idx: usize) -> IRect {
        let (s, frame) = (self.shot(), self.cursor.frame);
        let own = |image: &anima_core::Image| {
            let mut known = self.moving.bounds.borrow_mut();
            if known.len() > 500 {
                known.clear();
            }
            *known.entry(image.rev()).or_insert_with(|| image.content_bounds())
        };
        let found = motion::drawn_box(&s.layers, idx, frame, &own);
        found.unwrap_or(self.project.canvas())
    }

    fn start_of(&self, idx: usize) -> Start {
        let (s, frame) = (self.shot(), self.cursor.frame);
        let motion = s.layers[idx].motion.clone();
        let around = motion::around(&s.layers, idx, frame).unwrap_or(Affine::IDENTITY);
        Start { layer: idx, pose: motion.pose(frame as i32), pivot: self.pivot_of(idx), motion, around }
    }

    fn boxed(&self) -> Boxed {
        let list = self.movers();
        if let [one] = list[..] {
            let s = self.start_of(one);
            let rig = Rig { pivot: s.pivot, place: s.placement(), ..Rig::new(self.drawn_bounds(one)) };
            return Boxed { rig, lies: s.around };
        }
        let there = |i: &usize| {
            let m = motion::place(&self.shot().layers, *i, self.cursor.frame);
            m.unwrap_or(Affine::IDENTITY).map_rect(&self.drawn_bounds(*i))
        };
        let all = list.iter().map(there).reduce(|a, b| a.union(&b)).expect("something is selected");
        Boxed { rig: self.moving.held.unwrap_or(Rig::new(all)), lies: Affine::IDENTITY }
    }

    /// Where the pivot of the one selected layer is on the paper, frame by
    /// frame, and whether there is a key. Empty if it goes nowhere.
    fn way(&self) -> Vec<(i32, (f32, f32), bool)> {
        let list = self.movers();
        let (s, [one]) = (self.shot(), &list[..]) else { return Vec::new() };
        let (l, pivot) = (&s.layers[*one], self.pivot_of(*one));
        let keys = l.motion.key_frames(&[Channel::X, Channel::Y]);
        let (Some(a), Some(b)) = (keys.first(), keys.last()) else { return Vec::new() };
        let end = s.len().max(self.cursor.frame + 1) as i32;
        let spot = |f: i32| {
            let pose = l.motion.pose(f);
            let p = (pivot.0 + pose.x, pivot.1 + pose.y);
            let m = motion::around(&s.layers, *one, f.max(0) as u32).unwrap_or(Affine::IDENTITY);
            (f, m.apply(p.0, p.1), keys.binary_search(&f).is_ok())
        };
        // It may be on its way for longer than from the first key to the last.
        let goes_on = |of: fn(&Curve) -> Beyond| {
            [Channel::X, Channel::Y].into_iter().any(|c| of(l.motion.curve(c)) != Beyond::Hold)
        };
        let from = if goes_on(|c| c.before) { 0 } else { (*a).max(0) };
        let to = if goes_on(|c| c.after) { end } else { (*b).min(end) };
        let out: Vec<_> = (from..=to).map(spot).collect();
        let far = |p: &(i32, (f32, f32), bool)| (p.1 .0 - out[0].1 .0).hypot(p.1 .1 - out[0].1 .1) > 0.5;
        if out.iter().any(far) {
            out
        } else {
            Vec::new()
        }
    }

    /// The key on the way under the pointer, other than the one that is here.
    fn key_on_way(&self, p: Pos2, m: &Affine) -> Option<u32> {
        let now = self.cursor.frame as i32;
        let near = |k: &(i32, (f32, f32), bool)| {
            let at = m.apply(k.1 .0, k.1 .1);
            (k.0, pos2(at.0, at.1).distance(p))
        };
        let b = self.boxed();
        let here = b.lies.apply(b.rig.place.pos.0, b.rig.place.pos.1);
        if near(&(now, here, false)).1 < NEAR {
            // The layer may rest where a key is. Then it is the layer that is meant.
            return None;
        }
        let keys = self.way().into_iter().filter(|k| k.2 && k.0 != now);
        let best = keys.map(|k| near(&k)).min_by(|a, b| a.1.total_cmp(&b.1));
        best.filter(|k| k.1 < NEAR).map(|k| k.0 as u32)
    }

    /// Takes hold of what is under the pointer. `m` leads from the paper to the
    /// screen.
    pub fn grab_motion(&mut self, screen: Pos2, at: (f32, f32), m: &Affine, pivot: bool) -> Option<Grab> {
        self.canvas.at_home = false;
        let list = self.movers();
        if self.refuse_locked(&list) {
            return None;
        }
        if pivot && list.len() > 1 {
            self.toast("Select a single layer to move its pivot");
            return None;
        }
        let key = self.key_on_way(screen, m).filter(|_| !pivot && !self.record.armed);
        if let Some(f) = key {
            self.go_to_frame(f);
        }
        let b = self.boxed();
        let Some(back) = b.lies.invert() else {
            self.toast("The folder around this is scaled down to nothing here");
            return None;
        };
        let paper = at;
        let at = back.apply(at.0, at.1);
        let part = match key {
            Some(_) => b.rig.grab_whole(at),
            None => b.rig.grab(screen, at, &b.lies.then(m)),
        };
        let start = list.iter().map(|i| self.start_of(*i)).collect();
        let grab = Grab { part: (!pivot).then_some(part), rig: b.rig, lies: b.lies, start };
        if pivot {
            self.drag_motion(&mut grab.clone(), paper, m, false, false);
        }
        Some(grab)
    }

    pub fn drag_motion(&mut self, g: &mut Grab, at: (f32, f32), m: &Affine, shift: bool, alt: bool) {
        let frame = self.cursor.frame as i32;
        let Some(at) = g.lies.invert().map(|b| b.apply(at.0, at.1)) else { return };
        let list: Vec<usize> = g.start.iter().map(|s| s.layer).collect();
        let Some(part) = g.part else {
            // Handy places are easy to hit.
            let Some(back) = g.rig.matrix().invert() else { return };
            let view = g.rig.matrix().then(&g.lies).then(m);
            let on_screen = |p: (f32, f32)| {
                let p = view.apply(p.0, p.1);
                pos2(p.0, p.1)
            };
            let to = back.apply(at.0, at.1);
            let near = g.rig.spots().into_iter().find(|s| on_screen(*s).distance(on_screen(to)) < NEAR);
            let (to, before) = (near.unwrap_or(to), g.start[0].motion.clone());
            let from = g.start[0].pivot;
            return self.edit_motion("Move pivot", DRAG, &list, |_, m| {
                *m = before.clone();
                m.pivot = Some(from);
                m.set_pivot(frame, to);
            });
        };
        let before = g.rig.place;
        let poses = self.poses_at(g, &part, at, shift, alt);
        if g.rig.place == before {
            return;
        }
        let starts = &g.start;
        self.edit_motion("Move layer", DRAG, &list, |i, m| {
            let start = starts.iter().find(|s| s.layer == i);
            if let (Some(s), Some((_, pose))) = (start, poses.iter().find(|p| p.0 == i)) {
                *m = as_before(&s.motion, m);
                m.set_pose(frame, pose);
            }
        });
    }

    /// Where the pointer takes each of the layers. `at` is where it is, seen
    /// from their box.
    fn poses_at(
        &mut self,
        g: &mut Grab,
        part: &transform_tool::Grab,
        at: (f32, f32),
        shift: bool,
        alt: bool,
    ) -> Vec<(usize, Pose)> {
        let last = g.rig.place.rot;
        let mut place = g.rig.dragged(part, at, shift, !alt);
        place.rot = near_turn(place.rot, last);
        g.rig.place = place;
        match &g.start[..] {
            [one] => vec![(one.layer, posed(&one.pose, one.pivot, &place))],
            list => {
                self.moving.held = Some(g.rig);
                let m = g.rig.matrix();
                list.iter().filter_map(|s| Some((s.layer, s.along(&m, &place)?))).collect()
            }
        }
    }

    /// The same while a move is recorded: nothing is changed yet.
    pub fn follow_motion(&mut self, g: &mut Grab, at: (f32, f32), shift: bool, alt: bool) -> Vec<(usize, Pose)> {
        // Folders may be on their way meanwhile.
        let (layers, frame) = (&self.shot().layers, self.cursor.frame);
        for s in &mut g.start {
            s.around = motion::around(layers, s.layer, frame).unwrap_or(Affine::IDENTITY);
        }
        if let [one] = &g.start[..] {
            g.lies = one.around;
        }
        let (Some(part), Some(back)) = (g.part, g.lies.invert()) else { return Vec::new() };
        self.poses_at(g, &part, back.apply(at.0, at.1), shift, alt)
    }

    /// The layers that a drag moves.
    pub fn grabbed(g: &Grab) -> Vec<usize> {
        g.start.iter().map(|s| s.layer).collect()
    }

    pub fn release_motion(&mut self) {
        self.moving.held = None;
    }

    pub fn motion_cursor(&self, p: Pos2, m: &Affine, pivot: bool) -> CursorIcon {
        if pivot {
            return CursorIcon::Crosshair;
        }
        if !self.record.armed && self.key_on_way(p, m).is_some() {
            return CursorIcon::Grab;
        }
        let b = self.boxed();
        b.rig.cursor(p, &b.lies.then(m))
    }

    /// The box, the pivot and the way from key to key.
    pub fn paint_motion(&self, painter: &Painter, m: &Affine) {
        let on_screen = |p: (f32, f32)| {
            let p = m.apply(p.0, p.1);
            pos2(p.0, p.1)
        };
        let way = self.way();
        let line: Vec<Pos2> = way.iter().map(|w| on_screen(w.1)).collect();
        if line.len() > 1 {
            painter.add(Shape::line(line.clone(), Stroke::new(3.0, Color32::from_black_alpha(80))));
            painter.add(Shape::line(line.clone(), Stroke::new(1.0, theme::ACCENT)));
            let apart = line.windows(2).map(|w| w[0].distance(w[1])).fold(0.0, f32::max);
            if apart > 3.0 {
                painter.extend(line.iter().map(|p| Shape::circle_filled(*p, 1.6, theme::ACCENT)));
            }
            for (w, p) in way.iter().zip(&line).filter(|w| w.0 .2) {
                let fill = if w.0 == self.cursor.frame as i32 { theme::ACCENT } else { theme::PANEL };
                crate::keyrows::diamond(painter, *p, 5.0, fill, Stroke::new(1.5, theme::ACCENT));
            }
        }
        let b = self.boxed();
        b.rig.paint(painter, &b.lies.then(m));
        let c = b.lies.apply(b.rig.place.pos.0, b.rig.place.pos.1);
        painter.circle_stroke(on_screen(c), 5.0, Stroke::new(3.0, Color32::from_black_alpha(80)));
        painter.circle_stroke(on_screen(c), 5.0, Stroke::new(1.0, theme::ACCENT));
    }

    // ---- Keys -------------------------------------------------------------------

    /// Every selected layer has a key at this frame.
    pub fn on_motion_key(&self) -> bool {
        let frame = self.cursor.frame as i32;
        self.movers().iter().all(|i| self.shot().layers[*i].motion.has_key(frame))
    }

    /// Frames at which any of the selected layers has a key.
    pub fn motion_keys(&self) -> Vec<i32> {
        let list = self.movers();
        let mut out: Vec<i32> =
            list.iter().flat_map(|i| self.shot().layers[*i].motion.key_frames(&Channel::ALL)).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// What the selected layers are called.
    pub fn movers_name(&self) -> String {
        match &self.movers()[..] {
            [one] => self.shot().layers[*one].name.clone(),
            list => format!("{} layers", list.len()),
        }
    }

    /// Curves of the selected layers that have keys.
    fn moving_curves(&self) -> impl Iterator<Item = &Curve> {
        let motions = self.movers().into_iter().map(|i| &self.shot().layers[i].motion);
        motions.flat_map(|m| Channel::ALL.into_iter().map(|c| m.curve(c))).filter(|c| c.is_keyed())
    }

    /// Whether anything moves before the first key, and after the last one.
    pub fn motion_goes_on(&self) -> (bool, bool) {
        let any = |of: fn(&Curve) -> Beyond| self.moving_curves().any(|c| of(c) != Beyond::Hold);
        (any(|c| c.before), any(|c| c.after))
    }

    /// What comes before or after the keys of the selected layers. None if
    /// that differs.
    pub fn motion_beyond(&self, after: bool) -> Option<Beyond> {
        let mut all = self.moving_curves().map(|c| if after { c.after } else { c.before });
        let first = all.next()?;
        all.all(|b| b == first).then_some(first)
    }

    pub fn set_motion_beyond(&mut self, after: bool, to: Beyond) {
        let label = if after { "After the last key" } else { "Before the first key" };
        self.edit_motion(label, 0, &self.movers(), |_, m| {
            for c in Channel::ALL {
                let curve = m.curve_mut(c);
                if curve.is_keyed() {
                    *(if after { &mut curve.after } else { &mut curve.before }) = to;
                }
            }
        });
    }

    /// How the selected layers go on from their keys at a frame. None if they
    /// differ.
    pub fn motion_ease(&self, frame: i32) -> Option<Ease> {
        let list = self.movers();
        let motions = list.iter().map(|i| &self.shot().layers[*i].motion);
        let mut eases = motions.filter(|m| m.has_key(frame)).map(|m| m.ease_at(frame));
        let first = eases.next()?;
        first.filter(|_| eases.all(|e| e == first))
    }

    pub fn set_motion_ease(&mut self, frame: i32, ease: Ease) {
        self.edit_motion("Easing", 0, &self.movers(), |_, m| m.set_ease(frame, ease));
    }

    pub fn next_motion_key(&self, forward: bool) -> Option<u32> {
        let (keys, now) = (self.motion_keys(), self.cursor.frame as i32);
        let found = match forward {
            true => keys.into_iter().find(|f| *f > now),
            false => keys.into_iter().rfind(|f| (0..now).contains(f)),
        };
        found.map(|f| f as u32)
    }

    /// Whether any of the selected layers moves or fades by itself.
    pub fn has_motion(&self) -> bool {
        self.movers().iter().any(|i| !self.shot().layers[*i].motion.is_still())
    }

    /// Runs one of the commands about motion.
    pub fn motion_command(&mut self, cmd: Cmd) {
        let (frame, list) = (self.cursor.frame as i32, self.movers());
        match cmd {
            Cmd::MotionKey if self.on_motion_key() => {
                self.edit_motion("Remove layer key", 0, &list, |_, m| m.remove_key(frame));
            }
            Cmd::MotionKey => self.edit_motion("Layer key", 0, &list, |_, m| m.add_key(frame)),
            Cmd::PrevMotionKey | Cmd::NextMotionKey => {
                if let Some(f) = self.next_motion_key(cmd == Cmd::NextMotionKey) {
                    self.go_to_frame(f);
                }
            }
            Cmd::ResetMotion => {
                self.edit_motion("Put layer back", 0, &list, |_, m| m.set_pose(frame, &Pose::default()));
            }
            Cmd::ClearMotionKeys => {
                self.edit_motion("Remove all layer keys", 0, &list, |_, m| m.clear_keys(frame));
            }
            Cmd::ClearMotion => {
                self.edit_motion("Remove layer motion", 0, &list, |_, m| *m = Motion::default());
            }
            Cmd::CopyMotion => {
                let i = self.lead_mover();
                self.moving.copied = Some(self.shot().layers[i].motion.clone());
                let text = format!("Copied the motion of “{}”", self.shot().layers[i].name);
                self.toast(text);
            }
            Cmd::PasteMotion => {
                let Some(new) = self.moving.copied.clone() else { return };
                // Everything goes the same way, but around its own middle.
                self.edit_motion("Paste motion", 0, &list, |_, m| *m = as_before(&new, m));
            }
            Cmd::BakeMotion => {
                if !self.refuse_locked(&list) {
                    self.dialog = Some(Dialog::Bake(self.moving.bake.clone()));
                }
            }
            _ => {}
        }
    }

    pub fn can_motion(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::PrevMotionKey => self.next_motion_key(false).is_some(),
            Cmd::NextMotionKey => self.next_motion_key(true).is_some(),
            Cmd::ClearMotionKeys => !self.motion_keys().is_empty(),
            Cmd::ResetMotion | Cmd::ClearMotion | Cmd::CopyMotion => self.has_motion(),
            Cmd::PasteMotion => self.moving.copied.is_some(),
            Cmd::BakeMotion => self.shot().can_bake(&self.movers()),
            Cmd::StillLayers => self.canvas.at_home || self.shot().layers.iter().any(|l| !l.motion.is_still()),
            _ => true,
        }
    }
}

// ---- Options bar --------------------------------------------------------------

pub fn options(app: &mut App, ui: &mut Ui) {
    if record::options(app, ui) {
        return;
    }
    let (list, lead) = (app.movers(), app.lead_mover());
    let frame = app.cursor.frame as i32;
    let old = app.shot().layers[lead].motion.pose(frame);
    let mut new = old;
    let label = |ui: &mut Ui, text: &str| drop(ui.label(egui::RichText::new(text).color(theme::DIM)));
    let field = |ui: &mut Ui, v: egui::DragValue| ui.add_sized([58.0, 20.0], v);
    label(ui, "X");
    field(ui, egui::DragValue::new(&mut new.x).suffix(" px").max_decimals(1));
    label(ui, "Y");
    field(ui, egui::DragValue::new(&mut new.y).suffix(" px").max_decimals(1));
    label(ui, "Scale");
    let percent = |ui: &mut Ui, v: &mut f32| {
        let mut shown = *v * 100.0;
        if field(ui, egui::DragValue::new(&mut shown).speed(0.5).suffix(" %").max_decimals(1)).changed() {
            *v = shown / 100.0;
        }
    };
    percent(ui, &mut new.scale_x);
    if theme::icon_button(ui, Icon::Link, 20.0, app.moving.linked, "Width and height change together").clicked() {
        app.moving.linked = !app.moving.linked;
    }
    percent(ui, &mut new.scale_y);
    if app.moving.linked {
        let ratio = |new: f32, old: f32| if old == 0.0 { 1.0 } else { new / old };
        if new.scale_x != old.scale_x {
            new.scale_y =
                if old.scale_x == old.scale_y { new.scale_x } else { old.scale_y * ratio(new.scale_x, old.scale_x) };
        } else if new.scale_y != old.scale_y {
            new.scale_x =
                if old.scale_x == old.scale_y { new.scale_y } else { old.scale_x * ratio(new.scale_y, old.scale_y) };
        }
    }
    label(ui, "Rotation");
    field(ui, egui::DragValue::new(&mut new.turn).speed(0.2).suffix("°").max_decimals(1));
    label(ui, "Opacity");
    let mut opacity = new.opacity * 100.0;
    let v = egui::DragValue::new(&mut opacity).range(0.0..=100.0).speed(0.5).suffix(" %").max_decimals(0);
    if field(ui, v).changed() {
        new.opacity = opacity / 100.0;
    }
    if new != old {
        app.canvas.at_home = false;
        app.edit_motion("Move layer", FIELD, &list, |_, m| {
            // The others change by as much.
            let pose = m.pose(frame);
            let by = |c: Channel| {
                let (new, old, now) = (new.get(c), old.get(c), pose.get(c));
                match c {
                    _ if new == old => now,
                    Channel::Opacity => new,
                    Channel::ScaleX | Channel::ScaleY if old != 0.0 && now != old => now * new / old,
                    _ => now + new - old,
                }
            };
            m.set_pose(frame, &Pose::from_fn(by));
        });
    }
    ui.add_space(6.0);
    key_buttons(app, ui);
    ui.add_space(4.0);
    for (c, name) in [(Cmd::BakeMotion, "Turn into drawings…"), (Cmd::ResetMotion, "Reset")] {
        let b = ui.add_enabled(app.can(c), egui::Button::new(name)).on_hover_text(c.tip(ui.ctx()));
        if b.clicked() {
            app.run(c, ui.ctx());
        }
    }
    ui.add(
        egui::Label::new(
            egui::RichText::new(match app.motion_keys().is_empty() {
                true => "Without keys this counts for the whole shot. The diamond sets the first one.".into(),
                false => crate::keys::in_words("Alt: from the other side. Ctrl: moves the pivot."),
            })
            .weak(),
        )
        .truncate(),
    );
}

/// The way from key to key, and how it goes on from here.
pub fn key_buttons(app: &mut App, ui: &mut Ui) {
    commands::icon(app, ui, Cmd::PrevMotionKey, Icon::Prev, 22.0);
    commands::icon(app, ui, Cmd::MotionKey, Icon::Key, 22.0);
    commands::icon(app, ui, Cmd::NextMotionKey, Icon::Next, 22.0);
    let now = app.cursor.frame as i32;
    let Some(key) = app.motion_keys().into_iter().rfind(|f| *f <= now) else { return };
    let same = app.motion_ease(key);
    let mut new = None;
    egui::ComboBox::from_id_salt("motion-ease")
        .width(116.0)
        .selected_text(same.map_or("Different", |e| e.curve_label()))
        .show_ui(ui, |ui| new = curve_choices(ui, same, false))
        .response
        .on_hover_text("How the layer goes from this key to the next. The graph has more to say about it.");
    if let Some(e) = new {
        app.set_motion_ease(key, e);
    }
}

// ---- Turning motion into drawings -----------------------------------------------

#[derive(Clone)]
pub struct Bake {
    /// Frames each drawing is seen for.
    step: u32,
    fades: bool,
    /// The moving layer stays there as well, hidden.
    keep: bool,
}

pub fn bake_dialog(ui: &mut Ui, b: &mut Bake, app: &App) -> Outcome {
    let list = app.movers();
    let how = Baking { step: b.step, fades: b.fades, area: app.project.sheet() };
    ui.heading("Turn motion into drawings");
    let what = match &list[..] {
        [one] => format!("“{}”", app.shot().layers[*one].name),
        list => format!("{} layers", list.len()),
    };
    ui.label(format!("{what} gets real drawings where it moves, for you to work on by hand."));
    ui.horizontal(|ui| {
        ui.label("A new drawing every");
        for n in 1..=4 {
            ui.selectable_value(&mut b.step, n, n.to_string());
        }
        let unit = if b.step == 1 { " frame" } else { " frames" };
        ui.add(egui::DragValue::new(&mut b.step).range(1..=99).suffix(unit));
    });
    let layers = &app.shot().layers;
    let fades = app.shot().leaves(&list).iter().any(|i| layers[*i].motion.fades());
    if fades {
        ui.checkbox(&mut b.fades, "Paint the fading into the drawings as well")
            .on_hover_text("Otherwise the layer goes on fading by its keys");
    }
    ui.checkbox(&mut b.keep, "Keep the moving layer, hidden").on_hover_text("To go back to its keys later on");
    let n = app.shot().count_baked(&list, how);
    ui.weak(format!("This makes {}.", plural(n, "drawing")));
    match dialogs::buttons(ui, "Make drawings", n > 0) {
        Some(true) => {
            let b = b.clone();
            Outcome::Do(Box::new(move |app| app.bake_motion(b)))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

impl App {
    fn bake_motion(&mut self, b: Bake) {
        self.stop();
        let list = self.movers();
        let (canvas, area) = (self.project.canvas(), self.project.sheet());
        let how = Baking { step: b.step, fades: b.fades, area };
        let n = self.shot().count_baked(&list, how);
        let ids: Vec<u64> = list.iter().map(|i| self.shot().layers[*i].id).collect();
        self.edit_shot("Turn motion into drawings", |s, c| {
            if b.keep {
                let current = s.layers[c.layer].id;
                s.put_aside(&list);
                c.layer = s.find(current).unwrap_or(c.layer);
            }
            let list: Vec<usize> = ids.iter().filter_map(|id| s.find(*id)).collect();
            s.bake_motion(&list, how, canvas);
        });
        self.moving.bake = b;
        // They are there to be drawn on.
        if self.tool == Tool::Motion {
            self.tool = Tool::Brush;
        }
        self.toast(format!("Made {}. They can be changed like all others.", plural(n, "drawing")));
    }
}

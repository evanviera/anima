//! The graph: how a layer moves, or the camera while its tool is in hand, as
//! curves over time. It lies below the timeline and scrolls and zooms along
//! with it.

mod act;
mod bar;

pub use act::{beyond_choices, curve_choices, ease_choices, Act};

use crate::app::{App, Tool};
use crate::commands::{self, Cmd};
use crate::glide::{closer, Step, View};
use crate::keyrows::diamond;
use crate::theme::{self, Icon};
use crate::timeline::{scrub_to, zoom_cells, Grid, HEADER};
use act::{ask, beyond_menu, handle_choices, hint, Ask, Ends, Free};
use anima_core::camera::Camera;
use anima_core::keyed::Ease;
use anima_core::motion::{Beyond, Channel, Curve, Key, Motion, Side};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, PointerButton, Pos2, Rect, Sense, Shape, Stroke, Ui};
use std::cell::RefCell;

const TOP: f32 = 28.0;
const RULER: f32 = 16.0;
const ROW: f32 = 22.0;
/// How close the pointer has to be to something, in points.
const NEAR: f32 = 8.0;
const DRAG: u64 = 0x4D_0000_0003;
const FIELD: u64 = 0x4D_0000_0004;

/// Channels that are measured the same way share a scale.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unit {
    Pixels,
    Percent,
    Degrees,
}

fn unit(c: Channel) -> Unit {
    match c {
        Channel::X | Channel::Y => Unit::Pixels,
        Channel::Turn => Unit::Degrees,
        _ => Unit::Percent,
    }
}

impl Unit {
    const ALL: [Unit; 3] = [Unit::Pixels, Unit::Percent, Unit::Degrees];

    /// What people read for a value of 1.
    fn shown(self) -> f32 {
        if self == Unit::Percent {
            100.0
        } else {
            1.0
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Unit::Pixels => " px",
            Unit::Percent => " %",
            Unit::Degrees => "°",
        }
    }
    /// Values finer than this are of no use.
    fn round(self, v: f32) -> f32 {
        match self {
            Unit::Pixels => v.round(),
            Unit::Percent => (v * 1000.0).round() / 1000.0,
            Unit::Degrees => (v * 10.0).round() / 10.0,
        }
    }
    /// The least that is shown from bottom to top.
    fn least(self) -> f32 {
        match self {
            Unit::Pixels => 40.0,
            Unit::Percent => 0.2,
            Unit::Degrees => 20.0,
        }
    }
}

fn color(c: Channel) -> Color32 {
    match c {
        Channel::X => Color32::from_rgb(236, 104, 96),
        Channel::Y => Color32::from_rgb(134, 196, 92),
        Channel::ScaleX => Color32::from_rgb(82, 184, 220),
        Channel::ScaleY => Color32::from_rgb(150, 140, 240),
        Channel::Turn => Color32::from_rgb(236, 200, 80),
        Channel::Opacity => Color32::from_rgb(205, 205, 210),
    }
}

/// The values from the bottom to the top of the graph.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Scale {
    low: f32,
    high: f32,
    /// Chosen by hand. Otherwise it fits the curves by itself.
    fixed: bool,
}

impl Scale {
    /// With some room around the values.
    fn around((low, high): (f32, f32), unit: Unit) -> Scale {
        let (middle, size) = ((low + high) / 2.0, (high - low).max(unit.least()) * 1.3);
        Scale { low: middle - size / 2.0, high: middle + size / 2.0, fixed: false }
    }
    fn y(&self, v: f32, plot: Rect) -> f32 {
        plot.bottom() - (v - self.low) / (self.high - self.low) * plot.height()
    }
    fn value(&self, y: f32, plot: Rect) -> f32 {
        self.low + (plot.bottom() - y) / plot.height() * (self.high - self.low)
    }
    /// Value of one point on screen.
    fn per_point(&self, plot: Rect) -> f32 {
        (self.high - self.low) / plot.height()
    }
    /// The value at `at` stays where it is.
    fn zoom(&mut self, at: f32, k: f32) {
        let (low, high) = (at + (self.low - at) * k, at + (self.high - at) * k);
        if (1e-3..1e6).contains(&(high - low)) {
            *self = Scale { low, high, fixed: true };
        }
    }
    fn pan(&mut self, by: f32) {
        *self = Scale { low: self.low + by, high: self.high + by, fixed: true };
    }
}

/// What shows all curves of one kind, with some room around them.
fn fitted<'a>(curves: impl Iterator<Item = &'a Curve>, unit: Unit) -> Option<Scale> {
    let range = curves.map(|c| c.range()).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
    Some(Scale::around(range, unit))
}

/// A round number for the lines behind the curves, at least `min`.
fn step(min: f32) -> f32 {
    // Divided, not multiplied by a fraction, which would not be round.
    let e = min.log10().floor() as i32;
    let times = |k: f32| if e < 0 { k / 10f32.powi(-e) } else { k * 10f32.powi(e) };
    [1.0, 2.0, 5.0].into_iter().map(times).find(|s| *s >= min * 0.999).unwrap_or(times(10.0))
}

type Spot = (Channel, i32);

#[derive(Clone)]
enum Drag {
    Scrub,
    /// The scale, by the numbers beside it.
    Zoom,
    Keys {
        before: Motion,
        list: Vec<Spot>,
        /// The one that was grabbed.
        held: Spot,
        from: Pos2,
    },
    Handle {
        before: Motion,
        key: Spot,
        side: Side,
        /// From the pointer to the end of the handle.
        off: egui::Vec2,
    },
    Box {
        from: Pos2,
        keep: Vec<Spot>,
        /// The channel that was in hand.
        active: Channel,
    },
}

/// What the curves are about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Of {
    Layer(u64),
    Camera,
}

pub struct Graph {
    pub open: bool,
    /// The pointer is over it, and keys are about the curves.
    hovered: bool,
    hidden: Vec<Channel>,
    /// The channel in hand. Its values are beside the curves.
    active: Channel,
    selected: Vec<Spot>,
    of: Of,
    /// What was hidden and in hand for layers while this is about the camera,
    /// and the other way round.
    aside: (Vec<Channel>, Channel),
    scales: [Scale; 3],
    drag: Option<Drag>,
    /// The press that is going on has been dealt with.
    pressed: bool,
    /// Frames count from the first one that was copied.
    copied: Vec<(Channel, Key)>,
    /// Frame where the menu was opened.
    menu_at: i32,
    /// Keys on their way with the pointer, without a button held down.
    free: Option<Free>,
    /// The next drag selects with a box, whatever lies below.
    boxing: bool,
    /// The list that a key has opened, and where.
    ask: Option<Ask>,
    ask_at: Pos2,
    /// Which ends of the curves the choice of what comes there is about.
    ends: Ends,
    /// Where all of it is on screen.
    area: Rect,
    /// A camera that goes from pose to pose, and what it is as curves.
    made: RefCell<(Camera, Motion)>,
}

impl Default for Graph {
    fn default() -> Graph {
        Graph {
            open: false,
            hovered: false,
            hidden: Vec::new(),
            active: Channel::X,
            selected: Vec::new(),
            of: Of::Layer(0),
            aside: (Vec::new(), Channel::X),
            scales: [Scale { low: 0.0, high: 0.0, fixed: false }; 3],
            drag: None,
            pressed: false,
            copied: Vec::new(),
            menu_at: 0,
            free: None,
            boxing: false,
            ask: None,
            ask_at: Pos2::ZERO,
            ends: Ends::default(),
            area: Rect::ZERO,
            made: Default::default(),
        }
    }
}

impl Graph {
    fn scale(&self, c: Channel) -> Scale {
        self.scales[unit(c) as usize]
    }
    fn shows(&self, c: Channel) -> bool {
        !self.hidden.contains(&c)
    }
    fn on_camera(&self) -> bool {
        self.of == Of::Camera
    }
    fn channels(&self) -> &'static [Channel] {
        if self.on_camera() {
            &Camera::CHANNELS
        } else {
            &Channel::ALL
        }
    }
    fn label(&self, c: Channel) -> &'static str {
        match c {
            Channel::ScaleX if self.on_camera() => "Zoom",
            Channel::Turn if self.on_camera() => "Turn",
            c => c.label(),
        }
    }
    /// Whether the handles of a key can be seen: those of the curve in hand,
    /// and of selected keys.
    fn bends(&self, c: Channel, frame: i32) -> bool {
        c == self.active || self.selected.contains(&(c, frame))
    }
    /// The channels to look at, the one in hand first.
    fn order(&self) -> impl Iterator<Item = Channel> + '_ {
        let rest = self.channels().iter().copied().filter(|c| *c != self.active);
        std::iter::once(self.active).chain(rest).filter(|c| self.shows(*c))
    }
}

/// Where things are on screen.
struct Plot<'a> {
    rect: Rect,
    g: &'a Grid,
    scales: [Scale; 3],
}

impl Plot<'_> {
    fn at(&self, c: Channel, frame: f32, value: f32) -> Pos2 {
        pos2(self.g.x(frame + 0.5), self.scales[unit(c) as usize].y(value, self.rect))
    }

    fn key(&self, c: Channel, k: &Key) -> Pos2 {
        self.at(c, k.frame as f32, k.value)
    }

    /// The end of a handle.
    fn handle(&self, c: Channel, curve: &Curve, i: usize, side: Side) -> Option<Pos2> {
        let (k, h) = (&curve.keys()[i], curve.handle(i, side)?);
        Some(self.at(c, k.frame as f32 + h.0, k.value + h.1))
    }

    /// The curve from the first key to the last one. Without keys, from the
    /// left edge to the right one.
    fn line(&self, c: Channel, curve: &Curve) -> Vec<Pos2> {
        let (left, right) = (self.rect.left() - 2.0, self.rect.right() + 2.0);
        let keys = curve.keys();
        let Some(last) = keys.last() else {
            let y = self.at(c, 0.0, curve.value).y;
            return vec![pos2(left, y), pos2(right, y)];
        };
        let mut out = Vec::new();
        for w in keys.windows(2) {
            let (a, b) = (self.key(c, &w[0]), self.key(c, &w[1]));
            out.push(a);
            if b.x < left || a.x > right {
                continue;
            }
            match w[0].ease {
                Ease::Linear => {}
                Ease::Hold => out.push(pos2(b.x, a.y)),
                _ => {
                    let n = ((b.x - a.x) / 3.0).ceil().clamp(2.0, 400.0) as i32;
                    let span = (w[1].frame - w[0].frame) as f32;
                    let frame = |i: i32| w[0].frame as f32 + span * i as f32 / n as f32;
                    out.extend((1..n).map(|i| self.at(c, frame(i), curve.at(frame(i)))));
                }
            }
        }
        out.push(self.key(c, last));
        out
    }

    /// How it goes on before the first key and after the last one, as far as
    /// that can be seen.
    fn beyond(&self, c: Channel, curve: &Curve) -> [Vec<Pos2>; 2] {
        let (left, right) = (self.rect.left() - 2.0, self.rect.right() + 2.0);
        let keys = curve.keys();
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return Default::default() };
        let line = |how: Beyond, from: Pos2, to: Pos2| {
            // From here to there, both within what can be seen.
            if from.x >= to.x {
                return Vec::new();
            }
            let n = if how.loops() { ((to.x - from.x) / 2.0).ceil().clamp(1.0, 3000.0) as i32 } else { 1 };
            let x = |i: i32| from.x + (to.x - from.x) * i as f32 / n as f32;
            let frame = |x: f32| (x - self.g.x(0.0)) / self.g.cell() - 0.5;
            (0..=n).map(|i| self.at(c, frame(x(i)), curve.at(frame(x(i))))).collect()
        };
        let (a, b) = (self.key(c, first), self.key(c, last));
        [
            line(curve.before, pos2(left, a.y), pos2(a.x.min(right), a.y)),
            line(curve.after, pos2(b.x.max(left), b.y), pos2(right, b.y)),
        ]
    }

    /// Where keys come round again.
    fn echoes(&self, c: Channel, curve: &Curve) -> Vec<Pos2> {
        let keys = curve.keys();
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return Vec::new() };
        let seen = self.g.frame(self.rect.left()) as i32..=self.g.frame(self.rect.right()) as i32;
        let again = |f: &i32| (*f < first.frame && curve.before.loops()) || (*f > last.frame && curve.after.loops());
        let on_key = |f: &i32| curve.key_at(curve.home(*f)).is_some();
        seen.filter(again).filter(on_key).map(|f| self.at(c, f as f32, curve.at(f as f32))).collect()
    }
}

/// What is under the pointer.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Key(Spot),
    Handle(Spot, Side),
    Line(Channel),
}

fn hit(graph: &Graph, m: &Motion, plot: &Plot, p: Pos2) -> Option<Hit> {
    let mut best: Option<(f32, Hit)> = None;
    let mut offer = |d: f32, reach: f32, h: Hit| {
        if d < reach && best.is_none_or(|b| d + 0.5 < b.0) {
            best = Some((d, h));
        }
    };
    for c in graph.order() {
        for k in m.curve(c).keys() {
            offer(plot.key(c, k).distance(p), NEAR, Hit::Key((c, k.frame)));
        }
    }
    for c in graph.order() {
        let curve = m.curve(c);
        for (i, k) in curve.keys().iter().enumerate().filter(|k| graph.bends(c, k.1.frame)) {
            for side in [Side::Left, Side::Right] {
                if let Some(at) = plot.handle(c, curve, i, side) {
                    offer(at.distance(p), NEAR, Hit::Handle((c, k.frame), side));
                }
            }
        }
    }
    if let Some((_, h)) = best {
        return Some(h);
    }
    let mut best: Option<(f32, Channel)> = None;
    for c in graph.order().filter(|c| m.curve(*c).is_keyed()) {
        let [before, after] = plot.beyond(c, m.curve(c));
        for line in [plot.line(c, m.curve(c)), before, after] {
            for w in line.windows(2) {
                let d = to_line(p, w[0], w[1]);
                if d < 5.0 && best.is_none_or(|b| d + 0.5 < b.0) {
                    best = Some((d, c));
                }
            }
        }
    }
    best.map(|b| Hit::Line(b.1))
}

/// How far a point is from the line between two others.
fn to_line(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let (ab, ap) = (b - a, p - a);
    let t = (ap.dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Puts a key on a curve, which keeps its shape.
fn key_on(curve: &mut Curve, frame: i32) {
    if curve.is_keyed() {
        curve.split(frame);
    } else {
        curve.add_key(frame, curve.value);
    }
}

impl App {
    fn graph_layer(&self) -> usize {
        self.lead_mover()
    }
    /// The curves to look at.
    fn graph_motion(&self) -> Motion {
        match self.graph.of {
            Of::Camera => {
                let camera = &self.shot().camera;
                if camera.whole().is_none() {
                    return camera.curves();
                }
                let mut made = self.graph.made.borrow_mut();
                if made.0 != *camera {
                    *made = (camera.clone(), camera.curves());
                }
                made.1.clone()
            }
            Of::Layer(_) => self.shot().layers[self.graph_layer()].motion.clone(),
        }
    }

    /// Tells about it if nothing can be changed.
    fn refuse_graph(&mut self) -> bool {
        !self.graph.on_camera() && self.refuse_locked(&[self.graph_layer()])
    }
    /// Layers have to be seen where they go while that is being changed.
    fn see_graph_moves(&mut self) {
        self.canvas.at_home &= self.graph.on_camera();
    }

    /// The motion with keys moved or copied, and where these are then.
    fn with_moved(
        &self,
        before: &Motion,
        list: &[Spot],
        by: i32,
        more: impl Fn(Channel) -> f32,
        copy: bool,
    ) -> (Motion, Vec<Spot>) {
        let (m, now) = act::moved(before, list, by, more, copy);
        (self.taken_on(m), now)
    }
    fn with_scaled(&self, before: &Motion, list: &[Spot], by: (f32, f32)) -> (Motion, Vec<Spot>) {
        let (m, now) = act::scaled(before, list, by);
        (self.taken_on(m), now)
    }
    /// What becomes of curves: there are things that a camera cannot do.
    fn taken_on(&self, m: Motion) -> Motion {
        if self.graph.on_camera() {
            Camera::from_curves(&m).curves()
        } else {
            m
        }
    }

    fn edit_graph(&mut self, label: &str, key: u64, f: impl Fn(&mut Motion)) {
        if self.graph.on_camera() {
            let old = self.graph_motion();
            let mut m = old.clone();
            f(&mut m);
            if m != old {
                // From here on each of its values has keys of its own.
                self.edit_keyed(label, key, |p, c| p.shot_mut(c.shot).camera = Camera::from_curves(&m));
            }
            return;
        }
        self.edit_motion(label, key, &[self.graph_layer()], |_, m| f(m));
    }

    /// Changes keys, curve by curve.
    fn edit_graph_keys(&mut self, label: &str, list: &[Spot], f: impl Fn(&mut Curve, i32)) {
        if !list.is_empty() {
            self.edit_graph(label, 0, |m| list.iter().for_each(|(c, frame)| f(m.curve_mut(*c), *frame)));
        }
    }

    /// The keys that a choice is about: the selected ones, or else all of the
    /// curve in hand.
    fn graph_targets(&self) -> Vec<Spot> {
        if !self.graph.selected.is_empty() {
            return self.graph.selected.clone();
        }
        let c = self.graph.active;
        self.graph_motion().curve(c).keys().iter().map(|k| (c, k.frame)).collect()
    }

    fn delete_graph_keys(&mut self) {
        let list = std::mem::take(&mut self.graph.selected);
        self.edit_graph_keys(if list.len() == 1 { "Delete key" } else { "Delete keys" }, &list, |c, f| {
            c.remove_key(f);
        });
    }

    fn select_all_graph_keys(&mut self) {
        let all = self.graph_spots();
        self.graph.selected = if self.graph.selected.len() == all.len() { Vec::new() } else { all };
    }

    fn copy_graph_keys(&mut self) -> bool {
        let m = self.graph_motion();
        let list: Vec<(Channel, Key)> =
            self.graph.selected.iter().filter_map(|(c, f)| Some((*c, *m.curve(*c).key_at(*f)?))).collect();
        let Some(first) = list.iter().map(|k| k.1.frame).min() else { return false };
        self.graph.copied = list.into_iter().map(|(c, k)| (c, Key { frame: k.frame - first, ..k })).collect();
        true
    }

    /// Puts copied keys at the playhead.
    fn paste_graph_keys(&mut self) {
        let (now, mut list) = (self.cursor.frame as i32, self.graph.copied.clone());
        let Some(from) = list.first().map(|k| k.0) else { return };
        // Those of one curve can go to another one of the same kind.
        let to = self.graph.active;
        if list.iter().all(|k| k.0 == from) && unit(from) == unit(to) {
            list.iter_mut().for_each(|k| k.0 = to);
        }
        list.retain(|k| self.graph.channels().contains(&k.0));
        if list.is_empty() {
            return self.toast("The camera has nothing like the copied keys");
        }
        list.iter_mut().for_each(|k| k.1.frame += now);
        self.edit_graph("Paste keys", 0, |m| list.iter().for_each(|(c, k)| m.curve_mut(*c).insert(*k)));
        self.graph.selected = list.iter().map(|(c, k)| (*c, k.frame)).collect();
    }

    /// A key on a curve where there is none. The curve keeps its shape.
    fn add_graph_key(&mut self, c: Channel, frame: i32) {
        let home = self.graph_motion().curve(c).home(frame);
        self.edit_graph("Add key", 0, |m| key_on(m.curve_mut(c), frame));
        (self.graph.active, self.graph.selected) = (c, vec![(c, home)]);
    }

    /// Brings all curves into view, or only the selected keys.
    pub fn frame_graph(&mut self, only_selected: bool) {
        let m = self.graph_motion();
        let picked = self.graph.selected.clone();
        if only_selected && !picked.is_empty() {
            for u in Unit::ALL {
                let keys = picked.iter().filter(|s| unit(s.0) == u).filter_map(|(c, f)| m.curve(*c).key_at(*f));
                let values = keys.map(|k| (k.value, k.value)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
                if let Some(r) = values {
                    self.graph.scales[u as usize] = Scale { fixed: true, ..Scale::around(r, u) };
                }
            }
        } else {
            self.graph.scales.iter_mut().for_each(|s| s.fixed = false);
        }
        let times: Vec<i32> = match only_selected && !picked.is_empty() {
            true => picked.iter().map(|s| s.1).collect(),
            false => self.graph.order().flat_map(|c| m.key_frames(&[c])).collect(),
        };
        match (times.iter().min(), times.iter().max()) {
            (Some(a), Some(b)) => self.timeline.show_frames(*a as f32..*b as f32 + 1.0),
            _ => self.frame_timeline(false),
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(0.0);
    let panel = egui::Panel::bottom("graph").resizable(true).default_size(236.0).size_range(148.0..=640.0).frame(frame);
    panel.show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, Sense::hover());
        app.graph.hovered = ui.rect_contains_pointer(area) && !egui::Popup::is_any_open(ui.ctx());
        app.graph.area = area;
        tidy(app);
        let split = area.left() + HEADER;
        channels(app, ui, area.with_max_x(split));
        curves(app, ui, area.with_min_x(split));
        ask(app, ui);
        ui.painter().vline(split, area.y_range(), Stroke::new(1.0, theme::LINE));
        ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, theme::LINE));
    });
}

/// Forgets keys that are gone, and everything about another layer.
fn tidy(app: &mut App) {
    let of = match app.tool {
        Tool::Camera => Of::Camera,
        _ => Of::Layer(app.shot().layers[app.graph_layer()].id),
    };
    if app.graph.of != of {
        let other = app.graph.on_camera() != (of == Of::Camera);
        app.graph.of = of;
        if other {
            let g = &mut app.graph;
            std::mem::swap(&mut g.hidden, &mut g.aside.0);
            std::mem::swap(&mut g.active, &mut g.aside.1);
        }
        if other && of == Of::Camera {
            // What it does is of more interest than what it does not.
            let m = app.graph_motion();
            let moves = |c: Channel| m.curve(c).range().0 != m.curve(c).range().1;
            let next = app.graph.order().find(|c| moves(*c));
            app.graph.active = next.unwrap_or(app.graph.active);
        }
        app.graph.selected.clear();
        app.graph.drag = None;
        app.graph.free = None;
        app.graph.ask = None;
        app.graph.scales.iter_mut().for_each(|s| s.fixed = false);
    }
    let m = app.graph_motion();
    let shown = app.graph.hidden.clone();
    app.graph.selected.retain(|(c, f)| !shown.contains(c) && m.curve(*c).key_at(*f).is_some());
}

/// The list of values beside the curves.
fn channels(app: &mut App, ui: &mut Ui, area: Rect) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    ui.set_clip_rect(area.intersect(ui.clip_rect()));
    let ui = &mut ui;
    let bar = Rect::from_min_size(area.min, vec2(area.width(), TOP));
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    let mut top = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(5.0, 2.0))).layout(layout));
    top.spacing_mut().item_spacing.x = 2.0;
    if theme::icon_button(&mut top, Icon::Fit, 21.0, false, "Show all of the curves (Home)").clicked() {
        app.frame_graph(false);
    }
    top.add_space(4.0);
    let [next, key, prev] = match app.graph.on_camera() {
        true => [Cmd::NextCameraKey, Cmd::CameraKey, Cmd::PrevCameraKey],
        false => [Cmd::NextMotionKey, Cmd::MotionKey, Cmd::PrevMotionKey],
    };
    commands::icon(app, &mut top, next, Icon::Next, 21.0);
    commands::icon(app, &mut top, key, Icon::Key, 21.0);
    commands::icon(app, &mut top, prev, Icon::Prev, 21.0);
    let room = bar.with_max_x(top.min_rect().left() - 4.0);
    let p = ui.painter().with_clip_rect(room);
    let name = if app.graph.on_camera() { "Camera" } else { &app.shot().layers[app.graph_layer()].name };
    p.text(bar.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(12.0), theme::TEXT);
    ui.painter().hline(area.x_range(), bar.bottom(), Stroke::new(1.0, theme::LINE));

    let list = area.with_min_y(bar.bottom());
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(list));
    egui::ScrollArea::vertical().id_salt("channels").auto_shrink([false, false]).show(&mut ui, |ui| {
        app.graph.channels().iter().for_each(|c| channel(app, ui, *c));
    });
}

fn channel(app: &mut App, ui: &mut Ui, c: Channel) {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let (frame, unit) = (app.cursor.frame as i32, unit(c));
    let (active, shown) = (app.graph.active == c, app.graph.shows(c));
    let curve = app.graph_motion().curve(c).clone();
    if active || r.hovered() {
        let fill = if active { theme::RAISED } else { Color32::from_rgb(36, 37, 41) };
        ui.painter().rect_filled(rect, 0.0, fill);
    }
    let square = |x: f32| Rect::from_center_size(pos2(x, rect.center().y), vec2(18.0, 18.0));
    let eye = ui.interact(square(rect.left() + 14.0), Id::unique(("graph-eye", c)), Sense::click());
    let dot = if eye.hovered() { 6.0 } else { 4.5 };
    if shown {
        ui.painter().circle_filled(eye.rect.center(), dot, color(c));
    } else {
        ui.painter().circle_stroke(eye.rect.center(), dot, Stroke::new(1.5, color(c).gamma_multiply(0.5)));
    }
    let text = if shown && curve.is_keyed() || active { theme::TEXT } else { theme::DIM };
    let at = rect.left_center() + vec2(28.0, 0.0);
    ui.painter().text(at, Align2::LEFT_CENTER, app.graph.label(c), FontId::proportional(12.0), text);

    let now = if app.graph.on_camera() { app.pose().get(c) } else { curve.at(frame as f32) };
    let mut value = c.sane(now) * unit.shown();
    let field = egui::DragValue::new(&mut value).suffix(unit.suffix()).max_decimals(1);
    let field = field.speed(if unit == Unit::Pixels { 1.0 } else { 0.3 });
    let place = Rect::from_center_size(pos2(rect.right() - 62.0, rect.center().y), vec2(66.0, ROW - 4.0));
    if ui.put(place, field).changed() {
        app.see_graph_moves();
        app.graph.active = c;
        let v = c.sane(value / unit.shown());
        if app.graph.on_camera() && app.shot().camera.whole().is_some() {
            app.set_pose(app.pose().with(c, v), FIELD);
        } else {
            let label = if app.graph.on_camera() { "Move camera" } else { "Move layer" };
            app.edit_graph(label, FIELD, |m| m.curve_mut(c).set(frame, v));
        }
    }

    let here = curve.key_at(frame).is_some();
    let key = ui.interact(square(rect.right() - 14.0), Id::unique(("graph-key", c)), Sense::click());
    let line = if key.hovered() { theme::TEXT } else { theme::DIM };
    let fill = match () {
        _ if here => color(c),
        _ if curve.is_keyed() => color(c).gamma_multiply(0.25),
        _ => Color32::TRANSPARENT,
    };
    diamond(ui.painter(), key.rect.center(), 5.0, fill, Stroke::new(1.0, line));
    let taken = eye.contains_pointer() || key.contains_pointer();
    let tip = if here { "Remove this key" } else { "Set a key for this value only" };
    if key.on_hover_text(tip).clicked() {
        app.stop();
        if here {
            app.edit_graph("Remove key", 0, |m| {
                m.curve_mut(c).remove_key(frame);
            });
        } else {
            app.add_graph_key(c, frame);
        }
    }
    let only = ui.input(|i| i.modifiers.shift);
    if eye.on_hover_text("Show / hide this curve (Shift: only this)").clicked() {
        app.graph.hidden = match () {
            _ if only && app.graph.hidden.len() == 5 && shown => Vec::new(),
            _ if only => Channel::ALL.into_iter().filter(|o| *o != c).collect(),
            _ => {
                let mut list = std::mem::take(&mut app.graph.hidden);
                if shown {
                    list.push(c);
                } else {
                    list.retain(|o| *o != c);
                }
                list
            }
        };
    }
    if r.clicked() && !taken {
        app.graph.active = c;
        app.graph.hidden.retain(|o| *o != c);
        app.graph.selected = curve.keys().iter().map(|k| (c, k.frame)).collect();
    }
}

/// Brings the scales to where all curves can be seen, unless they were chosen
/// by hand.
fn fit(app: &mut App, ui: &Ui) {
    if app.graph.drag.is_some() {
        return;
    }
    let m = app.graph_motion();
    for u in Unit::ALL {
        let list = Channel::ALL.into_iter().filter(|c| unit(*c) == u);
        let seen = list.filter(|c| app.graph.shows(*c) && (m.curve(*c).is_keyed() || *c == app.graph.active));
        let Some(want) = fitted(seen.map(|c| m.curve(c)), u) else { continue };
        let now = &mut app.graph.scales[u as usize];
        if now.fixed || *now == want {
            continue;
        }
        let size = want.high - want.low;
        let far = (now.low - want.low).abs().max((now.high - want.high).abs());
        if now.low == now.high || far < size * 0.004 {
            *now = want;
            continue;
        }
        // Gliding there keeps the eye on the curve.
        now.low += (want.low - now.low) * 0.35;
        now.high += (want.high - now.high) * 0.35;
        ui.ctx().request_repaint();
    }
}

fn curves(app: &mut App, ui: &mut Ui, area: Rect) {
    fit(app, ui);
    let above = Rect::from_min_size(area.min, vec2(area.width(), TOP));
    let area = area.with_min_y(above.bottom());
    let ruler = Rect::from_min_size(area.min, vec2(area.width(), RULER));
    let rect = area.with_min_y(ruler.bottom());
    if rect.height() < 20.0 {
        return;
    }
    navigate(app, ui, area, rect);
    let g = Grid::bare(rect, &app.timeline);
    input(app, ui, &g, area, ruler, rect);
    let plot = Plot { rect, g: &g, scales: app.graph.scales };
    paint(app, ui, &plot, ruler);
    hint(app, ui, rect);
    bar::show(app, ui, above);
}

fn navigate(app: &mut App, ui: &Ui, area: Rect, rect: Rect) {
    let scale = &mut app.graph.scales[unit(app.graph.active) as usize];
    let t = &mut app.timeline;
    match app.glide.step(View::Graph, area) {
        Some(Step::Pan(by)) => {
            t.scroll.x = (t.scroll.x - by.x).max(0.0);
            if by.y != 0.0 {
                scale.pan(by.y * scale.per_point(rect));
            }
        }
        Some(Step::Zoom(from, by)) => {
            // Sideways it is about time, up and down about the values.
            zoom_cells(t, rect, from.x, closer(by.x));
            if by.y != 0.0 {
                scale.zoom(scale.value(from.y, rect), closer(-by.y));
            }
        }
        None => {}
    }
    if !app.graph.hovered || !ui.rect_contains_pointer(rect) {
        return;
    }
    let at = ui.input(|i| i.pointer.hover_pos()).unwrap_or(rect.center());
    for e in ui.input(|i| i.events.clone()) {
        match e {
            egui::Event::Zoom(z) => zoom_cells(t, rect, at.x, z),
            egui::Event::MouseWheel { unit, delta, modifiers, .. } => {
                let fine = unit == egui::MouseWheelUnit::Point;
                let k = if fine { 1.0 } else { 40.0 };
                if modifiers.command {
                    zoom_cells(t, rect, at.x, (delta.y * k * 0.004).exp());
                } else if modifiers.shift {
                    t.scroll.x = (t.scroll.x - (delta.x + delta.y) * k).max(0.0);
                } else if fine && !modifiers.alt {
                    t.scroll.x = (t.scroll.x - delta.x).max(0.0);
                    if delta.y != 0.0 {
                        scale.pan(delta.y * scale.per_point(rect));
                    }
                } else {
                    let f = ((delta.x + delta.y) * k * 0.004).exp();
                    scale.zoom(scale.value(at.y, rect), 1.0 / f);
                    if !modifiers.alt {
                        zoom_cells(t, rect, at.x, f);
                    }
                }
            }
            _ => {}
        }
    }
}

fn input(app: &mut App, ui: &mut Ui, g: &Grid, area: Rect, ruler: Rect, rect: Rect) {
    let r = ui.interact(area, Id::unique("graph-curves"), Sense::click_and_drag());
    let m = app.graph_motion();
    let plot = Plot { rect, g, scales: app.graph.scales };
    if app.graph.free.is_some() {
        if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
            app.move_freely(&plot, p);
        }
        ui.ctx().set_cursor_icon(CursorIcon::Move);
        if let Some(keep) = app.glide.hold() {
            app.let_go(keep);
        }
        return;
    }
    let (mods, origin) = ui.input(|i| (i.modifiers, i.pointer.press_origin()));
    let numbers = rect.with_max_x(rect.left() + 34.0);
    if let Some(p) = r.hover_pos().filter(|p| app.graph.drag.is_none() && rect.contains(*p)) {
        ui.ctx().set_cursor_icon(match hit(&app.graph, &m, &plot, p) {
            _ if app.graph.boxing => CursorIcon::Crosshair,
            Some(Hit::Key(_) | Hit::Handle(..)) => CursorIcon::Grab,
            Some(Hit::Line(_)) => CursorIcon::PointingHand,
            None if numbers.contains(p) => CursorIcon::ResizeVertical,
            None => CursorIcon::Default,
        });
    }
    let begin = |app: &mut App, o: Pos2, right: bool| {
        app.stop();
        let boxing = std::mem::take(&mut app.graph.boxing) && !right;
        app.graph.drag = match () {
            _ if boxing => Some(box_from(app, o, mods.shift)),
            _ if ruler.contains(o) && !right => Some(Drag::Scrub),
            _ => press(app, &m, &plot, o, mods, right, numbers.contains(o)),
        };
        app.graph.menu_at = g.frame(o.x).max(0) as i32;
        if let Some(Drag::Scrub) = app.graph.drag {
            scrub_to(app, g.frame(o.x).clamp(0, 99_999) as u32);
        }
    };
    if ui.input(|i| i.pointer.any_pressed()) && r.is_pointer_button_down_on() {
        if let Some(o) = origin {
            begin(app, o, ui.input(|i| i.pointer.button_down(PointerButton::Secondary)));
        }
        app.graph.pressed = true;
    } else if let (false, true, Some(p)) =
        (app.graph.pressed, r.clicked() || r.secondary_clicked(), r.interact_pointer_pos())
    {
        // A click can begin and end within a single frame.
        begin(app, p, r.secondary_clicked());
    }
    if !r.is_pointer_button_down_on() {
        app.graph.pressed = false;
    }
    if r.dragged() {
        app.timeline.drag_mods = mods;
    }
    if let (true, Some(p)) = (r.dragged() || r.drag_stopped(), r.interact_pointer_pos()) {
        // Keys that go up together with the button still count.
        drag(app, ui, &plot, p, app.timeline.drag_mods);
    }
    if r.double_clicked() {
        if let Some(p) = r.interact_pointer_pos().filter(|p| rect.contains(*p)) {
            let frame = g.frame(p.x).max(0) as i32;
            match hit(&app.graph, &m, &plot, p) {
                Some(Hit::Line(c)) => app.add_graph_key(c, frame),
                None if numbers.contains(p) => app.frame_graph(false),
                _ => {}
            }
        }
    }
    if ui.input(|i| !i.pointer.any_down()) {
        if let (Some(Drag::Box { from, .. }), true) = (&app.graph.drag, r.clicked()) {
            // Nothing was meant to be selected.
            scrub_to(app, g.frame(from.x).clamp(0, 99_999) as u32);
        }
        if let (Some(Drag::Keys { held, .. }), true) = (&app.graph.drag, r.clicked()) {
            // It was pressed together with others, but not to move them.
            app.graph.selected = vec![*held];
        }
        app.graph.drag = None;
    }
    r.context_menu(|ui| menu(app, ui));
}

fn press(
    app: &mut App,
    m: &Motion,
    plot: &Plot,
    o: Pos2,
    mods: egui::Modifiers,
    right: bool,
    numbers: bool,
) -> Option<Drag> {
    let found = hit(&app.graph, m, plot, o);
    match found {
        Some(Hit::Key(spot)) => {
            let chosen = app.graph.selected.contains(&spot);
            app.graph.active = spot.0;
            if mods.shift && !right {
                match chosen {
                    true => app.graph.selected.retain(|s| *s != spot),
                    false => app.graph.selected.push(spot),
                }
                return None;
            }
            if !chosen {
                app.graph.selected = vec![spot];
            }
            app.see_graph_moves();
            if spot.1 >= 0 {
                app.go_to_frame(spot.1 as u32);
            }
            let list = app.graph.selected.clone();
            (!right && !app.refuse_graph()).then(|| Drag::Keys { before: m.clone(), list, held: spot, from: o })
        }
        Some(Hit::Handle(spot, side)) if !right => {
            let curve = m.curve(spot.0);
            let i = curve.keys().iter().position(|k| k.frame == spot.1)?;
            let off = plot.handle(spot.0, curve, i, side)? - o;
            app.graph.active = spot.0;
            app.see_graph_moves();
            (!app.refuse_graph()).then(|| Drag::Handle { before: m.clone(), key: spot, side, off })
        }
        Some(Hit::Line(c)) if !mods.shift => {
            app.graph.active = c;
            if mods.command && !right {
                app.add_graph_key(c, plot.g.frame(o.x).max(0) as i32);
            } else if !right {
                app.graph.selected = m.curve(c).keys().iter().map(|k| (c, k.frame)).collect();
            }
            None
        }
        _ if right => None,
        None if numbers => Some(Drag::Zoom),
        _ => Some(box_from(app, o, mods.shift)),
    }
}

/// A box that selects what is in it, `more` than there is already or only that.
fn box_from(app: &mut App, from: Pos2, more: bool) -> Drag {
    if !more {
        app.graph.selected.clear();
    }
    Drag::Box { from, keep: app.graph.selected.clone(), active: app.graph.active }
}

fn drag(app: &mut App, ui: &Ui, plot: &Plot, p: Pos2, mods: egui::Modifiers) {
    let rect = plot.rect;
    match app.graph.drag.clone() {
        Some(Drag::Scrub) => scrub_to(app, plot.g.frame(p.x).clamp(0, 99_999) as u32),
        Some(Drag::Zoom) => {
            let by = ui.input(|i| i.pointer.delta().y);
            let s = &mut app.graph.scales[unit(app.graph.active) as usize];
            if by != 0.0 {
                s.zoom((s.low + s.high) / 2.0, (by * 0.01).exp());
            }
            ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
        }
        Some(Drag::Keys { before, list, held, from }) => {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let mut d = p - from;
            if mods.shift {
                // Only in time, or only in value.
                d = if d.x.abs() > d.y.abs() { vec2(d.x, 0.0) } else { vec2(0.0, d.y) };
            }
            let first = list.iter().map(|s| s.1).filter(|f| *f >= 0).min().unwrap_or(0);
            let by = ((d.x / plot.g.cell()).round() as i32).max(-first);
            let (new, now) = app.with_moved(&before, &list, by, |c| plot.lift(&before, held, c, d.y), false);
            if new != app.graph_motion() {
                app.edit_graph("Move keys", DRAG, |m| {
                    let pivot = m.pivot;
                    *m = new.clone();
                    m.pivot = pivot;
                });
                app.graph.selected = now;
                app.go_to_frame((held.1 + by).max(0) as u32);
            }
        }
        Some(Drag::Handle { before, key: (c, frame), side, off }) => {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let curve = before.curve(c);
            let Some(i) = curve.keys().iter().position(|k| k.frame == frame) else { return };
            let d = p + off - plot.key(c, &curve.keys()[i]);
            let mut to = (d.x / plot.g.cell(), -d.y * plot.scales[unit(c) as usize].per_point(rect));
            if mods.shift {
                to.1 = 0.0;
            }
            let join = curve.joined(i) && !mods.alt;
            app.edit_graph("Bend curve", DRAG, |m| {
                let mut new = before.curve(c).clone();
                new.set_handle(frame, side, to, join);
                *m.curve_mut(c) = new;
            });
        }
        Some(Drag::Box { from, keep, active }) => {
            let area = Rect::from_two_pos(from, p);
            let m = app.graph_motion();
            let inside = app.graph.order().flat_map(|c| {
                let keys = m.curve(c).keys().iter();
                keys.filter(move |k| area.contains(plot.key(c, k))).map(move |k| (c, k.frame))
            });
            let mut list: Vec<Spot> = inside.collect();
            list.retain(|s| !keep.contains(s));
            let first = list.first().filter(|_| !list.iter().any(|s| s.0 == active));
            app.graph.active = first.map_or(active, |s| s.0);
            app.graph.selected = keep.into_iter().chain(list).collect();
        }
        None => {}
    }
}

fn menu(app: &mut App, ui: &mut Ui) {
    // The key does the same without the menu.
    let name = |ui: &Ui, text: &str, act: Act| Cmd::Curve(act).explain(text, ui.ctx());
    let button = |app: &mut App, ui: &mut Ui, text: &str, act: Act| {
        let key = Cmd::Curve(act).shortcut(ui.ctx());
        if ui.add(egui::Button::new(text).shortcut_text(key)).clicked() {
            app.graph_act(&ui.ctx().clone(), act);
            ui.close();
        }
    };
    let keyed = app.graph_motion().is_keyed();
    if app.graph.selected.is_empty() {
        let (c, at) = (app.graph.active, app.graph.menu_at);
        if ui.button(format!("Add a key for {} here", app.graph.label(c))).clicked() {
            app.add_graph_key(c, at);
            ui.close();
        }
        commands::item(app, ui, if app.graph.on_camera() { Cmd::CameraKey } else { Cmd::MotionKey });
    } else {
        ui.menu_button(name(ui, "To the next key", Act::Interpolation), |ui| {
            if let Some(e) = curve_choices(ui, app.graph_ease(), false) {
                app.set_graph_ease(e);
            }
        });
        ui.menu_button(name(ui, "Handles", Act::Handles), |ui| {
            if let Some(h) = handle_choices(ui, app.graph_handles(), false) {
                app.set_graph_handles(h);
            }
        });
    }
    if keyed {
        ui.menu_button(name(ui, "Before and after the keys", Act::Beyond), |ui| beyond_menu(app, ui, false));
    }
    ui.separator();
    if !app.graph.selected.is_empty() {
        button(app, ui, "Move", Act::Move);
        button(app, ui, "Scale", Act::Scale);
        button(app, ui, "Duplicate", Act::Duplicate);
        if ui.button("Copy").clicked() {
            app.copy_graph_keys();
            ui.close();
        }
        button(app, ui, "Delete", Act::Delete);
    }
    if ui.add_enabled(!app.graph.copied.is_empty(), egui::Button::new("Paste at the playhead")).clicked() {
        app.paste_graph_keys();
        ui.close();
    }
    ui.separator();
    if keyed {
        button(app, ui, "Select all", Act::All);
        button(app, ui, "Select up to the playhead", Act::Earlier);
        button(app, ui, "Select from the playhead on", Act::Later);
    }
    button(app, ui, "Hide this curve", Act::Hide);
    button(app, ui, "Hide the others", Act::HideOthers);
    button(app, ui, "Show all curves again", Act::ShowAll);
    for (cmd, selected) in [(Cmd::FrameAll, false), (Cmd::FrameSelected, true)] {
        let text = if selected { "Zoom to the selected keys" } else { "Zoom to all of the curves" };
        let b = egui::Button::new(text).shortcut_text(cmd.shortcut(ui.ctx()));
        if ui.add_enabled(!selected || !app.graph.selected.is_empty(), b).clicked() {
            app.frame_graph(selected);
            ui.close();
        }
    }
    ui.weak("Double-click a curve to add a key.");
}

fn paint(app: &App, ui: &Ui, plot: &Plot, ruler: Rect) {
    let (rect, g, graph) = (plot.rect, plot.g, &app.graph);
    let all = ui.painter_at(rect.union(ruler));
    all.rect_filled(ruler, 0.0, theme::PANEL);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, theme::SUNKEN);
    let small = FontId::proportional(10.0);

    // Time. The same frames are numbered as on the timeline above.
    let step_of =
        |room: f32| [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000].into_iter().find(|s| *s as f32 * g.cell() >= room);
    let every = step_of(34.0).unwrap_or(2000);
    let shot = app.shot().range();
    let played = Rect::from_x_y_ranges(g.x(shot.start as f32)..=g.x(shot.end as f32), rect.y_range());
    p.rect_filled(played, 0.0, Color32::from_rgb(26, 27, 30));
    for f in g.frame(rect.left()).max(0)..=g.frame(rect.right()) {
        if f == 0 || (f + 1) % every == 0 {
            let x = g.x(f as f32 + 0.5);
            p.vline(x, rect.y_range(), Stroke::new(1.0, Color32::from_rgb(34, 35, 39)));
            all.text(pos2(x, ruler.center().y), Align2::CENTER_CENTER, f + 1, small.clone(), theme::DIM);
        }
    }
    crate::timeline::paint_used(app, &p, rect, |f| g.x(f));

    // Values of the channel in hand.
    let (u, scale) = (unit(graph.active), graph.scale(graph.active));
    let every = step(scale.per_point(rect) * u.shown() * 26.0);
    let (low, high) = (scale.low * u.shown() / every, scale.high * u.shown() / every);
    let lines = (low.ceil() as i64..=high.floor() as i64).map(|i| i as f32 * every);
    let mut labels = Vec::new();
    for v in lines.take(60) {
        let y = scale.y(v / u.shown(), rect);
        let line = if v == 0.0 { Color32::from_rgb(62, 64, 70) } else { Color32::from_rgb(38, 40, 44) };
        p.hline(rect.x_range(), y, Stroke::new(1.0, line));
        let digits = if every < 1.0 { 1 } else { 0 };
        labels.push((y, format!("{v:.digits$}")));
    }

    let m = app.graph_motion();
    let mut order: Vec<Channel> = graph.order().filter(|c| m.curve(*c).is_keyed() || *c == graph.active).collect();
    order.reverse();
    for &c in &order {
        let (curve, ink) = (m.curve(c), color(c));
        let ink = if c == graph.active { ink } else { ink.gamma_multiply(0.6) };
        let line = plot.line(c, curve);
        if curve.is_keyed() {
            let width = if c == graph.active { 2.0 } else { 1.4 };
            p.add(Shape::line(line, Stroke::new(width, ink)));
            // What nobody has set by hand is paler, and so are keys that come
            // round again.
            let pale = ink.gamma_multiply(0.5);
            for line in plot.beyond(c, curve) {
                p.add(Shape::line(line, Stroke::new(width * 0.8, pale)));
            }
            for at in plot.echoes(c, curve) {
                p.circle_filled(at, 2.5, pale);
            }
        } else {
            p.extend(Shape::dashed_line(&line, Stroke::new(1.0, ink.gamma_multiply(0.6)), 4.0, 5.0));
        }
    }
    for &c in &order {
        let (curve, ink) = (m.curve(c), color(c));
        for (i, k) in curve.keys().iter().enumerate() {
            let (at, chosen) = (plot.key(c, k), graph.selected.contains(&(c, k.frame)));
            if graph.bends(c, k.frame) {
                // Those of the selected keys stand out.
                let ink = if chosen { Color32::WHITE } else { ink };
                for h in [Side::Left, Side::Right].into_iter().filter_map(|s| plot.handle(c, curve, i, s)) {
                    p.line_segment([at, h], Stroke::new(1.0, ink.gamma_multiply(if chosen { 0.7 } else { 0.45 })));
                    p.circle(
                        h,
                        3.5,
                        theme::SUNKEN,
                        Stroke::new(1.4, ink.gamma_multiply(if chosen { 1.0 } else { 0.7 })),
                    );
                }
            }
            let (fill, edge) = if chosen { (Color32::WHITE, ink) } else { (ink, theme::SUNKEN) };
            diamond(&p, at, if chosen { 5.5 } else { 4.5 }, fill, Stroke::new(1.3, edge));
        }
    }

    // The playhead, with the value of the curve in hand.
    let now = app.cursor.frame as f32;
    let x = g.x(now + 0.5);
    let head = Rect::from_x_y_ranges(g.x(now)..=g.x(now) + g.cell().max(2.0), ruler.y_range());
    all.rect_filled(head, 2.0, theme::ACCENT);
    if g.cell() >= 14.0 {
        all.text(head.center(), Align2::CENTER_CENTER, now + 1.0, small.clone(), Color32::BLACK);
    }
    p.vline(x, rect.y_range(), Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.7)));
    if graph.shows(graph.active) && m.curve(graph.active).key_at(now as i32).is_none() {
        let v = m.curve(graph.active).at(now);
        p.circle(plot.at(graph.active, now, v), 3.0, color(graph.active), Stroke::new(1.0, theme::SUNKEN));
    }
    for (y, text) in labels {
        let at = pos2(rect.left() + 5.0, y - 6.0);
        p.text(at, Align2::LEFT_CENTER, text, small.clone(), color(graph.active).gamma_multiply(0.75));
    }
    if let (Some(Drag::Box { from, .. }), Some(to)) = (&graph.drag, ui.input(|i| i.pointer.latest_pos())) {
        let r = Rect::from_two_pos(*from, to);
        p.rect(r, 0.0, theme::ACCENT.gamma_multiply(0.1), Stroke::new(1.0, theme::ACCENT), egui::StrokeKind::Inside);
    }
    if !m.is_keyed() {
        let key = |c: Cmd| c.key_or_name(ui.ctx());
        let text = if graph.on_camera() {
            let (here, there) = (key(Cmd::Curve(Act::Add)), key(Cmd::CameraKey));
            format!("The camera has no keys yet. {here} sets one here, {there} on the canvas.")
        } else {
            format!("No keys yet. {} sets one for the layer, here or on the canvas.", key(Cmd::MotionKey))
        };
        let at = pos2(rect.center().x, rect.bottom() - rect.height() * 0.2);
        p.text(at, Align2::CENTER_CENTER, text, FontId::proportional(12.0), theme::DIM);
    }
}

#[cfg(test)]
mod tests {
    use super::act::moved;
    use super::*;
    use anima_core::camera::Pose;

    fn motion() -> Motion {
        let mut m = Motion::default();
        *m.curve_mut(Channel::X) = Curve::with_keys(0.0, [Key::new(0, 0.0), Key::new(10, 100.0), Key::new(20, 50.0)]);
        *m.curve_mut(Channel::Turn) = Curve::with_keys(0.0, [Key::new(0, 0.0), Key::new(10, 90.0)]);
        m
    }

    fn plot<R>(m: &Motion, f: impl FnOnce(&Graph, &Plot) -> R) -> R {
        let rect = Rect::from_min_size(pos2(246.0, 100.0), vec2(600.0, 200.0));
        let g = Grid::bare(rect, &crate::timeline::Timeline::default());
        let mut graph = Graph::default();
        for u in Unit::ALL {
            let list = Channel::ALL.into_iter().filter(|c| unit(*c) == u);
            graph.scales[u as usize] = fitted(list.map(|c| m.curve(c)), u).unwrap();
        }
        let scales = graph.scales;
        f(&graph, &Plot { rect, g: &g, scales })
    }

    #[test]
    fn all_curves_fit_and_flat_ones_are_in_the_middle() {
        let m = motion();
        plot(&m, |graph, p| {
            assert_eq!((graph.scales[0].low, graph.scales[0].high), (-15.0, 115.0));
            assert_eq!(p.at(Channel::ScaleX, 0.0, 1.0).y, 200.0);
            let s = graph.scales[0];
            assert!((s.value(s.y(42.0, p.rect), p.rect) - 42.0).abs() < 1e-3);
        });
    }

    #[test]
    fn keys_win_over_lines_and_handles_show_on_the_curve_in_hand() {
        let m = motion();
        plot(&m, |graph, p| {
            let key = p.at(Channel::X, 10.0, 100.0);
            assert_eq!(hit(graph, &m, p, key + vec2(2.0, 1.0)), Some(Hit::Key((Channel::X, 10))));
            let half = p.at(Channel::X, 5.0, m.curve(Channel::X).at(5.0));
            assert_eq!(hit(graph, &m, p, half), Some(Hit::Line(Channel::X)));
            let handle = p.handle(Channel::X, m.curve(Channel::X), 1, Side::Right).unwrap();
            let found = |graph: &Graph| hit(graph, &m, p, handle + vec2(0.0, -6.0));
            let it = Some(Hit::Handle((Channel::X, 10), Side::Right));
            assert_eq!(found(graph), it);
            assert_eq!(found(&Graph { active: Channel::Turn, ..Graph::default() }), None);
            let selected = vec![(Channel::X, 10)];
            assert_eq!(found(&Graph { active: Channel::Turn, selected, ..Graph::default() }), it);
            let graph = Graph { hidden: vec![Channel::X], ..Graph::default() };
            assert_ne!(hit(&graph, &m, p, key), Some(Hit::Key((Channel::X, 10))));
        });
    }

    #[test]
    fn keys_of_several_channels_move_together() {
        let list = [(Channel::X, 10), (Channel::Turn, 10)];
        let (m, now) = moved(&motion(), &list, 5, |c| if c == Channel::X { 7.0 } else { 0.0 }, false);
        assert_eq!(now, [(Channel::X, 15), (Channel::Turn, 15)]);
        assert_eq!((m.pose(15).x, m.pose(15).turn, m.pose(20).x), (107.0, 90.0, 50.0));
        assert!(!m.has_key(10));
        let (m, _) = moved(&motion(), &list, 15, |_| 1.0, true);
        assert_eq!((m.pose(10).x, m.pose(25).x), (100.0, 101.0), "a copy leaves them where they are");
    }

    #[test]
    fn it_can_be_seen_how_a_curve_goes_on() {
        let mut m = motion();
        let first = |m: &Motion, i: usize| plot(m, |_, p| p.beyond(Channel::X, m.curve(Channel::X))[i].clone());
        assert_eq!(first(&m, 1).len(), 2);
        m.curve_mut(Channel::X).after = Beyond::Cycle;
        plot(&m, |_, p| {
            let curve = m.curve(Channel::X);
            let at = p.at(Channel::X, 25.0, curve.at(25.0));
            let near = |q: &Pos2| q.distance(at) < 6.0;
            assert!(p.beyond(Channel::X, curve)[1].iter().any(near), "it is drawn where it is");
            assert_eq!(p.echoes(Channel::X, curve)[0], p.at(Channel::X, 20.0 + 10.0, 100.0));
        });
        assert!(first(&m, 0).iter().all(|p| p.y == first(&m, 0)[0].y));
    }

    #[test]
    fn the_camera_is_drawn_where_it_goes_and_has_handles() {
        let mut c = Camera::default();
        c.add_key(0, Pose::default());
        c.add_key(20, Pose { x: 300.0, zoom: 4.0, ..Pose::default() });
        c.set_ease(0, Ease::Linear);
        let m = c.curves();
        plot(&m, |_, p| {
            let graph = Graph { of: Of::Camera, ..Graph::default() };
            assert_eq!(graph.order().collect::<Vec<_>>(), Camera::CHANNELS);
            assert_eq!([Channel::X, Channel::ScaleX].map(|c| graph.label(c)), ["Position X", "Zoom"]);
            let curve = m.curve(Channel::X);
            // While it zooms, the way there is no straight line.
            assert!((c.at(10).x - 150.0).abs() > 20.0);
            let line = p.line(Channel::X, curve);
            for f in [4, 10, 16] {
                let at = p.at(Channel::X, f as f32, c.at(f).x);
                assert!(line.windows(2).any(|w| to_line(at, w[0], w[1]) < 3.0));
            }
            let key = p.at(Channel::X, 20.0, 300.0);
            assert_eq!(hit(&graph, &m, p, key), Some(Hit::Key((Channel::X, 20))));
            let handle = p.handle(Channel::X, curve, 1, Side::Left).unwrap();
            assert_eq!(hit(&graph, &m, p, handle), Some(Hit::Handle((Channel::X, 20), Side::Left)));
        });
    }

    #[test]
    fn lines_are_at_round_numbers() {
        assert_eq!([0.03, 0.7, 1.0, 1.1, 3.0, 26.0, 60.0].map(step), [0.05, 1.0, 1.0, 2.0, 5.0, 50.0, 100.0]);
    }
}

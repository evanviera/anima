//! The adjustments and filters of the Image and Filter menus, for painting. The
//! canvas shows what they do while their window is open, and with OK the
//! drawing is that way for good.

use crate::app::App;
use crate::commands::Cmd;
use crate::nodes::{curves, dropper, gradient};
use crate::repeat::{Action, Spot, Work};
use crate::theme;
use crate::timing::plural;
use anima_core::comp::retouch::{histogram, Ground};
use anima_core::comp::{Curve, Kind, Node, Value, What};
use anima_core::export::Progress;
use anima_core::keyed::Keyed;
use anima_core::{Image, Layer};
use egui::{pos2, vec2, Color32, Id, Mesh, Rect, RichText, Sense, Shape, Stroke, Ui};
use rayon::prelude::*;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::Ordering;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Effect {
    Hue,
    Brightness,
    Levels,
    Curves,
    Balance,
    GradientMap,
    Invert,
    Desaturate,
    SoftBlur,
    DirectionalBlur,
    ZoomBlur,
    LensBlur,
    Sharpen,
    Noise,
}

/// An effect with its settings.
pub struct Retouch {
    effect: Effect,
    node: Node,
}

impl Retouch {
    /// Whether each drawing gets another result, even if they are the same.
    pub fn by_frame(&self) -> bool {
        self.effect == Effect::Noise
    }
}

/// A slider for a value of a node, which is shown `by` times as large.
struct Dial(&'static str, &'static str, f32, std::ops::RangeInclusive<f32>, &'static str);

impl Effect {
    pub fn name(self) -> &'static str {
        Cmd::Retouch(self).label().trim_end_matches('…')
    }

    fn kind(self) -> (Kind, u32) {
        match self {
            Effect::Hue | Effect::Brightness | Effect::Desaturate => (Kind::Adjust, 0),
            Effect::Levels => (Kind::Levels, 0),
            Effect::Curves | Effect::Invert => (Kind::Curves, 0),
            Effect::Balance => (Kind::Balance, 0),
            Effect::GradientMap => (Kind::GradientMap, 0),
            Effect::SoftBlur => (Kind::Blur, 0),
            Effect::DirectionalBlur => (Kind::Blur, 1),
            Effect::ZoomBlur => (Kind::Blur, 2),
            Effect::LensBlur => (Kind::LensBlur, 0),
            Effect::Sharpen => (Kind::Sharpen, 0),
            Effect::Noise => (Kind::Grain, 0),
        }
    }

    /// Whether it is in the Filter menu. Those begin with the settings they had
    /// last time.
    fn is_filter(self) -> bool {
        matches!(self.kind().0, Kind::Blur | Kind::LensBlur | Kind::Sharpen | Kind::Grain)
    }

    fn node(self, app: &App) -> Node {
        let (kind, form) = self.kind();
        let mut n = Node::new(kind, [0.0; 2]);
        if kind == Kind::Blur {
            n.set_number("type", form as f32);
        }
        match self {
            Effect::Desaturate => n.set_number("saturation", -100.0),
            Effect::Invert => {
                let plain: Curve = vec![(0.0, 0.0), (1.0, 1.0)];
                let down: Curve = vec![(0.0, 1.0), (1.0, 0.0)];
                n.set("curves", Value::Curves(Box::new([down, plain.clone(), plain.clone(), plain])));
            }
            Effect::GradientMap => n.set("gradient", brush_colors(app)),
            Effect::ZoomBlur => {
                // Away from the middle of what is selected.
                if let Some(s) = &app.selection {
                    let (r, p) = (s.mask.bounds(), &app.project);
                    let middle =
                        |a: i32, b: i32, of: u32| ((a + b) as f32 / 2.0 / of as f32 * 100.0).clamp(-100.0, 200.0);
                    n.set_number("x", middle(r.x0, r.x1, p.width));
                    n.set_number("y", middle(r.y0, r.y1, p.height));
                }
            }
            _ => {}
        }
        n
    }

    fn dials(self) -> Vec<Dial> {
        let percent = |key, name| Dial(key, name, 1.0, -100.0..=100.0, "%");
        match self {
            Effect::Hue => vec![
                Dial("hue", "Hue", 1.0, -180.0..=180.0, "°"),
                percent("saturation", "Saturation"),
                Dial("exposure", "Brightness", 50.0, -100.0..=100.0, "%"),
            ],
            Effect::Brightness => vec![
                Dial("exposure", "Brightness", 50.0, -100.0..=100.0, "%"),
                percent("contrast", "Contrast"),
                percent("warmth", "Warmth"),
            ],
            Effect::SoftBlur => vec![Dial("size", "Size", 1.0, 0.0..=400.0, " px")],
            Effect::DirectionalBlur => vec![
                Dial("size", "Length", 1.0, 0.0..=1000.0, " px"),
                Dial("angle", "Direction", 1.0, -180.0..=180.0, "°"),
            ],
            Effect::ZoomBlur => vec![Dial("size", "Size", 1.0, 0.0..=1000.0, " px")],
            Effect::LensBlur => vec![
                Dial("size", "Size", 1.0, 0.0..=400.0, " px"),
                Dial("turn", "Turn", 1.0, -180.0..=180.0, "°"),
                Dial("round", "Rounded blades", 1.0, 0.0..=100.0, "%"),
                Dial("lights", "Bright spots", 1.0, 0.0..=100.0, "%"),
                Dial("rim", "Bright rim", 1.0, 0.0..=100.0, "%"),
            ],
            Effect::Sharpen => vec![
                Dial("amount", "Lines", 1.0, 0.0..=400.0, "%"),
                Dial("size", "Size", 1.0, 0.3..=50.0, " px"),
                percent("clarity", "Clarity"),
                Dial("skip", "Leave alone", 1.0, 0.0..=50.0, "%"),
            ],
            Effect::Noise => vec![
                Dial("amount", "Amount", 1.0, 0.0..=100.0, "%"),
                Dial("size", "Size", 1.0, 1.0..=50.0, " px"),
                Dial("colour", "In colour", 1.0, 0.0..=100.0, "%"),
            ],
            _ => Vec::new(),
        }
    }
}

/// From the colour to the one behind it, as they are.
fn brush_colors(app: &App) -> Value {
    Value::Gradient(vec![(0.0, app.prefs.fg), (1.0, app.prefs.bg)])
}

fn number(n: &Node, key: &str) -> f32 {
    match n.value(key) {
        Some(Value::Number(k)) => k.value,
        _ => 0.0,
    }
}

/// What the canvas shows instead of the drawings: for each layer and drawing
/// the changed one.
#[derive(Default)]
struct Shown {
    key: u64,
    images: HashMap<(usize, u64), Arc<Image>>,
}

/// The window with the settings.
pub struct Adjust {
    id: u64,
    effect: Effect,
    node: Node,
    /// For all drawings of the layers.
    all: bool,
    preview: bool,
    shown: Shown,
    busy: bool,
    /// The brightness of what is there, for a set of drawings.
    counted: (u64, Vec<f32>),
    /// The part that the colour balance is about.
    part: usize,
    /// What was answered with the keyboard.
    answer: Option<bool>,
}

#[derive(Default)]
pub struct Adjusting {
    pub open: Option<Adjust>,
    /// Filters with the settings they had last.
    used: Vec<(Effect, Node)>,
    last: Option<Effect>,
    next_id: u64,
}

impl Adjusting {
    /// A drawing as it will be, if the canvas is to show it.
    pub fn shown_on(&self, layer: usize, image: &Image) -> Option<Arc<Image>> {
        let a = self.open.as_ref().filter(|a| a.preview)?;
        a.shown.images.get(&(layer, image.rev())).cloned()
    }

    fn settings(&self, e: Effect) -> Option<&Node> {
        self.used.iter().find(|u| u.0 == e).map(|u| &u.1)
    }
}

impl Adjust {
    fn action(&self) -> Action {
        Action::Retouch(Arc::new(Retouch { effect: self.effect, node: self.node.clone() }))
    }

    /// The drawings to change, as (layer, drawing).
    fn drawings(&self, app: &App) -> Vec<(usize, usize)> {
        let layers = &app.shot().layers;
        let all = |i: usize| match self.all {
            true => 0..layers[i].instances.len(),
            false => layers[i].resolve(app.cursor.frame).map_or(0..0, |d| d..d + 1),
        };
        app.adjustable().into_iter().flat_map(|i| all(i).map(move |d| (i, d))).collect()
    }

    /// The drawings that are seen now.
    fn seen(&self, app: &App) -> Vec<(Spot, Arc<Image>)> {
        let layers = &app.shot().layers;
        let now = |i: usize| {
            let l = &layers[i];
            let d = l.resolve(app.cursor.frame)?;
            Some((Spot(i, l.head(d)), l.instances[d].image.clone()))
        };
        app.adjustable().into_iter().filter_map(now).collect()
    }

    /// The same number as long as the canvas would show the same.
    fn key(&self, app: &App, list: &[(Spot, Arc<Image>)]) -> u64 {
        let mut h = DefaultHasher::new();
        self.node.settings().hash(&mut h);
        app.selection.as_ref().map(|s| Arc::as_ptr(&s.mask)).hash(&mut h);
        for (at, i) in list {
            (at, i.rev(), app.shot().layers[at.0].alpha_lock).hash(&mut h);
        }
        // 0 stands for nothing yet.
        h.finish() | 1
    }

    /// Works out what to show on another thread. One thing after the other: what
    /// was set in the meantime comes next.
    fn prepare(&mut self, app: &App) {
        if !self.preview || self.busy {
            return;
        }
        let list = self.seen(app);
        let key = self.key(app, &list);
        if self.shown.key == key {
            return;
        }
        if self.node.does_nothing() || list.is_empty() {
            self.shown = Shown { key, images: HashMap::new() };
            return;
        }
        self.busy = true;
        let (id, (_, work)) = (self.id, app.work(&self.action(), 0));
        app.files.background(move || {
            let one = |(at, i): &(Spot, Arc<Image>)| Some(((at.0, i.rev()), Arc::new(work(*at, i)?)));
            let images = list.par_iter().filter_map(one).collect();
            Box::new(move |app: &mut App| {
                if let Some(a) = app.adjust.open.as_mut().filter(|a| a.id == id) {
                    a.busy = false;
                    a.shown = Shown { key, images };
                }
            })
        });
    }

    /// Counts the brightness again if the drawings are not the same any more.
    fn count(&mut self, app: &App) {
        let list = self.seen(app);
        let mut h = DefaultHasher::new();
        list.iter().for_each(|(_, i)| i.rev().hash(&mut h));
        app.selection.as_ref().map(|s| Arc::as_ptr(&s.mask)).hash(&mut h);
        let about = h.finish() | 1;
        if self.counted.0 == about {
            return;
        }
        let masks = app.masks(None);
        let mut sum = vec![0.0; 256];
        for (at, i) in &list {
            histogram(i, masks.on(at.0).as_deref()).iter().enumerate().for_each(|(v, n)| sum[v] += n);
        }
        self.counted = (about, sum);
    }
}

impl App {
    /// The selected layers that have paint of their own to change.
    fn adjustable(&self) -> Vec<usize> {
        let free = |i: &usize| {
            let l = &self.shot().layers[*i];
            !l.locked && l.coloring.is_none()
        };
        self.drawn().into_iter().filter(free).collect()
    }

    /// Opens the window of an effect, or does it at once if there is nothing to
    /// set.
    pub fn retouch(&mut self, effect: Effect) {
        self.commit_float();
        self.swap = None;
        if self.paintable().is_empty() {
            return;
        }
        if self.adjustable().is_empty() {
            return self.toast("The colours of this layer come from the lines of another one");
        }
        let node = self.adjust.settings(effect).cloned().unwrap_or_else(|| effect.node(self));
        self.adjust.next_id += 1;
        let a = Adjust {
            id: self.adjust.next_id,
            effect,
            node,
            all: false,
            preview: self.adjust.open.as_ref().is_none_or(|a| a.preview),
            shown: Shown::default(),
            busy: false,
            counted: (0, Vec::new()),
            part: 1,
            answer: None,
        };
        if matches!(effect, Effect::Invert | Effect::Desaturate) {
            self.adjust.open = None;
            return self.finish_adjust(a);
        }
        self.adjust.open = Some(a);
    }

    /// The last filter with the same settings, without asking.
    pub fn last_filter(&mut self) {
        let Some(effect) = self.adjust.last else {
            return self.toast("No filter was used yet. Choose one from the Filter menu.");
        };
        self.retouch(effect);
        if let Some(a) = self.adjust.open.take() {
            self.finish_adjust(a);
        }
    }

    fn finish_adjust(&mut self, a: Adjust) {
        self.stop();
        self.commit_float();
        if a.effect.is_filter() {
            self.adjust.used.retain(|u| u.0 != a.effect);
            self.adjust.used.push((a.effect, a.node.clone()));
            self.adjust.last = Some(a.effect);
        }
        let list = a.drawings(self);
        let (action, by_frame) = (a.action(), a.effect == Effect::Noise);
        let (label, work) = self.work(&action, 0);
        self.last_action = Some(Arc::new(action));
        if list.len() > 1 {
            return self.change_later(label, list, by_frame, work);
        }
        // Most often it is there already.
        let seen = a.seen(self);
        let ready = if a.shown.key == a.key(self, &seen) { a.shown.images } else { HashMap::new() };
        let work: Work = Box::new(move |at, i| match ready.get(&(at.0, i.rev())) {
            Some(i) => Some(Image::clone(i)),
            None => work(at, i),
        });
        if self.change_drawings(label, list, by_frame, work) == 0 {
            self.toast("That changes nothing here");
        }
    }

    /// Like [`App::change_drawings`], for work that takes longer: one can go on
    /// in the meantime. What was changed by hand until then stays that way.
    fn change_later(&mut self, label: &'static str, list: Vec<(usize, usize)>, by_frame: bool, work: Work) {
        type Key = (u64, u64, u32);
        let key = move |l: &Layer, d: usize| -> Key {
            (l.id, l.instances[d].image.rev(), if by_frame { l.head(d) } else { 0 })
        };
        let layers = &self.shot().layers;
        let mut jobs: HashMap<Key, (Spot, Arc<Image>)> = HashMap::new();
        for (i, d) in &list {
            let l = &layers[*i];
            jobs.entry(key(l, *d)).or_insert_with(|| (Spot(*i, l.head(*d)), l.instances[*d].image.clone()));
        }
        let jobs: Vec<_> = jobs.into_iter().filter(|(_, (_, i))| !i.is_blank()).collect();
        // Large ones need a lot of memory while they are worked on.
        let largest = jobs.iter().map(|(_, (_, i))| i.tile_bounds().area()).max().unwrap_or(0);
        let at_once = ((60 << 20) / largest.max(1)).clamp(1, 16);
        let progress = Arc::new(Progress::default());
        progress.total.store(jobs.len() as u32, Ordering::Relaxed);
        let (shot, shown) = (self.shot().id, Some(progress.clone()));
        self.files.task(format!("{label} on {}", plural(list.len(), "drawing")), shown, move || {
            let mut made: HashMap<Key, Arc<Image>> = HashMap::new();
            for some in jobs.chunks(at_once) {
                if progress.cancel.load(Ordering::Relaxed) {
                    made.clear();
                    break;
                }
                let one = |(k, (at, i)): &(Key, (Spot, Arc<Image>))| Some((*k, Arc::new(work(*at, i)?)));
                made.par_extend(some.par_iter().filter_map(one));
                progress.done.fetch_add(some.len() as u32, Ordering::Relaxed);
            }
            let stopped = progress.cancel.load(Ordering::Relaxed);
            Box::new(move |app: &mut App| {
                let Some(s) = app.project.shots.iter().position(|s| s.id == shot).filter(|_| !stopped) else { return };
                let mut places = Vec::new();
                for (i, l) in app.project.shots[s].layers.iter().enumerate() {
                    let new = |d: usize| Some((i, d, made.get(&key(l, d))?.clone()));
                    places.extend((0..l.instances.len()).filter_map(new));
                }
                if places.is_empty() {
                    return app.toast("That changes nothing here");
                }
                let n = places.len();
                app.edit(label, |p, _| {
                    let s = p.shot_mut(s);
                    places.into_iter().for_each(|(i, d, new)| s.layer_mut(i).instances[d].image = new);
                });
                app.toast(format!("{label} on {}", plural(n, "drawing")));
            })
        });
    }

    /// Looks at the keys that answer the window, before they mean something
    /// else.
    pub fn adjust_keys(&mut self, ctx: &egui::Context) {
        let Some(a) = &mut self.adjust.open else { return };
        if ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx) || dropper::waiting(ctx) {
            return;
        }
        let pressed = |k| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if pressed(egui::Key::Enter) {
            a.answer = Some(true);
        } else if pressed(egui::Key::Escape) {
            a.answer = Some(false);
        }
    }

    /// A click on the canvas while the window is open. True if that is all it
    /// does.
    pub fn adjust_press(&mut self, paper: (f32, f32)) -> bool {
        let Some(a) = &mut self.adjust.open else { return false };
        if a.effect == Effect::ZoomBlur {
            a.node.set_number("x", paper.0 / self.project.width as f32 * 100.0);
            a.node.set_number("y", paper.1 / self.project.height as f32 * 100.0);
            return true;
        }
        if matches!(self.tool, crate::app::Tool::Rect | crate::app::Tool::Lasso | crate::app::Tool::Wand) {
            return false;
        }
        let text = format!("Press OK or Cancel in “{}” first", a.effect.name());
        self.toast(text);
        true
    }

    /// The point that a zoom goes away from, on the paper.
    pub fn adjust_point(&self) -> Option<(f32, f32)> {
        let a = self.adjust.open.as_ref().filter(|a| a.effect == Effect::ZoomBlur)?;
        let at = |key, of: u32| number(&a.node, key) / 100.0 * of as f32;
        Some((at("x", self.project.width), at("y", self.project.height)))
    }

    pub fn close_adjust(&mut self) {
        if self.adjust.open.take().is_some() {
            dropper::stop(&self.files.ctx);
        }
    }

    /// What an effect needs to know about each layer.
    pub fn grounds(
        &self,
    ) -> impl Fn(usize, u32, &Image, &Node, Option<&anima_core::Mask>) -> Option<Image> + Send + Sync {
        let (project, shot) = (self.project.clone(), self.cursor.shot);
        let stage = project.stage(self.shot());
        let on = |i: usize| {
            let back = self.place_of(i).and_then(|m| m.invert());
            (back.map_or(stage, |m| m.map_rect(&stage)), self.shot().layers[i].alpha_lock)
        };
        let layers: Vec<_> = (0..self.shot().layers.len()).map(on).collect();
        move |layer, frame, image, node, mask| {
            let (stage, lock) = layers[layer];
            node.retouch(image, Ground { project: &project, shot, frame, stage, mask, lock })
        }
    }
}

impl Retouch {
    pub fn work(self: &Arc<Self>, app: &App) -> (&'static str, Work) {
        let (masks, on, this) = (app.masks(None), app.grounds(), self.clone());
        let go = move |at: Spot, i: &Arc<Image>| on(at.0, at.1, i, &this.node, masks.on(at.0).as_deref());
        (self.effect.name(), Box::new(go))
    }
}

// ---- The window -------------------------------------------------------------

/// Width of what is in it.
const WIDTH: f32 = 292.0;

fn dial(ui: &mut Ui, node: &mut Node, d: &Dial) {
    let Dial(key, name, by, range, unit) = d;
    let tip = node.kind.spec().params.iter().find(|p| p.key == *key).map_or("", |p| p.tip);
    let label = ui.add(egui::Label::new(*name).sense(Sense::click()));
    let mut v = number(node, key) * by;
    let long = *range.end() > 150.0 && *range.start() == 0.0;
    let slider = egui::Slider::new(&mut v, range.clone()).suffix(*unit).max_decimals(if *by == 1.0 { 1 } else { 0 });
    let r = ui.add(slider.logarithmic(long).smallest_positive(1.0));
    let plain = Node::new(node.kind, [0.0; 2]);
    if label.on_hover_text(format!("{tip}\nDouble-click to put it back").trim_start().to_owned()).double_clicked() {
        node.set_number(key, number(&plain, key));
    } else if r.changed() {
        node.set_number(key, v / by);
    }
    ui.end_row();
}

/// Small triangles under a strip, to be dragged. `at` are their places from 0
/// to 1. Returns the one that was moved, and where to.
fn stops(ui: &Ui, strip: Rect, id: &str, at: &[f32], fill: &[Color32]) -> Option<(usize, f32)> {
    let id = Id::unique(("adjust", id));
    let area = Rect::from_min_max(strip.left_bottom() - vec2(8.0, 0.0), strip.right_bottom() + vec2(8.0, 14.0));
    let r = ui.interact(area, id, Sense::click_and_drag());
    let x = |v: f32| strip.left() + v * strip.width();
    let near = |p: f32| {
        // Of two in the same place, the one that can go there.
        let far = |i: usize| (x(at[i]) - p).abs() + if at[i] < 0.5 { -0.01 * i as f32 } else { 0.01 * i as f32 };
        (0..at.len()).min_by(|a, b| far(*a).total_cmp(&far(*b)))
    };
    let pos = r.interact_pointer_pos();
    if ui.input(|i| i.pointer.primary_pressed()) && r.is_pointer_button_down_on() {
        let held = near(pos?.x)?;
        ui.data_mut(|d| d.insert_temp(id, held));
    }
    let held = ui.data(|d| d.get_temp::<usize>(id)).filter(|_| r.is_pointer_button_down_on());
    for (i, v) in at.iter().enumerate() {
        let c = pos2(x(*v), strip.bottom() + 1.0);
        let line = if held == Some(i) { theme::ACCENT } else { theme::TEXT };
        let points = [vec2(0.0, 0.0), vec2(5.0, 6.0), vec2(5.0, 11.0), vec2(-5.0, 11.0), vec2(-5.0, 6.0)];
        ui.painter().add(Shape::convex_polygon(points.map(|p| c + p).to_vec(), fill[i], Stroke::new(1.0, line)));
    }
    Some((held?, ((pos?.x - strip.left()) / strip.width()).clamp(0.0, 1.0)))
}

fn levels(ui: &mut Ui, n: &mut Node, counted: &[f32]) {
    let (all, _) = ui.allocate_exact_size(vec2(WIDTH, 86.0), Sense::hover());
    let graph = Rect::from_min_size(all.min + vec2(8.0, 0.0), vec2(WIDTH - 16.0, 70.0));
    let p = ui.painter().clone();
    p.rect_filled(graph, 2.0, theme::SUNKEN);
    // A single flat colour would leave no room for the rest.
    let mut sorted = counted.to_vec();
    sorted.sort_by(f32::total_cmp);
    let top = sorted.get(248).copied().unwrap_or(0.0).max(sorted.last().copied().unwrap_or(0.0) / 12.0).max(1e-3);
    let w = graph.width() / 256.0;
    for (i, v) in counted.iter().enumerate().filter(|v| *v.1 > 0.0) {
        let h = ((v / top).min(1.0).sqrt() * graph.height()).max(1.0);
        let left = graph.left() + i as f32 * w;
        let bar = Rect::from_min_max(pos2(left, graph.bottom() - h), pos2(left + w.max(1.0), graph.bottom()));
        p.rect_filled(bar, 0.0, theme::DIM);
    }
    let (black, white, middle) = (number(n, "black") / 100.0, number(n, "white") / 100.0, number(n, "middle"));
    // Where what comes out is half as bright as white.
    let half = black + (white - black) * 0.5f32.powf(middle);
    let tones = [Color32::BLACK, Color32::GRAY, Color32::WHITE];
    match stops(ui, graph, "levels", &[black, half, white], &tones) {
        Some((0, v)) => n.set_number("black", v.min(white - 0.01) * 100.0),
        Some((1, v)) => {
            let t = ((v - black) / (white - black).max(0.01)).clamp(0.03, 0.94);
            n.set_number("middle", (t.ln() / 0.5f32.ln()).clamp(0.1, 5.0));
        }
        Some((2, v)) => n.set_number("white", v.max(black + 0.01) * 100.0),
        _ => {}
    }
    ui.horizontal(|ui| {
        let mut field = |key: &str, by: f32, range: std::ops::RangeInclusive<f32>, decimals: usize, tip: &str| {
            let mut v = number(n, key) * by;
            let value = egui::DragValue::new(&mut v).range(range).max_decimals(decimals);
            if ui.add_sized([58.0, 20.0], value.speed(0.5 / 10f64.powi(decimals as i32))).on_hover_text(tip).changed() {
                n.set_number(key, v / by);
            }
        };
        field("black", 2.55, 0.0..=254.0, 0, "Everything darker than this becomes black");
        field("middle", 1.0, 0.1..=5.0, 2, "Above 1 brightens what is between, below 1 darkens it");
        field("white", 2.55, 1.0..=255.0, 0, "Everything brighter than this becomes white");
        let auto = ui.button("Auto").on_hover_text("Black and white where the darkest and the lightest paint is");
        if auto.clicked() {
            let (from, to) = ends(counted);
            n.set_number("black", from * 100.0);
            n.set_number("white", to * 100.0);
        }
    });
    ui.add_space(6.0);
    let (all, _) = ui.allocate_exact_size(vec2(WIDTH, 28.0), Sense::hover());
    let strip = Rect::from_min_size(all.min + vec2(8.0, 0.0), vec2(WIDTH - 16.0, 12.0));
    let mut mesh = Mesh::default();
    for (x, c) in [(strip.left(), Color32::BLACK), (strip.right(), Color32::WHITE)] {
        mesh.colored_vertex(pos2(x, strip.top()), c);
        mesh.colored_vertex(pos2(x, strip.bottom()), c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    p.add(mesh);
    let (low, high) = (number(n, "low") / 100.0, number(n, "high") / 100.0);
    match stops(ui, strip, "output", &[low, high], &[tones[0], tones[2]]) {
        Some((0, v)) => n.set_number("low", v * 100.0),
        Some((1, v)) => n.set_number("high", v * 100.0),
        _ => {}
    }
}

/// Where paint begins and ends between black and white, without the last few
/// pixels on both sides.
fn ends(counted: &[f32]) -> (f32, f32) {
    let few = counted.iter().sum::<f32>() * 0.001;
    fn first<'a>(mut values: impl Iterator<Item = &'a f32>, few: f32) -> Option<usize> {
        let mut sum = 0.0;
        values.position(|v| {
            sum += v;
            sum > few
        })
    }
    match (first(counted.iter(), few), first(counted.iter().rev(), few)) {
        (Some(a), Some(b)) if 255 - b > a => (a as f32 / 255.0, (255 - b) as f32 / 255.0),
        _ => (0.0, 1.0),
    }
}

fn balance(ui: &mut Ui, n: &mut Node, part: &mut usize) {
    ui.horizontal(|ui| {
        for (i, name) in ["Shadows", "Midtones", "Highlights"].into_iter().enumerate() {
            ui.selectable_value(part, i, name);
        }
    });
    let key = ["shadows", "middle", "lights"][*part];
    let Some(Value::Colour(k)) = n.value(key) else { return };
    let mut c = k.value;
    let before = c;
    for (i, (from, to)) in [("Cyan", "Red"), ("Magenta", "Green"), ("Yellow", "Blue")].into_iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add_sized([54.0, 18.0], egui::Label::new(from));
            let mut v = (c[i] - 0.5) * 200.0;
            ui.spacing_mut().slider_width = 120.0;
            if ui.add(egui::Slider::new(&mut v, -100.0..=100.0).show_value(false)).changed() {
                c[i] = 0.5 + v.round() / 200.0;
            }
            ui.add_sized([38.0, 18.0], egui::Label::new(to));
            if ui.add_sized([44.0, 18.0], egui::DragValue::new(&mut v).range(-100.0..=100.0).max_decimals(0)).changed()
            {
                c[i] = 0.5 + v / 200.0;
            }
        });
    }
    if c != before {
        n.set(key, Value::Colour(Keyed::new(c)));
    }
    let mut keep = number(n, "keep") >= 0.5;
    if ui.checkbox(&mut keep, "Keep the brightness").changed() {
        n.set_number("keep", keep as u8 as f32);
    }
}

fn settings(app: &App, ui: &mut Ui, a: &mut Adjust) {
    let place = |ui: &mut Ui, h: f32| ui.allocate_exact_size(vec2(WIDTH, h), Sense::hover()).0;
    match a.effect {
        Effect::Levels => {
            a.count(app);
            return levels(ui, &mut a.node, &a.counted.1);
        }
        Effect::Balance => return balance(ui, &mut a.node, &mut a.part),
        Effect::Curves => {
            let at = place(ui, 250.0);
            let Some(Value::Curves(c)) = a.node.value("curves") else { return };
            if let Some(c) = curves(ui, at, c) {
                a.node.set("curves", Value::Curves(Box::new(c)));
            }
            ui.weak("Click to add a point, drag it out to remove it");
            return;
        }
        Effect::GradientMap => {
            let at = place(ui, 58.0);
            let Some(Value::Gradient(g)) = a.node.value("gradient") else { return };
            let (mut new, old) = (gradient(app, ui, at, g), g.clone());
            ui.horizontal(|ui| {
                if ui.button("Brush colours").on_hover_text("From the colour to the background colour").clicked() {
                    a.node.set("gradient", brush_colors(app));
                }
                if ui.button("Turn around").on_hover_text("Dark becomes light").clicked() {
                    new = Some(old.iter().rev().map(|s| (1.0 - s.0, s.1)).collect());
                }
            });
            if let Some(g) = new {
                a.node.set("gradient", Value::Gradient(g));
            }
            return;
        }
        _ => {}
    }
    egui::Grid::new("dials").num_columns(2).spacing(vec2(10.0, 7.0)).show(ui, |ui| {
        ui.spacing_mut().slider_width = 130.0;
        for (i, d) in a.effect.dials().iter().enumerate() {
            let shape = number(&a.node, "shape") as usize;
            if a.effect == Effect::LensBlur {
                if i == 1 {
                    discs(ui, &mut a.node);
                }
                // These are for discs with corners.
                if (d.0 == "turn" && matches!(shape, 0 | 5)) || (d.0 == "round" && !(1..=4).contains(&shape)) {
                    continue;
                }
            }
            dial(ui, &mut a.node, d);
        }
    });
    if a.effect == Effect::ZoomBlur {
        ui.weak("Click on the canvas to set the middle");
    }
}

fn discs(ui: &mut Ui, n: &mut Node) {
    let Some(p) = n.kind.spec().params.iter().find(|p| p.key == "shape") else { return };
    let What::Choice { names, .. } = p.what else { return };
    let now = (number(n, "shape") as usize).min(names.len() - 1);
    ui.label(p.label).on_hover_text(p.tip);
    egui::ComboBox::from_id_salt("discs").width(130.0).selected_text(names[now]).show_ui(ui, |ui| {
        for (i, name) in names.iter().enumerate() {
            if ui.selectable_label(i == now, *name).clicked() {
                n.set_number("shape", i as f32);
            }
        }
    });
    ui.end_row();
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut a) = app.adjust.open.take() else { return };
    let (mut open, mut answer) = (true, a.answer.take());
    let r = app.canvas.rect;
    let at = pos2((r.right() - WIDTH - 40.0).max(r.left() + 10.0), r.top() + 24.0);
    let window = egui::Window::new(a.effect.name()).id(Id::unique("adjust")).open(&mut open).default_pos(at);
    window.default_width(WIDTH).collapsible(false).resizable(false).show(ctx, |ui| {
        ui.set_width(WIDTH);
        let layers = app.adjustable();
        let most = layers.iter().map(|i| app.shot().layers[*i].instances.len()).max().unwrap_or(0);
        if most > 1 {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut a.all, false, "This drawing").on_hover_text("The one you see");
                let all = if layers.len() > 1 { "All of the layers" } else { "All of the layer" };
                let n: usize = layers.iter().map(|i| app.shot().layers[*i].instances.len()).sum();
                ui.selectable_value(&mut a.all, true, format!("{all} ({n})"))
                    .on_hover_text("Every drawing, all through the shot");
            });
            ui.add_space(4.0);
        } else {
            a.all = false;
        }
        settings(app, ui, &mut a);
        ui.add_space(6.0);
        let list = a.drawings(app);
        if a.seen(app).iter().all(|(_, i)| i.is_blank()) {
            ui.weak("Nothing is painted here yet.");
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut a.preview, "Preview").on_hover_text("Show it on the canvas");
            if ui.button("Reset").on_hover_text("Puts all of it back").clicked() {
                a.node = a.effect.node(app);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = RichText::new("   OK   ").color(Color32::BLACK);
                let ok = ui.add_enabled(!list.is_empty(), egui::Button::new(ok).fill(theme::ACCENT));
                if ok.on_hover_text("Enter").clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").on_hover_text("Esc").clicked() {
                    answer = Some(false);
                }
            });
        });
    });
    if !open || answer.is_some() {
        dropper::stop(ctx);
        if answer == Some(true) && !a.drawings(app).is_empty() {
            app.finish_adjust(a);
        }
        return;
    }
    a.prepare(app);
    app.adjust.open = Some(a);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dials_are_values_of_their_effect() {
        use Effect::*;
        for e in [Hue, Brightness, SoftBlur, DirectionalBlur, ZoomBlur, LensBlur, Sharpen, Noise] {
            let n = Node::new(e.kind().0, [0.0; 2]);
            for Dial(key, name, by, range, _) in e.dials() {
                let p = n.kind.spec().params.iter().find(|p| p.key == key).unwrap_or_else(|| panic!("{e:?}: {name}"));
                let What::Number { min, max, default, .. } = p.what else { panic!("{e:?}: {name}") };
                assert!(*range.start() / by >= min && *range.end() / by <= max, "{e:?}: {name}");
                assert!(range.contains(&(default * by)), "{e:?}: {name}");
            }
        }
    }

    #[test]
    fn levels_find_the_ends_by_themselves() {
        let mut counted = vec![0.0; 256];
        assert_eq!(ends(&counted), (0.0, 1.0));
        counted[51..=204].fill(100.0);
        counted[3] = 1.0;
        assert_eq!(ends(&counted), (0.2, 0.8));
        // One flat colour cannot be stretched.
        counted.fill(0.0);
        counted[90] = 5.0;
        assert_eq!(ends(&counted), (0.0, 1.0));
    }
}

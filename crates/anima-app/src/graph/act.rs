//! What the keyboard does to the curves while the pointer is over the graph.
//! Those who know Blender will find everything on the keys they are used to.

use super::{unit, Plot, Spot, DRAG};
use crate::app::{App, Mode};
use crate::commands::{Cmd, Place};
use crate::keys::Keymap;
use crate::theme;
use anima_core::camera::Camera;
use anima_core::keyed::Ease;
use anima_core::motion::{Beyond, Channel, Curve, Handles, Key, Motion, Side};
use egui::{pos2, vec2, Align2, FontId, Id, Popup, Pos2, Rect, Sense, Shape, Stroke, Ui};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Act {
    /// These three open a list to choose from.
    Interpolation,
    Handles,
    Beyond,
    Move,
    Scale,
    Duplicate,
    Add,
    Delete,
    Box,
    All,
    Nothing,
    Invert,
    Earlier,
    Later,
    Hide,
    HideOthers,
    ShowAll,
}

/// Keys that go with the pointer without a button held down, until a click.
#[derive(Clone)]
pub(super) struct Free {
    how: How,
    before: Motion,
    list: Vec<Spot>,
    /// The key whose value is shown.
    held: Spot,
    from: Pos2,
    only: Option<Way>,
    /// A number typed instead of moving the pointer.
    typed: String,
    changed: bool,
    said: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum How {
    Move,
    Copy,
    Scale,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Way {
    Time,
    Value,
}

/// A list that was opened with a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Ask {
    Ease,
    Handles,
    Beyond,
}

/// Which ends of a curve are meant.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Ends {
    Before,
    #[default]
    After,
    Both,
}

impl Ends {
    fn before(self) -> bool {
        self != Ends::After
    }
    fn after(self) -> bool {
        self != Ends::Before
    }
    /// How a curve goes on there. None if its ends differ.
    fn of(self, c: &Curve) -> Option<Beyond> {
        match self {
            Ends::Before => Some(c.before),
            Ends::After => Some(c.after),
            Ends::Both => (c.before == c.after).then_some(c.after),
        }
    }
    fn set(self, c: &mut Curve, to: Beyond) {
        if self.before() {
            c.before = to;
        }
        if self.after() {
            c.after = to;
        }
    }
}

fn popup() -> Id {
    Id::unique("graph-ask")
}

/// 1 to 9 and 0 as they are typed.
fn digit(key: egui::Key) -> Option<char> {
    let name = key.name().chars().next()?;
    (key.name().len() == 1 && name.is_ascii_digit()).then_some(name)
}

/// Moves or copies keys of several channels, each by as much as its own scale
/// says. Returns the motion and where the keys are then.
pub(super) fn moved(
    before: &Motion,
    list: &[Spot],
    by: i32,
    more: impl Fn(Channel) -> f32,
    copy: bool,
) -> (Motion, Vec<Spot>) {
    let mut m = before.clone();
    for c in Channel::ALL {
        let frames = frames_of(list, c);
        if !frames.is_empty() {
            match copy {
                true => m.curve_mut(c).copy_keys(&frames, by, more(c)),
                false => m.curve_mut(c).move_keys(&frames, by, more(c)),
            }
        }
    }
    (m, list.iter().map(|s| (s.0, s.1 + by)).collect())
}

fn frames_of(list: &[Spot], c: Channel) -> Vec<i32> {
    list.iter().filter(|s| s.0 == c).map(|s| s.1).collect()
}

/// The middle between the smallest and the largest.
pub(super) fn middle(list: impl Iterator<Item = f32>) -> f32 {
    let r = list.fold(None, |r: Option<(f32, f32)>, v| Some(r.map_or((v, v), |r| (r.0.min(v), r.1.max(v)))));
    r.map_or(0.0, |r| (r.0 + r.1) / 2.0)
}

/// Around the middle of the keys, in time and in value.
pub(super) fn scaled(before: &Motion, list: &[Spot], by: (f32, f32)) -> (Motion, Vec<Spot>) {
    let (mut m, mut now) = (before.clone(), Vec::new());
    let time = middle(list.iter().map(|s| s.1 as f32));
    for c in Channel::ALL {
        let frames = frames_of(list, c);
        if frames.is_empty() {
            continue;
        }
        let value = middle(frames.iter().filter_map(|f| before.curve(c).key_at(*f)).map(|k| k.value));
        now.extend(m.curve_mut(c).scale_keys(&frames, (time, value), by).into_iter().map(|f| (c, f)));
    }
    (m, now)
}

impl App {
    /// Keys that work on the curves while the pointer is over them. The others
    /// go on to the rest of the program.
    pub fn graph_keys(&mut self, ctx: &egui::Context) {
        if self.graph.open {
            super::tidy(self);
        }
        let busy = self.graph.free.is_some() || self.graph.ask.is_some();
        let here = self.graph.hovered || busy;
        if !self.graph.open || !here || self.now() != Mode::Animate || ctx.egui_wants_keyboard_input() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let rest = events.into_iter().filter(|e| !self.graph_key(ctx, e)).collect();
        ctx.input_mut(|i| i.events = rest);
    }

    fn graph_key(&mut self, ctx: &egui::Context, e: &egui::Event) -> bool {
        use egui::Event;
        if self.graph.ask.is_some() || self.graph.free.is_some() {
            // Nothing else goes on until this is finished.
            if let Event::Key { key, pressed: true, repeat, modifiers: m, .. } = e {
                match self.graph.ask {
                    Some(ask) if !repeat => self.answer(ctx, ask, *key),
                    None if !m.command => self.steer(*key),
                    _ => {}
                }
            }
            return matches!(e, Event::Copy | Event::Cut | Event::Paste(_) | Event::Text(_) | Event::Key { .. });
        }
        let any = !self.graph.selected.is_empty();
        match e {
            Event::Copy => return self.copy_graph_keys(),
            Event::Cut => {
                let some = self.copy_graph_keys();
                self.delete_graph_keys();
                return some;
            }
            Event::Paste(_) if !self.graph.copied.is_empty() => self.paste_graph_keys(),
            Event::Key { key: egui::Key::Escape, pressed: true, .. } if any || self.graph.boxing => {
                self.graph.boxing = false;
                self.graph.selected.clear();
            }
            Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
                match Keymap::get(ctx).find_in(Place::Graph, *key, *modifiers) {
                    Some(Cmd::Curve(act)) => self.graph_act(ctx, act),
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }

    pub fn graph_act(&mut self, ctx: &egui::Context, act: Act) {
        let ask = |app: &mut App, what: Ask| {
            app.graph.ask = Some(what);
            app.graph.ask_at = ctx.input(|i| i.pointer.latest_pos()).unwrap_or(app.graph.area.center());
            Popup::open_id(ctx, popup());
        };
        self.graph.boxing = false;
        match act {
            Act::Interpolation | Act::Handles if self.graph_targets().is_empty() => {
                self.toast("The curve in hand has no keys yet");
            }
            Act::Interpolation => ask(self, Ask::Ease),
            Act::Handles => ask(self, Ask::Handles),
            Act::Beyond if self.looped().is_empty() => self.toast("There are no keys yet"),
            Act::Beyond => ask(self, Ask::Beyond),
            Act::Move => self.take_keys(ctx, How::Move),
            Act::Duplicate => self.take_keys(ctx, How::Copy),
            Act::Scale => self.take_keys(ctx, How::Scale),
            Act::Add => self.add_keys_here(),
            Act::Delete if self.has_graph_keys() => self.delete_graph_keys(),
            Act::Delete => {}
            Act::Box => self.graph.boxing = true,
            Act::All => self.select_all_graph_keys(),
            Act::Nothing => self.graph.selected.clear(),
            Act::Invert => {
                let old = std::mem::take(&mut self.graph.selected);
                self.graph.selected = self.graph_spots().into_iter().filter(|s| !old.contains(s)).collect();
            }
            Act::Earlier | Act::Later => {
                let now = self.cursor.frame as i32;
                let on = |s: &Spot| if act == Act::Earlier { s.1 <= now } else { s.1 >= now };
                self.graph.selected = self.graph_spots().into_iter().filter(on).collect();
            }
            Act::Hide | Act::HideOthers => {
                let mut mine: Vec<Channel> = self.graph.selected.iter().map(|s| s.0).collect();
                mine.push(self.graph.active);
                let gone = |c: &Channel| mine.contains(c) == (act == Act::Hide) || !self.graph.shows(*c);
                let gone: Vec<Channel> = Channel::ALL.into_iter().filter(gone).collect();
                self.graph.hidden = gone;
                // The one in hand should be one that can be seen.
                let m = self.graph_motion();
                let next = self.graph.order().max_by_key(|c| m.curve(*c).is_keyed());
                if let Some(c) = next.filter(|_| !self.graph.shows(self.graph.active)) {
                    self.graph.active = c;
                }
            }
            Act::ShowAll => self.graph.hidden.clear(),
        }
    }

    fn has_graph_keys(&mut self) -> bool {
        let any = !self.graph.selected.is_empty();
        if !any {
            self.toast("Select keys in the graph first");
        }
        any
    }

    /// Every key that can be seen.
    pub(super) fn graph_spots(&self) -> Vec<Spot> {
        let m = self.graph_motion();
        self.graph.order().flat_map(|c| m.curve(c).keys().iter().map(move |k| (c, k.frame))).collect()
    }

    /// Curves with selected keys, or all that can be seen.
    fn looped(&self) -> Vec<Channel> {
        let m = self.graph_motion();
        let (graph, some) = (&self.graph, !self.graph.selected.is_empty());
        let mine = |c: &Channel| if some { graph.selected.iter().any(|s| s.0 == *c) } else { graph.shows(*c) };
        Channel::ALL.into_iter().filter(|c| m.curve(*c).is_keyed() && mine(c)).collect()
    }

    /// On all curves that can be seen and have keys, or else on the one in
    /// hand.
    fn add_keys_here(&mut self) {
        let (now, m) = (self.cursor.frame as i32, self.graph_motion());
        let mut list: Vec<Channel> = self.graph.order().filter(|c| m.curve(*c).is_keyed()).collect();
        if list.is_empty() {
            match self.graph.on_camera() {
                // The first key of a camera is for all of it.
                true => list = Camera::CHANNELS.to_vec(),
                false => list.push(self.graph.active),
            }
        }
        let homes: Vec<Spot> = list.iter().map(|c| (*c, m.curve(*c).home(now))).collect();
        if self.graph.on_camera() && !m.is_keyed() {
            let pose = self.pose();
            self.edit_shot("Camera key", |s, _| s.camera.add_key(now, pose));
            self.graph.selected = homes;
            return;
        }
        self.edit_graph("Add keys", 0, |m| list.iter().for_each(|c| super::key_on(m.curve_mut(*c), now)));
        self.graph.selected = homes;
    }

    // ---- Moving without a button ------------------------------------------

    fn take_keys(&mut self, ctx: &egui::Context, how: How) {
        if !self.has_graph_keys() || self.refuse_graph() {
            return;
        }
        let list = self.graph.selected.clone();
        let held = *list.iter().find(|s| s.0 == self.graph.active).unwrap_or(&list[0]);
        let from = ctx.input(|i| i.pointer.latest_pos()).unwrap_or(self.graph.area.center());
        self.stop();
        self.see_graph_moves();
        // Not in one step with what was done before.
        self.history.seal();
        self.graph.active = held.0;
        self.graph.free = Some(Free {
            how,
            before: self.graph_motion(),
            list,
            held,
            from,
            only: None,
            typed: String::new(),
            changed: false,
            said: String::new(),
        });
    }

    /// Keys that mean something while others go with the pointer.
    fn steer(&mut self, key: egui::Key) {
        let Some(f) = &mut self.graph.free else { return };
        let way = |now: Option<Way>, to: Way| if now == Some(to) { None } else { Some(to) };
        match key {
            egui::Key::Escape => self.let_go(false),
            egui::Key::Enter => self.let_go(true),
            egui::Key::X => f.only = way(f.only, Way::Time),
            egui::Key::Y | egui::Key::Z => f.only = way(f.only, Way::Value),
            egui::Key::Minus => {
                f.typed = f.typed.strip_prefix('-').map_or(format!("-{}", f.typed), String::from);
            }
            crate::keys::PAD_POINT | egui::Key::Period | egui::Key::Comma if !f.typed.contains('.') => {
                f.typed.push('.');
            }
            egui::Key::Backspace => drop(f.typed.pop()),
            key => f.typed.extend(digit(key).filter(|_| f.typed.len() < 7)),
        }
    }

    /// Keeps what was moved, or puts it back.
    pub(super) fn let_go(&mut self, keep: bool) {
        let Some(f) = self.graph.free.take() else { return };
        if !keep && f.changed {
            self.undo_step();
        }
        if !keep {
            self.graph.selected = f.list;
        }
        self.history.seal();
    }

    pub(super) fn move_freely(&mut self, plot: &Plot, p: Pos2) {
        let Some(f) = self.graph.free.clone() else { return };
        let u = unit(f.held.0);
        let typed: Option<f32> = f.typed.parse().ok();
        let (new, now, said) = if f.how == How::Scale {
            let of = |c: Channel| frames_of(&f.list, c).into_iter().map(move |t| (c, t));
            let keys = |c| of(c).filter_map(|(c, t)| f.before.curve(c).key_at(t));
            let about =
                plot.at(f.held.0, middle(f.list.iter().map(|s| s.1 as f32)), middle(keys(f.held.0).map(|k| k.value)));
            // Close to the middle a hair's breadth would be a lot.
            let far = |q: Pos2| q.distance(about) + 30.0;
            let k = typed.unwrap_or_else(|| (far(p) / far(f.from) * 100.0).round() / 100.0);
            let by =
                (if f.only == Some(Way::Value) { 1.0 } else { k }, if f.only == Some(Way::Time) { 1.0 } else { k });
            let (new, now) = self.with_scaled(&f.before, &f.list, by);
            (new, now, format!("Scale  {k:.2}"))
        } else {
            let mut d = p - f.from;
            match f.only {
                Some(Way::Time) => d.y = 0.0,
                Some(Way::Value) => d.x = 0.0,
                None => {}
            }
            let first = f.list.iter().map(|s| s.1).filter(|t| *t >= 0).min().unwrap_or(0);
            let mut by = (d.x / plot.g.cell()).round() as i32;
            let mut value = None;
            if let Some(v) = typed {
                // A number alone is about time.
                (by, value) = if f.only == Some(Way::Value) { (0, Some(v / u.shown())) } else { (v as i32, Some(0.0)) };
            }
            let by = by.max(-first);
            let more = |c: Channel| match value {
                Some(v) if unit(c) == u => v,
                Some(_) => 0.0,
                None => plot.lift(&f.before, f.held, c, d.y),
            };
            let shown = more(f.held.0) * u.shown();
            let what = if f.how == How::Copy { "Duplicate" } else { "Move" };
            let (new, now) = self.with_moved(&f.before, &f.list, by, more, f.how == How::Copy);
            (new, now, format!("{what}  {by:+} frames, {}{}", trimmed(shown), u.suffix()))
        };
        let changed = new != self.graph_motion();
        if changed {
            let label = ["Move keys", "Duplicate keys", "Scale keys"][f.how as usize];
            self.edit_graph(label, DRAG, |m| {
                let pivot = m.pivot;
                *m = new.clone();
                m.pivot = pivot;
            });
            self.graph.selected = now;
        }
        if let Some(f) = &mut self.graph.free {
            f.changed |= changed;
            f.said = said;
        }
    }

    // ---- Lists to choose from ---------------------------------------------

    fn answer(&mut self, ctx: &egui::Context, ask: Ask, key: egui::Key) {
        let n = digit(key).and_then(|d| d.to_digit(10)).map(|d| d as usize);
        let Some(i) = n.and_then(|n| n.checked_sub(1)) else {
            if ask == Ask::Beyond && key == egui::Key::Tab {
                self.graph.ends = next_ends(self.graph.ends);
            }
            if key == egui::Key::Escape {
                Popup::close_id(ctx, popup());
                self.graph.ask = None;
            }
            return;
        };
        let known = match ask {
            Ask::Ease => Ease::ALL.get(i).map(|e| self.set_graph_ease(*e)),
            Ask::Handles => Handles::ALL.get(i).map(|h| self.set_graph_handles(*h)),
            Ask::Beyond => Beyond::ALL.get(i).map(|b| self.set_beyond(*b)),
        };
        if known.is_some() {
            Popup::close_id(ctx, popup());
            self.graph.ask = None;
        }
    }

    pub(super) fn set_graph_ease(&mut self, e: Ease) {
        let list = self.graph_targets();
        self.edit_graph_keys("Interpolation", &list, |c, f| c.set_ease(f, e));
        let m = self.graph_motion();
        let last = |s: &Spot| m.curve(s.0).keys().last().is_some_and(|k| k.frame == s.1);
        if !list.is_empty() && list.iter().all(last) {
            self.toast(
                "That is for the way to the next key, and nothing comes after this one. Select the key before it",
            );
        }
    }

    pub(super) fn set_graph_handles(&mut self, h: Handles) {
        let list = self.graph_targets();
        self.edit_graph_keys("Kind of handles", &list, |c, f| c.set_handles(f, h));
    }

    pub(super) fn set_beyond(&mut self, b: Beyond) {
        let (list, ends) = (self.looped(), self.graph.ends);
        let label = match ends {
            Ends::Before => "Before the first key",
            Ends::After => "After the last key",
            Ends::Both => "Before and after the keys",
        };
        self.edit_graph(label, 0, |m| list.iter().for_each(|c| ends.set(m.curve_mut(*c), b)));
    }
}

fn next_ends(e: Ends) -> Ends {
    [Ends::After, Ends::Both, Ends::Before][e as usize]
}

/// Without needless decimals, but always with a sign.
fn trimmed(v: f32) -> String {
    let v = if v.abs() < 0.05 { 0.0 } else { v };
    if v.fract().abs() < 0.05 {
        format!("{v:+.0}")
    } else {
        format!("{v:+.1}")
    }
}

/// The one value all have in common.
pub(super) fn common<T: PartialEq>(mut list: impl Iterator<Item = T>) -> Option<T> {
    let first = list.next()?;
    list.all(|o| o == first).then_some(first)
}

/// What an easing does, from 0 to 1.
pub(super) fn ease_sketch(e: Ease) -> Vec<(f32, f32)> {
    match e {
        Ease::Hold => vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)],
        e => (0..=24).map(|i| i as f32 / 24.0).map(|t| (t, e.apply(t))).collect(),
    }
}

fn beyond_sketch(b: Beyond) -> Vec<(f32, f32)> {
    let mut c = Curve::with_keys(0.0, [Key::new(0, 0.0), Key::new(10, 1.0)]);
    c.after = b;
    // Steps show best what adds up.
    let how = if matches!(b, Beyond::Offset | Beyond::Mirror) { Handles::Level } else { Handles::Straight };
    [0, 10].iter().for_each(|f| c.set_handles(*f, how));
    // A round and a half more, and a drop where the next one begins.
    let points = (0..=100).map(|i| i as f32 * 0.25).map(|t| (t, c.at(t))).collect::<Vec<_>>();
    let high = points.iter().fold(1.0, |h: f32, p| h.max(p.1));
    points.into_iter().map(|(t, v)| (t / 25.0, v / high)).collect()
}

fn handle_sketch(h: Handles) -> Vec<(f32, f32)> {
    let mut c = Curve::with_keys(0.0, [Key::new(0, 0.0), Key::new(10, 0.8), Key::new(20, 0.3)]);
    c.set_handles(10, h);
    if h == Handles::Free {
        c.set_handle(10, Side::Left, (-4.0, 0.3), false);
        c.set_handle(10, Side::Right, (4.0, 0.3), false);
    } else if h == Handles::Joined {
        c.set_handle(10, Side::Right, (4.0, 0.25), true);
    }
    (0..=40).map(|i| i as f32 * 0.5).map(|t| (t / 20.0, c.at(t).clamp(-0.2, 1.2))).collect()
}

/// One line of a list: a number to press, a little picture and what it is.
fn choice(ui: &mut Ui, n: Option<usize>, label: &str, on: bool, sketch: &[(f32, f32)]) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width().max(190.0), 22.0), Sense::click());
    let text = if on || r.hovered() { egui::Color32::WHITE } else { theme::TEXT };
    let fill = if on { theme::ACCENT_DIM } else { theme::HOVER };
    let p = ui.painter();
    if on || r.hovered() {
        p.rect_filled(rect, 3.0, fill);
    }
    let picture = Rect::from_min_size(rect.min + vec2(6.0, 5.0), vec2(30.0, 12.0));
    let at = |(x, y): &(f32, f32)| pos2(picture.left() + x * picture.width(), picture.bottom() - y * picture.height());
    p.add(Shape::line(sketch.iter().map(at).collect(), Stroke::new(1.4, if on { text } else { theme::ACCENT })));
    let font = FontId::proportional(12.5);
    p.text(rect.left_center() + vec2(45.0, 0.0), Align2::LEFT_CENTER, label, font.clone(), text);
    if let Some(n) = n {
        p.text(rect.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, n, font, theme::DIM);
    }
    r
}

/// Choices for how something gets to its next key.
pub fn ease_choices(ui: &mut Ui, now: Option<Ease>, numbers: bool) -> Option<Ease> {
    choose_ease(ui, &Ease::ALL, Ease::label, now, numbers)
}

/// The same for what can be shaped with handles in the graph.
pub fn curve_choices(ui: &mut Ui, now: Option<Ease>, numbers: bool) -> Option<Ease> {
    choose_ease(ui, &Ease::ALL, Ease::curve_label, now, numbers)
}

pub(super) fn choose_ease(
    ui: &mut Ui,
    list: &[Ease],
    label: fn(Ease) -> &'static str,
    now: Option<Ease>,
    numbers: bool,
) -> Option<Ease> {
    let mut out = None;
    for (i, &e) in list.iter().enumerate() {
        let r = choice(ui, numbers.then_some(i + 1), label(e), now == Some(e), &ease_sketch(e));
        if r.on_hover_text(e.about()).clicked() {
            out = Some(e);
            ui.close();
        }
    }
    out
}

pub(super) fn handle_choices(ui: &mut Ui, now: Option<Handles>, numbers: bool) -> Option<Handles> {
    let mut out = None;
    for (i, h) in Handles::ALL.into_iter().enumerate() {
        let r = choice(ui, numbers.then_some(i + 1), h.label(), now == Some(h), &handle_sketch(h));
        if r.on_hover_text(h.about()).clicked() {
            out = Some(h);
            ui.close();
        }
    }
    out
}

/// How curves go on beyond their keys.
pub fn beyond_choices(ui: &mut Ui, now: Option<Beyond>, numbers: bool) -> Option<Beyond> {
    let mut out = None;
    for (i, b) in Beyond::ALL.into_iter().enumerate() {
        if choice(ui, numbers.then_some(i + 1), b.label(), now == Some(b), &beyond_sketch(b)).clicked() {
            out = Some(b);
            ui.close();
        }
    }
    out
}

impl App {
    /// How the keys that a choice is about go on. None if they differ.
    pub(super) fn graph_ease(&self) -> Option<Ease> {
        let (m, list) = (self.graph_motion(), self.graph_targets());
        // The last key of a curve goes nowhere, so it only counts by itself.
        let last = |s: &Spot| m.curve(s.0).keys().last().is_some_and(|k| k.frame == s.1);
        let any = !list.iter().all(last);
        let list = list.iter().filter(|s| !any || !last(s));
        common(list.filter_map(|(c, f)| m.curve(*c).key_at(*f)).map(|k| k.ease))
    }

    /// What kind of handles they have. None if they differ, or have none.
    pub(super) fn graph_handles(&self) -> Option<Handles> {
        let m = self.graph_motion();
        common(self.graph_targets().iter().filter_map(|(c, f)| {
            let curve = m.curve(*c);
            let i = curve.keys().iter().position(|k| k.frame == *f)?;
            let any = [Side::Left, Side::Right].into_iter().any(|s| curve.handle(i, s).is_some());
            any.then(|| curve.handles(i))
        }))
    }
}

/// Which end it is about, and what happens there.
pub(super) fn beyond_menu(app: &mut App, ui: &mut Ui, numbers: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (e, name) in [(Ends::Before, "Before"), (Ends::After, "After"), (Ends::Both, "Both")] {
            if ui.selectable_label(app.graph.ends == e, name).clicked() {
                app.graph.ends = e;
            }
        }
    });
    let now = common(app.looped().into_iter().map(|c| app.graph.ends.of(app.graph_motion().curve(c)))).flatten();
    if let Some(b) = beyond_choices(ui, now, numbers) {
        app.set_beyond(b);
    }
}

/// The list that is open, if there is one.
pub(super) fn ask(app: &mut App, ui: &Ui) {
    let Some(what) = app.graph.ask else { return };
    let list = Popup::new(popup(), ui.ctx().clone(), app.graph.ask_at, ui.layer_id()).open_memory(None);
    let list = list.kind(egui::PopupKind::Menu).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    list.show(|ui| {
        ui.set_width(200.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        match what {
            Ask::Ease => {
                ui.weak("On the way to the next key");
                if let Some(e) = curve_choices(ui, app.graph_ease(), true) {
                    app.set_graph_ease(e);
                }
            }
            Ask::Handles => {
                ui.weak("At these keys");
                if let Some(h) = handle_choices(ui, app.graph_handles(), true) {
                    app.set_graph_handles(h);
                }
            }
            Ask::Beyond => {
                ui.weak("Beyond the keys");
                beyond_menu(app, ui, true);
            }
        }
    });
    if !Popup::is_id_open(ui.ctx(), popup()) {
        app.graph.ask = None;
    }
}

/// What goes on right now and how to end it, in a corner of the graph.
pub(super) fn hint(app: &App, ui: &Ui, rect: Rect) {
    let text = match &app.graph.free {
        Some(f) => {
            let only = match f.only {
                Some(Way::Time) => "  (only time)",
                Some(Way::Value) => "  (only value)",
                None => "",
            };
            format!("{}{only}    X, Y: one way only, or type a number. Click to keep it, Esc to go back.", f.said)
        }
        None if app.graph.boxing => "Drag a box around keys".into(),
        None => return,
    };
    let p = ui.painter_at(rect);
    let text = p.layout_no_wrap(text, FontId::proportional(11.5), theme::TEXT);
    let place = Rect::from_min_size(rect.left_bottom() + vec2(40.0, -26.0), text.size() + vec2(14.0, 8.0));
    p.rect_filled(place, 4.0, theme::PANEL.gamma_multiply(0.92));
    p.galley(place.min + vec2(7.0, 4.0), text, theme::TEXT);
}

impl Plot<'_> {
    /// How much a value changes when its key goes up or down by `y` points
    /// together with the one in hand, which gets a round value.
    pub(super) fn lift(&self, before: &Motion, held: Spot, c: Channel, y: f32) -> f32 {
        if y.abs() < 1.0 {
            return 0.0;
        }
        let more = -y * self.scales[unit(c) as usize].per_point(self.rect);
        let old = before.curve(held.0).key_at(held.1).map_or(0.0, |k| k.value);
        match c == held.0 {
            true => held.0.sane(unit(c).round(old + more)) - old,
            false => unit(c).round(more),
        }
    }
}

//! Motion sketch: the pen moves the camera or layers while the shot plays, and
//! the way it went becomes a few keys with smooth curves between them.

use crate::app::{App, Tool};
use crate::commands::{self, Cmd};
use crate::keys::in_words;
use crate::panels::bar_slider;
use crate::player::Player;
use crate::theme;
use crate::timing::plural;
use anima_core::camera::{self, Camera};
use anima_core::geom::Affine;
use anima_core::motion::{self, Channel, Curve, Key, Motion};
use anima_core::sketch::{fit, per_frame, steady, Track};
use anima_core::Project;
use egui::{vec2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordPrefs {
    /// How fast the shot plays meanwhile. Slower is easier for the hand.
    pub speed: f32,
    pub smoothing: f32,
}

impl Default for RecordPrefs {
    fn default() -> Self {
        RecordPrefs { speed: 1.0, smoothing: 0.4 }
    }
}

const SPEEDS: [(f32, &str); 4] =
    [(1.0, "Full speed"), (0.5, "Half speed"), (0.25, "Quarter speed"), (0.125, "1/8 speed")];

/// Steps of one take are one step to undo.
const TAKE: u64 = 0x52_0000_0001;
const RED: Color32 = Color32::from_rgb(232, 66, 58);

/// All values of something that moves, by channel.
type Values = [f32; 6];

fn values(of: impl Fn(Channel) -> f32) -> Values {
    Channel::ALL.map(of)
}

/// The camera or a layer, and how it was moved.
#[derive(Clone)]
struct Take {
    /// None for the camera.
    layer: Option<usize>,
    before: Motion,
    start: Values,
    /// By frame, which can be between two.
    list: Vec<(f32, Values)>,
}

/// So little is only a trembling hand.
fn least(c: Channel) -> f32 {
    match c {
        Channel::X | Channel::Y => 1.0,
        Channel::Turn => 0.25,
        _ => 0.004,
    }
}

impl Take {
    /// What the pen has changed so far. All else goes on as it was.
    fn moved(&self) -> Vec<Channel> {
        let i = |c: Channel| c as usize;
        let goes = |c: &Channel| self.list.iter().any(|(_, v)| (v[i(*c)] - self.start[i(*c)]).abs() > least(*c));
        let mut out: Vec<Channel> = Channel::ALL.into_iter().filter(goes).collect();
        // A place is made of two.
        for (a, b) in [(Channel::X, Channel::Y), (Channel::Y, Channel::X)] {
            if out.contains(&a) && !out.contains(&b) {
                out.push(b);
            }
        }
        out
    }

    /// How it is to be seen now, while it is recorded.
    fn shown(&self, frame: i32) -> Motion {
        let mut out = self.before.clone();
        let Some((_, now)) = self.list.last() else { return out };
        let pose = self.moved().into_iter().fold(self.before.pose(frame), |p, c| p.with(c, now[c as usize]));
        out.set_pose(frame, &pose);
        out
    }

    /// With what was recorded from one frame to another. Keys around them stay.
    fn taken(&self, from: i32, to: i32, smooth: f32) -> (Motion, usize) {
        let moved = self.moved();
        // More smoothing also means fewer keys.
        let slack = 1.0 + 5.0 * smooth;
        let track = |c: &Channel| {
            let list: Vec<(f32, f32)> = self.list.iter().map(|(f, v)| (*f, v[*c as usize])).collect();
            Track { values: steady(&per_frame(&list, from, to), smooth * 6.0), tolerance: least(*c) * slack }
        };
        let tracks: Vec<Track> = moved.iter().map(track).collect();
        let (curves, mut out) = (fit(&tracks, from), self.before.clone());
        let n = curves.first().map_or(0, |k| k.len());
        for (c, keys) in moved.into_iter().zip(curves) {
            let old = out.curve(c);
            let around = old.keys().iter().filter(|k| k.frame < from || k.frame > to).cloned();
            // Nobody wants to read that something is at -0.0001.
            let tidy = keys.into_iter().map(|k| Key { value: (k.value * 1e3).round() / 1e3 + 0.0, ..k });
            let mut new = Curve::with_keys(old.value, around.chain(tidy));
            (new.before, new.after) = (old.before, old.after);
            *out.curve_mut(c) = new;
        }
        (out, n)
    }
}

/// While the pen is down.
struct Run {
    shot: u64,
    from: u32,
    /// The last frame there is.
    end: u32,
    started: f64,
    speed: f32,
    takes: Vec<Take>,
    /// The document has been changed to show it.
    shown: bool,
    trail: Vec<(f32, f32)>,
}

/// The last take, for as long as nothing else was done.
struct Taken {
    run: Run,
    to: u32,
    project: Arc<Project>,
}

#[derive(Default)]
pub struct Record {
    /// The next drag is recorded.
    pub armed: bool,
    run: Option<Run>,
    last: Option<Taken>,
}

/// What is about to be moved.
pub enum Subject {
    Camera,
    Layers(Vec<usize>),
}

impl App {
    pub fn recording(&self) -> bool {
        self.record.run.is_some()
    }

    /// Whether the shot is over, and the recording with it.
    pub fn recorded_all(&self) -> bool {
        self.record
            .run
            .as_ref()
            .is_some_and(|r| r.frame(self.files.ctx.input(|i| i.time), self.project.fps) > r.end as f32 + 0.999)
    }

    pub fn arm_recording(&mut self) {
        self.record.armed = !self.record.armed;
        if self.record.armed && !matches!(self.tool, Tool::Motion | Tool::Camera) {
            self.commit_float();
            self.tool = Tool::Motion;
        }
        self.canvas.at_home &= !self.record.armed;
    }

    /// The pen is down on something: the shot begins to play. False if there is
    /// no time left in it.
    pub fn begin_recording(&mut self, what: Subject, at: (f32, f32)) -> bool {
        let (from, range) = (self.cursor.frame, self.shot().range());
        if from + 2 >= range.end {
            self.toast("Only a moment is left of this shot. Go to where the move begins, or make the shot longer.");
            return false;
        }
        let frame = from as i32;
        let take = |layer: Option<usize>, before: Motion| {
            let pose = before.pose(frame);
            let start = values(|c| pose.get(c));
            Take { layer, start, before, list: vec![(from as f32, start)] }
        };
        let s = self.shot();
        let takes = match &what {
            Subject::Camera => vec![take(None, s.camera.curves())],
            Subject::Layers(list) => list.iter().map(|i| take(Some(*i), s.layers[*i].motion.clone())).collect(),
        };
        let (shot, speed) = (s.id, self.prefs.record.speed.clamp(0.05, 1.0));
        let started = self.files.ctx.input(|i| i.time);
        self.player = Some(Player::once(self.cursor, from..range.end, started, speed));
        if speed == 1.0 {
            self.play_sound();
        }
        // It may have waited for the sound.
        let started = self.player.as_ref().map_or(started, |p| p.since());
        self.record.last = None;
        self.record.run =
            Some(Run { shot, from, end: range.end - 1, started, speed, takes, shown: false, trail: vec![at] });
        true
    }

    /// Where the camera is taken to at some moment.
    pub fn record_camera(&mut self, pose: camera::Pose, time: f64, at: (f32, f32)) {
        self.record_values(time, at, |_, _| Some(values(|c| pose.get(c))));
    }

    /// The same for layers, by their numbers.
    pub fn record_layers(&mut self, poses: &[(usize, motion::Pose)], time: f64, at: (f32, f32)) {
        self.record_values(time, at, |layer, _| {
            poses.iter().find(|p| Some(p.0) == layer).map(|(_, p)| values(|c| p.get(c)))
        });
    }

    fn record_values(&mut self, time: f64, at: (f32, f32), of: impl Fn(Option<usize>, &Take) -> Option<Values>) {
        let fps = self.project.fps;
        let Some(run) = &mut self.record.run else { return };
        let frame = run.frame(time, fps);
        for t in &mut run.takes {
            if let Some(v) = of(t.layer, t) {
                if t.list.last().is_none_or(|l| l.0 < frame) {
                    t.list.push((frame, v));
                } else if let Some(l) = t.list.last_mut() {
                    l.1 = v;
                }
            }
        }
        run.trail.push(at);
    }

    /// Shows everything where the pen has taken it, at the frame that is on.
    pub fn show_recording(&mut self) {
        let frame = self.cursor.frame as i32;
        let Some(run) = &mut self.record.run else { return };
        if run.takes.iter().all(|t| t.moved().is_empty()) {
            return;
        }
        run.shown = true;
        let new: Vec<(Option<usize>, Motion)> = run.takes.iter().map(|t| (t.layer, t.shown(frame))).collect();
        self.put_motions("Record a move", TAKE, new);
    }

    fn put_motions(&mut self, label: &str, key: u64, new: Vec<(Option<usize>, Motion)>) {
        let layers: Vec<usize> = new.iter().filter_map(|n| n.0).collect();
        if layers.is_empty() {
            let camera = new.first().map(|(_, m)| Camera::from_curves(m));
            return self.edit_keyed(label, key, |p, c| {
                if let Some(camera) = camera {
                    p.shot_mut(c.shot).camera = camera;
                }
            });
        }
        self.edit_motion(label, key, &layers, |i, m| {
            if let Some((_, new)) = new.iter().find(|n| n.0 == Some(i)) {
                let pivot = m.pivot;
                *m = new.clone();
                m.pivot = pivot;
            }
        });
    }

    /// As if nothing had been recorded.
    pub fn cancel_recording(&mut self) {
        let Some(run) = self.record.run.take() else { return };
        self.stop();
        self.lift_recording(&run);
        self.cursor.frame = run.from;
    }

    /// Takes back what is only there to be looked at.
    fn lift_recording(&mut self, run: &Run) {
        if run.shown {
            let cursor = self.cursor;
            self.history.undo(&mut self.project, &mut self.cursor);
            self.cursor = cursor;
        }
    }

    /// The pen is up again: the keys are made.
    pub fn finish_take(&mut self) {
        let Some(mut run) = self.record.run.take() else { return };
        let now = self.files.ctx.input(|i| i.time);
        let to = (run.frame(now, self.project.fps) as u32).min(run.end);
        self.stop();
        self.lift_recording(&run);
        run.shown = false;
        self.cursor.frame = run.from;
        self.timeline.reveal_frame = true;
        if to < run.from + 2 || run.takes.iter().all(|t| t.moved().is_empty()) {
            return self.toast("Keep the pen down and move it: the shot plays for as long as you do");
        }
        self.record.armed = false;
        let keys = self.keep_take(run, to);
        let seconds = (to - self.cursor.frame + 1) as f32 / self.project.fps.max(1.0);
        let play = Cmd::Play.key_or_name(&self.files.ctx);
        self.toast(format!("Recorded {seconds:.1} seconds as {}. {play} plays it.", plural(keys, "key")));
    }

    /// Makes keys of a take. Returns how many.
    fn keep_take(&mut self, run: Run, to: u32) -> usize {
        let (from, to_) = (run.from as i32, to as i32);
        let smooth = self.prefs.record.smoothing.clamp(0.0, 1.0);
        let done: Vec<(Option<usize>, (Motion, usize))> =
            run.takes.iter().map(|t| (t.layer, t.taken(from, to_, smooth))).collect();
        let keys = done.iter().map(|d| d.1 .1).max().unwrap_or(0);
        let label = if run.takes[0].layer.is_none() { "Record the camera" } else { "Record a move" };
        self.put_motions(label, 0, done.into_iter().map(|(i, (m, _))| (i, m)).collect());
        self.record.last = Some(Taken { run, to, project: self.project.clone() });
        keys
    }

    /// The last take is still what it was.
    fn can_smooth(&self) -> bool {
        let same = |t: &Taken| Arc::ptr_eq(&t.project, &self.project) && t.run.shot == self.shot().id;
        self.record.last.as_ref().is_some_and(same)
    }

    /// The smoothing was changed: the last take is worked out again.
    fn smooth_again(&mut self) {
        if !self.can_smooth() {
            return;
        }
        let Some(t) = self.record.last.take() else { return };
        let cursor = self.cursor;
        self.history.undo(&mut self.project, &mut self.cursor);
        self.cursor = cursor;
        self.keep_take(t.run, t.to);
    }

    /// What tells that the next drag is recorded, or that one is.
    pub fn paint_recording(&self, painter: &Painter, m: &Affine) {
        let rect = self.canvas.rect;
        let run = self.record.run.as_ref();
        let tools = matches!(self.tool, Tool::Motion | Tool::Camera);
        if run.is_none() && !(self.record.armed && tools && self.player.is_none()) {
            return;
        }
        painter.rect_stroke(rect.shrink(1.5), 0.0, Stroke::new(3.0, RED), StrokeKind::Inside);
        let text = match run {
            Some(r) => {
                let time = self.files.ctx.input(|i| i.time);
                format!("Recording   {:.1} s", (time - r.started) * r.speed as f64)
            }
            None if self.tool == Tool::Camera => {
                "Drag the camera: the shot plays while you do, and the move is recorded".into()
            }
            None => format!("Drag “{}”: the shot plays while you do, and the move is recorded", self.movers_name()),
        };
        let g = painter.layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE);
        let r = Rect::from_center_size(rect.center_top() + vec2(0.0, 28.0), g.size() + vec2(44.0, 14.0));
        painter.rect_filled(r, 6.0, Color32::from_black_alpha(190));
        painter.circle_filled(r.left_center() + vec2(16.0, 0.0), 5.0, RED);
        painter.galley(r.min + vec2(30.0, 7.0), g, Color32::WHITE);
        let Some(run) = run.filter(|_| !self.canvas.look_through) else { return };
        let way: Vec<Pos2> = run.trail.iter().map(|p| m.apply(p.0, p.1)).map(|p| Pos2::new(p.0, p.1)).collect();
        painter.add(Shape::line(way.clone(), Stroke::new(3.5, Color32::from_black_alpha(80))));
        painter.add(Shape::line(way, Stroke::new(1.5, RED)));
    }
}

impl Run {
    fn frame(&self, time: f64, fps: f32) -> f32 {
        self.from as f32 + ((time - self.started).max(0.0) * (fps * self.speed) as f64) as f32
    }
}

/// The button for it and, as long as it is about recording, all that belongs to
/// it. Then the usual options have to wait: true.
pub fn options(app: &mut App, ui: &mut Ui) -> bool {
    let (on, last) = (app.record.armed || app.recording(), app.can_smooth());
    let mut b = egui::Button::new(egui::RichText::new("     Record").color(theme::TEXT));
    if on {
        b = b.fill(RED.gamma_multiply(0.75));
    }
    let r = ui.add(b).on_hover_text(Cmd::Record.tip(ui.ctx()));
    ui.painter().circle_filled(r.rect.left_center() + vec2(15.0, 0.0), 5.0, if on { Color32::WHITE } else { RED });
    if r.clicked() {
        app.run(Cmd::Record, ui.ctx());
    }
    ui.add_space(4.0);
    if !on && !last {
        return false;
    }
    if on {
        let now = app.prefs.record.speed;
        let name = SPEEDS.iter().find(|s| s.0 == now).map_or("Full speed", |s| s.1);
        egui::ComboBox::from_id_salt("record-speed")
            .width(112.0)
            .selected_text(name)
            .show_ui(ui, |ui| {
                for (v, name) in SPEEDS {
                    ui.selectable_value(&mut app.prefs.record.speed, v, name);
                }
            })
            .response
            .on_hover_text("How fast the shot plays while you move. The move is played at full speed later");
    }
    if bar_slider(ui, "Smoothing", &mut app.prefs.record.smoothing, 0.0..=1.0, false, "%") {
        app.smooth_again();
    }
    if on {
        let text =
            "Press where the move begins and keep the pen down. A corner scales, just outside of it turns. Esc: stop.";
        ui.weak(in_words(text));
        return true;
    }
    ui.weak("of the last take");
    ui.add_space(4.0);
    commands::icon(app, ui, Cmd::Play, theme::Icon::Play, 22.0);
    ui.add_space(8.0);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(before: Motion, list: impl Iterator<Item = (f32, f32, f32)>) -> Take {
        let pose = before.pose(10);
        let start = values(|c| pose.get(c));
        let at = |(f, x, y): (f32, f32, f32)| (f, values(|c| pose.with(Channel::X, x).with(Channel::Y, y).get(c)));
        Take { layer: Some(0), before, start, list: list.map(at).collect() }
    }

    #[test]
    fn a_move_becomes_a_few_keys() {
        let way =
            (0..200).map(|i| i as f32 / 5.0).map(|t| (10.0 + t, 6.0 * t, (t / 8.0).sin() * 100.0 + (t * 9.0).sin()));
        let t = take(Motion::default(), way);
        assert_eq!(t.moved(), [Channel::X, Channel::Y]);
        let (m, keys) = t.taken(10, 49, 0.4);
        assert!((3..=8).contains(&keys), "{keys}");
        assert_eq!((m.curve(Channel::X).keys()[0].frame, m.curve(Channel::Y).keys().last().unwrap().frame), (10, 49));
        assert!(!m.curve(Channel::Turn).is_keyed(), "nobody turned it");
        for f in 10..50 {
            let (p, t) = (m.pose(f), f as f32 - 10.0);
            assert!((p.x - 6.0 * t).abs() < 6.0 && (p.y - (t / 8.0).sin() * 100.0).abs() < 9.0, "{f}: {p:?}");
        }
        // Before and after it stands still.
        assert_eq!((m.pose(0), m.pose(80)), (m.pose(10), m.pose(49)));
    }

    #[test]
    fn keys_around_a_take_stay() {
        let mut before = Motion::default();
        for (f, x) in [(0, -50.0), (20, 70.0), (100, 500.0)] {
            before.curve_mut(Channel::X).add_key(f, x);
            before.curve_mut(Channel::Turn).add_key(f, x);
        }
        let t = take(before.clone(), (0..=30).map(|i| (10.0 + i as f32, i as f32 * 4.0, 0.0)));
        let (m, _) = t.taken(10, 40, 0.0);
        let frames: Vec<i32> = m.curve(Channel::X).keys().iter().map(|k| k.frame).collect();
        assert_eq!((frames[0], frames[1], *frames.last().unwrap()), (0, 10, 100));
        assert!(!frames.contains(&20), "what was there meanwhile is replaced");
        assert_eq!(m.curve(Channel::Turn), before.curve(Channel::Turn));
        assert_eq!(m.pose(100).x, 500.0);
    }

    #[test]
    fn meanwhile_everything_else_goes_on() {
        let mut before = Motion::default();
        for (f, turn) in [(0, 0.0), (40, 80.0)] {
            before.curve_mut(Channel::Turn).add_key(f, turn);
        }
        let t = take(before, [(10.0, 0.0, 0.0), (20.0, 30.0, 5.0)].into_iter());
        let p = t.shown(20).pose(20);
        assert_eq!((p.x, p.y), (30.0, 5.0));
        assert!((p.turn - 40.0).abs() < 0.01, "{}", p.turn);
    }
}

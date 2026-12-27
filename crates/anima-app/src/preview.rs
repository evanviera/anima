//! The finished picture on the drawing surface: what the shot looks like
//! through its camera and with its look, laid over the plain layers.
//!
//! It is worked out in the background by the same code that exports, in the
//! resolution it has on screen, and kept for playback. Nothing here is ever
//! waited for: until a picture is ready, the plain layers are shown.

use crate::app::App;
use crate::commands::Cmd;
use crate::gpu::Finished;
use crate::keys::Keymap;
use anima_core::camera::Pose;
use anima_core::comp::{self, Memo, Scene};
use anima_core::{Project, Shot};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

/// A key held shorter than this was only tapped.
const TAP: f64 = 0.28;
/// Seconds without a change before pictures are worked out ahead of time.
const IDLE: f64 = 0.6;
/// How long the picture of another frame may stand in, while going through
/// the frames.
const LINGER: f64 = 0.15;
/// Width of the first, quick version.
const QUICK: f32 = 320.0;
/// Largest width while playing and for pictures made ahead of it.
const MOVING: f32 = 960.0;
/// Bytes of finished pictures to keep, and of results of single nodes.
const KEEP: usize = 640 << 20;
const MEMO: usize = 256 << 20;
/// Sizes that are worked out. In between, the next larger one is used.
const SCALES: [f32; 9] = [0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 0.75, 0.875, 1.0];

/// The size to work out for a picture that is shown at `zoom`.
fn step(zoom: f32) -> f32 {
    SCALES.into_iter().find(|s| *s >= zoom * 0.98).unwrap_or(1.0)
}

/// Finished pictures by content: the same content in another frame or shot is
/// the same picture.
#[derive(Default)]
struct Cache {
    items: HashMap<u64, Vec<Item>>,
    bytes: usize,
    clock: u64,
}

struct Item {
    scale: f32,
    used: u64,
    picture: Arc<Finished>,
}

impl Cache {
    /// The best for this size: the next larger one, or the largest there is.
    fn get(&mut self, content: u64, scale: f32) -> Option<(f32, Arc<Finished>)> {
        self.clock += 1;
        let list = self.items.get_mut(&content)?;
        let i = list.iter().position(|i| i.scale >= scale * 0.99).unwrap_or(list.len() - 1);
        list[i].used = self.clock;
        Some((list[i].scale, list[i].picture.clone()))
    }

    fn has(&self, content: u64, scale: f32) -> bool {
        self.items.get(&content).is_some_and(|l| l.iter().any(|i| i.scale >= scale * 0.99))
    }

    fn put(&mut self, content: u64, scale: f32, picture: Arc<Finished>, limit: usize) {
        self.clock += 1;
        self.bytes += picture.px.len() * 4;
        let list = self.items.entry(content).or_default();
        list.push(Item { scale, used: self.clock, picture });
        list.sort_by(|a, b| a.scale.total_cmp(&b.scale));
        while self.bytes > limit && self.items.len() > 1 {
            let last = |l: &Vec<Item>| l.iter().map(|i| i.used).max().unwrap_or(0);
            let oldest = *self.items.iter().min_by_key(|(_, l)| last(l)).expect("there is more than one").0;
            self.bytes -= self.items.remove(&oldest).map_or(0, |l| l.iter().map(|i| i.picture.px.len() * 4).sum());
        }
    }
}

/// One picture to work out.
#[derive(Clone, Copy, PartialEq)]
struct Want {
    shot: usize,
    frame: u32,
    content: u64,
    scale: f32,
    quick: bool,
}

struct Run {
    want: Want,
    cancel: Arc<AtomicBool>,
}

struct Done {
    want: Want,
    seconds: f32,
    project: Arc<Project>,
    /// None if it was cancelled.
    picture: Option<Finished>,
}

/// What lies over the drawing.
struct OnScreen {
    picture: Arc<Finished>,
    content: u64,
    shot: u64,
    frame: u32,
    /// Where the camera was.
    pose: Pose,
    /// Set as soon as the plain layers are newer than the picture.
    before: Option<u64>,
    /// When it was last known to be right.
    since: f64,
}

/// What the canvas has to show.
pub struct Overlay {
    pub picture: Arc<Finished>,
    pub pose: Pose,
    pub before: Option<u64>,
}

pub struct Preview {
    /// Shown without holding the key.
    pub kept: bool,
    pressed: Option<f64>,
    /// The button on the canvas is held down.
    pub button: bool,
    /// The node whose result is looked at, instead of the output.
    pub node: Option<u64>,
    /// Something better than what is shown is on its way.
    pub working: bool,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    pool: Option<rayon::ThreadPool>,
    running: Option<Run>,
    /// How long a picture takes on average.
    seconds: f32,
    cache: Cache,
    memo: Arc<Mutex<Memo>>,
    /// Contents of frames, as long as the project stays the same.
    stamps: (Weak<Project>, Option<u64>, HashMap<(usize, u32), u64>),
    on_screen: Option<OnScreen>,
    ids: u64,
    /// What there was to see last, and since when.
    last: (Weak<Project>, (usize, u32)),
    quiet_since: f64,
    /// To measure how long it takes to appear.
    asked: Option<Instant>,
}

impl Default for Preview {
    fn default() -> Self {
        let (tx, rx) = channel();
        Preview {
            kept: false,
            pressed: None,
            button: false,
            node: None,
            working: false,
            tx,
            rx,
            pool: None,
            running: None,
            seconds: 0.0,
            cache: Cache::default(),
            memo: Arc::new(Mutex::new(Memo::new(MEMO))),
            stamps: Default::default(),
            on_screen: None,
            ids: 0,
            last: Default::default(),
            quiet_since: 0.0,
            asked: None,
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Whether two states of a shot have the same drawings on the same layers, so
/// that a picture of one can stand in for the other.
fn same_paint(a: &Shot, b: &Shot) -> bool {
    a.id == b.id && a.layers.len() == b.layers.len() && a.layers.iter().zip(&b.layers).all(|(a, b)| Arc::ptr_eq(a, b))
}

fn scene(project: &Project, shot: usize, frame: u32, node: Option<u64>) -> Scene<'_> {
    Scene { node, ..Scene::new(project, &project.shots[shot], frame) }
}

impl Preview {
    fn content(&mut self, project: &Arc<Project>, shot: usize, frame: u32) -> u64 {
        let (of, node, known) = &mut self.stamps;
        if of.as_ptr() != Arc::as_ptr(project) || *node != self.node {
            (*of, *node) = (Arc::downgrade(project), self.node);
            known.clear();
        }
        let node = *node;
        *known.entry((shot, frame)).or_insert_with(|| comp::stamp(&scene(project, shot, frame, node)))
    }

    fn cancel(&mut self) {
        if let Some(r) = &self.running {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Where pictures are worked out.
    pub fn pool(&mut self) -> &rayon::ThreadPool {
        self.pool.get_or_insert_with(|| {
            // One core stays free for drawing.
            let n = std::thread::available_parallelism().map_or(2, |n| n.get());
            let name = |i| format!("final picture {i}");
            rayon::ThreadPoolBuilder::new().num_threads((n - 1).max(1)).thread_name(name).build().expect("threads")
        })
    }

    fn start(&mut self, project: &Arc<Project>, want: Want, ctx: &egui::Context) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.running = Some(Run { want, cancel: cancel.clone() });
        self.ids += 1;
        let (id, node, tx, ctx) = (self.ids, self.node, self.tx.clone(), ctx.clone());
        let (project, memo) = (project.clone(), self.memo.clone());
        self.pool().spawn(move || {
            let began = Instant::now();
            let s = Scene {
                scale: want.scale,
                cancel: Some(&cancel),
                memo: Some(&memo),
                ..scene(&project, want.shot, want.frame, node)
            };
            let (width, height) = s.size();
            let picture = comp::picture(&s).map(|p| Finished { id, width, height, px: p.to_px() });
            let _ = tx.send(Done { want, seconds: began.elapsed().as_secs_f32(), project, picture });
            ctx.request_repaint();
        });
    }
}

impl App {
    /// The shot looks the same without a preview.
    pub fn final_is_plain(&self) -> bool {
        comp::is_plain(&self.project, self.shot())
    }

    /// The finished picture is to be shown.
    pub fn final_on(&self) -> bool {
        self.preview.kept != self.preview.pressed.is_some() && !self.final_is_plain()
    }

    /// Looks at the key and the button for the finished picture. Holding it
    /// shows the picture as long as it is held, a tap until the next tap.
    pub fn update_preview(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.preview.node {
            // Other shots do not have it. It may also be inside of a group.
            if comp::group::whole(&self.project, self.shot()).is_none_or(|l| l.node(id).is_none()) {
                self.preview.node = None;
            }
        }
        let usable = self.dialog.is_none() && !ctx.egui_wants_keyboard_input();
        let keys = Keymap::get(ctx);
        let (held, now) = ctx.input(|i| (usable && keys.held(i, Cmd::Peek), i.time));
        let held = held || self.preview.button;
        match (held, self.preview.pressed) {
            (true, None) => {
                self.preview.pressed = Some(now);
                self.preview.asked = Some(Instant::now());
                ctx.request_repaint();
                if self.final_is_plain() && !self.preview.kept {
                    self.toast("This shot has no look and its camera was not moved: it already looks like the result");
                }
            }
            (false, Some(since)) => {
                self.preview.pressed = None;
                if now - since < TAP && (self.preview.kept || !self.final_is_plain()) {
                    self.preview.kept = !self.preview.kept;
                }
            }
            _ => {}
        }
    }

    /// The finished picture for this moment, shown at `zoom` screen pixels per
    /// pixel of the project. Also keeps the work going.
    pub fn overlay(&mut self, ctx: &egui::Context, zoom: f32) -> Option<Overlay> {
        let now = ctx.input(|i| i.time);
        self.take_finished(now);
        let (project, shot, frame) = (self.project.clone(), self.cursor.shot, self.cursor.frame);
        let (busy, live) = (self.canvas.holds_picture(), self.canvas.is_live());
        let seen = (Arc::downgrade(&project), (shot, frame));
        if busy || !Weak::ptr_eq(&seen.0, &self.preview.last.0) || seen.1 != self.preview.last.1 {
            (self.preview.last, self.preview.quiet_since) = (seen, now);
        }
        if self.final_is_plain() {
            self.preview.cancel();
            self.preview.on_screen = None;
            self.preview.working = false;
            return None;
        }

        let on = self.final_on();
        let scale = step(zoom);
        let moving = scale.min(step(MOVING / project.width as f32));
        let playing = self.player.is_some();
        let scale = if playing { moving } else { scale };
        let p = &mut self.preview;
        let content = p.content(&project, shot, frame);
        let known = p.cache.get(content, scale);
        p.working = on && known.as_ref().is_none_or(|k| k.0 < scale * 0.99);

        // What to work on, most urgent first.
        let mut wants: Vec<Want> = Vec::new();
        let mut add = |p: &mut Preview, shot: usize, frame: u32, scale: f32, quick: bool| {
            let content = p.content(&project, shot, frame);
            if !p.cache.has(content, scale) {
                wants.push(Want { shot, frame, content, scale, quick });
            }
        };
        let idle = !busy && now - p.quiet_since > IDLE;
        if !busy && !playing && (on || idle) {
            if on && known.is_none() {
                add(p, shot, frame, scale.min(QUICK / project.width as f32), true);
            }
            add(p, shot, frame, scale, false);
        }
        if on && playing && !busy {
            // What is too close to be ready in time gets its turn when the
            // loop comes round again.
            let late = (p.seconds * project.fps) as usize;
            let ahead = self.player.as_ref().map_or(Vec::new(), |p| p.ahead(&project, now, late + 24).collect());
            for (shot, frame) in ahead.into_iter().skip(late) {
                add(p, shot, frame, moving, false);
            }
        } else if idle && on {
            // The rest of the shot, as far as there is room for it.
            let r = project.shots[shot].range();
            let size = (project.width as f32 * moving) * (project.height as f32 * moving) * 4.0;
            let room = (KEEP as f32 * 0.7 / size) as usize;
            let (a, b) = (r.start.min(frame), r.end.max(frame + 1));
            for f in (frame + 1..b).chain(a..frame).take(room) {
                add(p, shot, f, moving, false);
            }
        } else if idle {
            for f in [frame + 1, frame.saturating_sub(1)] {
                add(p, shot, f, moving, false);
            }
        }
        p.work(&project, &wants, busy, playing, ctx);
        if !idle && !busy {
            // To begin once it is quiet, even if nothing else happens.
            let left = (IDLE - (now - p.quiet_since)).max(0.0) + 0.02;
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }

        if !on {
            p.on_screen = None;
            return None;
        }
        let here = (project.shots[shot].id, frame);
        // While playing it is better to skip frames than to switch to and fro.
        let old = p
            .on_screen
            .take()
            .filter(|o| (o.shot, o.frame) == here || now - o.since < LINGER || (playing && o.shot == here.0));
        let stays = |o: &OnScreen| (o.shot, o.frame) == here && o.content == content;
        p.on_screen = match (known, old) {
            // A stroke in progress lies on top of what was there before it.
            (Some((_, picture)), Some(mut o)) if live && stays(&o) => {
                if o.before.is_none() {
                    p.ids += 1;
                    o.before = Some(p.ids);
                }
                Some(OnScreen { picture, since: now, ..o })
            }
            (_, Some(o)) if live && (o.shot, o.frame) == here && o.before.is_some() => Some(o),
            (Some((have, picture)), old) => {
                let before = live.then(|| {
                    p.ids += 1;
                    p.ids
                });
                report(&mut p.asked, &picture, old.is_none(), have >= scale * 0.99);
                let pose = project.shots[shot].camera.at(frame as i32);
                Some(OnScreen { picture, content, shot: here.0, frame, pose, before, since: now })
            }
            (None, Some(mut o)) => {
                if (o.shot, o.frame) == here {
                    if o.before.is_none() {
                        p.ids += 1;
                        o.before = Some(p.ids);
                    }
                } else {
                    // Another frame only stands in for a moment.
                    o.before = None;
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(LINGER));
                }
                Some(o)
            }
            (None, None) => None,
        };
        p.on_screen.as_ref().map(|o| Overlay { picture: o.picture.clone(), pose: o.pose, before: o.before })
    }

    /// Stores what the workers have finished.
    fn take_finished(&mut self, now: f64) {
        while let Ok(done) = self.preview.rx.try_recv() {
            let p = &mut self.preview;
            p.running = None;
            let Some(picture) = done.picture.map(Arc::new) else { continue };
            let w = done.want;
            if !w.quick {
                p.seconds = p.seconds * 0.8 + done.seconds * 0.2;
            }
            p.cache.put(w.content, w.scale, picture.clone(), KEEP);
            // While something about the look is being changed, a picture that
            // is a little behind is better than one that is far behind.
            let Some(o) = &mut p.on_screen else { continue };
            let Some(shot) = self.project.shots.get(self.cursor.shot) else { continue };
            let from = &done.project.shots[w.shot];
            let fits = w.frame == self.cursor.frame && same_paint(from, shot) && !self.canvas.is_live();
            if fits && o.content != w.content {
                *o = OnScreen {
                    picture,
                    content: w.content,
                    shot: shot.id,
                    frame: w.frame,
                    pose: from.camera.at(w.frame as i32),
                    before: None,
                    since: now,
                };
            }
        }
    }
}

impl Preview {
    /// Begins with the first of `wants`, unless something useful is running.
    fn work(&mut self, project: &Arc<Project>, wants: &[Want], busy: bool, playing: bool, ctx: &egui::Context) {
        if let Some(r) = &self.running {
            // A quick version is let through even if there have been changes:
            // while a value is dragged there always are.
            let again = |w: &Want| w.quick && r.want.quick && (w.shot, w.frame) == (r.want.shot, r.want.frame);
            let useful = playing || wants.iter().any(|w| *w == r.want || again(w));
            // What is wanted right now does not wait for what may be wanted
            // later.
            let urgent = wants.first().is_some_and(|w| w.quick) && !r.want.quick;
            if busy || !useful || urgent {
                self.cancel();
            }
            return;
        }
        if let (Some(w), false) = (wants.first(), busy) {
            self.start(project, *w, ctx);
        }
    }
}

/// With `ANIMA_STATS=1`, reports how long the picture took to appear, first in
/// any quality and then in the best.
fn report(asked: &mut Option<Instant>, picture: &Finished, first: bool, best: bool) {
    let Some(t) = asked.filter(|_| first || best) else { return };
    if std::env::var_os("ANIMA_STATS").is_some() {
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        eprintln!("final picture after {ms:.1} ms, {} x {}", picture.width, picture.height);
    }
    if best {
        *asked = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(id: u64, n: usize) -> Arc<Finished> {
        Arc::new(Finished { id, width: n as u32, height: 1, px: vec![[0; 4]; n] })
    }

    #[test]
    fn sizes_fit_the_screen() {
        assert_eq!(step(0.4), 0.5);
        assert_eq!(step(0.5), 0.5);
        assert_eq!(step(0.505), 0.5, "hardly smaller than on screen");
        assert_eq!(step(3.0), 1.0);
        assert_eq!(step(0.01), 0.125);
    }

    #[test]
    fn the_cache_gives_the_best_there_is() {
        let mut c = Cache::default();
        c.put(1, 0.5, picture(5, 10), 1000);
        assert_eq!(c.get(1, 1.0).unwrap().1.id, 5, "better than nothing");
        assert!(!c.has(1, 1.0) && c.has(1, 0.25));
        c.put(1, 1.0, picture(6, 40), 1000);
        assert_eq!((c.get(1, 1.0).unwrap().1.id, c.get(1, 0.3).unwrap().1.id), (6, 5));
        assert!(c.get(2, 0.1).is_none());
        // What was not looked at for longest goes first.
        c.put(2, 1.0, picture(7, 100), 1000);
        c.get(1, 1.0);
        c.put(3, 1.0, picture(8, 100), 900);
        assert!(c.has(1, 1.0) && !c.has(2, 1.0) && c.has(3, 1.0));
        assert_eq!(c.bytes, 600);
    }
}

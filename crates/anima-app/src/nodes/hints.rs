//! Says on a node why it does nothing where it stands. Worked out in the
//! background, as soon as nothing has changed for a moment.

use crate::app::App;
use anima_core::{comp, Project};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// Seconds without a change before it is worth looking.
const QUIET: f64 = 0.4;

type Moment = (Weak<Project>, (usize, u32));

pub struct Hints {
    /// By the id of the node in the look as a whole.
    list: Vec<(u64, &'static str)>,
    /// What there was to see last, since when, and whether that was looked at.
    seen: Moment,
    since: f64,
    asked: bool,
    cancel: Arc<AtomicBool>,
    tx: Sender<(Moment, Vec<(u64, &'static str)>)>,
    rx: Receiver<(Moment, Vec<(u64, &'static str)>)>,
}

impl Default for Hints {
    fn default() -> Self {
        let (tx, rx) = channel();
        Hints {
            list: Vec::new(),
            seen: Default::default(),
            since: 0.0,
            asked: false,
            cancel: Default::default(),
            tx,
            rx,
        }
    }
}

impl Drop for Hints {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn same(a: &Moment, b: &Moment) -> bool {
    Weak::ptr_eq(&a.0, &b.0) && a.1 == b.1
}

impl Hints {
    pub fn of(&self, whole_id: u64) -> Option<&'static str> {
        self.list.iter().find(|h| h.0 == whole_id).map(|h| h.1)
    }
}

impl App {
    pub(super) fn update_hints(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let here = (Arc::downgrade(&self.project), (self.cursor.shot, self.cursor.frame));
        let busy = self.player.is_some() || self.canvas.holds_picture() || ctx.input(|i| i.pointer.any_down());
        let h = &mut self.nodes.hints;
        while let Ok((of, list)) = h.rx.try_recv() {
            // What was said before stays until there is something better, so
            // that nothing flickers.
            if same(&of, &h.seen) {
                h.list = list;
            }
        }
        if busy || !same(&here, &h.seen) {
            h.cancel.store(true, Ordering::Relaxed);
            (h.seen, h.since, h.asked) = (here, now, false);
        }
        if h.asked || busy {
            return;
        }
        let left = QUIET - (now - h.since);
        if left > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(left + 0.02));
            return;
        }
        h.asked = true;
        h.cancel = Arc::new(AtomicBool::new(false));
        let (tx, cancel, seen, ctx) = (h.tx.clone(), h.cancel.clone(), h.seen.clone(), ctx.clone());
        let project = self.project.clone();
        self.preview.pool().spawn(move || {
            let (shot, frame) = seen.1;
            let list = comp::hints(&project, &project.shots[shot], frame, Some(&cancel));
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send((seen, list));
                ctx.request_repaint();
            }
        });
    }
}

//! Colour layers on screen: worked out in the background, so that drawing a
//! line never waits for the colour behind it.

use crate::app::App;
use crate::files::workers;
use anima_core::image::Image;
use anima_core::regions::{self, Areas, Request};
use anima_core::{Instance, Layer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Marks, lines and settings: what a job is about.
type Key = (u64, Vec<u64>, u32, u32);

fn key(r: &Request) -> Key {
    (r.marks.rev(), r.lines.iter().map(|i| i.rev()).collect(), r.gaps, r.threshold.to_bits())
}

#[derive(Default)]
pub struct Colors {
    /// Jobs that were started and have not been used yet.
    started: RefCell<Vec<Key>>,
    running: Arc<AtomicUsize>,
    /// What each layer showed last: (frame, colours).
    last: RefCell<HashMap<u64, (u32, Arc<Image>)>>,
}

impl Colors {
    fn start(&self, r: Request, ctx: &egui::Context) {
        let key = key(&r);
        let mut started = self.started.borrow_mut();
        if started.contains(&key) || self.running.load(Ordering::Relaxed) > 8 {
            return;
        }
        started.push(key);
        if started.len() > 64 {
            started.remove(0);
        }
        self.running.fetch_add(1, Ordering::Relaxed);
        let (running, ctx) = (self.running.clone(), ctx.clone());
        workers().spawn(move || {
            r.result();
            running.fetch_sub(1, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }
}

impl App {
    /// The picture of a colour layer, or the last one while a new one is being
    /// worked out.
    pub fn colored(&self, idx: usize) -> Option<Arc<Image>> {
        let (shot, frame) = (self.shot(), self.cursor.frame);
        let r = Request::new(&shot.layers, idx, frame, self.project.stage(shot))?;
        let id = shot.layers[idx].id;
        let mut last = self.colors.last.borrow_mut();
        if let Some(image) = r.known() {
            self.colors.started.borrow_mut().retain(|k| *k != key(&r));
            last.insert(id, (frame, image.clone()));
            return Some(image);
        }
        self.colors.start(r, &self.files.ctx);
        last.get(&id).filter(|(at, _)| *at == frame || self.player.is_some()).map(|l| l.1.clone())
    }

    /// Gets the colours of a frame ready. Returns them if they are.
    pub fn prepare_colors(&self, shot: usize, idx: usize, frame: u32) -> Option<Arc<Image>> {
        let r =
            Request::new(&self.project.shots[shot].layers, idx, frame, self.project.stage(&self.project.shots[shot]))?;
        let known = r.known();
        if known.is_none() {
            self.colors.start(r, &self.files.ctx);
        }
        known
    }

    /// Where the lines shown at `frame` begin, for marks that should count
    /// from there on.
    pub fn lines_since(&self, idx: usize, frame: u32) -> u32 {
        let layers = &self.shot().layers;
        let shown = |f: u32| -> Vec<Option<usize>> {
            regions::sources(layers, idx).into_iter().map(|i| layers[i].resolve(f)).collect()
        };
        let now = shown(frame);
        (0..frame).rev().take_while(|f| shown(*f) == now).last().unwrap_or(frame)
    }

    /// Copies the marks of the current drawing to the ones after it, moved to
    /// where the same areas are now.
    pub fn carry_colors(&mut self) {
        let (layer, canvas) = (self.cursor.layer, self.project.stage(self.shot()));
        let l = self.layer().clone();
        let Some((at, _)) = l.locate(self.cursor.frame).filter(|_| l.coloring.is_some()) else {
            return self.toast("Go to a drawing with marks on a colour layer first");
        };
        let layers = self.shot().layers.clone();
        let (from, end) =
            (self.lines_since(layer, self.cursor.frame).max(l.head(at)), l.head(at) + l.instances[at].len);
        // Every frame at which the lines change, up to the next marks.
        let lines = |f: u32| -> Vec<u64> { regions::lines_at(&layers, layer, f).iter().map(|i| i.rev()).collect() };
        let mut frames = Vec::new();
        let mut before = lines(from);
        for f in from + 1..end {
            let now = lines(f);
            if now != before && !now.is_empty() {
                frames.push(f);
                before = now;
            }
        }
        if frames.is_empty() {
            return self.toast("The lines do not change until the next marks");
        }
        let Some(first) = Request::new(&layers, layer, from, canvas) else {
            return self.toast("Paint some marks first");
        };
        let (id, shot, old) = (l.id, self.shot().id, l.instances[at].image.rev());
        let (n, layers) = (frames.len(), layers.clone());
        self.files.task(format!("Carrying colours over {n} drawings"), None, move || {
            let areas = |lines: &[Arc<Image>]| Areas::new(lines, first.gaps, first.threshold, canvas);
            let mut fill = areas(&first.lines).fill(&first.marks);
            let mut made: Vec<(u32, Arc<Image>)> = Vec::new();
            for f in frames {
                let next = areas(&regions::lines_at(&layers, layer, f));
                let marks = next.marks_like(&fill);
                fill = next.fill(&marks);
                made.push((f, Arc::new(marks)));
            }
            Box::new(move |app: &mut App| {
                let Some(s) = app.project.shots.iter().position(|s| s.id == shot) else { return };
                let Some(i) = app.project.shots[s].layers.iter().position(|l| l.id == id) else { return };
                let same =
                    |l: &Layer| l.instances.get(at).is_some_and(|d| d.image.rev() == old && l.head(at) + d.len == end);
                if !same(&app.project.shots[s].layers[i]) {
                    return app.toast("The marks have changed in the meantime, so nothing was carried over");
                }
                app.edit("Carry colours", |p, _| {
                    let l = p.shot_mut(s).layer_mut(i);
                    let head = l.head(at);
                    let marks = l.instances[at].image.clone();
                    let mut parts = vec![(head, marks)];
                    parts.extend(made);
                    let ends = parts.iter().skip(1).map(|p| p.0).chain([end]).collect::<Vec<_>>();
                    let new = parts.into_iter().zip(ends).map(|((f, image), to)| Instance::new(image, to - f));
                    l.instances.splice(at..=at, new);
                });
                app.toast(format!("Colours carried over {n} drawings"));
            })
        });
    }
}

//! Small pictures of what is on the timeline and in the bin.

use anima_core::comp::Looks;
use anima_core::film::Moment;
use anima_core::film::{Cut, Source, Strip};
use anima_core::Project;
use egui::{Color32, ColorImage, TextureHandle, TextureId};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Weak};

/// Their height in pixels.
const SIZE: f32 = 96.0;
const KEEP: usize = 2000;
/// Made at the same time. The rest waits until it is seen again.
const BUSY: usize = 6;

struct Entry {
    texture: Option<TextureHandle>,
    used: u64,
}

pub struct Stills {
    tx: Sender<(u64, ColorImage)>,
    rx: Receiver<(u64, ColorImage)>,
    known: HashMap<u64, Entry>,
    /// Contents by source and frame, as long as the project stays the same.
    stamps: (Weak<Project>, HashMap<(u64, u32), u64>),
    /// What was shown last for a frame, until it is up to date again.
    last: HashMap<(u64, u32), u64>,
    clock: u64,
    busy: usize,
}

impl Default for Stills {
    fn default() -> Self {
        let (tx, rx) = channel();
        Stills { tx, rx, known: HashMap::new(), stamps: Default::default(), last: HashMap::new(), clock: 0, busy: 0 }
    }
}

/// The same for the same source.
pub(super) fn name(s: &Source) -> u64 {
    match s {
        Source::Part(p) => {
            let mut h = DefaultHasher::new();
            (p.scene.id, p.which.key, p.which.nth).hash(&mut h);
            h.finish()
        }
        Source::Shot(id) => *id,
        Source::Sound(c) => c.id,
        Source::Picture(f) => f.id,
        Source::Movie(m) => m.id,
        Source::Linked(l) => l.id,
        Source::Title(t) => {
            let mut h = DefaultHasher::new();
            format!("{t:?}").hash(&mut h);
            h.finish()
        }
    }
}

/// A film that shows nothing but one frame of a source.
fn frame_of(source: &Source, looks: Looks, frame: u32) -> Cut {
    let mut cut = Cut::new("");
    let strip = Strip { from: frame as f64, looks, ..Strip::new(source.clone(), 0, 1) };
    cut.video[0].strips.push(Arc::new(strip));
    cut
}

impl Stills {
    /// What is known by its name may look different now.
    pub fn forget(&mut self) {
        self.stamps = Default::default();
    }

    pub fn begin(&mut self, ctx: &egui::Context) {
        self.clock += 1;
        while let Ok((content, image)) = self.rx.try_recv() {
            self.busy -= 1;
            if let Some(e) = self.known.get_mut(&content) {
                e.texture = Some(ctx.load_texture("still", image, egui::TextureOptions::LINEAR));
            }
        }
        if self.known.len() > KEEP * 5 / 4 {
            let mut used: Vec<u64> = self.known.values().map(|e| e.used).collect();
            let at = used.len() - KEEP;
            let limit = *used.select_nth_unstable(at).1;
            self.known.retain(|_, e| e.used >= limit || e.texture.is_none());
            let known = &self.known;
            self.last.retain(|_, c| known.contains_key(c));
        }
    }

    /// One frame of a source. Keeps showing the old one until a new one is
    /// done.
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        project: &Arc<Project>,
        (source, looks): (&Source, Looks),
        frame: u32,
    ) -> Option<TextureId> {
        if matches!(source, Source::Sound(_)) {
            return None;
        }
        let (of, stamps) = &mut self.stamps;
        if of.as_ptr() != Arc::as_ptr(project) {
            *of = Arc::downgrade(project);
            stamps.clear();
        }
        let key = (name(source) ^ (looks as u64) << 60, frame);
        let scale = SIZE / project.height as f32;
        let content = match stamps.get(&key) {
            Some(c) => *c,
            None => {
                let cut = frame_of(source, looks, frame);
                let m = Moment { scale, ..Moment::new(project, &cut, 0) };
                if m.waits() {
                    return self.old(key);
                }
                *stamps.entry(key).or_insert(m.stamp())
            }
        };
        if let Some(e) = self.known.get_mut(&content) {
            e.used = self.clock;
            if let Some(t) = &e.texture {
                self.last.insert(key, content);
                return Some(t.id());
            }
        } else if self.busy < BUSY {
            self.busy += 1;
            self.known.insert(content, Entry { texture: None, used: self.clock });
            let (project, source, tx, ctx) = (project.clone(), source.clone(), self.tx.clone(), ctx.clone());
            crate::files::workers().spawn(move || {
                let cut = frame_of(&source, looks, frame);
                let m = Moment { scale, ..Moment::new(&project, &cut, 0) };
                let (w, h) = m.size();
                let px = m.picture().map_or(Vec::new(), |p| p.to_px());
                let color = |p: [u8; 4]| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]);
                let mut px: Vec<Color32> = px.into_iter().map(color).collect();
                px.resize((w * h) as usize, Color32::BLACK);
                let _ = tx.send((content, ColorImage::new([w as usize, h as usize], px)));
                ctx.request_repaint();
            });
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
        self.old(key)
    }

    fn old(&mut self, key: (u64, u32)) -> Option<TextureId> {
        let e = self.known.get_mut(self.last.get(&key)?)?;
        e.used = self.clock;
        e.texture.as_ref().map(|t| t.id())
    }
}

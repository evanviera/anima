//! Thumbnails for drawings and shots, rendered in the background.

use anima_core::comp::Look;
use anima_core::{render, Group, IRect, Image, Project, Px, Shot};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

enum Key {
    /// Revision, and where the paint is horizontally (0..=1).
    Drawing(u64, f32),
    Shot(u64),
}

struct Entry {
    texture: Option<egui::TextureHandle>,
    focus: f32,
    used: u64,
}

/// Everything a thumbnail of a shot depends on.
struct Seen {
    shot: Arc<Shot>,
    /// Its own, and that of the film.
    looks: [Option<Arc<Look>>; 2],
    groups: Vec<Group>,
    node_groups: Vec<Arc<Look>>,
    paper: (Option<[u8; 3]>, IRect),
}

impl Seen {
    fn new(p: &Project, shot: &Arc<Shot>) -> Seen {
        let paper = (p.background, p.canvas());
        let (groups, node_groups) = (p.groups.clone(), p.node_groups.clone());
        Seen { shot: shot.clone(), looks: Seen::looks(p, shot), groups, node_groups, paper }
    }
    fn looks(p: &Project, shot: &Shot) -> [Option<Arc<Look>>; 2] {
        [p.look_of(shot).cloned(), p.look_of_film().cloned()]
    }
    fn is(&self, p: &Project, shot: &Arc<Shot>) -> bool {
        let same_look = |(a, b): (&Option<Arc<Look>>, &Option<Arc<Look>>)| match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        let look = self.looks.iter().zip(&Seen::looks(p, shot)).all(same_look);
        // Without a look nobody uses them.
        let inside = self.looks.iter().all(Option::is_none)
            || self.node_groups.len() == p.node_groups.len()
                && self.node_groups.iter().zip(&p.node_groups).all(|(a, b)| Arc::ptr_eq(a, b));
        let same = Arc::ptr_eq(&self.shot, shot) && look && inside && self.paper == (p.background, p.canvas());
        // Depths only matter to the camera and to a look.
        same && (self.groups == p.groups || anima_core::comp::is_plain(p, shot))
    }
}

struct ShotEntry {
    texture: Option<egui::TextureHandle>,
    /// What the texture shows.
    shot: Option<Seen>,
    pending: Option<Seen>,
    asked: f64,
}

pub struct Thumbs {
    ctx: egui::Context,
    tx: Sender<(Key, egui::ColorImage)>,
    rx: Receiver<(Key, egui::ColorImage)>,
    drawings: HashMap<u64, Entry>,
    shots: HashMap<u64, ShotEntry>,
    frame: u64,
    in_flight: usize,
}

const SIZE: usize = 72;
/// Thumbnails kept, whether visible or not.
const KEEP: usize = 1500;

fn size_for(canvas: IRect, height: usize) -> (usize, usize) {
    let aspect = canvas.width() as f32 / canvas.height().max(1) as f32;
    (((height as f32 * aspect).round() as usize).clamp(8, 400), height)
}

fn picture(px: Vec<Px>, w: usize, h: usize) -> egui::ColorImage {
    let pixels = px.iter().map(|p| egui::Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
    egui::ColorImage::new([w, h], pixels)
}

/// The frame that stands for a shot in its small picture.
pub fn middle(shot: &Shot) -> u32 {
    let r = shot.range();
    r.start + (r.end - r.start) / 2
}

impl Thumbs {
    pub fn new(ctx: egui::Context) -> Thumbs {
        let (tx, rx) = channel();
        Thumbs { ctx, tx, rx, drawings: HashMap::new(), shots: HashMap::new(), frame: 0, in_flight: 0 }
    }

    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        while let Ok((key, image)) = self.rx.try_recv() {
            self.in_flight -= 1;
            let texture = Some(ctx.load_texture("thumb", image, egui::TextureOptions::LINEAR));
            match key {
                Key::Drawing(rev, focus) => {
                    if let Some(e) = self.drawings.get_mut(&rev) {
                        e.texture = texture;
                        e.focus = focus;
                    }
                }
                Key::Shot(id) => {
                    if let Some(e) = self.shots.get_mut(&id) {
                        e.texture = texture;
                        e.shot = e.pending.take();
                    }
                }
            }
        }
        if self.drawings.len() > KEEP * 5 / 4 {
            let mut used: Vec<u64> = self.drawings.values().map(|e| e.used).collect();
            let at = used.len() - KEEP;
            let limit = *used.select_nth_unstable(at).1;
            self.drawings.retain(|_, e| e.used >= limit || e.texture.is_none());
        }
    }

    /// The thumbnail, and which part to show if there is no room for all of it.
    pub fn drawing(&mut self, image: &Arc<Image>, canvas: IRect) -> Option<(egui::TextureId, f32)> {
        let rev = image.rev();
        if let Some(e) = self.drawings.get_mut(&rev) {
            e.used = self.frame;
            return e.texture.as_ref().map(|t| (t.id(), e.focus));
        }
        // Do not queue more than the workers can do soon: scrolling past a
        // thousand drawings should not render all of them.
        if self.in_flight >= 24 {
            self.ctx.request_repaint();
            return None;
        }
        self.in_flight += 1;
        self.drawings.insert(rev, Entry { texture: None, focus: 0.5, used: self.frame });
        let (image, tx, ctx) = (image.clone(), self.tx.clone(), self.ctx.clone());
        crate::files::workers().spawn(move || {
            let (w, h) = size_for(canvas, SIZE);
            let px = render::thumbnail(&image, render::thumbnail_area(&image, canvas), w, h);
            let (sum, at) = px.iter().enumerate().fold((0u64, 0u64), |(sum, at), (i, p)| {
                let a = p[3] as u64;
                (sum + a, at + a * (i % w) as u64)
            });
            let focus = if sum == 0 { 0.5 } else { (at as f32 / sum as f32 + 0.5) / w as f32 };
            let _ = tx.send((Key::Drawing(rev, focus), picture(px, w, h)));
            ctx.request_repaint();
        });
        None
    }

    /// Thumbnail of a shot. Keeps showing the old one until a new one is done.
    pub fn shot(&mut self, project: &Arc<Project>, shot: &Arc<Shot>, busy: bool) -> Option<egui::TextureId> {
        let now = self.ctx.input(|i| i.time);
        let e = self.shots.entry(shot.id).or_insert(ShotEntry {
            texture: None,
            shot: None,
            pending: None,
            asked: f64::NEG_INFINITY,
        });
        let current = e.shot.as_ref().is_some_and(|s| s.is(project, shot));
        if !current && e.pending.is_none() && !busy {
            if now - e.asked < 0.7 {
                self.ctx.request_repaint_after(std::time::Duration::from_millis(750));
            } else {
                e.asked = now;
                e.pending = Some(Seen::new(project, shot));
                self.in_flight += 1;
                let (project, shot, tx, ctx) = (project.clone(), shot.clone(), self.tx.clone(), self.ctx.clone());
                crate::files::workers().spawn(move || {
                    let (w, h) = size_for(project.canvas(), 96);
                    let px = render::shot_thumbnail(&project, &shot, middle(&shot), w, h);
                    let _ = tx.send((Key::Shot(shot.id), picture(px, w, h)));
                    ctx.request_repaint();
                });
            }
        }
        e.texture.as_ref().map(|t| t.id())
    }
}

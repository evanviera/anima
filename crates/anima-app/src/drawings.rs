//! Commands that add, copy, change and remove drawings, on all selected layers
//! at once.

use crate::app::{App, Clip, Row, Tool};
use crate::commands::Cmd;
use anima_core::export::place_picture;
use anima_core::transform::{paste, transform};
use anima_core::{Image, Instance, Layer, Mark, Timing};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

/// Adds a drawing that begins at `frame`, whatever is there.
fn new_at(l: &mut Layer, frame: u32, hold: u32) {
    match l.locate(frame) {
        // Later drawings make room.
        Some((i, 0)) => l.instances.insert(i, Instance::blank(hold)),
        Some(_) => _ = l.new_drawing(frame),
        None => {
            let head = l.new_drawing(frame);
            let i = l.locate(head).map_or(0, |(i, _)| i);
            l.set_exposure(i, l.instances[i].len.max(hold));
        }
    }
}

/// Where something from the clipboard goes.
#[derive(Clone, Copy, PartialEq)]
pub enum PasteTo {
    Drawing {
        over: bool,
    },
    /// To the pictures one only looks at.
    Reference,
}

/// For how many frames to wait for the clipboard.
const PATIENCE: u8 = 4;

impl App {
    /// Changes the chosen drawings of each layer in `list` as one step. They
    /// stay selected. False if there are none.
    pub fn edit_chosen(
        &mut self,
        label: &str,
        list: &[usize],
        chosen: impl Fn(&App, usize) -> Option<RangeInclusive<usize>>,
        f: impl Fn(&mut Layer, RangeInclusive<usize>),
    ) -> bool {
        let list: Vec<_> = list.iter().filter_map(|i| Some((*i, chosen(self, *i)?))).collect();
        if list.is_empty() {
            return false;
        }
        let keep = self.timeline.range.clone();
        self.edit_shot(label, |s, _| list.into_iter().for_each(|(i, r)| f(s.layer_mut(i), r)));
        self.timeline.range = keep;
        true
    }

    /// Runs one of the commands about drawings.
    pub fn drawing_command(&mut self, cmd: Cmd) {
        let frame = self.cursor.frame;
        if let Cmd::MarkAs(mark) = cmd {
            let list = self.paintable();
            let l = &self.shot().layers;
            let marks = |i: usize| self.seen_on(i).into_iter().flatten().map(move |d| l[i].instances[d].mark);
            // The same key takes it away again.
            let new = if list.iter().flat_map(|i| marks(*i)).all(|m| m == mark) { Mark::None } else { mark };
            self.edit_chosen("Mark drawing", &list, App::seen_on, |l, r| {
                l.instances[r].iter_mut().for_each(|i| i.mark = new);
            });
            return;
        }
        let list = self.timeable();
        // The playhead goes by the current layer, or else by the topmost.
        let Some(lead) = list.iter().copied().find(|i| *i == self.cursor.layer).or(list.last().copied()) else {
            return;
        };
        let hold = self.prefs.exposure.max(1);
        let chosen: Vec<_> = list.iter().filter_map(|i| Some((*i, self.chosen_on(*i)?))).collect();
        match cmd {
            Cmd::NewDrawing => {
                self.edit_shot("New drawing", |s, c| {
                    let l = s.layer_mut(lead);
                    let fits = l.locate(c.frame).is_none_or(|(_, off)| off == 0);
                    c.frame = l.new_drawing(c.frame);
                    if let Some((i, 0)) = l.locate(c.frame).filter(|_| fits) {
                        l.set_exposure(i, l.instances[i].len.max(hold));
                    }
                    // The others get theirs at the same frame.
                    for i in list.into_iter().filter(|i| *i != lead) {
                        new_at(s.layer_mut(i), c.frame, hold);
                    }
                });
                self.timeline.reveal_frame = true;
            }
            Cmd::InsertDrawing => {
                self.edit_shot("Insert drawing", |s, c| {
                    for i in list {
                        let l = s.layer_mut(i);
                        let head = match l.locate(frame) {
                            Some((i, _)) => {
                                l.instances.insert(i, Instance::blank(hold));
                                l.head(i)
                            }
                            None => l.new_drawing(frame),
                        };
                        if i == lead {
                            c.frame = head;
                        }
                    }
                });
                self.timeline.reveal_frame = true;
            }
            Cmd::DuplicateDrawing if !chosen.is_empty() => {
                self.edit_shot("Duplicate drawing", |s, c| {
                    for (i, r) in chosen {
                        let l = s.layer_mut(i);
                        let copies: Vec<_> = l.instances[r.clone()].iter().map(Instance::copy).collect();
                        let at = r.end() + 1;
                        l.instances.splice(at..at, copies);
                        if i == lead {
                            c.frame = l.head(at);
                        }
                    }
                });
                self.timeline.reveal_frame = true;
            }
            Cmd::SplitDrawing => {
                let held = |i: &usize| self.shot().layers[*i].locate(frame).is_some_and(|(_, off)| off > 0);
                let list: Vec<usize> = list.into_iter().filter(held).collect();
                if list.is_empty() {
                    return self.toast("Move the playhead into a hold to split it");
                }
                self.edit_shot("Split drawing", |s, _| {
                    list.into_iter().for_each(|i| _ = s.layer_mut(i).split_instance(frame));
                });
            }
            Cmd::DeleteDrawing | Cmd::RemoveDrawing if !chosen.is_empty() => {
                let close = cmd == Cmd::RemoveDrawing;
                self.edit_shot("Delete drawing", |s, c| {
                    for (i, r) in chosen {
                        let l = s.layer_mut(i);
                        let head = l.head(*r.start());
                        for d in r.rev() {
                            if close {
                                l.remove_instance(d)
                            } else {
                                l.erase_instance(d)
                            }
                        }
                        if close && i == lead {
                            c.frame = head.min(l.end().saturating_sub(1));
                        }
                    }
                });
            }
            Cmd::Longer | Cmd::Shorter if !chosen.is_empty() => {
                let keep = self.timeline.range.clone();
                self.edit_shot("Change exposure", |s, c| {
                    for (i, r) in chosen {
                        let l = s.layer_mut(i);
                        for d in r {
                            let len = l.instances[d].len;
                            l.set_exposure(d, if cmd == Cmd::Longer { len + 1 } else { len - (len > 1) as u32 });
                        }
                    }
                    // The playhead stays on the drawing.
                    let l = &s.layers[lead];
                    if let Some((i, _)) = l.locate(c.frame).filter(|_| keep.is_none()) {
                        c.frame = c.frame.min(l.head(i) + l.instances[i].len - 1);
                    }
                });
                self.timeline.range = keep;
            }
            _ => {}
        }
    }

    // ---- Clipboard ----------------------------------------------------------

    /// A picture from one layer as it lies on the current one.
    fn brought(&self, image: &Arc<Image>, from: usize) -> Arc<Image> {
        match self.between(from, self.cursor.layer) {
            Some(way) => Arc::new(transform(image, &way, self.project.sheet())),
            None => image.clone(),
        }
    }

    /// The selected area of all selected layers, as one picture.
    fn selected_pixels(&self) -> Option<Arc<Image>> {
        let parts: Vec<Arc<Image>> = match self.canvas.float.as_ref().filter(|f| f.touched) {
            Some(f) => f.previews().map(|(i, image)| self.brought(image, i)).collect(),
            None => {
                // A layer is one picture while painting.
                let all = self.selection.is_none() && self.painting;
                if self.selection.is_none() && !all {
                    return None;
                }
                let masks = self.masks(None);
                let shown = |i: usize| {
                    let l = &self.shot().layers[i];
                    let image = &l.instances[l.resolve(self.cursor.frame)?].image;
                    if all {
                        return Some(self.brought(image, i));
                    }
                    Some(self.brought(&Arc::new(masks.on(i)?.cut(image).0), i))
                };
                self.drawn().into_iter().filter_map(shown).collect()
            }
        };
        parts.into_iter().reduce(|below, above| Arc::new(paste(&below, &above)))
    }

    pub fn copy(&mut self, ctx: &egui::Context) {
        if let Some(f) = &mut self.canvas.float {
            f.settle();
        }
        let clip = self.selected_pixels().map(Clip::Pixels).or_else(|| {
            let heads = |i: usize| {
                let (l, r) = (&self.shot().layers[i], self.seen_on(i)?);
                let row = Row { name: l.name.clone(), after: 0, list: l.instances[r.clone()].to_vec() };
                Some((l.head(*r.start()), row))
            };
            let rows: Vec<(u32, Row)> = self.drawn().into_iter().filter_map(heads).collect();
            let first = rows.iter().map(|r| r.0).min()?;
            Some(Clip::Drawings(rows.into_iter().map(|(at, r)| Row { after: at - first, ..r }).collect()))
        });
        match clip {
            None => self.toast("Nothing to copy here"),
            Some(Clip::Pixels(i)) if i.is_blank() => self.toast("Nothing to copy here"),
            Some(c) => {
                let one = !self.several();
                let all = self.selection.is_none();
                self.toast(match &c {
                    Clip::Pixels(_) if all && one => "Copied the layer".to_owned(),
                    Clip::Pixels(_) if all => "Copied the selected layers as one picture".to_owned(),
                    Clip::Pixels(_) if one => "Copied selection".to_owned(),
                    Clip::Pixels(_) => "Copied the selection from all selected layers as one picture".to_owned(),
                    Clip::Drawings(rows) => {
                        let n: usize = rows.iter().map(|r| r.list.len()).sum();
                        let on = if rows.len() > 1 { format!(" on {} layers", rows.len()) } else { String::new() };
                        if n == 1 {
                            "Copied drawing".to_owned()
                        } else {
                            format!("Copied {n} drawings{on}")
                        }
                    }
                });
                self.clip = Some(c);
                // The system only sends a paste event if there is something
                // on its clipboard.
                ctx.copy_text("Anima drawing".into());
            }
        }
    }

    pub fn clear(&mut self, label: &str) {
        if self.canvas.touched() {
            self.drop_float(label);
            return;
        }
        let list = self.paintable();
        let masks = self.masks(None);
        let on: HashMap<u64, _> = list.iter().map(|i| (self.shot().layers[*i].id, masks.on(*i))).collect();
        self.edit_chosen(label, &list, App::seen_on, |l, r| {
            let mask = on.get(&l.id).and_then(|m| m.as_ref());
            for i in &mut l.instances[r] {
                i.image = Arc::new(mask.map_or_else(Image::new, |m| m.cut(&i.image).1));
            }
        });
    }

    /// Pastes what is on the clipboard. For a key it is here already. A menu
    /// has to ask for it, and it comes a moment later.
    pub fn ask_to_paste(&mut self, to: PasteTo, ctx: &egui::Context) {
        if ctx.input(|i| i.events.iter().any(is_paste)) {
            self.take_picture(ctx);
            return self.paste_to(to);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        self.pasting = Some((to, PATIENCE));
        ctx.request_repaint();
    }

    pub fn wait_for_clipboard(&mut self, ctx: &egui::Context) {
        let Some((to, left)) = self.pasting.take() else { return };
        if ctx.input(|i| i.events.iter().any(is_paste)) {
            self.take_picture(ctx);
            // It is not one for the key as well.
            ctx.input_mut(|i| i.events.retain(|e| !is_paste(e)));
        } else if left > 0 {
            self.pasting = Some((to, left - 1));
            return ctx.request_repaint();
        }
        self.paste_to(to);
    }

    /// A picture that another app has put on the clipboard.
    fn take_picture(&mut self, ctx: &egui::Context) {
        let picture = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::PasteImage(p) => Some(p.clone()),
                _ => None,
            })
        });
        if let Some(p) = picture {
            let px = p.pixels().iter().map(|c| c.to_array()).collect();
            let image =
                place_picture(p.resolution()[0], p.resolution()[1], px, self.project.canvas(), self.project.sheet());
            self.clip = Some(Clip::Pixels(Arc::new(image)));
        }
    }

    fn paste_to(&mut self, to: PasteTo) {
        match to {
            PasteTo::Reference => self.paste_reference(),
            PasteTo::Drawing { .. } if self.clip.is_none() => self.toast("There is nothing to paste"),
            PasteTo::Drawing { .. } if self.painting => self.paste_layer(),
            PasteTo::Drawing { over } => self.paste(over),
        }
    }

    /// While painting, what is pasted gets a layer of its own.
    fn paste_layer(&mut self) {
        let image = match self.clip.clone() {
            Some(Clip::Pixels(image)) => Some(image),
            Some(Clip::Drawings(rows)) => {
                let first = rows.iter().filter_map(|r| Some(r.list.first()?.image.clone()));
                first.reduce(|below, above| Arc::new(paste(&below, &above)))
            }
            None => None,
        };
        let Some(image) = image.filter(|i| !i.is_blank()) else { return self.toast("There is nothing to paste") };
        self.commit_float();
        self.selection = None;
        self.keep_in_view(|app| {
            app.edit_shot("Paste", |s, c| {
                let mut l = Layer::new(s.free_layer_name());
                l.hold_throughout(s.len());
                l.instances[0].image = image;
                c.layer = s.insert_above(c.layer, l);
            })
        });
        self.timeline.reveal_layer = true;
        self.tool = Tool::Transform;
    }

    fn paste(&mut self, over: bool) {
        match self.clip.clone() {
            Some(Clip::Pixels(image)) => match self.target() {
                Ok(t) => self.start_float(t, image),
                Err(e) => self.toast(e),
            },
            Some(Clip::Drawings(rows)) => self.paste_rows(rows, over),
            None => {}
        }
    }

    fn paste_rows(&mut self, rows: Vec<Row>, over: bool) {
        let frame = self.cursor.frame;
        let picked = self.drawn();
        if rows.len() > 1 && picked.len() != rows.len() {
            // There are no layers they obviously belong to.
            let n = rows.len();
            let new = self.edit_shot("Paste drawings", |s, c| {
                let mut ids = Vec::new();
                for r in rows {
                    let mut l = Layer::with_instances(r.name, frame + r.after, copies(&r.list));
                    let taken = |n: &str| s.layers.iter().any(|l| l.name == n);
                    if taken(&l.name) {
                        l.name = anima_core::timing::next_name(&l.name, taken);
                    }
                    ids.push(l.id);
                    c.layer = s.insert_above(c.layer, l);
                }
                ids
            });
            self.select_new(&new);
            return self.toast(format!("Pasted on {n} new layers"));
        }
        let to = if rows.len() > 1 { picked } else { vec![self.cursor.layer] };
        if let Some(i) = to.iter().find(|i| self.shot().layers[**i].locked) {
            let text = format!("“{}” is locked", self.shot().layers[*i].name);
            return self.toast(text);
        }
        if rows.len() == 1 && !self.unlocked() {
            return;
        }
        let current = self.cursor.layer;
        // With a fixed timing, the pictures go into the drawings there are.
        let fixed = |app: &App, i: usize| app.shot().layers[i].timing != Timing::Free;
        let mut note = None;
        for (i, r) in to.iter().zip(&rows).filter(|(i, _)| fixed(self, **i)) {
            let l = &self.shot().layers[*i];
            match l.locate(frame + r.after) {
                None => return self.toast(self.timing_note(*i).unwrap_or_default()),
                Some((d, _)) if l.instances.len() - d < r.list.len() => {
                    let n = l.instances.len() - d;
                    note = Some(format!(
                        "There was room for {n} of the drawings only: the timing of “{}” is locked",
                        l.name
                    ));
                }
                _ => {}
            }
        }
        self.edit_shot("Paste drawings", |s, c| {
            for (i, r) in to.into_iter().zip(rows) {
                let l = s.layer_mut(i);
                let at = frame + r.after;
                let mut go = |f: u32| c.frame = if i == current { f } else { c.frame };
                if l.timing != Timing::Free {
                    let d = l.locate(at).map_or(0, |(d, _)| d);
                    l.fill_in(d, &r.list);
                    continue;
                }
                match l.locate(at) {
                    Some((d, _)) if !over => {
                        l.instances.splice(d + 1..d + 1, copies(&r.list));
                        go(l.head(d + 1));
                    }
                    None if at < l.start && !over => {
                        // Up to the first drawing, in place of a new one.
                        l.new_drawing(at);
                        l.instances.splice(0..1, copies(&r.list));
                    }
                    // At the end there is nothing to move along.
                    _ => _ = l.overwrite(at, copies(&r.list)),
                }
            }
        });
        note.into_iter().for_each(|n| self.toast(n));
        self.timeline.reveal_frame = true;
    }
}

fn copies(list: &[Instance]) -> Vec<Instance> {
    list.iter().map(Instance::copy).collect()
}

fn is_paste(e: &egui::Event) -> bool {
    matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_drawing_begins_where_it_is_asked_for() {
        let lens = |l: &Layer| (l.start, l.instances.iter().map(|i| i.len).collect::<Vec<_>>());
        let layer = || Layer::with_instances("l", 1, [2, 4].map(Instance::blank).to_vec());
        let with = |frame: u32| {
            let mut l = layer();
            new_at(&mut l, frame, 2);
            assert_eq!(l.locate(frame).map(|(_, off)| off), Some(0), "{frame}");
            lens(&l)
        };
        // On a head the rest makes room, and a hold is cut.
        assert_eq!(with(3), (1, vec![2, 2, 4]));
        assert_eq!(with(4), (1, vec![2, 1, 3]));
        assert_eq!(with(7), (1, vec![2, 4, 2]));
        assert_eq!(with(9), (1, vec![2, 6, 2]));
        assert_eq!(with(0), (0, vec![2, 2, 4]));
    }
}

//! Working on several layers at once: which ones are selected, which of their
//! drawings, and what the commands about layers do to them.

use crate::app::App;
use crate::commands::Cmd;
use anima_core::{Layer, Shot, Timing};
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};

/// Layers that are selected along with the current one.
#[derive(Default)]
pub struct Picked {
    /// The layer that was the current one then. With another one they do not
    /// count any more.
    with: u64,
    layers: Vec<u64>,
    /// Their selected drawings, for as long as some of the current layer are
    /// selected.
    ranges: HashMap<u64, RangeInclusive<usize>>,
}

impl Picked {
    /// Forgets everything unless this is still the current layer.
    pub fn keep_with(&mut self, current: u64) {
        if self.with != current {
            *self = Picked::default();
        }
    }
}

/// The drawings that are seen at some point of `frames`.
fn within(l: &Layer, frames: &Range<u32>) -> Option<RangeInclusive<usize>> {
    let mut head = l.start;
    let mut seen = l.instances.iter().enumerate().filter_map(|(i, d)| {
        let from = head;
        head += d.len;
        (from < frames.end && head > frames.start).then_some(i)
    });
    let first = seen.next()?;
    Some(first..=seen.last().unwrap_or(first))
}

impl App {
    /// The selected layers from bottom to top. The current one is always there.
    pub fn picked(&self) -> Vec<usize> {
        let (shot, now, p) = (self.shot(), self.cursor.layer, &self.timeline.picked);
        let mut out = vec![now];
        if p.with == self.layer().id {
            out.extend(p.layers.iter().filter_map(|id| shot.find(*id)).filter(|i| *i != now));
            out.sort_unstable();
        }
        out
    }

    pub fn is_picked(&self, idx: usize) -> bool {
        self.picked().contains(&idx)
    }

    pub fn several(&self) -> bool {
        self.picked().len() > 1
    }

    /// The layers with drawings that commands work on. Folders only stand for
    /// what is in them if more than one thing is selected.
    pub fn drawn(&self) -> Vec<usize> {
        match self.picked() {
            p if p.len() > 1 => self.shot().leaves(&p),
            _ if self.layer().folder => Vec::new(),
            p => p,
        }
    }

    /// Drawings of a selected layer that commands about timing work on: the
    /// selected ones or the one under the playhead.
    pub fn chosen_on(&self, idx: usize) -> Option<RangeInclusive<usize>> {
        let l = &self.shot().layers[idx];
        match &self.timeline.range {
            None => l.locate(self.cursor.frame).map(|(i, _)| i..=i),
            Some(r) if idx == self.cursor.layer => Some(r.clone()),
            Some(_) => {
                let r = self.timeline.picked.ranges.get(&l.id)?;
                let last = l.instances.len() - 1;
                (*r.start() <= last).then(|| *r.start()..=(*r.end()).min(last))
            }
        }
    }

    /// The same for commands about pictures, which also reach the drawing that
    /// is held or repeated here.
    pub fn seen_on(&self, idx: usize) -> Option<RangeInclusive<usize>> {
        let held = || self.shot().layers[idx].resolve(self.cursor.frame).filter(|_| self.timeline.range.is_none());
        self.chosen_on(idx).or_else(|| held().map(|i| i..=i))
    }

    /// The selected drawings, or all of the layer.
    pub fn chosen_or_all_on(&self, idx: usize) -> Option<RangeInclusive<usize>> {
        match self.timeline.range {
            Some(_) => self.chosen_on(idx),
            None => Some(0..=self.shot().layers[idx].instances.len() - 1),
        }
    }

    /// Selects drawings of the current layer and, on the other selected layers,
    /// what is seen at the same time.
    pub fn select_drawings(&mut self, range: RangeInclusive<usize>) {
        let l = self.layer();
        let frames = l.head(*range.start())..l.head(*range.end()) + l.instances[*range.end()].len;
        self.select_time(frames);
        self.timeline.range = Some(range);
    }

    /// Selects all drawings of the selected layers that are seen in `frames`.
    pub fn select_time(&mut self, frames: Range<u32>) {
        let (project, shot) = (self.project.clone(), self.cursor.shot);
        let layers = &project.shots[shot].layers;
        self.timeline.range = within(&layers[self.cursor.layer], &frames).filter(|_| !self.layer().folder);
        let ranges = self.drawn().into_iter().filter_map(|i| Some((layers[i].id, within(&layers[i], &frames)?)));
        self.timeline.picked.ranges = ranges.collect();
    }

    /// Selects layers. The current one has to be among them.
    pub fn select_layers(&mut self, list: &[usize]) {
        self.commit_float();
        let ids = list.iter().map(|i| self.shot().layers[*i].id).collect();
        let range = self.timeline.range.take();
        self.timeline.picked = Picked { with: self.layer().id, layers: ids, ranges: HashMap::new() };
        if let Some(r) = range {
            self.select_drawings(r);
        }
    }

    /// Goes to a layer and selects nothing else.
    pub fn only_layer(&mut self, idx: usize) {
        if self.several() {
            self.commit_float();
        }
        self.timeline.picked = Picked::default();
        self.go_to_layer(idx);
    }

    /// Goes to a layer. If it is one of those selected they all stay selected.
    pub fn make_current(&mut self, idx: usize) {
        let list = self.picked();
        if idx == self.cursor.layer {
            return;
        }
        if !list.contains(&idx) {
            return self.go_to_layer(idx);
        }
        self.commit_float();
        let old = self.layer().id;
        let own = self.timeline.range.take();
        let ranges = &mut self.timeline.picked.ranges;
        if own.is_none() {
            ranges.clear();
        }
        ranges.extend(own.map(|r| (old, r)));
        self.cursor.layer = idx;
        let new = self.layer().id;
        self.timeline.range = self.timeline.picked.ranges.remove(&new);
        self.timeline.picked.with = new;
        self.timeline.picked.layers.push(old);
        self.timeline.reveal_layer = true;
    }

    /// Adds a layer to the selection or takes it out.
    pub fn toggle_layer(&mut self, idx: usize) {
        let mut list = self.picked();
        match list.iter().position(|i| *i == idx) {
            None => list.push(idx),
            Some(_) if list.len() == 1 => return,
            Some(at) => {
                list.remove(at);
                if idx == self.cursor.layer {
                    let next = list.iter().copied().min_by_key(|i| i.abs_diff(idx));
                    self.make_current(next.expect("there are others"));
                }
            }
        }
        self.select_layers(&list);
    }

    /// Selects everything from the current layer to this one.
    pub fn pick_up_to(&mut self, idx: usize) {
        let rows = self.timeline_rows();
        let row = |i: usize| rows.iter().position(|r| *r == i);
        if let (Some(a), Some(b)) = (row(self.cursor.layer), row(idx)) {
            self.select_layers(&rows[a.min(b)..=a.max(b)]);
        }
    }

    /// Makes the selection one layer larger, or smaller if it goes back.
    fn extend_layers(&mut self, up: bool) {
        let rows = self.timeline_rows();
        let Some(at) = rows.iter().position(|r| *r == self.cursor.layer) else { return };
        let to = if up { at.checked_sub(1) } else { Some(at + 1) };
        let Some(next) = to.and_then(|t| rows.get(t)).copied() else { return };
        let mut list = self.picked();
        if list.contains(&next) {
            list.retain(|i| *i != self.cursor.layer);
        } else {
            list.push(next);
            self.select_layers(&list);
        }
        self.make_current(next);
        self.select_layers(&list);
    }

    /// The selected layers whose drawings may be changed. Tells why if there
    /// are none or if some are left out.
    pub fn paintable(&mut self) -> Vec<usize> {
        if !self.several() {
            return if self.unlocked() { vec![self.cursor.layer] } else { Vec::new() };
        }
        self.sort_out(|app, i| app.shot().layers[i].locked.then(|| app.locked_note(i)))
    }

    /// The same for changes of the timing.
    pub fn timeable(&mut self) -> Vec<usize> {
        if !self.several() {
            return if self.timing_free() { vec![self.cursor.layer] } else { Vec::new() };
        }
        let all = self.drawn();
        let free = |s: &Shot, i: usize| !s.layers[i].locked && s.layers[i].timing == Timing::Free;
        self.sort_out(|app, i| {
            let (s, l) = (app.shot(), &app.shot().layers[i]);
            // What it follows is changed as well: it goes along by itself.
            let along = !l.locked && s.timing_source(i).is_some_and(|of| all.contains(&of) && free(s, of));
            match app.timing_note(i) {
                _ if along => Some(String::new()),
                _ if l.locked => Some(app.locked_note(i)),
                note => note,
            }
        })
    }

    fn sort_out(&mut self, why_not: impl Fn(&App, usize) -> Option<String>) -> Vec<usize> {
        let mut note = String::new();
        let mut out = self.drawn();
        out.retain(|i| match why_not(self, *i) {
            Some(why) => {
                if note.is_empty() {
                    note = why;
                }
                false
            }
            None => true,
        });
        if !note.is_empty() {
            self.toast(note);
        }
        out
    }

    fn locked_note(&self, idx: usize) -> String {
        format!("“{}” is locked", self.shot().layers[idx].name)
    }

    /// Changes the selected layers, folders and all, in one step.
    pub fn edit_picked(&mut self, label: &str, f: impl Fn(&mut Layer)) {
        let list = self.picked();
        self.edit_shot(label, |s, _| list.iter().for_each(|i| f(s.layer_mut(*i))));
    }

    /// What a click on a switch of layer `idx` changes: all selected layers if
    /// it is one of them.
    pub fn along_with(&self, idx: usize) -> Vec<usize> {
        let list = self.picked();
        if list.contains(&idx) {
            list
        } else {
            vec![idx]
        }
    }

    /// Selects layers that were just made, with the last one as the current.
    pub fn select_new(&mut self, ids: &[u64]) {
        let list: Vec<usize> = ids.iter().filter_map(|id| self.shot().find(*id)).collect();
        if let Some(last) = list.last() {
            self.only_layer(*last);
            self.select_layers(&list);
            self.timeline.reveal_layer = true;
        }
    }

    /// Runs one of the commands about layers.
    pub fn layer_command(&mut self, cmd: Cmd) {
        let (layer, frame) = (self.cursor.layer, self.cursor.frame);
        let list = self.picked();
        let several = list.len() > 1;
        match cmd {
            Cmd::AddLayerUp | Cmd::AddLayerDown => self.extend_layers(cmd == Cmd::AddLayerUp),
            Cmd::SelectLayers => self.select_layers(&self.timeline_rows()),
            Cmd::Preset(id) => self.new_from_preset(id),
            Cmd::NewLayer if self.painting => {
                self.edit_shot("New layer", |s, c| {
                    let mut l = Layer::new(s.free_layer_name());
                    l.hold_throughout(s.len());
                    c.layer = s.insert_above(c.layer, l);
                });
                self.timeline.reveal_layer = true;
            }
            Cmd::NewLayer if self.prefs.layers.usual.is_some_and(|id| self.prefs.layers.get(id).is_some()) => {
                self.new_from_preset(self.prefs.layers.usual.expect("just checked"));
            }
            Cmd::NewLayer => {
                self.edit_shot("New layer", |s, c| c.layer = s.insert_above(c.layer, Layer::new(s.free_layer_name())));
                self.timeline.reveal_layer = true;
            }
            Cmd::NewColorLayer => {
                let lines: Vec<u64> = list.iter().map(|i| self.shot().layers[*i].id).collect();
                self.edit_shot("New colour layer", |s, c| {
                    let name = format!("{} colour", s.layers[c.layer].name);
                    let own = s.layers[c.layer].id;
                    // Below all of the lines.
                    let low = *s.roots(&list).first().expect("the current one");
                    c.layer = s.insert_coloring(low, name);
                    if let Some(c) = &mut s.layer_mut(c.layer).coloring {
                        c.lines = std::iter::once(own).chain(lines.into_iter().filter(|l| *l != own)).collect();
                    }
                });
                self.timeline.reveal_layer = true;
                self.toast("Paint rough marks: each area between the lines takes the colour of its mark");
            }
            Cmd::NewFolder => {
                self.edit_shot("New folder", |s, c| c.layer = s.insert_above(c.layer, Layer::folder("Folder")));
                self.timeline.reveal_layer = true;
            }
            Cmd::GroupLayer => self.edit_shot("Group", |s, c| c.layer = s.group_layers(&list, "Folder")),
            Cmd::DuplicateLayer if self.painting && self.selection.is_some() => {
                // Only what is selected, as in Photoshop.
                self.timing_command(Cmd::CopyToLayer);
                self.selection = None;
            }
            Cmd::DuplicateLayer => {
                let new = self.edit_shot("Duplicate layer", |s, _| {
                    let new = s.duplicate_layers(&list);
                    new.iter().map(|i| s.layers[*i].id).collect::<Vec<_>>()
                });
                self.select_new(&new);
            }
            Cmd::DeleteLayer => self.edit_shot("Delete layer", |s, c| {
                let low = s.roots(&list)[0];
                let below = s.span(low).start.saturating_sub(1);
                s.remove_layers(&list);
                c.layer = below;
            }),
            Cmd::SplitLayer => {
                let cut = |l: &Layer| frame > l.start && frame < l.end();
                let mut ids: Vec<u64> = Vec::new();
                for i in self.timeable() {
                    ids.extend(Some(&self.shot().layers[i]).filter(|l| cut(l)).map(|l| l.id));
                }
                if !ids.is_empty() {
                    let new = self.edit_shot("Split layer", |s, c| {
                        let mut new = Vec::new();
                        for id in ids {
                            let half = s.find(id).and_then(|i| s.split_layer(i, c.frame));
                            new.extend(half.map(|i| s.layers[i].id));
                        }
                        new
                    });
                    self.select_new(&new);
                } else if several || self.layer().timing == Timing::Free && !self.layer().locked {
                    self.toast("Move the playhead inside the layer to split it");
                }
            }
            Cmd::MergeDown => {
                let folder = self.layer().folder;
                let canvas = self.project.stage(self.shot());
                let label = match () {
                    _ if several => "Merge layers",
                    _ if folder => "Flatten folder",
                    _ => "Merge down",
                };
                let ok = self.edit_shot(label, |s, c| {
                    let to = if several {
                        s.merge_layers(&list, canvas)
                    } else if folder {
                        let start = s.span(c.layer).start;
                        s.flatten_folder(c.layer, canvas).then_some(start)
                    } else {
                        s.merge_down(c.layer, canvas).then(|| c.layer - 1)
                    };
                    c.layer = to.unwrap_or(c.layer);
                    to.is_some()
                });
                if !ok {
                    self.history.discard_last();
                    self.toast("There is no matching layer directly below to merge with");
                }
            }
            Cmd::ClipLayer => {
                let on = !self.layer().clip;
                self.edit_picked("Clip layer", |l| l.clip = on);
            }
            Cmd::ToggleLayer => {
                let on = !self.layer().visible;
                self.edit_picked("Show / hide layer", |l| l.visible = on);
            }
            Cmd::RenameLayer => self.rename_layer(layer),
            Cmd::SoloLayer => self.edit_shot("Show only this layer", |s, _| show_only(s, &list)),
            Cmd::ShowAllLayers => self.edit_shot("Show all layers", |s, _| {
                (0..s.layers.len()).for_each(|i| s.layer_mut(i).visible = true);
            }),
            Cmd::LayerLight => {
                let on = !self.layer().light_table;
                list.iter().for_each(|i| self.tweak_layer(*i, |l| l.light_table = on));
            }
            Cmd::MoveLayerUp | Cmd::MoveLayerDown => {
                let id = self.layer().id;
                let up = cmd == Cmd::MoveLayerUp;
                let moved = self.edit_shot("Move layer", |s, c| {
                    let moved = s.step_layers(&list, up);
                    c.layer = s.find(id).unwrap_or(c.layer);
                    moved
                });
                if !moved {
                    self.history.discard_last();
                }
                self.timeline.reveal_layer = true;
            }
            Cmd::PickLayer => match self.layer_under_pointer() {
                Some(l) => {
                    self.only_layer(l);
                    self.timeline.reveal_layer = true;
                    let text = format!("Layer “{}”", self.layer().name);
                    self.toast(text);
                }
                None => self.toast("Point at a drawing to go to its layer"),
            },
            Cmd::LayerUp | Cmd::LayerDown => {
                let rows = self.timeline_rows();
                if let Some(at) = rows.iter().position(|r| *r == layer) {
                    let to = if cmd == Cmd::LayerUp { at.checked_sub(1) } else { Some(at + 1) };
                    if let Some(l) = to.and_then(|t| rows.get(t)) {
                        self.only_layer(*l);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Hides all layers but these, or shows them again if they are hidden already.
pub fn show_only(s: &mut Shot, list: &[usize]) {
    let mut keep: Vec<usize> = s.roots(list).into_iter().flat_map(|i| s.span(i)).collect();
    for i in list {
        let mut at = *i;
        while let Some(p) = s.parent(at) {
            keep.push(p);
            at = p;
        }
    }
    let others: Vec<usize> = (0..s.layers.len()).filter(|i| !keep.contains(i)).collect();
    let hide = others.iter().any(|i| s.layers[*i].visible);
    others.iter().for_each(|i| s.layer_mut(*i).visible = !hide);
    keep.iter().for_each(|i| s.layer_mut(*i).visible = true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::Instance;

    #[test]
    fn drawings_seen_in_a_stretch_of_time() {
        // Frames 2, 3 to 5 and 6.
        let l = Layer::with_instances("l", 2, [1, 3, 1].map(Instance::blank).to_vec());
        assert_eq!(within(&l, &(0..2)), None);
        assert_eq!(within(&l, &(0..3)), Some(0..=0));
        assert_eq!(within(&l, &(4..5)), Some(1..=1));
        assert_eq!(within(&l, &(5..20)), Some(1..=2));
        assert_eq!(within(&l, &(7..20)), None);
    }

    #[test]
    fn showing_only_some_layers() {
        let mut s = Shot::new("s");
        for i in 0..3 {
            s.insert_above(i, Layer::new("l"));
        }
        s.group(3, "f");
        let seen = |s: &Shot| s.layers.iter().map(|l| l.visible).collect::<Vec<_>>();
        show_only(&mut s, &[0, 3]);
        assert_eq!(seen(&s), [true, false, false, true, true]);
        show_only(&mut s, &[0, 3]);
        assert_eq!(seen(&s), [true; 5]);
    }
}

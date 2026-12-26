//! Things done to several layers of a shot at once. Layers are named by their
//! places, in any order; a folder stands for everything inside it.

use crate::doc::{duplicate_layers, Layer, Shot};
use crate::geom::IRect;
use std::ops::Range;
use std::sync::Arc;

impl Shot {
    /// The layers of `list` from bottom to top, without those that are inside a
    /// folder of the list.
    pub fn roots(&self, list: &[usize]) -> Vec<usize> {
        let inside = |i: usize| {
            let mut at = i;
            while let Some(p) = self.parent(at) {
                if list.contains(&p) {
                    return true;
                }
                at = p;
            }
            false
        };
        let mut out: Vec<usize> = list.iter().copied().filter(|i| !inside(*i)).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// All layers with drawings in `list` and in the folders there.
    pub fn leaves(&self, list: &[usize]) -> Vec<usize> {
        let roots = self.roots(list);
        roots.into_iter().flat_map(|i| self.span(i)).filter(|i| !self.layers[*i].folder).collect()
    }

    /// Neighbours in the same folder, together with all that is inside them.
    fn runs(&self, list: &[usize]) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for i in self.roots(list) {
            let span = self.span(i);
            match out.last_mut() {
                Some(r) if r.end == span.start && self.layers[r.end - 1].depth == self.layers[i].depth => {
                    r.end = span.end
                }
                _ => out.push(span),
            }
        }
        out
    }

    fn places(&self, ids: &[u64]) -> Vec<usize> {
        ids.iter().filter_map(|id| self.find(*id)).collect()
    }
    fn ids(&self, list: &[usize]) -> Vec<u64> {
        list.iter().map(|i| self.layers[*i].id).collect()
    }

    /// Copies layers right above themselves; neighbours stay together. Copies
    /// that belong to each other, such as lines and their colours, know about
    /// it. Returns where they are.
    pub fn duplicate_layers(&mut self, list: &[usize]) -> Vec<usize> {
        let runs = self.runs(list);
        let old: Vec<Arc<Layer>> = runs.iter().flat_map(|r| self.layers[r.clone()].iter().cloned()).collect();
        let tops = self.ids(&self.roots(list));
        let mut copies = duplicate_layers(&old);
        let mut new = Vec::new();
        for (o, c) in old.iter().zip(&mut copies).filter(|(o, _)| tops.contains(&o.id)) {
            c.name = format!("{} copy", o.name);
            new.push(c.id);
        }
        let mut copies = copies.into_iter().map(Arc::new);
        let mut added = 0;
        for r in runs {
            let at = r.end + added;
            self.layers.splice(at..at, copies.by_ref().take(r.len()).collect::<Vec<_>>());
            added += r.len();
        }
        self.places(&new)
    }

    pub fn remove_layers(&mut self, list: &[usize]) {
        let mut layers = self.layers.clone();
        for r in self.runs(list).into_iter().rev() {
            layers.drain(r);
        }
        self.set_layers(layers);
    }

    /// Moves layers into the gap below layer `gap`, where they end up next to
    /// each other. Returns their new places.
    pub fn move_layers(&mut self, list: &[usize], gap: usize, depth: u8) -> Vec<usize> {
        let roots = self.roots(list);
        let ids = self.ids(&roots);
        let mut at = gap;
        let mut blocks: Vec<Vec<Arc<Layer>>> = Vec::new();
        for i in roots.iter().rev() {
            let span = self.span(*i);
            at -= gap.clamp(span.start, span.end) - span.start;
            blocks.push(self.layers.drain(span).collect());
        }
        let (min, max) = self.gap_depths(at);
        let depth = depth.clamp(min, max);
        for b in &mut blocks {
            let old = b.last().expect("has the layer itself").depth;
            if old != depth {
                b.iter_mut().map(Arc::make_mut).for_each(|l| l.depth = l.depth - old + depth);
            }
        }
        self.layers.splice(at..at, blocks.into_iter().rev().flatten());
        self.fix_depths();
        self.places(&ids)
    }

    /// Where a run of layers goes when it is moved by one place: (gap, depth).
    fn step(&self, run: &Range<usize>, up: bool) -> Option<(usize, u8)> {
        let depth = self.layers[run.end - 1].depth;
        if up {
            let next = self.layers[run.end..].iter().position(|l| l.depth <= depth)? + run.end;
            // The next one is either beside it or the folder it is in.
            Some((next + 1, self.layers[next].depth.min(depth)))
        } else {
            let below = run.start.checked_sub(1)?;
            match self.layers[below].depth {
                d if d >= depth => Some((self.span(below).start, depth)),
                d => Some((run.start, d)),
            }
        }
    }

    /// Moves layers up or down by one place. False if none of them can go any
    /// further.
    pub fn step_layers(&mut self, list: &[usize], up: bool) -> bool {
        let mut runs: Vec<Vec<u64>> =
            self.runs(list).into_iter().map(|r| self.ids(&self.roots(&r.collect::<Vec<_>>()))).collect();
        if up {
            runs.reverse();
        }
        let mut moved = false;
        for ids in runs {
            let list = self.places(&ids);
            let run = self.span(list[0]).start..list[list.len() - 1] + 1;
            if let Some((gap, depth)) = self.step(&run, up) {
                self.move_layers(&list, gap, depth);
                moved = true;
            }
        }
        moved
    }

    /// Puts layers into a new folder, where the topmost one is. Returns the
    /// place of the folder.
    pub fn group_layers(&mut self, list: &[usize], name: impl Into<String>) -> usize {
        let top = *self.roots(list).last().expect("at least one layer");
        let mut folder = Layer::folder(name);
        folder.depth = self.layers[top].depth;
        let inside = self.move_layers(list, top + 1, folder.depth);
        let (first, last) = (self.span(inside[0]).start, inside[inside.len() - 1]);
        self.layers[first..=last].iter_mut().for_each(|l| Arc::make_mut(l).depth += 1);
        self.layers.insert(last + 1, Arc::new(folder));
        last + 1
    }

    /// Makes one layer of several, where the topmost one is. It keeps the name
    /// of the lowest. None if there is only one.
    pub fn merge_layers(&mut self, list: &[usize], canvas: IRect) -> Option<usize> {
        let roots = self.roots(list);
        if roots.len() < 2 {
            return None;
        }
        let low = self.layers[roots[0]].clone();
        let gone = self.ids(&self.leaves(list));
        let clip = roots.iter().all(|i| self.layers[*i].clip);
        roots.iter().for_each(|i| self.layer_mut(*i).visible = true);
        let folder = self.group_layers(list, low.name.clone());
        let at = self.span(folder).start;
        self.flatten_folder(folder, canvas);
        let l = self.layer_mut(at);
        (l.id, l.tag, l.group, l.clip) = (low.id, low.tag, low.group, clip);
        self.replace_lines(&gone, low.id);
        Some(at)
    }

    /// Layers that coloured in lines which are part of another layer now go on
    /// with that one.
    pub(crate) fn replace_lines(&mut self, gone: &[u64], new: u64) {
        for l in &mut self.layers {
            if l.coloring.as_ref().is_some_and(|c| c.lines.iter().any(|i| gone.contains(i))) {
                let lines = &mut Arc::make_mut(l).coloring.as_mut().expect("just seen").lines;
                lines.retain(|i| !gone.contains(i) && *i != new);
                lines.push(new);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Coloring;
    use crate::doc::{Behavior, Instance};
    use crate::image::Image;
    use crate::Timing;

    /// Layers from bottom to top as "name" or "name/" for a folder, with one
    /// space for each folder they are in.
    fn shot(list: &[&str]) -> Shot {
        let mut s = Shot::new("s");
        s.layers = list
            .iter()
            .map(|t| {
                let name = t.trim_start();
                let mut l = match name.strip_suffix('/') {
                    Some(n) => Layer::folder(n),
                    None => Layer::new(name),
                };
                l.depth = (t.len() - name.len()) as u8;
                Arc::new(l)
            })
            .collect();
        s
    }

    fn list(s: &Shot) -> Vec<String> {
        let name =
            |l: &Arc<Layer>| format!("{}{}{}", " ".repeat(l.depth as usize), l.name, if l.folder { "/" } else { "" });
        s.layers.iter().map(name).collect()
    }

    fn at(s: &Shot, names: &[&str]) -> Vec<usize> {
        names.iter().map(|n| s.layers.iter().position(|l| l.name == *n).unwrap()).collect()
    }

    fn names(s: &Shot, places: &[usize]) -> Vec<String> {
        places.iter().map(|i| s.layers[*i].name.clone()).collect()
    }

    fn dot(x: i32, c: [u8; 4]) -> Arc<Image> {
        Arc::new(Image::from_pixels(IRect::new(x, 0, x + 1, 1), &[c]))
    }

    #[test]
    fn folders_stand_for_what_is_in_them() {
        let s = shot(&["a", " b", " c", "f/", "d"]);
        assert_eq!(s.roots(&[4, 2, 3]), [3, 4]);
        assert_eq!(s.roots(&[2, 0]), [0, 2]);
        assert_eq!(s.leaves(&[3, 4]), [1, 2, 4]);
    }

    #[test]
    fn copies_of_neighbours_stay_together() {
        let mut s = shot(&["a", "b", "c", " d", "f/"]);
        let (a, b) = (s.layers[0].id, s.layers[1].id);
        s.layer_mut(1).timing = Timing::Follows(a);
        s.layer_mut(4).open = false;
        let new = s.duplicate_layers(&[1, 0, 4]);
        assert_eq!(list(&s), ["a", "b", "a copy", "b copy", "c", " d", "f/", " d", "f copy/"]);
        assert_eq!(names(&s, &new), ["a copy", "b copy", "f copy"]);
        // The copy goes by the copy.
        assert_eq!(s.layers[3].timing, Timing::Follows(s.layers[2].id));
        assert_eq!((s.layers[0].id, s.layers[1].id), (a, b));
    }

    #[test]
    fn removing_several() {
        let mut s = shot(&["a", " b", " c", "f/", "d"]);
        s.remove_layers(&[0, 1, 4]);
        assert_eq!(list(&s), [" c", "f/"]);
        s.remove_layers(&[0, 1]);
        assert_eq!(list(&s), ["Layer 1"]);
    }

    #[test]
    fn moving_several_puts_them_side_by_side() {
        let mut s = shot(&["a", " b", " c", "f/", "d", "e"]);
        let list_of = at(&s, &["a", "d"]);
        let new = s.move_layers(&list_of, 2, 1);
        assert_eq!(list(&s), [" b", " a", " d", " c", "f/", "e"]);
        assert_eq!(names(&s, &new), ["a", "d"]);
        // A folder with its contents, and into the space it takes up itself.
        let list_of = at(&s, &["f", "e"]);
        s.move_layers(&list_of, 0, 0);
        assert_eq!(list(&s), [" b", " a", " d", " c", "f/", "e"]);
        let list_of = at(&s, &["b", "c"]);
        s.move_layers(&list_of, 6, 0);
        assert_eq!(list(&s), [" a", " d", "f/", "e", "b", "c"]);
    }

    #[test]
    fn stepping_keeps_the_order() {
        let mut s = shot(&["a", "b", "c", "d"]);
        assert!(s.step_layers(&[0, 1], true));
        assert_eq!(list(&s), ["c", "a", "b", "d"]);
        assert!(s.step_layers(&[1, 2], true));
        assert!(!s.step_layers(&[2, 3], true));
        assert_eq!(list(&s), ["c", "d", "a", "b"]);
        // Apart from each other they each go their own way.
        assert!(s.step_layers(&[1, 3], false));
        assert_eq!(list(&s), ["d", "c", "b", "a"]);
        // Past a folder in one go, and out of one.
        let mut s = shot(&["a", " b", " c", " d", "f/"]);
        assert!(s.step_layers(&[0], true));
        assert_eq!(list(&s), [" b", " c", " d", "f/", "a"]);
        assert!(s.step_layers(&[1, 2], true));
        assert_eq!(list(&s), [" b", "f/", "c", "d", "a"]);
    }

    #[test]
    fn stepping_through_folders() {
        let s = shot(&["a", " b", " c", "f/", "d"]);
        let step = |i: usize, up: bool| {
            let mut s = s.clone();
            s.step_layers(&[i], up);
            list(&s)
        };
        assert_eq!(step(1, true), ["a", " c", " b", "f/", "d"]);
        assert_eq!(step(2, true), ["a", " b", "f/", "c", "d"], "out of the folder");
        assert_eq!(step(1, false), ["a", "b", " c", "f/", "d"], "out of the folder");
        assert_eq!(step(3, true), ["a", "d", " b", " c", "f/"]);
        assert_eq!(step(4, false), ["a", "d", " b", " c", "f/"], "past the whole folder");
        assert_eq!(step(4, true), list(&s));
        assert_eq!(step(0, false), list(&s));
    }

    #[test]
    fn grouping_layers_from_different_folders() {
        let mut s = shot(&["a", " b", " c", "f/", "d"]);
        let list_of = at(&s, &["a", "c"]);
        let f = s.group_layers(&list_of, "new");
        assert_eq!(list(&s), [" b", "  a", "  c", " new/", "f/", "d"]);
        assert_eq!(f, 3);
    }

    #[test]
    fn merging_several_looks_the_same() {
        let mut s = shot(&["a", "x", "b", "colour"]);
        let i = |image, len| Instance::new(image, len);
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        s.layer_mut(0).instances = vec![i(dot(0, red), 2), i(dot(1, red), 2)];
        s.layer_mut(2).instances = vec![i(dot(2, blue), 3), i(dot(3, blue), 1)];
        (s.layer_mut(0).post, s.layer_mut(2).post) = (Behavior::Hold, Behavior::Hold);
        let (a, b) = (s.layers[0].id, s.layers[2].id);
        s.layer_mut(3).coloring = Some(Coloring::new(vec![b]));
        let new = s.merge_layers(&[0, 2], IRect::from_size(8, 8)).unwrap();
        assert_eq!(list(&s), ["x", "a", "colour"]);
        let l = &s.layers[new];
        assert_eq!((l.id, l.post), (a, Behavior::Hold));
        assert_eq!(l.instances.iter().map(|i| i.len).collect::<Vec<_>>(), [2, 1, 1]);
        let seen = |f: usize| (0..4).filter(|x| l.instances[f].image.get(*x, 0)[3] > 0).collect::<Vec<_>>();
        assert_eq!([seen(0), seen(1), seen(2)], [vec![0, 2], vec![1, 2], vec![1, 3]]);
        // What coloured the lines of one of them has them still.
        assert_eq!(s.layers[2].coloring.as_ref().unwrap().lines, [a]);
        assert!(s.merge_layers(&[1], IRect::from_size(8, 8)).is_none());
    }
}

//! Undo by snapshot. Snapshots share everything that did not change, so a
//! step costs only the tiles it replaced.

use crate::doc::Project;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

/// Where the user was; restored together with the document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub shot: usize,
    pub layer: usize,
    pub frame: u32,
}

struct Step {
    /// Counts up.
    id: u64,
    label: String,
    /// Consecutive steps with the same non-zero key merge (slider drags).
    key: u64,
    project: Arc<Project>,
    cursor: Cursor,
    bytes: usize,
}

pub struct History {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// Id of the newest step ever recorded.
    count: u64,
    max_steps: usize,
    max_bytes: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(500, 2 << 30)
    }
}

impl History {
    pub fn new(max_steps: usize, max_bytes: usize) -> Self {
        History { undo: VecDeque::new(), redo: Vec::new(), count: 0, max_steps, max_bytes }
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.back().map(|s| s.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    /// Which step would be undone next. Every one has a number of its own.
    pub fn last(&self) -> Option<u64> {
        self.undo.back().map(|s| s.id)
    }

    /// Whether an edit with this key would be a part of the last step.
    pub fn is_open(&self, key: u64) -> bool {
        key != 0 && self.redo.is_empty() && self.undo.back().is_some_and(|s| s.key == key)
    }

    /// Records the state *before* an edit.
    pub fn record(&mut self, label: &str, key: u64, project: &Arc<Project>, cursor: Cursor) {
        if self.is_open(key) {
            return;
        }
        self.redo.clear();
        if let Some(last) = self.undo.back_mut() {
            last.bytes = replaced_bytes(&last.project, project);
        }
        self.count += 1;
        let id = self.count;
        self.undo.push_back(Step { id, label: label.into(), key, project: project.clone(), cursor, bytes: 0 });
        let mut bytes: usize = self.undo.iter().map(|s| s.bytes).sum();
        while self.undo.len() > self.max_steps || (bytes > self.max_bytes && self.undo.len() > 1) {
            bytes -= self.undo.pop_front().map_or(0, |s| s.bytes);
        }
    }

    /// Ends merging, so the next edit with the same key is its own step.
    pub fn seal(&mut self) {
        if let Some(s) = self.undo.back_mut() {
            s.key = 0;
        }
    }

    /// To give to [`join`](Self::join) later.
    pub fn mark(&mut self) -> u64 {
        self.seal();
        self.count
    }

    /// Makes one step of all that were recorded since the mark.
    pub fn join(&mut self, mark: u64, label: &str) {
        let since = self.undo.partition_point(|s| s.id <= mark);
        if self.undo.len() > since + 1 {
            self.undo.truncate(since + 1);
            self.undo[since].label = label.into();
        }
        self.seal();
    }

    /// Forgets the last recorded step (for edits that turned out empty).
    pub fn discard_last(&mut self) {
        self.undo.pop_back();
    }

    pub fn undo(&mut self, project: &mut Arc<Project>, cursor: &mut Cursor) -> Option<String> {
        let step = self.undo.pop_back()?;
        Some(Self::swap(step, project, cursor, |s| self.redo.push(s)))
    }

    pub fn redo(&mut self, project: &mut Arc<Project>, cursor: &mut Cursor) -> Option<String> {
        let step = self.redo.pop()?;
        Some(Self::swap(step, project, cursor, |s| self.undo.push_back(s)))
    }

    fn swap(mut step: Step, project: &mut Arc<Project>, cursor: &mut Cursor, keep: impl FnOnce(Step)) -> String {
        std::mem::swap(&mut step.project, project);
        std::mem::swap(&mut step.cursor, cursor);
        step.key = 0;
        let label = step.label.clone();
        keep(step);
        label
    }
}

/// Pixel bytes `old` keeps alive that `new` no longer uses.
fn replaced_bytes(old: &Arc<Project>, new: &Arc<Project>) -> usize {
    let same = |a: &Arc<crate::doc::Shot>| new.shots.iter().any(|b| Arc::ptr_eq(a, b));
    let changed: Vec<_> = old.shots.iter().filter(|s| !same(s)).collect();
    if changed.is_empty() {
        return 0;
    }
    let mut kept_layers = HashSet::new();
    let mut kept_tiles = HashSet::new();
    let mut seen = HashSet::new();
    let changed_new = new.shots.iter().filter(|s| !old.shots.iter().any(|o| Arc::ptr_eq(s, o)));
    let (olds, news): (Vec<_>, Vec<_>) =
        (changed.iter().flat_map(|s| &s.layers).collect(), changed_new.flat_map(|s| &s.layers).collect());
    news.iter().for_each(|l| {
        kept_layers.insert(Arc::as_ptr(l));
    });
    let old_ptrs: HashSet<_> = olds.iter().map(|l| Arc::as_ptr(l)).collect();
    for l in news.iter().filter(|l| !old_ptrs.contains(&Arc::as_ptr(l))) {
        for inst in &l.instances {
            if seen.insert(inst.image.rev()) {
                kept_tiles.extend(inst.image.tiles().map(|(_, t)| t.id()));
            }
        }
    }
    let mut bytes = 0;
    for l in olds.iter().filter(|l| !kept_layers.contains(&Arc::as_ptr(l))) {
        for inst in l.instances.iter().filter(|i| !seen.contains(&i.image.rev())) {
            bytes += inst.image.tiles().filter(|(_, t)| kept_tiles.insert(t.id())).count() * crate::image::TILE_LEN * 4;
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IRect;
    use crate::image::{Image, TILE};

    fn paint(p: &mut Arc<Project>, v: u8) {
        let img = Image::from_pixels(IRect::new(0, 0, TILE, TILE), &vec![[v, v, v, 255]; (TILE * TILE) as usize]);
        Arc::make_mut(p).shot_mut(0).layer_mut(0).instances[0].image = Arc::new(img);
    }
    fn value(p: &Project) -> u8 {
        p.shots[0].layers[0].instances[0].image.get(0, 0)[0]
    }

    #[test]
    fn undo_redo_round_trip() {
        let mut p = Arc::new(Project::new("p", 10, 10, 24.0));
        let mut h = History::default();
        let mut c = Cursor::default();
        for v in [1, 2, 3] {
            h.record("paint", 0, &p, c);
            paint(&mut p, v);
            c.frame = v as u32;
        }
        assert_eq!(value(&p), 3);
        h.undo(&mut p, &mut c);
        h.undo(&mut p, &mut c);
        assert_eq!((value(&p), c.frame), (1, 1));
        h.redo(&mut p, &mut c);
        assert_eq!((value(&p), c.frame), (2, 2));
        h.record("paint", 0, &p, c);
        paint(&mut p, 9);
        assert!(h.redo(&mut p, &mut c).is_none(), "a new edit drops the redo branch");
        h.undo(&mut p, &mut c);
        assert_eq!(value(&p), 2);
    }

    #[test]
    fn keyed_edits_merge() {
        let mut p = Arc::new(Project::new("p", 10, 10, 24.0));
        let (mut h, mut c) = (History::default(), Cursor::default());
        for v in 1..5 {
            h.record("slider", 77, &p, c);
            paint(&mut p, v);
        }
        h.undo(&mut p, &mut c);
        assert_eq!(value(&p), 0);
        assert!(h.undo_label().is_none());
    }

    #[test]
    fn several_steps_become_one() {
        let mut p = Arc::new(Project::new("p", 10, 10, 24.0));
        let (mut h, mut c) = (History::default(), Cursor::default());
        let set = |h: &mut History, p: &mut Arc<Project>, v: u8| {
            h.record(&format!("set {v}"), 0, p, Cursor { frame: v as u32, ..Default::default() });
            paint(p, v);
        };
        set(&mut h, &mut p, 1);
        let mark = h.mark();
        (2..5).for_each(|v| set(&mut h, &mut p, v));
        h.join(mark, "all of it");
        assert_eq!(h.undo(&mut p, &mut c).as_deref(), Some("all of it"));
        assert_eq!((value(&p), c.frame), (1, 2));
        h.redo(&mut p, &mut c);
        assert_eq!((value(&p), h.undo_label()), (4, Some("all of it")));
        // One alone keeps its name, none at all changes nothing.
        let mark = h.mark();
        h.join(mark, "nothing");
        assert_eq!(h.undo_label(), Some("all of it"));
        set(&mut h, &mut p, 9);
        h.join(mark, "one");
        assert_eq!(h.undo_label(), Some("set 9"));
        // Even if older steps were undone on the way.
        let mark = h.mark();
        h.undo(&mut p, &mut c);
        (5..7).for_each(|v| set(&mut h, &mut p, v));
        h.join(mark, "again");
        h.undo(&mut p, &mut c);
        assert_eq!((value(&p), h.undo_label()), (4, Some("all of it")));
    }

    #[test]
    fn memory_is_bounded() {
        let tile = (TILE * TILE * 4) as usize;
        let mut p = Arc::new(Project::new("p", 10, 10, 24.0));
        let mut h = History::new(1000, tile * 5);
        for v in 1..50 {
            h.record("paint", 0, &p, Cursor::default());
            paint(&mut p, v);
        }
        assert!((4..=7).contains(&h.undo.len()), "{}", h.undo.len());
    }
}

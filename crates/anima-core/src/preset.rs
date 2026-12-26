//! Set-ups for new layers: what they are called and how they start out.

use crate::blend::BlendMode;
use crate::doc::{Behavior, Instance, Layer, Shot};
use crate::timing::next_name;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Drawings,
    /// Colours in the lines of the layer it is made for.
    Colors,
    Folder,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Drawings, Kind::Colors, Kind::Folder];
    pub fn label(self) -> &'static str {
        match self {
            Kind::Drawings => "Drawings",
            Kind::Colors => "Colour for the lines",
            Kind::Folder => "Folder",
        }
    }
}

/// Where the first drawing is and how long it is held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Span {
    #[default]
    First,
    Here,
    Shot,
}

impl Span {
    pub const ALL: [Span; 3] = [Span::First, Span::Here, Span::Shot];
    pub fn label(self) -> &'static str {
        match self {
            Span::First => "On the first frame",
            Span::Here => "At the playhead",
            Span::Shot => "Held for the whole shot",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayerPreset {
    /// Stays the same when the list is put into another order.
    pub id: u32,
    /// `#` stands for a number that counts up, `##` for one with two digits.
    pub name: String,
    pub kind: Kind,
    /// Under the current layer instead of on top of it.
    pub below: bool,
    pub span: Span,
    pub pre: Behavior,
    pub post: Behavior,
    pub opacity: f32,
    pub blend: BlendMode,
    pub clip: bool,
    pub light_table: bool,
    pub tag: u8,
    /// Name of a group, as these differ from project to project.
    pub group: Option<String>,
}

impl Default for LayerPreset {
    fn default() -> Self {
        LayerPreset {
            id: 0,
            name: String::new(),
            kind: Kind::Drawings,
            below: false,
            span: Span::First,
            pre: Behavior::None,
            post: Behavior::None,
            opacity: 1.0,
            blend: BlendMode::Normal,
            clip: false,
            light_table: false,
            tag: 0,
            group: None,
        }
    }
}

/// The name for the next layer: `Rough #` gives "Rough 1", then "Rough 2".
/// Without a `#`, a number is only added if the name is taken.
pub fn count_name(pattern: &str, taken: impl Fn(&str) -> bool) -> String {
    let pattern = pattern.trim();
    let Some(at) = pattern.find('#') else {
        return if taken(pattern) { next_name(pattern, taken) } else { pattern.to_owned() };
    };
    let digits = pattern[at..].chars().take_while(|c| *c == '#').count();
    let (before, after) = (&pattern[..at], &pattern[at + digits..]);
    let digits = digits.min(9);
    (1u32..).map(|n| format!("{before}{n:0digits$}{after}")).find(|n| !taken(n)).expect("there are enough numbers")
}

impl LayerPreset {
    /// Ones to start from.
    pub fn usual() -> Vec<LayerPreset> {
        let new = |id, name: &str, tag| LayerPreset { id, name: name.into(), tag, ..Default::default() };
        vec![
            new(1, "Rough", 6),
            new(2, "Clean", 1),
            LayerPreset { kind: Kind::Colors, below: true, ..new(3, "Colour", 4) },
            LayerPreset {
                blend: BlendMode::Multiply,
                opacity: 0.4,
                clip: true,
                span: Span::Shot,
                ..new(4, "Shadow", 7)
            },
        ]
    }

    /// A layer like this one. Its number becomes a `#`.
    pub fn of(shot: &Shot, idx: usize, group: Option<String>) -> LayerPreset {
        let l = &shot.layers[idx];
        let stem = l.name.trim_end_matches(|c: char| c.is_ascii_digit());
        let whole = l.instances.len() == 1 && l.start == 0 && l.end() > 1 && l.end() == shot.len();
        LayerPreset {
            id: 0,
            name: format!("{stem}{}", "#".repeat(l.name.len() - stem.len())),
            kind: match () {
                _ if l.folder => Kind::Folder,
                _ if l.coloring.is_some() => Kind::Colors,
                _ => Kind::Drawings,
            },
            below: l.coloring.is_some(),
            span: if whole { Span::Shot } else { Span::First },
            pre: l.pre,
            post: l.post,
            opacity: l.opacity,
            blend: l.blend,
            clip: l.clip,
            light_table: l.light_table,
            tag: l.tag,
            group,
        }
    }
}

impl Shot {
    /// Inserts a layer under layer `idx`, in the same folder.
    pub fn insert_below(&mut self, idx: usize, mut layer: Layer) -> usize {
        layer.depth = self.layers[idx].depth;
        let at = self.span(idx).start;
        self.layers.insert(at, Arc::new(layer));
        self.fix_depths();
        at
    }

    /// Adds a layer the way the preset says, next to layer `idx`. One that
    /// colours in lines takes those of `idx`.
    pub fn insert_preset(&mut self, idx: usize, p: &LayerPreset, group: Option<u64>, frame: u32) -> usize {
        let taken = |n: &str| self.layers.iter().any(|l| l.name == n);
        let name = if p.name.trim().is_empty() { self.free_layer_name() } else { count_name(&p.name, taken) };
        let len = self.len();
        let at = match p.kind {
            Kind::Colors => {
                let at = self.insert_coloring(idx, name);
                if !p.below {
                    // It went right under the lines, which are at idx + 1 now.
                    let new = self.layers.remove(at);
                    self.layers.insert(idx + 1, new);
                    self.fix_depths();
                }
                if p.below {
                    at
                } else {
                    idx + 1
                }
            }
            kind => {
                let mut l = if kind == Kind::Folder { Layer::folder(name) } else { Layer::new(name) };
                match p.span {
                    _ if kind == Kind::Folder => {}
                    Span::First => {}
                    Span::Here => l.start = frame,
                    Span::Shot => l.instances = vec![Instance::blank(len)],
                }
                (l.pre, l.post) = (p.pre, p.post);
                if p.below {
                    self.insert_below(idx, l)
                } else {
                    self.insert_above(idx, l)
                }
            }
        };
        let l = self.layer_mut(at);
        (l.opacity, l.blend, l.tag, l.group) = (p.opacity.clamp(0.0, 1.0), p.blend, p.tag, group);
        (l.clip, l.light_table) = (p.clip, p.light_table);
        if l.blend == BlendMode::PassThrough && !l.folder {
            l.blend = BlendMode::Normal;
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(s: &Shot) -> Vec<&str> {
        s.layers.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn names_count_up() {
        let count = |p: &str, taken: &[&str]| count_name(p, |n| taken.contains(&n));
        assert_eq!(count("Rough", &[]), "Rough");
        assert_eq!(count("Rough", &["Rough"]), "Rough 2");
        assert_eq!(count("Rough", &["Rough", "Rough 2"]), "Rough 3");
        assert_eq!(count("Rough #", &[]), "Rough 1");
        assert_eq!(count("CU_##_line", &["CU_01_line"]), "CU_02_line");
        assert_eq!(count("#", &["1", "2"]), "3");
    }

    #[test]
    fn a_set_of_layers() {
        let mut s = Shot::new("s");
        s.layer_mut(0).instances = vec![Instance::blank(12)];
        let [rough, clean, color, shadow] = LayerPreset::usual().try_into().unwrap();
        let mut at = 0;
        for p in [&rough, &clean] {
            at = s.insert_preset(at, p, None, 5);
        }
        assert_eq!((names(&s), at), (vec!["Layer 1", "Rough", "Clean"], 2));
        let lines = s.layers[at].id;
        let c = s.insert_preset(at, &color, Some(7), 5);
        assert_eq!((names(&s), c), (vec!["Layer 1", "Rough", "Colour", "Clean"], 2));
        assert_eq!(s.layers[c].coloring.as_ref().unwrap().lines, [lines]);
        assert_eq!((s.layers[c].group, s.layers[c].tag), (Some(7), 4));
        let x = s.insert_preset(c, &shadow, None, 5);
        assert_eq!(names(&s), ["Layer 1", "Rough", "Colour", "Shadow", "Clean"]);
        let l = &s.layers[x];
        assert_eq!((l.start, l.end(), l.clip, l.blend, l.opacity), (0, 12, true, BlendMode::Multiply, 0.4));
        // Colour on top of the lines instead, and one more of a kind.
        let above = LayerPreset { below: false, ..color };
        let c = s.insert_preset(4, &above, None, 5);
        assert_eq!((names(&s)[4..].to_vec(), c), (vec!["Clean", "Colour 2"], 5));
        assert_eq!(s.layers[c].coloring.as_ref().unwrap().lines, [lines]);
        let here = LayerPreset { span: Span::Here, below: true, ..rough };
        let r = s.insert_preset(1, &here, None, 5);
        assert_eq!((names(&s)[1..3].to_vec(), r, s.layers[r].start), (vec!["Rough 2", "Rough"], 1, 5));
    }

    #[test]
    fn folders_keep_what_is_inside() {
        let mut s = Shot::new("s");
        let folder = LayerPreset { name: "Hero".into(), kind: Kind::Folder, ..Default::default() };
        let f = s.insert_preset(0, &LayerPreset { blend: BlendMode::PassThrough, ..folder.clone() }, None, 0);
        assert!(s.layers[f].folder && s.layers[f].blend == BlendMode::PassThrough);
        let plain = LayerPreset { name: "Line".into(), blend: BlendMode::PassThrough, ..Default::default() };
        let l = s.insert_preset(f, &plain, None, 0);
        assert_eq!((s.layers[l].depth, s.layers[l].blend), (1, BlendMode::Normal));
        let f = s.find(s.layers[f + 1].id).unwrap();
        let under = s.insert_preset(f, &LayerPreset { below: true, ..plain.clone() }, None, 0);
        assert_eq!((names(&s), s.layers[under].depth), (vec!["Layer 1", "Line 2", "Line", "Hero"], 0));
        // Colour for a whole folder, on top of it.
        let color = LayerPreset { name: "C".into(), kind: Kind::Colors, ..Default::default() };
        let c = s.insert_preset(3, &color, None, 0);
        assert_eq!((names(&s), c), (vec!["Layer 1", "Line 2", "Line", "Hero", "C"], 4));
        assert_eq!((s.layers[2].depth, s.layers[4].depth), (1, 0));
    }

    #[test]
    fn made_from_a_layer() {
        let mut s = Shot::new("s");
        let p = LayerPreset { name: "CU_##".into(), tag: 3, opacity: 0.5, post: Behavior::Hold, ..Default::default() };
        let i = s.insert_preset(0, &p, None, 0);
        assert_eq!(s.layers[i].name, "CU_01");
        assert_eq!(LayerPreset::of(&s, i, None), p);
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<LayerPreset>(&json).unwrap(), p);
        assert_eq!(serde_json::from_str::<LayerPreset>("{}").unwrap(), LayerPreset::default());
    }
}

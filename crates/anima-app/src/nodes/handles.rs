//! Points of the selected node, to be moved by hand on the canvas: the middle
//! of rays, the corners of a picture that is pinned.

use crate::app::App;
use crate::theme;
use anima_core::comp::{Kind, Node, Value};
use anima_core::geom::Affine;
use egui::{pos2, vec2, Color32, Painter, Pos2, Shape, Stroke};

/// Two values of a node that make a point.
struct Point {
    x: &'static str,
    y: &'static str,
    /// It is so many pixels away from another point, instead of a part of the
    /// frame.
    from: Option<(&'static str, &'static str)>,
}

/// A point that is being moved.
#[derive(Clone, Copy)]
pub struct Grab {
    node: u64,
    point: usize,
    /// From the pointer to the point, on screen.
    off: egui::Vec2,
    key: u64,
}

/// Grabbed from as far away as this.
const NEAR: f32 = 11.0;

fn number(n: &Node, key: &str, frame: i32) -> f32 {
    match n.value(key) {
        Some(Value::Number(k)) => k.at(frame),
        _ => 0.0,
    }
}

fn points(n: &Node, frame: i32) -> Vec<Point> {
    let point = |x, y| Point { x, y, from: None };
    let kind = number(n, "type", frame).round() as i32;
    match n.kind {
        Kind::CornerPin => vec![point("x1", "y1"), point("x2", "y2"), point("x3", "y3"), point("x4", "y4")],
        Kind::Transform => vec![Point { x: "x", y: "y", from: Some(("cx", "cy")) }],
        Kind::Shape | Kind::Rays | Kind::Vignette => vec![point("x", "y")],
        Kind::Colour if kind > 0 => vec![point("x", "y")],
        Kind::Blur if kind == 2 => vec![point("x", "y")],
        Kind::Focus if kind < 2 => vec![point("x", "y")],
        Kind::Fringes if kind == 0 => vec![point("x", "y")],
        _ => Vec::new(),
    }
}

impl App {
    /// The selected node, if it has points.
    fn pointed(&self) -> Option<&Node> {
        if !self.nodes.open || self.painting || self.player.is_some() {
            return None;
        }
        let [one] = self.nodes.selected[..] else { return None };
        self.graph()?.node(one).filter(|n| !n.muted)
    }

    /// From the frame, or from the paper for what lies on it, to the screen.
    /// `m` leads there from the paper.
    fn from_frame(&self, n: &Node, m: &Affine) -> Affine {
        if number(n, "camera", 0) >= 0.5 {
            return *m;
        }
        self.pose().to_paper(self.project.canvas(), 1.0).then(m)
    }

    /// Where the points are, in pixels of the frame.
    fn places(&self, n: &Node) -> Vec<(f32, f32)> {
        let frame = self.cursor.frame as i32;
        let (w, h) = (self.project.width as f32 / 100.0, self.project.height as f32 / 100.0);
        let at = |k: &str| number(n, k, frame);
        let place = |p: &Point| match p.from {
            Some((x, y)) => (at(x) * w + at(p.x), at(y) * h + at(p.y)),
            None => (at(p.x) * w, at(p.y) * h),
        };
        points(n, frame).iter().map(place).collect()
    }

    fn node_points(&self, m: &Affine) -> Vec<Pos2> {
        let Some(n) = self.pointed() else { return Vec::new() };
        let m = self.from_frame(n, m);
        let on_screen = |(x, y)| {
            let p = m.apply(x, y);
            pos2(p.0, p.1)
        };
        self.places(n).into_iter().map(on_screen).collect()
    }

    /// The point under the pointer.
    pub fn grab_node_point(&mut self, p: Pos2, m: &Affine) -> Option<Grab> {
        let all = self.node_points(m);
        let near = (0..all.len()).min_by(|a, b| all[*a].distance(p).total_cmp(&all[*b].distance(p)))?;
        if all[near].distance(p) > NEAR {
            return None;
        }
        let node = self.pointed()?.id;
        self.nodes.drag_id += 1;
        Some(Grab { node, point: near, off: all[near] - p, key: self.nodes.key() })
    }

    pub fn over_node_point(&self, p: Pos2, m: &Affine) -> bool {
        self.node_points(m).iter().any(|q| q.distance(p) <= NEAR)
    }

    pub fn drag_node_point(&mut self, g: &Grab, p: Pos2, m: &Affine) {
        let frame = self.cursor.frame as i32;
        let Some(n) = self.pointed().filter(|n| n.id == g.node) else { return };
        let Some(back) = self.from_frame(n, m).invert() else { return };
        let Some(point) = points(n, frame).into_iter().nth(g.point) else { return };
        let to = back.apply(p.x + g.off.x, p.y + g.off.y);
        let (w, h) = (self.project.width as f32 / 100.0, self.project.height as f32 / 100.0);
        // To a tenth, as the fields show it.
        let tidy = |v: f32| (v * 10.0).round() / 10.0;
        let (x, y) = match point.from {
            Some((x, y)) => (to.0 - number(n, x, frame) * w, to.1 - number(n, y, frame) * h),
            None => (to.0 / w, to.1 / h),
        };
        let new = [(point.x, tidy(x)), (point.y, tidy(y))];
        if new.iter().all(|(k, v)| number(n, k, frame) == *v) {
            return;
        }
        self.edit_look("Move a point", g.key, |l| {
            let Some(n) = l.node_mut(g.node) else { return };
            for (key, v) in new {
                if let Some(Value::Number(k)) = n.value(key) {
                    let mut k = k.clone();
                    k.set(frame, v);
                    n.set(key, Value::Number(k));
                }
            }
        });
    }

    pub fn paint_node_points(&self, painter: &Painter, m: &Affine) {
        let all = self.node_points(m);
        let (dark, line) = (Color32::from_black_alpha(110), Color32::WHITE);
        if all.len() == 4 {
            painter.add(Shape::closed_line(all.clone(), Stroke::new(3.0, dark)));
            painter.add(Shape::closed_line(all.clone(), Stroke::new(1.0, theme::ACCENT)));
        }
        for p in all {
            painter.circle_stroke(p, 7.0, Stroke::new(3.0, dark));
            painter.circle_stroke(p, 7.0, Stroke::new(1.5, line));
            for d in [vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(-1.0, 0.0), vec2(0.0, -1.0)] {
                painter.line_segment([p + d * 4.0, p + d * 11.0], (3.0, dark));
                painter.line_segment([p + d * 4.0, p + d * 11.0], (1.5, line));
            }
            painter.circle_filled(p, 1.5, theme::ACCENT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::comp::{Unit, What, SPECS};

    #[test]
    fn points_are_values_that_exist() {
        for s in SPECS.iter() {
            for kind in 0..4 {
                let mut n = Node::new(s.kind, [0.0; 2]);
                n.set_number("type", kind as f32);
                for p in points(&n, 0) {
                    let far = p.from.map_or(vec![], |f| vec![f.0, f.1]);
                    let unit = if p.from.is_some() { Unit::Pixels } else { Unit::Percent };
                    let is = |key: &str, want: Unit| {
                        let p = s.params.iter().find(|p| p.key == key).unwrap_or_else(|| panic!("{} {key}", s.name));
                        assert!(matches!(p.what, What::Number { unit, .. } if unit == want), "{} {key}", s.name);
                    };
                    [p.x, p.y].into_iter().for_each(|k| is(k, unit));
                    far.into_iter().for_each(|k| is(k, Unit::Percent));
                }
            }
        }
    }
}

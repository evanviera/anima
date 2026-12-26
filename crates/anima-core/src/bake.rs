//! Turns the way layers move into drawings that can be painted on.

use crate::doc::{Behavior, Instance, Layer, Mark, Shot};
use crate::geom::{Affine, IRect};
use crate::image::Image;
use crate::motion::{self, Channel, Motion};
use crate::render::moved;
use crate::Timing;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// How to make drawings of a move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Baking {
    /// There is a new drawing after this many frames, as long as the layer is
    /// moving. 1 is as smooth as it gets.
    pub step: u32,
    /// Paint fades as well. Otherwise the layer goes on doing that.
    pub fades: bool,
    /// Paint that ends up outside of it is lost.
    pub area: IRect,
}

/// The place of a drawing as a key, and how much of it is seen.
type Look = (u64, [u32; 6], u32);

/// A drawing to be, before anything is painted.
struct Plan {
    look: Look,
    image: Arc<Image>,
    place: Option<Affine>,
    opacity: f32,
    len: u32,
    mark: Mark,
}

impl Plan {
    fn paint(&self, area: IRect) -> Arc<Image> {
        let image = self.place.map_or_else(|| self.image.clone(), |m| Arc::new(moved(&self.image, &m, area)));
        if self.opacity >= 1.0 {
            return image;
        }
        let mut out = (*image).clone();
        let k = self.opacity;
        out.update_tiles(image.tile_bounds(), |_, px| {
            px.iter_mut().for_each(|p| *p = p.map(|c| (c as f32 * k).round() as u8));
        });
        Arc::new(out)
    }
}

/// What baking some layers comes to.
struct Work {
    /// Everything whose motion goes: the layers themselves, and folders with
    /// all that is in them.
    gone: Vec<usize>,
    /// Those that get new drawings.
    paint: Vec<usize>,
    /// Colours that will not go where their lines do. They cannot be worked out
    /// again after that.
    fixed: Vec<usize>,
}

impl Shot {
    fn work(&self, list: &[usize]) -> Work {
        let gone: Vec<usize> = self.roots(list).into_iter().flat_map(|r| self.span(r)).collect();
        // The motion that becomes part of a layer's drawings.
        let taken = |idx: usize| -> Vec<&Motion> {
            let from = motion::source(&self.layers, idx);
            let own = (gone.contains(&idx) || gone.contains(&from)).then(|| &self.layers[from].motion);
            let around = self.around(idx).filter(|p| gone.contains(p)).map(|p| &self.layers[p].motion);
            own.into_iter().chain(around).filter(|m| !m.is_still()).collect()
        };
        let paint = (0..self.layers.len()).filter(|i| !self.layers[*i].folder && !taken(*i).is_empty()).collect();
        let strays = |i: &usize| {
            let Some(c) = &self.layers[*i].coloring else { return false };
            let own = taken(*i);
            let mut lines = c.lines.iter().filter_map(|id| self.find(*id));
            !self.layers[*i].motion.is_still() && !own.is_empty() || lines.any(|l| taken(l) != own)
        };
        let fixed = (0..self.layers.len()).filter(strays).collect();
        Work { gone, paint, fixed }
    }

    /// The folders a layer is in, from the inside out.
    fn around(&self, idx: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.parent(idx), |i| self.parent(*i))
    }

    /// Where a layer goes with the motion that becomes part of its drawings.
    fn taken_to(&self, work: &Work, idx: usize, frame: u32) -> Option<Affine> {
        let own = motion::of(&self.layers, idx).place(frame as i32);
        let around = self.around(idx).filter(|p| work.gone.contains(p));
        let m = around.fold(own, |m, p| motion::join(m, self.layers[p].motion.place(frame as i32)));
        m.filter(|m| !motion::same_place(m, &Affine::IDENTITY))
    }

    /// Makes drawings of the way layers move: each frame, or every few frames,
    /// gets a drawing of its own, already in place. After that the layers do
    /// not move any more. Folders pass their motion on to what is inside them.
    /// Returns how many layers got new drawings.
    pub fn bake_motion(&mut self, list: &[usize], how: Baking, canvas: IRect) -> usize {
        for i in self.work(list).fixed {
            self.bake_coloring(i, canvas);
        }
        let work = self.work(list);
        let end = self.range().end.max(self.len());
        let plan = |&idx: &usize| {
            let (start, list) = self.plan(idx, end, how, &|f| self.taken_to(&work, idx, f))?;
            Some((idx, start, list))
        };
        let plans: Vec<(usize, u32, Vec<Plan>)> = work.paint.iter().filter_map(plan).collect();
        let mut jobs: HashMap<Look, &Plan> = HashMap::new();
        plans.iter().flat_map(|p| &p.2).for_each(|p| {
            jobs.entry(p.look).or_insert(p);
        });
        let done: HashMap<Look, Arc<Image>> = jobs.into_par_iter().map(|(look, p)| (look, p.paint(how.area))).collect();
        let paint = |(idx, start, list): &(usize, u32, Vec<Plan>)| {
            let old = &self.layers[*idx];
            let image = |p: &Plan| Instance { mark: p.mark, ..Instance::new(done[&p.look].clone(), p.len) };
            let new = Layer {
                start: *start,
                instances: list.iter().map(image).collect(),
                pre: Behavior::None,
                post: if old.post == Behavior::Hold { Behavior::Hold } else { Behavior::None },
                timing: if old.timing == Timing::Locked { Timing::Locked } else { Timing::Free },
                motion: if how.fades { Motion::default() } else { old.motion.without_place() },
                ..(**old).clone()
            };
            (*idx, Arc::new(new))
        };
        let made: Vec<(usize, Arc<Layer>)> = plans.iter().map(paint).collect();
        let n = made.len();
        for (idx, l) in made {
            self.layers[idx] = l;
        }
        for i in work.gone {
            // What fades as a whole cannot be painted into its parts.
            if self.layers[i].folder && !self.layers[i].motion.is_still() {
                let l = self.layer_mut(i);
                l.motion = l.motion.without_place();
            }
        }
        n
    }

    /// Puts a hidden copy of layers below each of them, together with the
    /// colours that go along, to be able to go back after baking.
    pub fn put_aside(&mut self, list: &[usize]) {
        let mut all = self.roots(list);
        all.extend(self.work(list).paint);
        let old: Vec<(u64, String)> =
            self.roots(&all).iter().map(|i| (self.layers[*i].id, self.layers[*i].name.clone())).collect();
        let new: Vec<u64> = self.duplicate_layers(&all).iter().map(|i| self.layers[*i].id).collect();
        for ((id, name), copy) in old.into_iter().zip(new) {
            let (Some(of), Some(at)) = (self.find(id), self.find(copy)) else { continue };
            let (gap, depth) = (self.span(of).start, self.layers[of].depth);
            let at = self.move_layer(at, gap, depth);
            let l = self.layer_mut(at);
            (l.name, l.visible) = (format!("{name} (moving)"), false);
        }
    }

    /// The drawings one layer needs, and the frame of the first one.
    fn plan(
        &self,
        idx: usize,
        end: u32,
        how: Baking,
        place: &dyn Fn(u32) -> Option<Affine>,
    ) -> Option<(u32, Vec<Plan>)> {
        let l = &self.layers[idx];
        let from = if l.pre == Behavior::None { l.start } else { 0 };
        let end = if l.post == Behavior::None { l.end() } else { end.max(l.end()) };
        let fade = motion::of(&self.layers, idx);
        let fades = how.fades && l.coloring.is_none();
        let mut out: Vec<Plan> = Vec::new();
        let (mut start, mut last, mut since) = (None, None, 0);
        for f in from..end {
            let now = l.resolve(f);
            let head = matches!(l.locate(f), Some((_, 0)));
            let fresh = now != last || head;
            last = now;
            let Some(i) = now else { continue };
            start.get_or_insert(f);
            if fresh {
                since = f;
            } else if !(f - since).is_multiple_of(how.step.max(1)) {
                out.last_mut().expect("there was one before").len += 1;
                continue;
            }
            let image = &l.instances[i].image;
            let place = if image.is_blank() { None } else { place(f) };
            let opacity = if fades && !image.is_blank() { fade.opacity(f as i32) } else { 1.0 };
            let m = place.unwrap_or(Affine::IDENTITY);
            let look = (image.rev(), [m.a, m.b, m.c, m.d, m.e, m.f].map(f32::to_bits), opacity.to_bits());
            match out.last_mut() {
                Some(p) if !fresh && p.opacity == opacity && still(p.place, place) => p.len += 1,
                _ => {
                    let mark = if head { l.instances[i].mark } else { Mark::None };
                    out.push(Plan { look, image: image.clone(), place, opacity, len: 1, mark });
                }
            }
        }
        // Repeats that were written out begin at the first drawing there is.
        start.map(|s| (s, out))
    }

    /// Whether there is anything to make drawings of.
    pub fn can_bake(&self, list: &[usize]) -> bool {
        !self.work(list).paint.is_empty()
    }

    /// How many drawings that would make.
    pub fn count_baked(&self, list: &[usize], how: Baking) -> usize {
        let work = self.work(list);
        let end = self.range().end.max(self.len());
        let count = |&i: &usize| self.plan(i, end, how, &|f| self.taken_to(&work, i, f)).map_or(0, |p| p.1.len());
        work.paint.iter().map(count).sum()
    }

    /// The first and the last frame at which any of these layers has a key.
    pub fn key_span(&self, list: &[usize]) -> Option<(i32, i32)> {
        let keys = list.iter().flat_map(|i| motion::of(&self.layers, *i).key_frames(&Channel::ALL));
        keys.fold(None, |r: Option<(i32, i32)>, f| Some(r.map_or((f, f), |r| (r.0.min(f), r.1.max(f)))))
    }
}

/// Not worth another drawing.
fn still(a: Option<Affine>, b: Option<Affine>) -> bool {
    motion::same_place(&a.unwrap_or(Affine::IDENTITY), &b.unwrap_or(Affine::IDENTITY))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comp;
    use crate::doc::{Coloring, Project};
    use crate::image::Px;
    use crate::motion::Pose;
    use crate::render;
    use crate::BlendMode;

    const CANVAS: IRect = IRect { x0: 0, y0: 0, x1: 160, y1: 150 };

    struct Dice(u32);
    impl Dice {
        fn next(&mut self, n: u32) -> u32 {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            (self.0 >> 12) % n
        }
        fn one(&mut self, n: u32) -> bool {
            self.next(n) == 0
        }
    }

    /// Blocks of colour, some of them see-through.
    fn blocks(d: &mut Dice) -> Arc<Image> {
        let x = d.next(100) as i32 - 30;
        let y = d.next(100) as i32 - 30;
        let r = IRect::new(x, y, x + 20 + d.next(60) as i32, y + 20 + d.next(60) as i32);
        let colors: Vec<Px> = (0..16)
            .map(|_| {
                let a = [255, 255, 128, 0][d.next(4) as usize];
                [d.next(a + 1) as u8, d.next(a + 1) as u8, d.next(a + 1) as u8, a as u8]
            })
            .collect();
        let at = |i: usize| (i as i32 % r.width() / 9, i as i32 / r.width() / 7);
        let px: Vec<Px> = (0..r.area()).map(|i| colors[((at(i).0 + at(i).1 * 3) % 16) as usize]).collect();
        Arc::new(Image::from_pixels(r, &px))
    }

    #[test]
    fn the_moving_layers_can_be_kept() {
        let mut s = Shot::new("s");
        let picture = || vec![Instance::new(blocks(&mut Dice(5)), 4)];
        let mut lines = Layer::with_instances("lines", 0, picture());
        lines.motion.add_key(0);
        lines.motion.set_pose(3, &Pose { x: 30.0, ..Pose::default() });
        let mut colors = Layer::with_instances("colours", 0, picture());
        colors.coloring = Some(Coloring::new(vec![lines.id]));
        let ids = (lines.id, colors.id);
        s.layers = [Layer::with_instances("paper", 0, picture()), lines, colors].map(Arc::new).to_vec();
        s.put_aside(&[1]);
        let names = |s: &Shot| s.layers.iter().map(|l| (l.name.clone(), l.visible)).collect::<Vec<_>>();
        let want = [("paper", true), ("lines (moving)", false), ("lines", true)];
        let want = want.into_iter().chain([("colours (moving)", false), ("colours", true)]);
        assert_eq!(names(&s), want.map(|(n, v)| (n.to_owned(), v)).collect::<Vec<_>>());
        assert_eq!((s.layers[2].id, s.layers[4].id), ids, "the originals are the ones to be baked");
        assert_eq!(s.layers[3].coloring.as_ref().unwrap().lines, [s.layers[1].id], "the copies belong together");
        let at = s.find(ids.0).unwrap();
        s.bake_motion(&[at], Baking { step: 1, fades: false, area: CANVAS }, CANVAS);
        assert!(s.layers[at].motion.is_still() && s.layers[1].motion.is_keyed());
        assert_eq!((s.layers[at].instances.len(), s.layers[1].instances.len()), (4, 1));
    }

    /// Goes from one place to another where no pixel falls between others.
    fn exact(d: &mut Dice, folder: bool) -> Motion {
        let mut m = Motion::around(Some((d.next(90) as f32, d.next(90) as f32)));
        for _ in 0..1 + d.next(3) {
            let f = d.next(12) as i32 - 1;
            m.add_key(f);
            let sign = |d: &mut Dice| if d.one(4) { -1.0 } else { 1.0 };
            let pose = Pose {
                x: d.next(60) as f32 - 30.0,
                y: d.next(60) as f32 - 30.0,
                scale_x: sign(d),
                scale_y: sign(d),
                turn: if d.one(2) { 0.0 } else { 90.0 * d.next(4) as f32 },
                opacity: if folder || d.one(2) { 1.0 } else { 0.25 * (1 + d.next(4)) as f32 },
            };
            m.set_pose(f, &pose);
        }
        for f in m.key_frames(&Channel::ALL) {
            m.set_ease(f, crate::keyed::Ease::Hold);
        }
        m
    }

    fn project(d: &mut Dice) -> Project {
        let mut p = Project::new("p", CANVAS.x1 as u32, CANVAS.y1 as u32, 24.0);
        let mut layers: Vec<Arc<Layer>> = Vec::new();
        let mut depth = 0;
        for i in 0..6 {
            let ends = depth > 0 && !d.one(3);
            let list = (0..1 + d.next(3)).map(|_| Instance::new(blocks(d), 1 + d.next(4))).collect();
            let mut l = Layer::with_instances(format!("{i}"), d.next(3), list);
            let sides = [Behavior::None, Behavior::Hold, Behavior::Repeat, Behavior::PingPong];
            (l.pre, l.post) = (sides[d.next(4) as usize], sides[d.next(4) as usize]);
            l.opacity = if d.one(3) { 0.5 } else { 1.0 };
            l.blend =
                if d.one(3) { [BlendMode::Multiply, BlendMode::Screen][d.next(2) as usize] } else { BlendMode::Normal };
            if ends {
                l = Layer::folder(format!("{i}"));
                depth -= 1;
            } else if layers.last().is_none_or(|l| l.depth <= depth) && d.one(2) {
                depth += 1;
            }
            l.depth = depth;
            l.clip = d.one(4);
            if !d.one(3) {
                l.motion = exact(d, l.folder);
            }
            layers.push(Arc::new(l));
        }
        p.shot_mut(0).set_layers(layers);
        p
    }

    fn see(p: &Project, f: u32) -> Vec<Px> {
        render::compose(p, &p.shots[0], f, false)
    }
    fn apart(a: &[Px], b: &[Px]) -> u8 {
        a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
    }
    fn how(p: &Project, step: u32) -> Baking {
        Baking { step, fades: false, area: p.sheet() }
    }

    #[test]
    fn everyone_sees_the_same_move() {
        for seed in 0..60 {
            let p = project(&mut Dice(seed));
            let s = &p.shots[0];
            for f in [0, 3, 8] {
                let whole = see(&p, f);
                let steps = render::steps(&s.layers, f, &[], &|_| None);
                for (x, y) in [(3, 4), (40, 41), (77, 20), (120, 99), (60, 141)] {
                    let one = render::sample(&steps, x, y, None);
                    assert!(apart(&[one], &[whole[(y * 160 + x) as usize]]) <= 2, "seed {seed}, frame {f}, {x} {y}");
                }
                // The same through the compositor's way of moving things.
                let still = |_: usize| Affine::IDENTITY;
                let pic = comp::stage::view(&steps, &still, CANVAS, [0.0; 4]).to_px();
                assert!(apart(&pic, &whole) <= 3, "seed {seed}, frame {f}: {}", apart(&pic, &whole));
                // And looked at from somewhere else and back.
                let back = Affine::translate(11.0, -7.0);
                let there = render::flatten(&render::seen_from(&steps, &back), IRect::new(11, -7, 171, 143), None);
                assert!(apart(&there, &whole) <= 2, "seed {seed}, frame {f}: {}", apart(&there, &whole));
            }
        }
    }

    #[test]
    fn drawings_look_like_the_move_they_were_made_of() {
        for seed in 0..60 {
            let mut p = project(&mut Dice(seed));
            let before: Vec<_> = (0..16).map(|f| see(&p, f)).collect();
            let area = p.sheet();
            let shot = p.shot_mut(0);
            let all: Vec<usize> = (0..shot.layers.len()).collect();
            let count = shot.count_baked(&all, Baking { step: 1, fades: false, area });
            let moved = shot.can_bake(&all);
            let n = shot.bake_motion(&all, Baking { step: 1, fades: false, area }, CANVAS);
            assert_eq!((n > 0, count > 0), (moved, moved));
            assert!(shot.layers.iter().all(|l| l.motion.stays()));
            for (f, b) in before.iter().enumerate().take(p.shots[0].range().end as usize) {
                let off = apart(&see(&p, f as u32), b);
                assert!(off <= 3, "seed {seed}, frame {f}: {off}");
            }
        }
    }

    #[test]
    fn merging_and_cutting_keep_the_picture() {
        for seed in 0..60 {
            let p = project(&mut Dice(seed));
            let end = p.shots[0].range().end;
            let before: Vec<_> = (0..end).map(|f| see(&p, f)).collect();
            // Cut in two.
            let mut q = p.clone();
            if let Some(second) = q.shot_mut(0).split_at(4.min(end - 1)) {
                q.shots.push(Arc::new(second));
                for f in 4..end.min(9) {
                    let now = render::compose(&q, &q.shots[1], f - 4, false);
                    assert!(apart(&now, &before[f as usize]) <= 1, "seed {seed}, cut, frame {f}");
                }
            }
            // All in one folder, made one layer.
            let mut q = p.clone();
            let shot = q.shot_mut(0);
            let all: Vec<usize> = (0..shot.layers.len()).collect();
            let top = all.len() - 1;
            if shot.merge_layers(&all, CANVAS).is_none() && !shot.flatten_folder(top, CANVAS) {
                continue;
            }
            assert_eq!(q.shots[0].layers.len(), 1);
            for (f, b) in before.iter().enumerate() {
                let off = apart(&see(&q, f as u32), b);
                assert!(off <= 3, "seed {seed}, merged, frame {f}: {off}");
            }
        }
    }

    #[test]
    fn a_new_drawing_every_few_frames() {
        let mut p = Project::new("p", 160, 150, 24.0);
        let image = blocks(&mut Dice(5));
        let mut l =
            Layer::with_instances("a", 2, vec![Instance::new(image.clone(), 5), Instance::new(image.clone(), 7)]);
        l.instances[1].mark = Mark::Key;
        l.motion.add_key(4);
        l.motion.set_pose(10, &Pose { x: 60.0, ..Pose::default() });
        p.shot_mut(0).layers = vec![Arc::new(l)];
        let mut q = p.clone();
        let count = q.shots[0].count_baked(&[0], how(&p, 2));
        assert_eq!(q.shot_mut(0).bake_motion(&[0], how(&p, 2), CANVAS), 1);
        let l = &q.shots[0].layers[0];
        // On twos while it moves, cut where it was cut, held where it rests.
        let lens: Vec<u32> = l.instances.iter().map(|i| i.len).collect();
        assert_eq!((l.start, lens, count), (2, vec![4, 1, 2, 2, 3], 5));
        assert_eq!(l.instances[0].image.rev(), image.rev(), "nothing to change");
        assert_eq!(l.instances.iter().map(|i| i.mark).filter(|m| *m == Mark::Key).count(), 1);
        assert_eq!(l.instances[2].mark, Mark::Key);
        assert!(l.motion.is_still());
        assert!(l.instances[4].image.same_pixels(&image.translated(60, 0)));
        // Whole again with a fade.
        let mut q = p.clone();
        let m = &mut q.shot_mut(0).layer_mut(0).motion;
        m.set_pose(10, &Pose { x: 60.0, opacity: 0.0, ..Pose::default() });
        let mut r = q.clone();
        q.shot_mut(0).bake_motion(&[0], how(&p, 1), CANVAS);
        assert!(q.shots[0].layers[0].motion.stays() && q.shots[0].layers[0].motion.is_keyed());
        r.shot_mut(0).bake_motion(&[0], Baking { fades: true, ..how(&p, 1) }, CANVAS);
        assert!(r.shots[0].layers[0].motion.is_still());
        assert!(r.shots[0].layers[0].instances.last().unwrap().image.is_blank());
        for f in 0..14 {
            assert!(apart(&see(&q, f), &see(&r, f)) <= 1, "frame {f}");
        }
    }

    #[test]
    fn colours_go_with_their_lines() {
        // A ring of line with a dab of colour inside.
        let ring = |x: i32, y: i32| {
            (10..50).contains(&x) && (10..50).contains(&y) && !((13..47).contains(&x) && (13..47).contains(&y))
        };
        let all = IRect::from_size(60, 60);
        let px = |f: &dyn Fn(i32, i32) -> bool, c: Px| -> Arc<Image> {
            let px: Vec<Px> = (0..3600).map(|i| if f(i % 60, i / 60) { c } else { [0; 4] }).collect();
            Arc::new(Image::from_pixels(all, &px))
        };
        let mut lines = Layer::with_instances("lines", 0, vec![Instance::new(px(&ring, [0, 0, 0, 255]), 8)]);
        lines.motion.add_key(0);
        lines.motion.set_pose(6, &Pose { x: 90.0, y: 12.0, ..Pose::default() });
        let dab = px(&|x, y| (28..32).contains(&x) && (28..32).contains(&y), [255, 0, 0, 255]);
        let mut colour = Layer::with_instances("colour", 0, vec![Instance::new(dab, 8)]);
        colour.coloring = Some(Coloring::new(vec![lines.id]));
        let mut p = Project::new("p", 160, 150, 24.0);
        p.shot_mut(0).layers = vec![Arc::new(colour), Arc::new(lines)];
        let before: Vec<_> = (0..8).map(|f| see(&p, f)).collect();
        assert_eq!(before[7][(30 + 12) * 160 + 30 + 90], [255, 0, 0, 255]);
        let mut q = p.clone();
        assert_eq!(q.shot_mut(0).bake_motion(&[1], how(&p, 1), CANVAS), 2, "lines and colour");
        assert!(q.shots[0].layers[0].coloring.is_some(), "still filled in by itself");
        let mut r = p.clone();
        assert_eq!(r.shot_mut(0).bake_motion(&[0], how(&p, 1), CANVAS), 1, "the colour alone");
        assert!(r.shots[0].layers[0].coloring.is_none() && r.shots[0].layers[1].motion.is_keyed());
        // In a folder that moves while its lines are elsewhere.
        let mut t = p.clone();
        let list = &mut t.shot_mut(0).layers;
        Arc::make_mut(&mut list[0]).depth = 1;
        let mut folder = Layer::folder("f");
        folder.motion.set_pose(0, &Pose { y: 20.0, ..Pose::default() });
        list.insert(1, Arc::new(folder));
        let there: Vec<_> = (0..8).map(|f| see(&t, f)).collect();
        assert_eq!(t.shot_mut(0).bake_motion(&[1], how(&p, 1), CANVAS), 1);
        assert!(t.shots[0].layers[0].coloring.is_none() && t.shots[0].layers[1].motion.is_still());
        let mut s = p.clone();
        assert!(s.shot_mut(0).merge_down(1, CANVAS));
        assert!(s.shots[0].layers[0].instances.len() == 1 && s.shots[0].layers[0].motion.is_keyed(), "moves on");
        for (f, b) in before.iter().enumerate() {
            // In between, edges are filled a little differently.
            let now = see(&q, f as u32);
            let middle = (30 + (12.0 * p.shots[0].layers[1].motion.pose(f as i32).x / 90.0) as usize) * 160
                + 30
                + p.shots[0].layers[1].motion.pose(f as i32).x as usize;
            assert!(apart(&now, b) <= 2 || (![0, 6, 7].contains(&f) && now[middle] == b[middle]), "frame {f}");
            assert!(apart(&see(&s, f as u32), b) <= 2, "frame {f}");
            assert!(apart(&see(&r, f as u32), b) <= 2, "frame {f}");
            assert!(apart(&see(&t, f as u32), &there[f]) <= 2, "frame {f}");
        }
    }
}

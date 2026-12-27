//! Looks to begin with. Each is a chain of ordinary nodes, to be changed or
//! taken apart like any others.

use super::{Kind, Look, Node, STEP};

type Numbers = &'static [(&'static str, f32)];
type Colours = &'static [(&'static str, [f32; 3])];

pub struct Starter {
    pub name: &'static str,
    pub tip: &'static str,
    steps: &'static [(Kind, Numbers, Colours)],
}

pub const STARTERS: &[Starter] = &[
    Starter {
        name: "Cinema",
        tip: "Wide bars, blue streaks from lights, soft edges and fine grain",
        steps: &[
            (Kind::Balance, &[], &[("shadows", [0.45, 0.50, 0.56]), ("lights", [0.54, 0.50, 0.46])]),
            (Kind::Glow, &[("size", 80.0), ("strength", 45.0)], &[]),
            (Kind::Glare, &[("type", 1.0), ("from", 99.0), ("length", 900.0), ("strength", 55.0)], &[]),
            (Kind::Fringes, &[("size", 5.0)], &[]),
            (Kind::Vignette, &[("strength", 40.0)], &[]),
            (Kind::FilmGrain, &[("stock", 0.0), ("colours", 40.0)], &[]),
            (Kind::Letterbox, &[], &[]),
        ],
    },
    Starter {
        name: "Night",
        tip: "Day turned into moonlight, with glowing lights",
        steps: &[
            (Kind::Adjust, &[("exposure", -1.1), ("saturation", -35.0), ("warmth", -30.0)], &[]),
            (Kind::Balance, &[], &[("shadows", [0.42, 0.47, 0.62]), ("lights", [0.47, 0.50, 0.55])]),
            (Kind::Glow, &[("from", 45.0), ("size", 90.0), ("strength", 80.0)], &[]),
            (Kind::Vignette, &[("open", 60.0), ("soft", 90.0), ("strength", 65.0)], &[("colour", [0.01, 0.02, 0.07])]),
            (Kind::FilmGrain, &[("stock", 1.0), ("colours", 0.0), ("amount", 60.0)], &[]),
        ],
    },
    Starter {
        name: "Golden hour",
        tip: "Low, warm sun with rays and dust in the air",
        steps: &[
            (
                Kind::Balance,
                &[],
                &[("shadows", [0.52, 0.47, 0.53]), ("middle", [0.55, 0.50, 0.44]), ("lights", [0.56, 0.51, 0.42])],
            ),
            (Kind::Haze, &[("type", 1.0), ("amount", 40.0), ("from", 20.0)], &[("colour", [1.0, 0.80, 0.55])]),
            (
                Kind::Rays,
                &[("x", 85.0), ("y", 5.0), ("from", 65.0), ("strength", 60.0)],
                &[("colour", [1.0, 0.85, 0.60])],
            ),
            (Kind::Glow, &[("type", 1.0), ("size", 90.0), ("strength", 45.0)], &[]),
            (Kind::Vignette, &[("strength", 35.0)], &[("colour", [0.16, 0.05, 0.02])]),
        ],
    },
    Starter {
        name: "Misty morning",
        tip: "Cool, pale and quiet, with mist on the ground",
        steps: &[
            (Kind::Adjust, &[("contrast", -12.0), ("saturation", -25.0), ("warmth", -10.0)], &[]),
            (Kind::Haze, &[("type", 1.0), ("amount", 75.0), ("from", 25.0), ("uneven", 50.0)], &[]),
            (Kind::Glow, &[("type", 1.0), ("size", 120.0), ("strength", 55.0)], &[]),
        ],
    },
    Starter {
        name: "Dream",
        tip: "Soft light all over and colours that come apart at the edges",
        steps: &[
            (Kind::Adjust, &[("exposure", 0.15), ("contrast", -10.0), ("saturation", 12.0)], &[]),
            (Kind::Glow, &[("type", 1.0), ("size", 160.0), ("strength", 90.0)], &[]),
            (Kind::Focus, &[("type", 1.0), ("size", 26.0), ("sharp", 55.0), ("fall", 70.0), ("y", 50.0)], &[]),
            (Kind::Fringes, &[("size", 12.0)], &[]),
            (Kind::Vignette, &[("open", 70.0), ("strength", 45.0)], &[("colour", [0.95, 0.90, 1.0])]),
        ],
    },
    Starter {
        name: "Silent film",
        tip: "Black and white from the 1920s: worn, unsteady and nearly square",
        steps: &[
            (Kind::Adjust, &[("exposure", 0.45), ("contrast", 12.0)], &[]),
            (Kind::Glow, &[("type", 1.0), ("size", 50.0), ("strength", 50.0)], &[]),
            (Kind::FilmGrain, &[("stock", 10.0)], &[]),
            (Kind::OldFilm, &[("dust", 55.0), ("scratches", 60.0), ("flicker", 60.0), ("weave", 5.0)], &[]),
            (Kind::Vignette, &[("open", 65.0), ("soft", 80.0), ("strength", 60.0)], &[]),
            (Kind::Letterbox, &[("format", 3.0), ("round", 50.0), ("soft", 14.0)], &[]),
        ],
    },
    Starter {
        name: "Home movie",
        tip: "8 mm film from the attic: grainy, worn, held by hand",
        steps: &[
            (Kind::Shake, &[("amount", 9.0), ("turn", 0.3), ("cover", 1.0)], &[]),
            (Kind::Glow, &[("type", 2.0), ("size", 40.0), ("strength", 60.0)], &[]),
            (Kind::FilmGrain, &[("stock", 6.0)], &[]),
            (Kind::OldFilm, &[("dust", 35.0), ("scratches", 25.0), ("flicker", 40.0), ("weave", 4.0)], &[]),
            (Kind::Letterbox, &[("format", 3.0), ("round", 90.0), ("soft", 24.0)], &[]),
        ],
    },
    Starter {
        name: "Television",
        tip: "A tube with lines and round glass",
        steps: &[
            (Kind::Adjust, &[("contrast", 12.0), ("saturation", 15.0)], &[]),
            (Kind::Glow, &[("from", 55.0), ("size", 30.0), ("strength", 50.0)], &[]),
            (Kind::OldScreen, &[("bend", 45.0)], &[]),
        ],
    },
    Starter {
        name: "Video tape",
        tip: "A camcorder and a tape that was played too often",
        steps: &[
            (Kind::FilmGrain, &[("stock", 14.0)], &[]),
            (
                Kind::OldScreen,
                &[
                    ("tape", 70.0),
                    ("lines", 18.0),
                    ("dots", 0.0),
                    ("bend", 0.0),
                    ("shift", 3.0),
                    ("smear", 110.0),
                    ("noise", 22.0),
                ],
                &[],
            ),
        ],
    },
    Starter {
        name: "Comic",
        tip: "A few flat colours, printed with dots",
        steps: &[
            (Kind::Adjust, &[("contrast", 15.0), ("saturation", 25.0)], &[]),
            (Kind::Posterise, &[("steps", 6.0)], &[]),
            (Kind::Halftone, &[("mode", 2.0), ("size", 12.0), ("strength", 45.0)], &[]),
        ],
    },
    Starter {
        name: "Manga",
        tip: "Black ink on white paper, with screentone for the shades",
        steps: &[
            (Kind::Adjust, &[("saturation", -100.0), ("contrast", 10.0), ("exposure", 1.0)], &[]),
            (
                Kind::Halftone,
                &[("mode", 0.0), ("size", 8.0), ("contrast", 25.0)],
                &[("ink", [0.05, 0.05, 0.06]), ("paper", [1.0, 1.0, 1.0])],
            ),
        ],
    },
    Starter {
        name: "Painted",
        tip: "Thick paint with the marks of a brush",
        steps: &[
            (Kind::Painterly, &[("size", 9.0), ("marks", 45.0)], &[]),
            (Kind::Sharpen, &[("amount", 40.0), ("clarity", 25.0), ("size", 3.0)], &[]),
        ],
    },
];

impl Starter {
    fn nodes(&self) -> Vec<Node> {
        let node = |(kind, numbers, colours): &(Kind, Numbers, Colours)| {
            let mut n = Node::new(*kind, [0.0; 2]);
            numbers.iter().for_each(|(k, v)| n.set_number(k, *v));
            colours.iter().for_each(|(k, v)| n.set_colour(k, *v));
            n
        };
        self.steps.iter().map(node).collect()
    }
}

impl Look {
    /// Puts nodes between the output and what leads to it. Returns their ids.
    pub fn put_on_top(&mut self, starter: &Starter) -> Vec<u64> {
        let nodes = starter.nodes();
        let out = match self.output() {
            Some(n) => n.id,
            None => self.add(Node::new(Kind::Output, [STEP[0], 0.0])),
        };
        let mut at = self.node(out).expect("it is there").pos;
        let mut last = self.input(out, 0).map(|l| l.from);
        // New looks have a gap before the output.
        if let Some(n) = last.and_then(|id| self.node(id)) {
            at[0] = at[0].min(n.pos[0] + STEP[0]);
        }
        let mut ids = Vec::new();
        for (i, mut n) in nodes.into_iter().enumerate() {
            n.pos = [at[0] + i as f32 * STEP[0], at[1]];
            let id = self.add(n);
            last.map(|from| self.connect(from, id, 0));
            (last, _) = (Some(id), ids.push(id));
        }
        last.map(|from| self.connect(from, out, 0));
        self.node_mut(out).expect("it is there").pos[0] = at[0] + ids.len() as f32 * STEP[0];
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::super::{picture, Scene, Value};
    use super::*;
    use crate::doc::{Instance, Layer, Project};
    use crate::geom::IRect;
    use crate::image::Image;
    use crate::keyed::Keyed;
    use std::sync::Arc;

    #[test]
    fn starters_say_what_they_mean() {
        for s in STARTERS {
            for ((kind, numbers, colours), n) in s.steps.iter().zip(s.nodes()) {
                for (key, v) in *numbers {
                    let p = kind.spec().params.iter().find(|p| p.key == *key);
                    let p = p.unwrap_or_else(|| panic!("{}: {} has no {key}", s.name, kind.spec().name));
                    // Within bounds, and not simply what it is anyway.
                    assert_eq!(n.value(key).unwrap().clone().sane(&p.what), Value::Number(Keyed::new(*v)), "{key}");
                }
                for (key, v) in *colours {
                    assert_eq!(n.value(key), Some(&Value::Colour(Keyed::new(*v))), "{}: {key}", s.name);
                }
            }
            assert!(!s.tip.ends_with('.') && STARTERS.iter().filter(|o| o.name == s.name).count() == 1);
        }
    }

    #[test]
    fn every_starter_changes_the_picture() {
        let mut p = Project::new("p", 192, 108, 24.0);
        let mut img = Image::from_pixels(IRect::new(0, 0, 192, 108), &vec![[120, 140, 170, 255]; 192 * 108]);
        for (x, c) in [(20, [255, 240, 200, 255]), (90, [200, 60, 50, 255]), (140, [30, 30, 60, 255])] {
            let block = Image::from_pixels(IRect::new(x, 30, x + 30, 80), &vec![c; 1500]);
            img = crate::transform::paste(&img, &block);
        }
        p.shot_mut(0).layers = vec![Arc::new(Layer::with_instances("a", 0, vec![Instance::new(Arc::new(img), 5)]))];
        let plain = picture(&Scene::new(&p, &p.shots[0], 0)).unwrap();
        for s in STARTERS {
            let mut look = Look::for_shot("l", &p.shots[0]);
            let before = look.nodes.len();
            let ids = look.put_on_top(s);
            assert_eq!(look.nodes.len(), before + ids.len());
            assert_eq!(look.input(look.output().unwrap().id, 0).unwrap().from, *ids.last().unwrap());
            let mut p = p.clone();
            p.shot_mut(0).look = Some(look.id);
            p.looks.push(Arc::new(look));
            let new = picture(&Scene::new(&p, &p.shots[0], 0)).unwrap();
            let off = |(a, b): (&[f32; 4], &[f32; 4])| (0..3).map(|i| (a[i] - b[i]).abs()).sum::<f32>();
            let off = plain.px.iter().zip(&new.px).map(off).sum::<f32>() / plain.px.len() as f32;
            assert!(off > 0.02, "{}: {off}", s.name);
            assert!(new.px.iter().all(|p| p.iter().all(|v| v.is_finite()) && p[3] > 0.99), "{}", s.name);
        }
    }
}

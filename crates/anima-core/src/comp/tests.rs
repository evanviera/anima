use super::*;
use crate::camera::Pose;
use crate::doc::{Group, Instance, Layer};
use crate::geom::IRect;
use crate::image::Image;
use crate::keyed::Ease;
use crate::pic::{Pic, CLEAR};
use crate::render;
use std::sync::atomic::AtomicBool;

const W: i32 = 160;
const H: i32 = 100;
const RED: Px = [255, 0, 0, 255];
const GREEN: Px = [0, 255, 0, 255];
const BLUE: Px = [0, 0, 255, 255];
const WHITE: Px = [255; 4];
const GREY: Px = [128, 128, 128, 255];

fn paint(name: &str, parts: &[(Px, IRect)]) -> Layer {
    let mut img = Image::new();
    for (c, r) in parts {
        img = crate::transform::paste(&img, &Image::from_pixels(*r, &vec![*c; r.area()]));
    }
    let mut l = Layer::with_instances(name, 0, vec![Instance::new(Arc::new(img), 100)]);
    l.name = name.into();
    l
}
fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> IRect {
    IRect::new(x0, y0, x1, y1)
}
/// A block in the middle, away from the edges.
const BLOCK: IRect = IRect::new(60, 30, 100, 70);

/// A project with these layers, each going into one socket of the node.
fn setup(node: Node, layers: Vec<Layer>) -> Project {
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    p.shot_mut(0).layers = layers.into_iter().map(Arc::new).collect();
    let mut look = Look::empty("look");
    let id = look.add(node);
    for (i, l) in p.shots[0].layers.iter().enumerate() {
        let from = look.add(Node::layers(Source::Layer(l.name.clone()), [0.0; 2]));
        assert!(look.connect(from, id, i));
    }
    let out = look.add(Node::new(Kind::Output, [0.0; 2]));
    assert!(look.connect(id, out, 0));
    p.shot_mut(0).look = Some(look.id);
    p.looks.push(Arc::new(look));
    p
}
fn at_frame(p: &Project, frame: u32) -> Pic {
    picture(&Scene { paper: false, ..Scene::new(p, &p.shots[0], frame) }).unwrap()
}
/// The result of one node with its values set by `f`.
fn run(kind: Kind, layers: Vec<Layer>, f: impl Fn(&mut Node)) -> Pic {
    let mut n = Node::new(kind, [0.0; 2]);
    f(&mut n);
    at_frame(&setup(n, layers), 0)
}
fn block(c: Px) -> Vec<Layer> {
    vec![paint("a", &[(c, BLOCK)])]
}
fn near(a: [f32; 4], b: [f32; 4], by: f32) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= by)
}
#[track_caller]
fn is(p: &Pic, x: i32, y: i32, want: [f32; 4]) {
    assert!(near(p.at(x, y), want, 0.012), "at {x}, {y}: {:?} instead of {want:?}", p.at(x, y));
}
const R: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const B: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[test]
fn the_list_of_nodes_is_in_order() {
    for (i, s) in SPECS.iter().enumerate() {
        assert_eq!(s.kind as usize, i, "{}", s.id);
        assert_eq!(Kind::from_id(s.id), Some(s.kind));
        for (i, p) in s.params.iter().enumerate() {
            assert!(s.params[..i].iter().all(|o| o.key != p.key), "{} {}", s.id, p.key);
            let v = Value::default_for(&p.what);
            assert_eq!(v.clone().sane(&p.what), v, "{} {}", s.id, p.key);
        }
        // Everything one can point at says what it is for.
        let sockets = s.inputs.iter().map(|i| (i.name, i.tip));
        let texts = sockets.chain(s.params.iter().map(|p| (p.label, p.tip))).chain([(s.name, s.tip)]);
        for (name, tip) in texts.chain((s.kind != Kind::Output).then_some(("the result", s.output))) {
            assert!(tip.len() >= 4 && !tip.ends_with('.') && !tip.contains("  "), "{}, {name}: “{tip}”", s.name);
        }
        assert!(
            !s.fades
                || (s.params.iter().any(|p| p.key == "strength") && s.inputs.last().is_some_and(|i| i.name == "Mask"))
        );
    }
    assert_eq!(SPECS.len(), 54, "the reroute and both nodes for groups among them");
}

#[test]
fn layers_shows_a_group_a_layer_or_everything() {
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    let (bg, fg) = (p.groups[0].id, p.groups[2].id);
    let mut folder = Layer::folder("Folder");
    folder.group = Some(bg);
    let mut inner = paint("inner", &[(RED, rect(0, 0, 40, 100))]);
    inner.depth = 1;
    let mut clipped = paint("shade", &[(BLUE, rect(0, 0, 160, 20))]);
    clipped.clip = true;
    clipped.depth = 1;
    let mut front = paint("front", &[(GREEN, rect(80, 0, 120, 100))]);
    front.group = Some(fg);
    let loose = paint("loose", &[(GREY, rect(140, 0, 160, 100))]);
    p.shot_mut(0).layers = [inner, clipped, folder, front, loose].map(Arc::new).into();
    let show = |source: Source, paper: bool| {
        let mut p = p.clone();
        let mut l = Look::empty("l");
        let mut n = Node::layers(source, [0.0; 2]);
        n.set_number("paper", paper as u8 as f32);
        let n = l.add(n);
        let o = l.add(Node::new(Kind::Output, [0.0; 2]));
        l.connect(n, o, 0);
        p.shot_mut(0).look = Some(l.id);
        p.looks.push(Arc::new(l));
        let px = at_frame(&p, 0).to_px();
        [(10, 50), (10, 10), (50, 10), (100, 50), (150, 50)].map(|(x, y)| px[y * W as usize + x])
    };
    let no = [0; 4];
    assert_eq!(show(Source::Shot, false), [RED, BLUE, no, GREEN, GREY]);
    assert_eq!(show(Source::Group(bg), false), [RED, BLUE, no, no, no], "clipped layers go with their base");
    assert_eq!(show(Source::Group(fg), false), [no, no, no, GREEN, no]);
    assert_eq!(show(Source::Rest, false), [no, no, no, no, GREY]);
    assert_eq!(show(Source::Layer("front".into()), false), [no, no, no, GREEN, no]);
    assert_eq!(show(Source::Layer("Folder".into()), false), [RED, BLUE, no, no, no]);
    assert_eq!(show(Source::Layer("gone".into()), false), [no; 5]);
    assert_eq!(show(Source::Group(bg), true), [RED, BLUE, no, no, no], "no paper when there should be none");
}

/// 2 x 1 pixels: red, blue.
fn small_picture() -> Arc<File> {
    let mut bytes = Vec::new();
    use image::ImageEncoder;
    let px: Vec<u8> = [RED, BLUE].concat();
    image::codecs::png::PngEncoder::new(&mut bytes).write_image(&px, 2, 1, image::ExtendedColorType::Rgba8).unwrap();
    Arc::new(File::new("small.png", bytes))
}

#[test]
fn pictures_are_laid_out() {
    let with = |fit: f32, size: f32, frame: u32, files: Vec<Arc<File>>| {
        let mut n = Node::new(Kind::Picture, [0.0; 2]);
        n.set("files", Value::Pictures(files));
        n.set_number("fit", fit);
        n.set_number("size", size);
        n.set_number("after", 2.0);
        n.set_number("hold", 2.0);
        at_frame(&setup(n, vec![]), frame)
    };
    let one = || vec![small_picture()];
    let p = with(0.0, 100.0, 0, one()); // 200 x 100, so 20 are cut off left and right
    is(&p, 10, 50, R);
    is(&p, 150, 50, B);
    let p = with(1.0, 100.0, 0, one()); // 160 x 80
    is(&p, 20, 5, CLEAR);
    is(&p, 20, 50, R);
    let p = with(2.0, 1000.0, 0, one()); // 20 x 10 in the middle
    is(&p, 74, 50, R);
    is(&p, 86, 50, B);
    is(&p, 50, 50, CLEAR);
    let p = with(3.0, 1000.0, 0, one()); // tiles of 20 x 10
    for i in 0..8 {
        assert!(near(p.at(4 + i * 20, 33), R, 0.06) && near(p.at(14 + i * 20, 77), B, 0.06));
    }
    let two = || vec![small_picture(), Arc::new(File::new("broken.png", vec![1, 2, 3]))];
    is(&with(0.0, 100.0, 1, two()), 10, 50, R);
    is(&with(0.0, 100.0, 2, two()), 10, 50, CLEAR);
    is(&with(0.0, 100.0, 4, two()), 10, 50, CLEAR);
    is(&with(0.0, 100.0, 0, vec![]), 10, 50, CLEAR);
}

#[test]
fn colours_are_even_or_gradients() {
    let go = |kind: f32| {
        run(Kind::Colour, vec![], |n| {
            n.set_number("type", kind);
            n.set_colour("a", [1.0, 0.0, 0.0]);
            n.set_colour("b", [0.0, 0.0, 1.0]);
            n.set_number("angle", 0.0);
        })
    };
    is(&go(0.0), 3, 3, R);
    let p = go(1.0);
    is(&p, 0, 50, R);
    is(&p, 159, 10, B);
    is(&p, 80, 50, [0.5, 0.0, 0.5, 1.0]);
    let p = go(2.0);
    is(&p, 80, 50, R);
    is(&p, 0, 0, B);
}

#[test]
fn noise_covers_more_or_less_and_moves() {
    let node = |f: &dyn Fn(&mut Node)| {
        let mut n = Node::new(Kind::Noise, [0.0; 2]);
        n.set_number("size", 40.0);
        f(&mut n);
        setup(n, vec![])
    };
    let mean = |p: &Pic| p.px.iter().map(|p| p[3]).sum::<f32>() / p.px.len() as f32;
    let amount = |a: f32| mean(&at_frame(&node(&|n| n.set_number("amount", a)), 0));
    assert_eq!((amount(0.0), amount(100.0)), (0.0, 1.0));
    assert!(amount(30.0) < amount(50.0) && (amount(50.0) - 0.5).abs() < 0.12);
    let still = node(&|_| {});
    assert_eq!(at_frame(&still, 0), at_frame(&still, 9));
    let drift = node(&|n| n.set_number("drift_x", 24.0)); // a pixel each frame
    let (a, b) = (at_frame(&drift, 0), at_frame(&drift, 10));
    assert!(near(a.at(50, 50), b.at(60, 50), 0.01) && a != b);
    assert_ne!(at_frame(&node(&|n| n.set_number("change", 100.0)), 9), at_frame(&still, 9));
    assert_ne!(at_frame(&node(&|n| n.set_number("seed", 4.0)), 0), at_frame(&still, 0));
}

#[test]
fn mix_blends_with_strength_and_mask() {
    let layers = || {
        vec![
            paint("low", &[(RED, rect(0, 0, 100, 100))]),
            paint("top", &[(BLUE, rect(50, 0, 160, 100))]),
            paint("mask", &[(WHITE, rect(0, 0, 160, 50))]),
        ]
    };
    let p = run(Kind::Mix, layers(), |_| {});
    is(&p, 20, 20, R);
    is(&p, 70, 20, B);
    is(&p, 70, 80, R);
    is(&p, 130, 20, B);
    is(&p, 130, 80, CLEAR);
    let p = run(Kind::Mix, layers(), |n| n.set_number("strength", 50.0));
    is(&p, 70, 20, [0.5, 0.0, 0.5, 1.0]);
    let p = run(Kind::Mix, layers(), |n| n.set_number("inside", 1.0));
    is(&p, 130, 20, CLEAR);
    let mode = BlendMode::Add.index() as f32;
    let p = run(Kind::Mix, layers(), |n| n.set_number("mode", mode));
    is(&p, 70, 20, [1.0, 0.0, 1.0, 1.0]);
    // With one side missing the other is left.
    is(&run(Kind::Mix, vec![paint("low", &[(RED, BLOCK)])], |_| {}), 80, 50, R);
}

#[test]
fn mask_shows_and_hides() {
    let layers = || {
        vec![
            paint("a", &[(RED, rect(0, 0, 160, 100))]),
            paint("s", &[(GREY, rect(0, 0, 80, 50)), (WHITE, rect(0, 50, 80, 100))]),
        ]
    };
    let p = run(Kind::Mask, layers(), |_| {});
    is(&p, 40, 25, R);
    is(&p, 120, 25, CLEAR);
    let p = run(Kind::Mask, layers(), |n| n.set_number("invert", 1.0));
    is(&p, 40, 25, CLEAR);
    is(&p, 120, 25, R);
    let p = run(Kind::Mask, layers(), |n| n.set_number("by", 1.0));
    is(&p, 40, 25, [0.5, 0.0, 0.0, 0.5]);
    is(&p, 40, 75, R);
    let p = run(Kind::Mask, layers(), |n| n.set_number("soft", 20.0));
    assert!((p.at(80, 50)[3] - 0.5).abs() < 0.05 && p.at(70, 50)[3] > 0.6 && p.at(90, 50)[3] < 0.4);
    let p = run(Kind::Mask, layers(), |n| n.set_number("strength", 25.0));
    is(&p, 120, 25, [0.75, 0.0, 0.0, 0.75]);
}

#[test]
fn adjust_changes_light_and_colour() {
    let go = |c: Px, key: &str, v: f32| run(Kind::Adjust, block(c), |n| n.set_number(key, v)).at(80, 50);
    let grey = go(GREY, "exposure", 0.0);
    assert!(near(grey, [0.502, 0.502, 0.502, 1.0], 0.002));
    assert!(near(go(GREY, "exposure", 1.0), [0.69, 0.69, 0.69, 1.0], 0.01), "twice the light");
    assert!(go(GREY, "exposure", -2.0)[0] < 0.3);
    assert!(near(go(GREY, "contrast", -100.0), [0.5, 0.5, 0.5, 1.0], 0.01));
    assert!(go([90, 90, 90, 255], "contrast", 50.0)[0] < 0.2);
    let p = go(RED, "saturation", -100.0);
    assert!(near(p, [0.299, 0.299, 0.299, 1.0], 0.01), "{p:?}");
    let p = go([200, 40, 40, 255], "hue", 120.0);
    assert!(p[1] > p[0] && p[1] > p[2], "red to green: {p:?}");
    let p = go(GREY, "warmth", 50.0);
    assert!(p[0] > p[1] && p[1] > p[2]);
    // Opacity stays.
    assert!((go([60, 60, 60, 128], "exposure", 2.0)[3] - 0.502).abs() < 0.01);
}

#[test]
fn curves_bend_values() {
    let line = || vec![(0.0, 0.0), (1.0, 1.0)];
    let mut all = Value::Curves(Box::new([vec![(0.0, 1.0), (1.0, 0.0)], line(), line(), line()]));
    let p = run(Kind::Curves, block(RED), |n| n.set("curves", all.clone()));
    is(&p, 80, 50, [0.0, 1.0, 1.0, 1.0]);
    all = Value::Curves(Box::new([line(), vec![(0.0, 0.0), (1.0, 0.5)], line(), line()]));
    let p = run(Kind::Curves, block(WHITE), |n| n.set("curves", all.clone()));
    is(&p, 80, 50, [0.5, 1.0, 1.0, 1.0]);
    // Smooth through its points without swinging past them.
    let c = vec![(0.0, 0.0), (0.3, 0.1), (0.4, 0.9), (1.0, 1.0)];
    let v: Vec<f32> = (0..=100).map(|i| curve_at(&c, i as f32 / 100.0)).collect();
    assert!((v[30] - 0.1).abs() < 1e-5 && (v[40] - 0.9).abs() < 1e-5);
    assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-6) && v.iter().all(|v| (0.0..=1.0).contains(v)));
}

#[test]
fn colour_balance_tints_by_brightness() {
    let dark = [40, 40, 40, 255];
    let light = [220, 220, 220, 255];
    let go = |c: Px, key: &str| run(Kind::Balance, block(c), |n| n.set_colour(key, [0.3, 0.4, 0.9])).at(80, 50);
    let blue = |p: [f32; 4]| p[2] - p[0];
    assert!(blue(go(dark, "shadows")) > 0.2 && blue(go(light, "shadows")) < 0.05);
    assert!(blue(go(light, "lights")) > 0.1 && blue(go(dark, "lights")) < 0.05);
    assert!(blue(go(GREY, "middle")) > 0.2);
    let p = go(GREY, "middle");
    assert!((0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2] - 0.502).abs() < 0.01, "as bright as before");
    assert!(near(run(Kind::Balance, block(dark), |_| {}).at(80, 50), [0.157, 0.157, 0.157, 1.0], 0.002));
}

#[test]
fn gradient_map_and_flat_colour_replace_colours() {
    let stops = Value::Gradient(vec![(0.0, [0.0, 0.0, 1.0]), (0.5, [1.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 0.0])]);
    let go = |c: Px| run(Kind::GradientMap, block(c), |n| n.set("gradient", stops.clone())).at(80, 50);
    assert!(near(go([0, 0, 0, 255]), B, 0.01));
    assert!(near(go([127, 127, 127, 255]), R, 0.02));
    assert!(near(go(WHITE), [1.0, 1.0, 0.0, 1.0], 0.01));
    let flat = |c: Px| run(Kind::Flat, block(c), |n| n.set_colour("colour", [0.0, 0.0, 1.0]));
    is(&flat(RED), 80, 50, B);
    is(&flat(RED), 10, 10, CLEAR);
    assert!(near(flat([100, 0, 0, 100]).at(80, 50), [0.0, 0.0, 0.392, 0.392], 0.01));
}

#[test]
fn colours_are_selected_and_swapped() {
    let layers = || {
        vec![paint(
            "a",
            &[(RED, rect(0, 0, 50, 100)), (GREEN, rect(50, 0, 100, 100)), ([225, 20, 20, 255], rect(100, 0, 160, 100))],
        )]
    };
    let p = run(Kind::SelectColour, layers(), |n| n.set_number("soft", 0.0));
    is(&p, 20, 20, R);
    is(&p, 70, 20, CLEAR);
    assert!(p.at(120, 20)[3] > 0.99, "similar enough");
    let p = run(Kind::SelectColour, layers(), |n| n.set_number("invert", 1.0));
    is(&p, 20, 20, CLEAR);
    is(&p, 70, 20, [0.0, 1.0, 0.0, 1.0]);

    let night = Value::Palette(vec![([255, 0, 0], [40, 0, 60]), ([0, 255, 0], [0, 30, 80])]);
    let p = run(Kind::ReplaceColour, layers(), |n| n.set("palette", night.clone()));
    is(&p, 20, 20, [0.157, 0.0, 0.235, 1.0]);
    is(&p, 70, 20, [0.0, 0.118, 0.314, 1.0]);
    // Edges between two colours get the mix of the new ones.
    let mixed = [128, 127, 0, 255];
    let p = run(Kind::ReplaceColour, block(mixed), |n| n.set("palette", night.clone()));
    is(&p, 80, 50, [0.078, 0.059, 0.275, 1.0]);
    // So do edges with black lines, and other colours stay.
    let p = run(Kind::ReplaceColour, block([128, 0, 0, 255]), |n| n.set("palette", night.clone()));
    is(&p, 80, 50, [0.078, 0.0, 0.118, 1.0]);
    let p = run(Kind::ReplaceColour, block([230, 200, 90, 255]), |n| n.set("palette", night.clone()));
    is(&p, 80, 50, [0.902, 0.784, 0.353, 1.0]);
}

#[test]
fn tone_and_highlight_stay_on_the_character() {
    let layers = |n: usize| {
        let mut l = block(GREY);
        l.push(paint("tone", &[(RED, rect(40, 0, 80, 100))]));
        l.push(paint("light", &[(RED, rect(90, 0, 160, 100))]));
        l.truncate(n);
        l
    };
    let set = |n: &mut Node| {
        n.set_colour("tone", [0.0; 3]);
        n.set_colour("light", [1.0; 3]);
        ["tone_soft", "light_soft"].iter().for_each(|k| n.set_number(k, 0.0));
        ["tone_strength", "light_strength"].iter().for_each(|k| n.set_number(k, 50.0));
    };
    let p = run(Kind::Tone, layers(3), set);
    is(&p, 70, 50, [0.251, 0.251, 0.251, 1.0]);
    is(&p, 85, 50, [0.502, 0.502, 0.502, 1.0]);
    is(&p, 95, 50, [0.751, 0.751, 0.751, 1.0]);
    is(&p, 50, 50, CLEAR);
    is(&p, 120, 50, CLEAR);
    let p = run(Kind::Tone, layers(2), |n| {
        set(n);
        n.set_number("invert", 1.0);
    });
    is(&p, 70, 50, [0.502, 0.502, 0.502, 1.0]);
    is(&p, 95, 50, [0.251, 0.251, 0.251, 1.0]);
    is(&run(Kind::Tone, layers(1), |n| n.set_number("invert", 1.0)), 70, 50, [0.502, 0.502, 0.502, 1.0]);
}

#[test]
fn rim_light_comes_from_one_side() {
    let set = |n: &mut Node| {
        n.set_colour("colour", [1.0; 3]);
        n.set_number("angle", 0.0);
        n.set_number("width", 6.0);
        n.set_number("soft", 0.0);
    };
    let p = run(Kind::Rim, block(BLUE), set);
    is(&p, 97, 50, [1.0; 4]);
    is(&p, 80, 50, B);
    is(&p, 62, 50, B);
    is(&p, 103, 50, CLEAR);
    let p = run(Kind::Rim, block(BLUE), |n| {
        set(n);
        n.set_number("round", 1.0);
    });
    assert!(p.at(61, 50)[0] > 0.5 && p.at(98, 50)[0] > 0.5 && p.at(80, 31)[0] > 0.5 && p.at(80, 50)[0] < 0.01);
}

#[test]
fn shadows_start_at_the_feet() {
    let set = |n: &mut Node| {
        n.set_colour("colour", [0.0; 3]);
        n.set_number("soft", 0.0);
        n.set_number("lean", 45.0);
        n.set_number("height", 50.0);
        n.set_number("strength", 100.0);
    };
    // 40 high, so the shadow is 20 high and its top 40 to the right.
    let p = run(Kind::Shadow, block(RED), set);
    is(&p, 80, 50, R);
    is(&p, 105, 66, [0.0, 0.0, 0.0, 1.0]);
    is(&p, 125, 53, [0.0, 0.0, 0.0, 1.0]);
    is(&p, 125, 47, CLEAR);
    is(&p, 80, 72, CLEAR);
    let p = run(Kind::Shadow, block(RED), |n| {
        set(n);
        n.set_number("height", -50.0);
        n.set_number("lean", 0.0);
        n.set_number("show", 1.0);
        n.set_number("fade", 100.0);
    });
    is(&p, 80, 50, CLEAR);
    assert!(p.at(80, 71)[3] > 0.9 && p.at(80, 88)[3] < 0.12, "falls to the front and fades");
    let p = run(Kind::Shadow, block(RED), |n| {
        set(n);
        n.set_number("feet", 0.0);
        n.set_number("ground", 90.0);
        n.set_number("lean", 0.0);
        n.set_number("show", 1.0);
    });
    is(&p, 80, 65, [0.0, 0.0, 0.0, 1.0]);
    is(&p, 80, 82, CLEAR);
    is(&run(Kind::Shadow, vec![], |_| {}), 5, 5, CLEAR);
}

#[test]
fn glow_comes_from_bright_parts() {
    let two = || vec![paint("a", &[([60, 0, 0, 255], rect(0, 0, 160, 100)), (WHITE, BLOCK)])];
    let p = run(Kind::Glow, two(), |n| n.set_number("size", 20.0));
    assert!(p.at(103, 50)[1] > 0.1 && p.at(103, 50)[1] > p.at(115, 50)[1]);
    assert!(near(p.at(5, 5), [0.235, 0.0, 0.0, 1.0], 0.02));
    let p = run(Kind::Glow, block(WHITE), |n| n.set_number("size", 20.0));
    assert!(p.at(104, 50)[3] > 0.1, "also over nothing");
    let dark = run(Kind::Glow, block([60, 60, 60, 255]), |n| n.set_number("size", 20.0));
    is(&dark, 104, 50, CLEAR);
    let p = run(Kind::Glow, two(), |n| {
        n.set_number("type", 2.0);
        n.set_number("size", 20.0);
    });
    let halo = p.at(103, 50);
    assert!(halo[0] > 0.3 && halo[0] - 0.235 > 2.0 * halo[1] && halo[1] > halo[2], "red: {halo:?}");
    let p = run(Kind::Glow, two(), |n| {
        n.set_number("type", 1.0);
        n.set_number("size", 20.0);
    });
    assert!(p.at(62, 50)[1] < 0.99 && p.at(57, 50)[1] > 0.05, "softer on both sides of an edge");
}

#[test]
fn light_wrap_spills_over_edges() {
    let layers = || vec![paint("a", &[([40, 40, 40, 255], BLOCK)]), paint("b", &[(BLUE, rect(0, 0, 160, 100))])];
    let p = run(Kind::LightWrap, layers(), |n| n.set_number("size", 10.0));
    assert!(p.at(61, 50)[2] > 0.4 && p.at(80, 50)[2] < 0.17 && p.at(61, 50)[0] < 0.17);
    is(&p, 20, 20, CLEAR);
    let p = run(Kind::LightWrap, layers(), |n| n.set_number("together", 1.0));
    is(&p, 20, 20, B);
}

#[test]
fn blurs_soften_in_their_own_way() {
    let go = |kind: f32, size: f32| {
        run(Kind::Blur, block(WHITE), |n| {
            n.set_number("type", kind);
            n.set_number("size", size);
        })
    };
    let p = go(0.0, 16.0);
    assert!((p.at(100, 50)[3] - 0.47).abs() < 0.05 && (p.at(80, 70)[3] - 0.47).abs() < 0.05);
    let p = go(1.0, 20.0);
    assert!((p.at(100, 50)[3] - 0.5).abs() < 0.05 && p.at(108, 50)[3] > 0.0 && p.at(112, 50)[3] == 0.0);
    is(&p, 80, 28, CLEAR);
    is(&p, 80, 32, [1.0; 4]);
    let p = go(2.0, 60.0);
    is(&p, 80, 50, [1.0; 4]);
    assert!((0.1..0.9).contains(&p.at(100, 50)[3]));
    is(&go(0.0, 0.0), 99, 50, [1.0; 4]);
}

#[test]
fn a_full_frame_has_no_dark_edges_when_blurred() {
    // The background goes on past the frame, and that part is used.
    let wide = || vec![paint("a", &[(BLUE, rect(-160, -100, 320, 200))])];
    for (kind, key) in [(Kind::Blur, "size"), (Kind::LensBlur, "size")] {
        let p = run(kind, wide(), |n| n.set_number(key, 30.0));
        for (x, y) in [(0, 0), (159, 0), (80, 50), (0, 99), (159, 99)] {
            is(&p, x, y, B);
        }
    }
    let p = run(Kind::Transform, wide(), |n| n.set_number("x", 60.0));
    is(&p, 0, 50, B);
}

#[test]
fn a_drawing_that_ends_at_the_frame_goes_on_for_blurs() {
    let full = || vec![paint("a", &[(BLUE, rect(0, 0, W, H))])];
    let corners = [(0, 0), (159, 0), (80, 50), (0, 99), (159, 99), (0, 50), (80, 99)];
    for (kind, key) in [(Kind::Blur, "size"), (Kind::LensBlur, "size"), (Kind::Glow, "size"), (Kind::Distort, "amount")]
    {
        let p = run(kind, full(), |n| n.set_number(key, 30.0));
        corners.iter().for_each(|(x, y)| is(&p, *x, *y, B));
    }
    // With white paper in the picture, and one after the other.
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    p.shot_mut(0).layers = full().into_iter().map(Arc::new).collect();
    let mut look = Look::empty("look");
    let mut all = Node::layers(Source::Shot, [0.0; 2]);
    all.set_number("paper", 1.0);
    let ids =
        [all, Node::new(Kind::Blur, [0.0; 2]), Node::new(Kind::Glow, [0.0; 2]), Node::new(Kind::Output, [0.0; 2])]
            .map(|n| look.add(n));
    ids.windows(2).for_each(|w| assert!(look.connect(w[0], w[1], 0)));
    look.node_mut(ids[1]).unwrap().set_number("size", 20.0);
    p.shot_mut(0).look = Some(look.id);
    p.looks.push(Arc::new(look));
    for scale in [1.0, 0.5, 0.31] {
        let pic = picture(&Scene { scale, ..Scene::new(&p, &p.shots[0], 0) }).unwrap();
        let (w, h) = (pic.rect.x1, pic.rect.y1);
        for (x, y) in [(0, 0), (w - 1, 0), (w / 2, h / 2), (0, h - 1), (w - 1, h - 1)] {
            let p = pic.at(x, y);
            assert!(near(p, B, if scale == 0.31 { 0.04 } else { 0.012 }), "{scale}: {p:?} at {x}, {y}");
        }
    }
    // The paper that the camera does see counts.
    let pose = crate::camera::Pose { zoom: 0.5, ..Default::default() };
    p.shot_mut(0).camera.set(0, pose);
    Arc::make_mut(&mut p.looks[0]).node_mut(ids[2]).unwrap().muted = true;
    let pic = picture(&Scene::new(&p, &p.shots[0], 0)).unwrap();
    is(&pic, 0, 0, [1.0; 4]);
    is(&pic, 80, 50, B);
    assert!(pic.at(41, 50)[0] > 0.2, "soft at the edge of the drawing");
}

#[test]
fn nothing_is_made_up_where_it_can_be_seen() {
    let p = run(Kind::Transform, vec![paint("a", &[(BLUE, rect(0, 0, W, H))])], |n| n.set_number("x", 60.0));
    is(&p, 58, 50, [0.0; 4]);
    is(&p, 62, 50, B);
    is(&p, 159, 50, B);
}

#[test]
fn lens_blur_makes_discs() {
    let dot = || vec![paint("a", &[([0, 0, 0, 255], rect(-200, -200, 400, 400)), (WHITE, rect(79, 49, 81, 51))])];
    for (size, by) in [(20.0, 1), (40.0, 2)] {
        let r = (size / 2.0) as i32;
        let p = run(Kind::LensBlur, dot(), |n| n.set_number("size", size));
        let mid = p.at(80, 50)[0];
        assert!(mid > 0.05, "{size}: {mid}");
        assert!((p.at(80 + r - 2 - by, 50)[0] - mid).abs() < 0.04, "{size}: even up to its edge");
        assert!((p.at(80, 50 - r + 2 + by)[0] - mid).abs() < 0.04);
        assert!(p.at(80 + r + 1 + by * 2, 50)[0] < 0.02, "{size}: and nothing after it");
        assert!(p.at(80 + r - 2, 50 + r - 2)[0] < 0.02, "{size}: round");
    }
    let bright = |v: f32| run(Kind::LensBlur, dot(), |n| n.set_number("lights", v)).at(80, 50)[0];
    assert!(bright(100.0) > bright(0.0) * 1.5);
    let six = run(Kind::LensBlur, dot(), |n| {
        n.set_number("size", 24.0);
        n.set_number("shape", 1.0);
    });
    assert!(six.at(90, 50)[0] > 0.05 && six.at(80, 61)[0] < 0.02, "pointed to the side, flat on top");
}

#[test]
fn discs_come_in_many_shapes() {
    let dot = || vec![paint("a", &[([0, 0, 0, 255], rect(-200, -200, 400, 400)), (WHITE, rect(79, 49, 81, 51))])];
    let go = |f: &dyn Fn(&mut Node)| {
        run(Kind::LensBlur, dot(), |n| {
            n.set_number("size", 26.0);
            n.set_number("lights", 100.0);
            f(n);
        })
    };
    let v = |p: &Pic, x: i32, y: i32| p.at(80 + x, 50 + y)[0];
    let ring = go(&|n| n.set_number("shape", 5.0));
    assert!(v(&ring, 0, 0) < 0.02 && v(&ring, 10, 0) > 0.1 && v(&ring, 0, -10) > 0.1, "a hole in the middle");
    let heart = go(&|n| n.set_number("shape", 6.0));
    assert!(v(&heart, 0, -11) < 0.02 && v(&heart, 6, -8) > 0.05 && v(&heart, -6, -8) > 0.05, "two bows on top");
    assert!(v(&heart, 0, 9) > 0.05 && v(&heart, 8, 9) < 0.02, "a point below");
    let star = go(&|n| n.set_number("shape", 7.0));
    assert!(
        v(&star, 0, -10) > 0.05 && v(&star, 0, 0) > 0.05 && v(&star, 7, -10) < 0.02 && v(&star, 0, 10) < 0.02,
        "a point on top"
    );
    let tall = go(&|n| n.set_number("stretch", 200.0));
    assert!(v(&tall, 0, 11) > 0.05 && v(&tall, 11, 0) < 0.02);
    let wide = go(&|n| n.set_number("stretch", 50.0));
    assert!(v(&wide, 0, 11) < 0.02 && v(&wide, 11, 0) > 0.05);
    let rim = go(&|n| n.set_number("rim", 100.0));
    assert!(v(&rim, 11, 0) > v(&rim, 0, 0) * 1.2 && v(&rim, 0, 0) > 0.02, "brighter along the edge");
    let corner = |round: f32| {
        let p = go(&|n| {
            n.set_number("shape", 1.0);
            n.set_number("round", round);
        });
        v(&p, 0, 12)
    };
    assert!(corner(0.0) < 0.02 && corner(100.0) > 0.05, "round blades make a circle");
    // An even picture stays as it is, whatever the shape.
    for shape in 0..8 {
        let p = run(Kind::LensBlur, vec![paint("a", &[(GREY, rect(-200, -200, 400, 400))])], |n| {
            n.set_number("shape", shape as f32);
            n.set_number("rim", 60.0);
            n.set_number("size", 50.0);
        });
        is(&p, 80, 50, [0.502, 0.502, 0.502, 1.0]);
        is(&p, 0, 0, [0.502, 0.502, 0.502, 1.0]);
    }
}

/// Stripes two pixels wide, across the whole picture.
fn stripes() -> Layer {
    let parts: Vec<_> = (-40..120)
        .map(|i| (if i % 2 == 0 { WHITE } else { [0, 0, 0, 255] }, rect(i * 2, -100, i * 2 + 2, 200)))
        .collect();
    paint("a", &parts)
}
/// How much is left of them around a place.
fn detail(p: &Pic, x: i32, y: i32) -> f32 {
    let v = (x - 4..x + 4).map(|x| p.at(x, y)[0]);
    v.clone().fold(0.0, f32::max) - v.fold(1.0, f32::min)
}

#[test]
fn focus_is_lost_further_away() {
    let set = |n: &mut Node| {
        n.set_number("size", 12.0);
        n.set_number("y", 50.0);
        n.set_number("sharp", 20.0);
        n.set_number("fall", 30.0);
        n.set_number("lights", 0.0);
    };
    let p = run(Kind::Focus, vec![stripes()], set);
    assert!(detail(&p, 80, 50) > 0.99 && detail(&p, 20, 45) > 0.99, "a sharp band");
    assert!(detail(&p, 80, 3) < 0.2 && detail(&p, 80, 97) < 0.2);
    let (near, far) = (detail(&p, 80, 68), detail(&p, 80, 78));
    assert!(near < 0.99 && far < near, "little by little: {near}, {far}");
    let p = run(Kind::Focus, vec![stripes()], |n| {
        set(n);
        n.set_number("turn", 90.0);
    });
    assert!(detail(&p, 80, 3) > 0.99 && detail(&p, 10, 50) < 0.2, "upright");
    let p = run(Kind::Focus, vec![stripes()], |n| {
        set(n);
        n.set_number("type", 1.0);
    });
    assert!(detail(&p, 80, 50) > 0.99 && detail(&p, 80, 3) < 0.2 && detail(&p, 10, 50) < 0.2, "a circle");
    let depth = || vec![stripes(), paint("d", &[(WHITE, rect(-100, -100, 80, 200))])];
    let p = run(Kind::Focus, depth(), |n| {
        set(n);
        n.set_number("type", 2.0);
    });
    assert!(detail(&p, 40, 50) > 0.99 && detail(&p, 120, 50) < 0.2, "by a picture");
    // What is sharp has no halo in what is not.
    let red = || {
        vec![
            paint("a", &[(BLUE, rect(-200, -200, 400, 400)), (RED, rect(-200, -200, 80, 400))]),
            paint("d", &[(WHITE, rect(-200, -200, 80, 400))]),
        ]
    };
    let p = run(Kind::Focus, red(), |n| {
        set(n);
        n.set_number("size", 30.0);
        n.set_number("type", 2.0);
    });
    is(&p, 78, 50, R);
    assert!(p.at(84, 50)[0] < 0.25, "{:?}", p.at(84, 50));
    let p = run(Kind::Focus, vec![paint("a", &[(BLUE, rect(0, 0, W, H))])], |n| n.set_number("size", 40.0));
    [(0, 0), (159, 0), (80, 50), (0, 99), (159, 99)].iter().for_each(|(x, y)| is(&p, *x, *y, B));
}

#[test]
fn each_distance_has_its_own_blur() {
    let grey = |v: u8| [v, v, v, 255];
    // A red post before a blue wall, or before nothing.
    let post = |wall: bool, near: u8, far: u8, focus: f32| {
        let all = rect(-200, -200, 600, 600);
        let post = rect(60, -200, 100, 600);
        let mut a = vec![(RED, post)];
        let mut d = vec![(grey(near), post)];
        if wall {
            a.insert(0, (BLUE, all));
            d.insert(0, (grey(far), all));
        }
        run(Kind::Focus, vec![paint("a", &a), paint("d", &d)], move |n| {
            n.set_number("type", 2.0);
            n.set_number("size", 40.0);
            n.set_number("sharp", 10.0);
            n.set_number("fall", 90.0);
            n.set_number("lights", 0.0);
            n.set_number("focus", focus);
        })
    };
    let smooth = |p: &Pic, c: usize| (40..120).map(|x| (p.at(x, 50)[c] - p.at(x + 1, 50)[c]).abs()).fold(0.0, f32::max);
    let whole = |p: &Pic| (0..W).all(|x| p.at(x, 50)[3] > 0.99);

    // A little out of focus, before a wall that is far more so.
    let p = post(true, 140, 0, 100.0);
    assert!(p.at(102, 50)[0] > 0.2, "it spreads over the wall: {:?}", p.at(102, 50));
    assert!(p.at(118, 50)[0] < 0.03, "but not as far as the wall is blurred: {:?}", p.at(118, 50));
    assert!(smooth(&p, 0) < 0.2 && whole(&p), "{}", smooth(&p, 0));
    // Nearer than what is sharp: over everything, with a soft edge.
    let p = post(true, 255, 0, 0.0);
    assert!(p.at(105, 50)[0] > 0.1 && p.at(96, 50)[2] > 0.1, "{:?} {:?}", p.at(105, 50), p.at(96, 50));
    assert!(smooth(&p, 0) < 0.2 && whole(&p), "{}", smooth(&p, 0));
    is(&p, 80, 50, R);
    is(&p, 140, 50, B);
    // Before nothing it fades away, and what is sharp just ends.
    let p = post(false, 255, 0, 0.0);
    assert!(smooth(&p, 3) < 0.2 && p.at(105, 50)[3] > 0.1 && p.at(130, 50)[3] == 0.0, "{}", smooth(&p, 3));
    is(&p, 80, 50, R);
    let p = post(false, 255, 0, 100.0);
    is(&p, 98, 50, R);
    assert!(p.at(103, 50)[3] < 0.01, "no halo on empty ground: {:?}", p.at(103, 50));
}

#[test]
fn sharpening_is_for_lines_and_shapes() {
    let step = || {
        vec![paint("a", &[([100, 100, 100, 255], rect(0, 0, 80, 100)), ([150, 150, 150, 255], rect(80, 0, 160, 100))])]
    };
    let p = run(Kind::Sharpen, step(), |_| {});
    assert!(p.at(79, 50)[0] < 0.36 && p.at(80, 50)[0] > 0.62, "more of a difference at the edge");
    is(&p, 40, 50, [0.392, 0.392, 0.392, 1.0]);
    let p = run(Kind::Sharpen, step(), |n| n.set_number("skip", 50.0));
    is(&p, 80, 50, [0.588, 0.588, 0.588, 1.0]);
    let clear = |v: f32| {
        let p = run(Kind::Sharpen, step(), |n| {
            n.set_number("amount", 0.0);
            n.set_number("clarity", v);
        });
        p.at(82, 50)[0] - p.at(77, 50)[0]
    };
    assert!(clear(100.0) > clear(0.0) + 0.04 && clear(-100.0) < clear(0.0) - 0.04);
    // Where paint ends nothing changes.
    let p = run(Kind::Sharpen, block(GREY), |n| n.set_number("clarity", 100.0));
    is(&p, BLOCK.x0, 50, [0.502, 0.502, 0.502, 1.0]);
    is(&p, BLOCK.x0 - 1, 50, CLEAR);
}

#[test]
fn stars_and_streaks_come_from_lights() {
    let night = || vec![paint("a", &[([20, 20, 40, 255], rect(0, 0, 160, 100)), (WHITE, rect(78, 48, 82, 52))])];
    let go = |f: &dyn Fn(&mut Node)| {
        run(Kind::Glare, night(), |n| {
            n.set_number("length", 60.0);
            n.set_number("shift", 0.0);
            f(n);
        })
    };
    let v = |p: &Pic, x: i32, y: i32| p.at(80 + x, 50 + y)[1];
    let p = go(&|n| n.set_number("rays", 4.0));
    let dark = 20.0 / 255.0;
    assert!(v(&p, 8, 0) > 0.4 && v(&p, -8, 0) > 0.4 && v(&p, 0, 8) > 0.4 && v(&p, 0, -8) > 0.4);
    assert!(v(&p, 8, 0) > v(&p, 20, 0) && v(&p, 20, 0) > v(&p, 40, 0), "weaker on the way");
    assert!((v(&p, 14, 14) - dark).abs() < 0.02, "dark between the rays: {}", v(&p, 14, 14));
    assert!((v(&p, 8, 0) - v(&p, -9, 0)).abs() < 0.02 && (v(&p, 8, 0) - v(&p, 0, 8)).abs() < 0.03, "all the same");
    let p = go(&|n| {
        n.set_number("rays", 1.0);
        n.set_number("turn", 45.0);
    });
    assert!(v(&p, 10, 10) > 0.3 && (v(&p, -10, -10) - dark).abs() < 0.02 && (v(&p, 14, 0) - dark).abs() < 0.02);
    let p = go(&|n| n.set_number("type", 1.0));
    assert!(p.at(100, 50)[2] > p.at(100, 50)[0] + 0.1 && (v(&p, 0, 10) - dark).abs() < 0.02, "blue and level");
    let p = go(&|n| {
        n.set_number("rays", 4.0);
        n.set_number("shift", 100.0);
    });
    assert!(p.at(112, 50)[0] > p.at(112, 50)[2] + 0.03, "red goes furthest");
    // Nothing bright, nothing to see.
    let p = run(Kind::Glare, block(GREY), |_| {});
    is(&p, 80, 50, [0.502, 0.502, 0.502, 1.0]);
    is(&p, 105, 50, CLEAR);
    // Another layer gives the light, and it is shown alone.
    let p = run(
        Kind::Glare,
        vec![paint("a", &[(WHITE, rect(0, 0, 160, 20))]), paint("b", &[(WHITE, rect(78, 48, 82, 52))])],
        |n| {
            n.set_number("show", 1.0);
            n.set_number("rays", 4.0);
            n.set_number("length", 40.0);
        },
    );
    is(&p, 20, 10, CLEAR);
    assert!(p.at(90, 50)[3] > 0.2 && p.at(20, 60) == CLEAR);
}

#[test]
fn reflections_lie_across_the_middle() {
    let night = || vec![paint("a", &[([0, 0, 0, 255], rect(0, 0, 160, 100)), (WHITE, rect(28, 28, 36, 36))])];
    let p = run(Kind::Glare, night(), |n| {
        n.set_number("type", 2.0);
        n.set_number("disc", 16.0);
        n.set_number("strength", 100.0);
    });
    // The light is 48 to the left of the middle and 18 above it.
    let at = |k: f32| p.at((80.0 - 48.0 * k) as i32, (50.0 - 18.0 * k) as i32);
    assert!(at(-0.62)[0] > 0.3 && at(-0.62)[0] > at(-0.62)[2] + 0.1, "on the other side: {:?}", at(-0.62));
    assert!(at(0.45)[0] > 0.2 && at(-0.9)[1] > 0.15);
    is(&p, 40, 85, [0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn rays_come_from_the_light_and_are_blocked() {
    // A bright strip with a dark post in it, and the light above.
    let window = || {
        vec![paint(
            "a",
            &[
                ([10, 10, 10, 255], rect(0, 0, 160, 100)),
                (WHITE, rect(50, 20, 110, 30)),
                ([10, 10, 10, 255], rect(74, 20, 86, 30)),
            ],
        )]
    };
    let set = |n: &mut Node| {
        n.set_colour("colour", [1.0; 3]);
        n.set_number("x", 50.0);
        n.set_number("y", 0.0);
        n.set_number("shimmer", 0.0);
        n.set_number("strength", 100.0);
    };
    let p = run(Kind::Rays, window(), set);
    let v = |x: i32, y: i32| p.at(x, y)[0];
    assert!(v(60, 45) > 0.2 && v(100, 45) > 0.2, "{} {}", v(60, 45), v(100, 45));
    assert!(v(80, 45) < v(60, 45) * 0.4, "the shadow of the post");
    assert!(v(60, 45) > v(45, 75), "weaker on the way");
    assert!((v(80, 10) - 0.04).abs() < 0.02, "nothing towards the light");
    assert!((v(5, 15) - 0.04).abs() < 0.02);
    // They shimmer, unless that is turned off.
    let node = |shimmer: f32| {
        let mut n = Node::new(Kind::Rays, [0.0; 2]);
        set(&mut n);
        n.set_number("shimmer", shimmer);
        setup(n, window())
    };
    assert_eq!(at_frame(&node(0.0), 0), at_frame(&node(0.0), 9));
    assert_ne!(at_frame(&node(80.0), 0), at_frame(&node(80.0), 9));
    // A light outside of the picture works as well.
    let p = run(Kind::Rays, window(), |n| {
        set(n);
        n.set_number("y", -80.0);
    });
    assert!(p.at(60, 45)[0] > 0.2 && p.px.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
}

#[test]
fn a_shape_is_a_mask() {
    let go = |f: &dyn Fn(&mut Node)| {
        run(Kind::Shape, vec![], |n| {
            n.set_number("soft", 0.0);
            f(n);
        })
    };
    // 80 x 50 in the middle.
    let p = go(&|_| {});
    is(&p, 80, 50, [1.0; 4]);
    is(&p, 42, 50, [1.0; 4]);
    is(&p, 38, 50, CLEAR);
    is(&p, 45, 30, CLEAR);
    let area = p.px.iter().map(|p| p[3]).sum::<f32>();
    assert!((area - std::f32::consts::PI * 40.0 * 25.0).abs() < 40.0, "{area}");
    let p = go(&|n| n.set_number("type", 1.0));
    is(&p, 41, 26, [1.0; 4]);
    is(&p, 38, 50, CLEAR);
    let p = go(&|n| {
        n.set_number("type", 1.0);
        n.set_number("round", 100.0);
    });
    is(&p, 42, 27, CLEAR);
    is(&p, 42, 50, [1.0; 4]);
    let p = go(&|n| n.set_number("turn", 90.0));
    is(&p, 80, 85, [1.0; 4]);
    is(&p, 50, 50, CLEAR);
    let p = go(&|n| n.set_number("invert", 1.0));
    is(&p, 80, 50, CLEAR);
    is(&p, 2, 2, [1.0; 4]);
    let p = go(&|n| n.set_number("soft", 20.0));
    assert!((p.at(40, 50)[3] - 0.5).abs() < 0.05 && p.at(34, 50)[3] > 0.05 && p.at(46, 50)[3] < 0.95);
    let p = go(&|n| n.set_number("width", 0.0));
    is(&p, 80, 50, CLEAR);
    // On the paper it goes along with the camera.
    let mut n = Node::new(Kind::Shape, [0.0; 2]);
    n.set_number("camera", 1.0);
    n.set_number("soft", 4.0);
    let mut p = setup(n, vec![]);
    p.shot_mut(0).camera.set(0, Pose { x: 40.0, ..Pose::default() });
    let p = at_frame(&p, 0);
    assert!(p.at(10, 50)[3] > 0.9 && p.at(110, 50)[3] < 0.1);
}

#[test]
fn levels_stretch_and_fade() {
    let go = |c: u8, f: &dyn Fn(&mut Node)| run(Kind::Levels, block([c, c, c, 255]), f).at(80, 50)[0];
    assert!((go(128, &|_| {}) - 0.502).abs() < 0.002);
    let ends = |n: &mut Node| {
        n.set_number("black", 20.0);
        n.set_number("white", 80.0);
    };
    assert!(go(40, &ends) < 0.002 && go(230, &ends) > 0.998 && (go(128, &ends) - 0.503).abs() < 0.01);
    assert!(go(128, &|n| n.set_number("middle", 2.0)) > 0.69 && go(128, &|n| n.set_number("middle", 0.5)) < 0.27);
    let faded = |n: &mut Node| {
        n.set_number("low", 20.0);
        n.set_number("high", 90.0);
    };
    assert!((go(0, &faded) - 0.2).abs() < 0.002 && (go(255, &faded) - 0.9).abs() < 0.002);
    // Black above white is a hard step and nothing worse.
    let odd = |n: &mut Node| {
        n.set_number("black", 60.0);
        n.set_number("white", 40.0);
    };
    assert_eq!((go(100, &odd), go(200, &odd)), (0.0, 1.0));
}

#[test]
fn fringes_come_apart_from_a_point_or_to_one_side() {
    let line = || vec![paint("a", &[([0, 0, 0, 255], rect(-200, -200, 400, 400)), (WHITE, rect(118, -200, 122, 400))])];
    // Where a colour is, on average.
    let place = |p: &Pic, c: usize| {
        let (sum, at) = (60..160).fold((0.0, 0.0), |(s, a), x| (s + p.at(x, 50)[c], a + p.at(x, 50)[c] * x as f32));
        at / sum
    };
    for smooth in [0.0, 1.0] {
        let go = |kind: f32| {
            run(Kind::Fringes, line(), |n| {
                n.set_number("type", kind);
                n.set_number("size", 10.0);
                n.set_number("smooth", smooth);
            })
        };
        let p = go(1.0);
        let by = place(&p, 0) - place(&p, 1);
        assert!((4.0..=10.5).contains(&by) && (place(&p, 1) - place(&p, 2) - by).abs() < 0.2, "{smooth}: {by}");
        let p = go(0.0);
        let by = place(&p, 0) - place(&p, 1);
        assert!((0.5..5.0).contains(&by), "less than in the corners: {by}");
    }
    let p = run(Kind::Fringes, vec![paint("a", &[(BLUE, rect(0, 0, W, H))])], |n| n.set_number("size", 20.0));
    [(0, 0), (159, 0), (80, 50), (0, 99)].iter().for_each(|(x, y)| is(&p, *x, *y, B));
}

#[test]
fn a_vignette_has_a_place_a_shape_and_a_colour() {
    let white = || vec![paint("a", &[(WHITE, rect(0, 0, W, H))])];
    let p = run(Kind::Vignette, white(), |_| {});
    is(&p, 80, 50, [1.0; 4]);
    assert!(p.at(0, 0)[0] < 0.42 && p.at(0, 50)[0] > p.at(0, 0)[0] && p.at(0, 0)[3] == 1.0);
    let p = run(Kind::Vignette, white(), |n| {
        n.set_number("round", 0.0);
        n.set_number("open", 90.0);
        n.set_number("soft", 5.0);
        n.set_number("strength", 100.0);
    });
    is(&p, 14, 9, [1.0; 4]);
    is(&p, 1, 50, [0.0, 0.0, 0.0, 1.0]);
    let p = run(Kind::Vignette, white(), |n| {
        n.set_number("x", 0.0);
        n.set_number("mode", BlendMode::Normal.index() as f32);
        n.set_colour("colour", [0.0, 0.0, 1.0]);
        n.set_number("strength", 100.0);
    });
    is(&p, 2, 50, [1.0; 4]);
    is(&p, 159, 50, B);
}

#[test]
fn the_camera_shakes_and_the_picture_goes_on() {
    let node = |f: &dyn Fn(&mut Node)| {
        let mut n = Node::new(Kind::Shake, [0.0; 2]);
        n.set_number("amount", 10.0);
        f(&mut n);
        setup(n, vec![paint("a", &[(BLUE, rect(0, 0, W, H)), (RED, BLOCK)])])
    };
    // The middle of the block.
    let place = |p: &Pic| {
        let red = p.px.iter().enumerate().map(|(i, p)| ((i % W as usize) as f32, (i / W as usize) as f32, p[0]));
        let (x, y, n) = red.fold((0.0, 0.0, 0.0), |a, r| (a.0 + r.0 * r.2, a.1 + r.1 * r.2, a.2 + r.2));
        (x / n - 79.5, y / n - 49.5)
    };
    for kind in 0..3 {
        let p = node(&|n| n.set_number("type", kind as f32));
        let on: Vec<(f32, f32)> = (0..48).map(|f| place(&at_frame(&p, f))).collect();
        assert!(on.iter().all(|p| p.0.abs() < 11.0 && p.1.abs() < 11.0), "{kind}: never too far");
        let wide = |v: &dyn Fn(&(f32, f32)) -> f32| on.iter().map(|p| v(p).abs()).fold(0.0, f32::max);
        assert!(wide(&|p| p.0) > 1.0 && wide(&|p| p.1) > 3.0, "{kind}: but far enough");
        for f in [0, 5, 20] {
            let p = at_frame(&p, f);
            assert!(p.px.iter().all(|p| p[3] > 0.98), "{kind}: no empty edges");
        }
    }
    let twos = node(&|n| n.set_number("hold", 2.0));
    assert_eq!(at_frame(&twos, 4), at_frame(&twos, 5));
    assert_ne!(at_frame(&twos, 5), at_frame(&twos, 6));
    let still = node(&|n| {
        n.set_number("amount", 0.0);
        n.set_number("turn", 0.0);
    });
    is(&at_frame(&still, 7), 80, 50, R);
    assert_eq!(at_frame(&still, 7), at_frame(&still, 8));
    // With an open shutter edges are soft, and the place is the same.
    let hit = |blur: f32| {
        let p = node(&|n| {
            n.set_number("type", 1.0);
            n.set_number("amount", 30.0);
            n.set_number("blur", blur);
        });
        at_frame(&p, 3)
    };
    let soft = |p: &Pic| p.px.iter().filter(|p| p[0] > 0.05 && p[0] < 0.95).count();
    assert!(soft(&hit(100.0)) > 2 * soft(&hit(0.0)));
    // Zoomed in far enough that nothing from outside is needed.
    let p = node(&|n| {
        n.set_number("cover", 1.0);
        n.set_number("turn", 3.0);
    });
    let id = p.looks[0].nodes[0].id;
    let look = &p.looks[0];
    let scene = Scene { paper: false, node: Some(id), ..Scene::new(&p, &p.shots[0], 11) };
    let grown = place(&picture(&scene).unwrap());
    assert!(look.nodes[0].kind == Kind::Shake && grown.0.is_finite());
    let red = |p: &Pic| p.px.iter().map(|p| p[0]).sum::<f32>();
    assert!(red(&at_frame(&p, 11)) > 1600.0 * 1.3);
}

#[test]
fn bars_leave_a_picture_of_another_shape() {
    let white = || vec![paint("a", &[(WHITE, rect(0, 0, W, H))])];
    let black = [0.0, 0.0, 0.0, 1.0];
    let go = |f: &dyn Fn(&mut Node)| run(Kind::Letterbox, white(), f);
    let p = go(&|_| {}); // 160 / 2.39 = 67 high
    is(&p, 0, 15, black);
    is(&p, 0, 18, [1.0; 4]);
    is(&p, 159, 82, [1.0; 4]);
    is(&p, 80, 85, black);
    let p = go(&|n| n.set_number("format", 4.0)); // a square of 100
    is(&p, 28, 50, black);
    is(&p, 31, 0, [1.0; 4]);
    let p = go(&|n| {
        n.set_number("format", 5.0);
        n.set_number("ratio", 4.0);
    }); // 40 high
    is(&p, 80, 28, black);
    is(&p, 80, 31, [1.0; 4]);
    let p = go(&|n| n.set_number("closed", 0.0));
    assert!(p.px.iter().all(|p| *p == [1.0; 4]));
    let p = go(&|n| n.set_number("closed", 50.0));
    is(&p, 80, 7, black);
    is(&p, 80, 10, [1.0; 4]);
    let p = go(&|n| n.set_number("round", 20.0));
    is(&p, 1, 18, black);
    is(&p, 80, 18, [1.0; 4]);
    let p = go(&|n| n.set_number("opacity", 50.0));
    is(&p, 80, 5, [0.5, 0.5, 0.5, 1.0]);
    // Also over nothing.
    is(&run(Kind::Letterbox, block(RED), |_| {}), 5, 5, black);
}

#[test]
fn the_lens_bends_fringes_and_darkens() {
    let grid = || vec![paint("a", &[(WHITE, rect(-200, -200, 400, 400)), ([0, 0, 0, 255], rect(140, -200, 144, 400))])];
    let line = |p: &Pic, y: i32| (100..160).min_by(|a, b| p.at(*a, y)[1].total_cmp(&p.at(*b, y)[1])).unwrap();
    let p = run(Kind::Lens, grid(), |n| n.set_number("bend", 40.0));
    assert!(line(&p, 50) < 141 && line(&p, 2) < line(&p, 50), "bulges out");
    let p = run(Kind::Lens, grid(), |n| n.set_number("bend", -40.0));
    assert!(line(&p, 50) > 142);
    let p = run(Kind::Lens, grid(), |n| n.set_number("fringe", 8.0));
    assert!((130..155).any(|x| (p.at(x, 5)[0] - p.at(x, 5)[2]).abs() > 0.3));
    is(&p, 80, 50, [1.0; 4]);
    let p = run(Kind::Lens, grid(), |n| n.set_number("dark", 80.0));
    is(&p, 80, 50, [1.0; 4]);
    assert!(p.at(0, 0)[0] < 0.4 && p.at(0, 0)[3] == 1.0);
    assert_eq!(run(Kind::Lens, block(RED), |_| {}).at(80, 50), R);
}

#[test]
fn transform_moves_scales_and_turns() {
    let p = run(Kind::Transform, block(RED), |n| n.set_number("x", 30.0));
    is(&p, 65, 50, CLEAR);
    is(&p, 125, 50, R);
    let p = run(Kind::Transform, block(RED), |n| n.set_number("size", 50.0));
    is(&p, 80, 50, R);
    is(&p, 65, 50, CLEAR);
    let wide = || vec![paint("a", &[(RED, rect(60, 45, 100, 55))])];
    let p = run(Kind::Transform, wide(), |n| n.set_number("turn", 90.0));
    is(&p, 80, 65, R);
    is(&p, 95, 50, CLEAR);
    let half = || vec![paint("a", &[(RED, rect(100, 45, 120, 55))])];
    is(&run(Kind::Transform, half(), |n| n.set_number("flip", 1.0)), 50, 50, R);
    is(&run(Kind::Transform, block(RED), |n| n.set_number("size", 0.0)), 80, 50, CLEAR);
    // Something from far outside can be moved in.
    let far = || vec![paint("a", &[(RED, rect(200, 0, 260, 100))])];
    is(&run(Kind::Transform, far(), |n| n.set_number("x", -150.0)), 80, 50, R);
}

#[test]
fn shapes_grow_and_shrink() {
    let area = |v: f32| {
        let p = run(Kind::Grow, block(RED), |n| n.set_number("size", v));
        (p.at(80, 50), p.px.iter().map(|p| p[3]).sum::<f32>())
    };
    assert_eq!(area(0.0), (R, 1600.0));
    let (p, a) = area(5.0);
    // 40 x 40, 4 sides of 5 x 40 and a round corner of radius 5 in total.
    assert!(near(p, R, 0.01) && (a - (1600.0 + 800.0 + 78.5)).abs() < 30.0, "{a}");
    let (p, a) = area(-5.0);
    assert!(near(p, R, 0.01) && (a - 900.0).abs() < 10.0, "{a}");
    let grown = run(Kind::Grow, block(RED), |n| n.set_number("size", 5.0));
    is(&grown, 103, 50, R);
    is(&grown, 107, 50, CLEAR);
    // Half sizes make half pixels, so that keys give a smooth change.
    let (a, b, c) = (area(4.0).1, area(4.5).1, area(5.0).1);
    assert!(((b - a) - (c - b)).abs() < 12.0);
    is(&run(Kind::Grow, block(RED), |n| n.set_number("size", -30.0)), 80, 50, CLEAR);
}

#[test]
fn distortions_move_with_time() {
    let stripes: Vec<(Px, IRect)> =
        (0..20).map(|i| (if i % 2 == 0 { RED } else { BLUE }, rect(i * 8, -50, i * 8 + 8, 150))).collect();
    let go = |kind: f32, frame: u32, amount: f32| {
        let mut n = Node::new(Kind::Distort, [0.0; 2]);
        n.set_number("type", kind);
        n.set_number("amount", amount);
        n.set_number("size", 40.0);
        at_frame(&setup(n, vec![paint("a", &stripes)]), frame)
    };
    let differ = |a: &Pic, b: &Pic| a.px.iter().zip(&b.px).filter(|(a, b)| !near(**a, **b, 0.05)).count();
    let plain = go(0.0, 0, 0.0);
    for kind in [0.0, 1.0, 2.0] {
        let (a, b) = (go(kind, 0, 6.0), go(kind, 1, 6.0));
        assert!(differ(&a, &plain) > 1000, "{kind}");
        assert_eq!(a == b, kind == 2.0, "the wobble holds for two frames");
        assert!(differ(&a, &go(kind, 2, 6.0)) > 200);
    }
}

#[test]
fn grain_is_only_on_paint_and_keeps_the_average() {
    let go = |frame: u32, colour: f32| {
        let mut n = Node::new(Kind::Grain, [0.0; 2]);
        n.set_number("amount", 50.0);
        n.set_number("size", 1.0);
        n.set_number("colour", colour);
        n.set_number("hold", 2.0);
        at_frame(&setup(n, block(GREY)), frame)
    };
    let a = go(0, 0.0);
    is(&a, 10, 10, CLEAR);
    let inside: Vec<_> = a.px.iter().filter(|p| p[3] > 0.0).collect();
    let mean = inside.iter().map(|p| p[0]).sum::<f32>() / inside.len() as f32;
    assert!((mean - 0.502).abs() < 0.02 && inside.iter().any(|p| (p[0] - 0.502).abs() > 0.1));
    assert!(inside.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
    assert!(go(0, 100.0).px.iter().any(|p| (p[0] - p[1]).abs() > 0.1));
    assert_eq!(a, go(1, 0.0));
    assert_ne!(a, go(2, 0.0));
}

/// The average of a channel, and how far it strays from that.
fn spread(px: &[[f32; 4]], channel: usize) -> (f32, f32) {
    let n = px.len() as f32;
    let mean = px.iter().map(|p| p[channel]).sum::<f32>() / n;
    (mean, (px.iter().map(|p| (p[channel] - mean).powi(2)).sum::<f32>() / n).sqrt())
}
/// A frame full of one colour.
fn full(c: Px) -> Vec<Layer> {
    vec![paint("a", &[(c, rect(-60, -60, W + 60, H + 60))])]
}

#[test]
fn every_stock_has_its_own_grain() {
    let go = |stock: usize, c: Px, set: &[(&str, f32)]| {
        run(Kind::FilmGrain, full(c), |n| {
            // One pixel of this small frame is one of a frame 1080 high.
            n.set_number("size", 800.0);
            n.set_number("colours", 0.0);
            n.set_number("soft", 0.0);
            n.set_number("stock", stock as f32);
            set.iter().for_each(|(k, v)| n.set_number(k, *v));
        })
    };
    let strength = |stock: usize, c: Px| spread(&go(stock, c, &[]).px, 1).1;
    // From fine to coarse, and always around the colour that was there.
    let film = [2, 0, 1, 3, 4].map(|s| strength(s, GREY));
    assert!(film.windows(2).all(|w| w[0] < w[1]), "{film:?}");
    for stock in 0..15 {
        let (mean, by) = spread(&go(stock, GREY, &[]).px, 1);
        assert!((mean - 0.502).abs() < 0.012 && by > 0.002, "stock {stock}: {mean} and {by}");
        assert_eq!(go(stock, [0, 0, 0, 0], &[]).px[500], CLEAR, "nothing where nothing is painted");
    }
    // Film has most of it in the middle, a sensor in the dark.
    let dark: Px = [40, 40, 40, 255];
    assert!(strength(0, GREY) > 1.5 * strength(0, [250, 250, 250, 255]));
    assert!(strength(13, dark) > 1.3 * strength(13, GREY));
    assert!(strength(13, dark) > 2.0 * strength(13, WHITE));

    let coloured = |p: &Pic| p.px.iter().any(|p| (p[0] - p[1]).abs() > 0.004);
    assert!(
        coloured(&go(5, GREY, &[])) && !coloured(&go(5, GREY, &[("chroma", 0.0)])) && !coloured(&go(10, GREY, &[]))
    );
    // The colours come and go by themselves.
    let still = &[("amount", 0.0), ("colours", 100.0)];
    is(&go(0, RED, still), 50, 50, R);
    let grey = go(9, RED, still).at(50, 50);
    assert!(grey[0] == grey[1] && grey[0] < 0.5, "{grey:?}");
    assert!(go(6, [0, 0, 0, 255], still).at(50, 50)[0] > 0.08, "faded blacks");
    // Twice the setting is twice the grain, and grey is where it comes from.
    let twice = spread(&go(3, GREY, &[("amount", 200.0)]).px, 1).1;
    assert!((twice / strength(3, GREY) - 2.0).abs() < 0.1);
    let only = go(3, RED, &[("show", 1.0)]);
    assert!((spread(&only.px, 1).0 - 0.5).abs() < 0.012 && only.at(5, 5)[3] == 1.0);
}

#[test]
fn film_grain_is_new_in_every_frame() {
    let mut n = Node::new(Kind::FilmGrain, [0.0; 2]);
    n.set_number("size", 400.0);
    let p = setup(n.clone(), full(GREY));
    assert_ne!(at_frame(&p, 0), at_frame(&p, 1));
    n.set_number("hold", 2.0);
    let p = setup(n, full(GREY));
    assert_eq!(at_frame(&p, 0), at_frame(&p, 1));
    assert_ne!(at_frame(&p, 1), at_frame(&p, 2));
}

#[test]
fn halftone_has_as_much_ink_as_it_is_dark() {
    for kind in 0..4 {
        for shade in [40u8, 128, 210] {
            let p = run(Kind::Halftone, full([shade, shade, shade, 255]), |n| {
                n.set_number("type", kind as f32);
                n.set_number("size", 10.0);
                n.set_colour("ink", [0.0; 3]);
                n.set_colour("paper", [1.0; 3]);
            });
            let (mean, by) = spread(&p.px, 0);
            assert!((mean - shade as f32 / 255.0).abs() < 0.05, "pattern {kind}, {shade}: {mean}");
            assert!(by > 0.2, "ink and paper, not grey");
        }
    }
    let go = |c: Px, mode: f32| run(Kind::Halftone, full(c), |n| n.set_number("mode", mode));
    // Bare paper and full ink have no dots, and pictures keep their colours.
    let paper = [0.98, 0.96, 0.91, 1.0];
    assert!(go(WHITE, 0.0).px.iter().all(|p| near(*p, paper, 0.01)));
    assert!(go([0, 0, 0, 255], 0.0).px.iter().all(|p| near(*p, [0.08, 0.07, 0.10, 1.0], 0.01)));
    let print = go(RED, 3.0);
    let mean = [0, 1, 2].map(|c| spread(&print.px, c).0);
    assert!(mean[0] > 0.7 && mean[1] < 0.35 && mean[2] < 0.35, "{mean:?}");
}

#[test]
fn fine_dots_have_the_same_shades_in_a_preview() {
    for (mode, size) in [(0.0, 16.0), (0.0, 6.0), (0.0, 3.0), (3.0, 16.0), (3.0, 6.0), (3.0, 3.0)] {
        for shade in [30u8, 90, 160, 235] {
            let mut n = Node::new(Kind::Halftone, [0.0; 2]);
            n.set_number("mode", mode);
            n.set_number("size", size);
            let p = setup(n, full([shade, shade / 2 + 60, 120, 255]));
            let scene = Scene::new(&p, &p.shots[0], 0);
            let (large, small) = (picture(&scene).unwrap(), picture(&Scene { scale: 0.5, ..scene }).unwrap());
            for c in 0..3 {
                let (a, b) = (spread(&large.px, c).0, spread(&small.px, c).0);
                assert!((a - b).abs() < 0.025, "print {mode}, size {size}, shade {shade}: {a} and {b}");
            }
        }
    }
}

#[test]
fn posterise_makes_steps() {
    // From dark to light, sixteen shades.
    let shades = || {
        let all = (0..16u8).map(|i| ([i * 17, i * 17, i * 17, 255], rect(i as i32 * 10, 0, i as i32 * 10 + 10, H)));
        vec![paint("a", &all.collect::<Vec<_>>())]
    };
    for by in [0.0, 1.0] {
        let p = run(Kind::Posterise, shades(), |n| {
            n.set_number("steps", 3.0);
            n.set_number("by", by);
        });
        let mut found: Vec<i32> = (0..16).map(|i| (p.at(i * 10 + 5, 50)[0] * 100.0).round() as i32).collect();
        assert!(found.is_sorted());
        found.dedup();
        assert_eq!(found, [0, 50, 100]);
    }
    // By brightness, a colour stays what it is.
    let p = run(Kind::Posterise, full([200, 100, 50, 255]), |n| n.set_number("steps", 3.0)).at(50, 50);
    assert!((p[0] / p[1] - 2.0).abs() < 0.05 && (p[1] / p[2] - 2.0).abs() < 0.05, "{p:?}");
}

#[test]
fn an_outline_goes_around_the_shape() {
    let go = |place: f32, set: &[(&str, f32)]| {
        run(Kind::Outline, block(RED), |n| {
            n.set_number("place", place);
            n.set_number("width", 6.0);
            n.set_colour("colour", [0.0, 0.0, 1.0]);
            set.iter().for_each(|(k, v)| n.set_number(k, *v));
        })
    };
    let blue = [0.0, 0.0, 1.0, 1.0];
    let out = go(0.0, &[]);
    is(&out, 57, 50, blue);
    is(&out, 62, 50, R);
    is(&out, 52, 50, CLEAR);
    let into = go(1.0, &[]);
    is(&into, 57, 50, CLEAR);
    is(&into, 62, 50, blue);
    is(&into, 80, 50, R);
    let both = go(2.0, &[]);
    is(&both, 58, 50, blue);
    is(&both, 61, 50, blue);
    is(&both, 65, 50, R);
    let only = go(0.0, &[("show", 1.0)]);
    is(&only, 57, 50, blue);
    is(&only, 80, 50, CLEAR);
    // By hand it is not the same everywhere, and not in every drawing.
    let hand = go(0.0, &[("rough", 100.0)]);
    let width = |y: i32| (40..60).filter(|x| hand.at(*x, y)[3] > 0.5).count();
    let all: Vec<usize> = (32..68).map(width).collect();
    assert!(all.iter().max() > all.iter().min(), "{all:?}");
}

#[test]
fn painterly_keeps_shapes_and_paints_over_what_is_fine() {
    let mut parts = vec![(GREY, rect(-60, -60, W + 60, H + 60)), (RED, BLOCK)];
    // Fine stripes at the left.
    parts.extend((0..10).map(|i| (WHITE, rect(4 + i * 4, 10, 6 + i * 4, 90))));
    let p = run(Kind::Painterly, vec![paint("a", &parts)], |n| {
        n.set_number("size", 10.0);
        n.set_number("marks", 0.0);
    });
    assert!(near(p.at(80, 50), R, 0.02) && near(p.at(130, 50), [0.502, 0.502, 0.502, 1.0], 0.02));
    // The edge stays where it was, and clear.
    assert!(p.at(62, 50)[1] < 0.12 && p.at(56, 50)[1] > 0.38, "{:?} {:?}", p.at(62, 50), p.at(56, 50));
    let stripes: Vec<f32> = (12..36).map(|x| p.at(x, 50)[0]).collect();
    let (low, high) = (stripes.iter().copied().fold(1.0, f32::min), stripes.iter().copied().fold(0.0, f32::max));
    assert!(high - low < 0.12, "from {low} to {high}");
    let marks = |frame: u32, hold: f32| {
        let mut n = Node::new(Kind::Painterly, [0.0; 2]);
        n.set_number("marks", 100.0);
        n.set_number("hold", hold);
        at_frame(&setup(n, full(GREY)), frame)
    };
    assert!(spread(&marks(0, 0.0).px, 0).1 > 0.01);
    assert_eq!(marks(0, 0.0), marks(5, 0.0));
    assert_ne!(marks(0, 2.0), marks(2, 2.0));
}

#[test]
fn old_film_is_worn_and_unsteady() {
    let go = |frame: u32, c: Vec<Layer>, set: &[(&str, f32)]| {
        let mut n = Node::new(Kind::OldFilm, [0.0; 2]);
        ["dust", "scratches", "flicker", "weave"].iter().for_each(|k| n.set_number(k, 0.0));
        set.iter().for_each(|(k, v)| n.set_number(k, *v));
        at_frame(&setup(n, c), frame)
    };
    let plain = go(3, full(GREY), &[]);
    is(&plain, 50, 50, [0.502, 0.502, 0.502, 1.0]);
    let spots = |p: &Pic| p.px.iter().filter(|p| (p[0] - 0.502).abs() > 0.05).count();
    // This frame is small, so the dust is made larger.
    let dust = |frame, much| spots(&go(frame, full(GREY), &[("dust", much), ("size", 500.0)]));
    let sum = |much| (0..12).map(|f| dust(f, much)).sum::<usize>();
    let (little, lots) = (sum(20.0), sum(100.0));
    assert!(little > 0 && lots > little * 2 && lots < 12 * 1600, "{little} and {lots}");
    let lamp: Vec<f32> = (0..60).map(|f| spread(&go(f, full(GREY), &[("flicker", 100.0)]).px, 0).0).collect();
    let mean = lamp.iter().sum::<f32>() / 60.0;
    assert!((mean - 0.502).abs() < 0.02 && lamp.iter().any(|v| *v > 0.54) && lamp.iter().any(|v| *v < 0.46), "{mean}");
    // The film moves, and no edge comes into view.
    let places: Vec<Pic> = (0..6).map(|f| go(f, block(RED), &[("weave", 6.0)])).collect();
    assert!(places.windows(2).all(|p| p[0] != p[1]));
    assert!(go(2, full(GREY), &[("weave", 20.0)]).px.iter().all(|p| p[3] > 0.99));
}

#[test]
fn old_screens_have_lines_and_round_glass() {
    let go = |c: Vec<Layer>, set: &[(&str, f32)]| {
        run(Kind::OldScreen, c, |n| {
            for k in ["lines", "dots", "bend", "shift", "smear", "tape", "noise"] {
                n.set_number(k, 0.0);
            }
            set.iter().for_each(|(k, v)| n.set_number(k, *v));
        })
    };
    is(&go(block(RED), &[]), 80, 50, R);
    is(&go(block(RED), &[]), 20, 50, CLEAR);
    let lines = go(full(GREY), &[("lines", 100.0), ("line", 10.0)]);
    let column: Vec<f32> = (20..60).map(|y| lines.at(80, y)[0]).collect();
    assert!((0..30).all(|i| (column[i] - column[i + 10]).abs() < 0.001), "again after ten pixels: {column:?}");
    assert!(column.iter().any(|v| *v < 0.25) && column.iter().any(|v| *v > 0.6));
    let bent = go(full(WHITE), &[("bend", 100.0)]);
    is(&bent, 0, 0, [0.0, 0.0, 0.0, 1.0]);
    assert!(bent.at(80, 50)[0] > 0.99);
    let apart = go(block(WHITE), &[("shift", 5.0)]);
    assert!(near(apart.at(57, 50), [0.0, 0.0, 1.0, 1.0], 0.02) && near(apart.at(102, 50), R, 0.02));
    // Also when they bleed.
    let both = go(block(WHITE), &[("shift", 5.0), ("smear", 100.0)]);
    assert!(both.at(57, 50)[2] > both.at(57, 50)[0] + 0.5 && both.at(102, 50)[0] > both.at(102, 50)[2] + 0.5);
    // A worn tape pushes lines aside, each its own way.
    let tape = go(block(WHITE), &[("tape", 200.0)]);
    let left = |y: i32| (0..W).find(|x| tape.at(*x, y)[0] > 0.5);
    assert_ne!((32..68).map(left).collect::<std::collections::HashSet<_>>().len(), 1);
}

#[test]
fn haze_hides_what_is_far_away() {
    let fog = [0.0, 0.0, 1.0];
    let go = |kind: f32, set: &[(&str, f32)]| {
        let depth = paint("d", &[(WHITE, rect(0, 0, 80, H)), ([0, 0, 0, 255], rect(80, 0, W, H))]);
        run(Kind::Haze, vec![paint("a", &[(RED, rect(0, 0, W, H))]), depth], |n| {
            n.set_colour("colour", fog);
            n.set_number("type", kind);
            for (k, v) in [("uneven", 0.0), ("light", 0.0), ("amount", 100.0), ("from", 0.0)] {
                n.set_number(k, v);
            }
            set.iter().for_each(|(k, v)| n.set_number(k, *v));
        })
    };
    is(&go(0.0, &[("amount", 50.0)]), 30, 30, [0.5, 0.0, 0.5, 1.0]);
    let ground = go(1.0, &[("from", 50.0)]);
    is(&ground, 30, 40, R);
    assert!(ground.at(30, 99)[2] > 0.95 && ground.at(30, 75)[2] < 0.6);
    let depth = go(2.0, &[]);
    is(&depth, 30, 50, R);
    is(&depth, 130, 50, [0.0, 0.0, 1.0, 1.0]);
    // Banks of it come by.
    let mut n = Node::new(Kind::Haze, [0.0; 2]);
    n.set_number("size", 40.0);
    n.set_number("uneven", 100.0);
    let p = setup(n, full(RED));
    assert!(spread(&at_frame(&p, 0).px, 2).1 > 0.03);
    assert_ne!(at_frame(&p, 0), at_frame(&p, 5));
}

/// A block on its way to the right, so many pixels in each frame.
fn moving(c: Px, by: f32, ease: crate::keyed::Ease) -> Vec<Layer> {
    let mut l = paint("a", &[(c, BLOCK)]);
    let mut x = crate::motion::Curve::new(0.0);
    for (f, v) in [(0, -2.0 * by), (4, 2.0 * by)] {
        x.insert(crate::motion::Key { ease, ..crate::motion::Key::new(f, v) });
    }
    *l.motion.curve_mut(crate::motion::Channel::X) = x;
    vec![l]
}

#[test]
fn motion_blur_follows_what_moves() {
    use crate::keyed::Ease;
    let node = |open: f32| {
        let mut n = Node::new(Kind::MotionBlur, [0.0; 2]);
        n.set_number("open", open);
        n
    };
    // In frame 2 the block is where it was drawn, 60 to 100, and goes 10 a frame.
    let p = at_frame(&setup(node(100.0), moving(RED, 10.0, Ease::Linear)), 2);
    let edge: Vec<f32> = (50..70).map(|x| p.at(x, 50)[3]).collect();
    assert!(edge.is_sorted() && edge[3] < 0.02 && edge[16] > 0.98, "{edge:?}");
    assert!((p.at(60, 50)[3] - 0.5).abs() < 0.12, "{edge:?}");
    is(&p, 80, 50, R);
    is(&p, 80, 29, CLEAR);
    let sum = |p: &Pic| p.px.iter().map(|p| p[3]).sum::<f32>();
    assert!((sum(&p) - 1600.0).abs() < 8.0, "as much paint as before: {}", sum(&p));
    // Open for half as long, it is blurred half as far.
    let half = at_frame(&setup(node(50.0), moving(RED, 10.0, Ease::Linear)), 2);
    assert!(half.at(56, 50)[3] < 0.02 && p.at(56, 50)[3] > 0.08);
    // Nothing happens to what stands still, or jumps from place to place.
    assert_eq!(at_frame(&setup(node(100.0), block(RED)), 2), at_frame(&setup(node(0.0), block(RED)), 2));
    for frame in [3, 4, 5] {
        let jumps = |open| at_frame(&setup(node(open), moving(RED, 10.0, Ease::Hold)), frame);
        assert_eq!(jumps(100.0), jumps(0.0), "frame {frame}");
    }
    // Moves of the camera count as well, and cuts do not.
    for ease in [Ease::Linear, Ease::Hold] {
        let mut p = setup(node(100.0), block(RED));
        p.shot_mut(0).camera.add_key(0, Pose::default());
        p.shot_mut(0).camera.add_key(4, Pose { x: 40.0, ..Pose::default() });
        let mut v = p.shots[0].camera.whole().unwrap().clone();
        v.set_ease(0, ease);
        p.shot_mut(0).camera = v.into();
        let blurred = at_frame(&p, 4).px.iter().filter(|p| p[3] > 0.05 && p[3] < 0.95).count();
        assert_eq!(blurred > 100, ease == Ease::Linear, "{ease:?}: {blurred}");
    }
}

#[test]
fn echoes_are_copies_from_other_frames() {
    use crate::keyed::Ease;
    let go = |frame: u32, set: &[(&str, f32)]| {
        let mut n = Node::new(Kind::Echo, [0.0; 2]);
        for (k, v) in [("copies", 2.0), ("gap", 1.0), ("first", 50.0), ("keep", 50.0)].iter().chain(set) {
            n.set_number(k, *v);
        }
        n.set_colour("colour", [0.0, 0.0, 1.0]);
        // The block is at 10 + 25 * frame, and 40 wide.
        let mut p = setup(n, moving(RED, 25.0, Ease::Linear));
        p.shot_mut(0).marks = Some((0, 9));
        at_frame(&p, frame)
    };
    let p = go(2, &[]);
    is(&p, 80, 50, R);
    is(&p, 57, 50, [0.5, 0.0, 0.0, 0.5]);
    is(&p, 20, 50, [0.25, 0.0, 0.0, 0.25]);
    is(&p, 102, 50, CLEAR);
    // There is nothing before the first frame.
    is(&go(0, &[]), 60, 50, CLEAR);
    let after = go(2, &[("when", 1.0)]);
    is(&after, 57, 50, CLEAR);
    is(&after, 102, 50, [0.5, 0.0, 0.0, 0.5]);
    let blue = go(2, &[("tint", 100.0)]);
    is(&blue, 57, 50, [0.0, 0.0, 0.5, 0.5]);
    is(&blue, 80, 50, R);
    // In front they lie on the picture itself.
    is(&go(2, &[("place", 1.0), ("tint", 100.0)]), 62, 50, [0.5, 0.0, 0.5, 1.0]);
    assert_eq!(go(2, &[("copies", 0.0)]).at(57, 50), CLEAR);
}

#[test]
fn frames_can_be_held_and_shown_later() {
    use crate::keyed::Ease;
    let p = {
        let mut p = setup(Node::new(Kind::Hold, [0.0; 2]), moving(RED, 10.0, Ease::Linear));
        p.shot_mut(0).marks = Some((0, 9));
        p
    };
    let go = |frame: u32, every: f32, late: f32| {
        let mut p = p.clone();
        let n = &mut Arc::make_mut(&mut p.looks[0]).nodes[0];
        n.set_number("every", every);
        n.set_number("late", late);
        let stamp = stamp(&Scene { paper: false, ..Scene::new(&p, &p.shots[0], frame) });
        (at_frame(&p, frame), stamp)
    };
    let plain: Vec<_> = (0..5).map(|f| go(f, 1.0, 0.0).0).collect();
    assert!(plain.windows(2).all(|p| p[0] != p[1]));
    for (f, want) in [(0, 0), (1, 0), (2, 2), (3, 2), (4, 4)] {
        assert_eq!(go(f, 2.0, 0.0).0, plain[want], "frame {f}");
    }
    // The same picture is known to be the same without working it out.
    assert_eq!(go(2, 2.0, 0.0).1, go(3, 2.0, 0.0).1);
    assert_ne!(go(1, 2.0, 0.0).1, go(2, 2.0, 0.0).1);
    assert_eq!(go(3, 1.0, 1.0).0, plain[2]);
    assert_eq!(go(3, 1.0, -1.0).0, plain[4]);
    assert_eq!(go(0, 1.0, 5.0).0, plain[0], "nothing is before the start");
}

#[test]
fn nodes_that_look_at_other_frames_can_follow_each_other() {
    use crate::keyed::Ease;
    // Each looks at 25 frames of the one before: that would be ten million.
    let mut p = setup(Node::new(Kind::Hold, [0.0; 2]), moving(RED, 3.0, Ease::Linear));
    p.shot_mut(0).marks = Some((0, 99));
    let look = Arc::make_mut(&mut p.looks[0]);
    let (mut last, out) = (look.nodes[0].id, look.output().unwrap().id);
    for _ in 0..5 {
        let mut n = Node::new(Kind::Echo, [0.0; 2]);
        n.set_number("copies", 24.0);
        n.set_number("gap", 1.0);
        let n = look.add(n);
        look.connect(last, n, 0);
        last = n;
    }
    look.connect(last, out, 0);
    let begun = std::time::Instant::now();
    assert!(at_frame(&p, 50).at(80, 50)[3] > 0.9);
    assert!(begun.elapsed().as_secs() < 30);
}

#[test]
fn a_picture_can_be_pinned_to_four_corners() {
    let quarters = || {
        let (x, y) = (W / 2, H / 2);
        let parts =
            [(RED, rect(0, 0, x, y)), (GREEN, rect(x, 0, W, y)), (BLUE, rect(x, y, W, H)), (WHITE, rect(0, y, x, H))];
        vec![paint("a", &parts)]
    };
    let go = |to: [f32; 8]| {
        run(Kind::CornerPin, quarters(), |n| {
            for (k, v) in ["x1", "y1", "x2", "y2", "x3", "y3", "x4", "y4"].iter().zip(to) {
                n.set_number(k, v);
            }
        })
    };
    let (green, white) = ([0.0, 1.0, 0.0, 1.0], [1.0; 4]);
    let same = go([0.0, 0.0, 100.0, 0.0, 100.0, 100.0, 0.0, 100.0]);
    is(&same, 5, 5, R);
    // To half its size, in the middle.
    let half = go([25.0, 25.0, 75.0, 25.0, 75.0, 75.0, 25.0, 75.0]);
    is(&half, 35, 50, CLEAR);
    is(&half, 45, 30, R);
    is(&half, 115, 30, green);
    is(&half, 115, 70, B);
    is(&half, 45, 70, white);
    // Seen from the side: the middle of the picture is where the diagonals
    // cross, nearer to the side that is further away.
    let side = go([0.0, 0.0, 100.0, 30.0, 100.0, 70.0, 0.0, 100.0]);
    let middle = (0..W).find(|x| near(side.at(*x, 48), green, 0.3)).unwrap();
    assert!((middle - 114).abs() <= 2, "{middle}");
    is(&side, 155, 10, CLEAR);
    // Turned over it is a mirror image. Folded there is nothing to see.
    is(&go([100.0, 0.0, 0.0, 0.0, 0.0, 100.0, 100.0, 100.0]), 5, 5, green);
    assert!(go([0.0, 0.0, 100.0, 100.0, 100.0, 0.0, 0.0, 100.0]).px.iter().all(|p| *p == CLEAR));
}

#[test]
fn a_map_displaces_a_picture() {
    let go = |map: Layer, by: f32| {
        run(Kind::Displace, vec![paint("a", &[(RED, BLOCK)]), map], |n| {
            n.set_number("by", by);
            n.set_number("x", 20.0);
            n.set_number("y", 0.0);
            n.set_number("soft", 0.0);
        })
    };
    let all = rect(-60, -60, W + 60, H + 60);
    // White moves it all the way to the right, grey and nothing not at all.
    let white = go(paint("m", &[(WHITE, all)]), 1.0);
    is(&white, 70, 50, CLEAR);
    is(&white, 115, 50, R);
    is(&go(paint("m", &[(GREY, all)]), 1.0), 62, 50, R);
    is(&go(paint("m", &[(WHITE, rect(0, 0, 10, 10))]), 1.0), 65, 50, R);
    // Red says how far sideways.
    is(&go(paint("m", &[([0, 128, 0, 255], all)]), 2.0), 45, 50, R);
    // An even map has no slopes.
    is(&go(paint("m", &[(WHITE, all)]), 0.0), 62, 50, R);
    let step =
        go(paint("m", &[([0, 0, 0, 255], rect(-60, -60, 80, H + 60)), (WHITE, rect(80, -60, 300, H + 60))]), 0.0);
    assert!(near(step.at(62, 50), R, 0.02) && near(step.at(95, 50), R, 0.02));
}

#[test]
fn effects_are_faded_by_their_mask() {
    let layers = vec![paint("a", &[(RED, rect(0, 0, 160, 100))]), paint("m", &[(WHITE, rect(0, 0, 80, 100))])];
    let p = run(Kind::Flat, layers, |n| {
        n.set_colour("colour", [0.0, 0.0, 1.0]);
        n.set_number("strength", 50.0);
    });
    is(&p, 40, 50, [0.5, 0.0, 0.5, 1.0]);
    is(&p, 120, 50, R);
}

#[test]
fn a_look_that_does_nothing_changes_nothing() {
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    p.background = Some([30, 200, 60]);
    let (bg, ch) = (p.groups[0].id, p.groups[3].id);
    let mut a = paint("a", &[([200, 90, 0, 200], rect(5, 5, 120, 90))]);
    a.group = Some(bg);
    a.opacity = 0.7;
    let mut b = paint("b", &[([0, 0, 90, 100], rect(50, 20, 155, 80))]);
    b.group = Some(ch);
    p.shot_mut(0).layers = vec![Arc::new(a), Arc::new(b)];
    assert!(is_plain(&p, &p.shots[0]));
    let want = final_px(&p, &p.shots[0], 0, true);
    let bare = final_px(&p, &p.shots[0], 0, false);
    for look in [Look::new("whole"), Look::for_shot("branches", &p.shots[0])] {
        let branches = look.nodes.len();
        p.shot_mut(0).look = Some(look.id);
        p.looks = vec![Arc::new(look)];
        assert!(!is_plain(&p, &p.shots[0]));
        let (got, got_bare) = (final_px(&p, &p.shots[0], 0, true), final_px(&p, &p.shots[0], 0, false));
        let off = |a: &[Px], b: &[Px]| a.iter().zip(b).flat_map(|(a, b)| (0..4).map(|i| a[i].abs_diff(b[i]))).max();
        assert_eq!((off(&got, &want), off(&got_bare, &bare)), (Some(0), Some(0)), "{branches} nodes");
    }
    p.shot_mut(0).look = Some(12345678);
    assert!(is_plain(&p, &p.shots[0]), "a look that is gone counts as none");
}

#[test]
fn the_camera_is_used_with_and_without_a_look() {
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    p.shot_mut(0).layers = vec![Arc::new(paint("a", &[(RED, rect(-80, 0, 0, 100)), (BLUE, rect(80, 0, 160, 100))]))];
    let group = p.groups[0].id;
    p.shot_mut(0).camera.add_key(0, Pose::default());
    p.shot_mut(0).camera.add_key(10, Pose { x: -80.0, ..Pose::default() });
    let px = |p: &Project, f: u32, x: usize| final_px(p, &p.shots[0], f, true)[50 * W as usize + x];
    assert_eq!((px(&p, 0, 10), px(&p, 0, 100)), (WHITE, BLUE));
    assert_eq!((px(&p, 10, 10), px(&p, 10, 100)), (RED, WHITE));
    assert_eq!((px(&p, 5, 10), px(&p, 5, 60), px(&p, 5, 140)), (RED, WHITE, BLUE));
    // Further away: half as far.
    p.shot_mut(0).layer_mut(0).group = Some(group);
    p.groups[0].depth = 0.5;
    assert_eq!((px(&p, 10, 10), px(&p, 10, 60), px(&p, 10, 140)), (RED, WHITE, BLUE));
    let look = Look::new("l");
    p.shot_mut(0).look = Some(look.id);
    p.looks = vec![Arc::new(look)];
    assert_eq!((px(&p, 10, 10), px(&p, 10, 60), px(&p, 10, 140)), (RED, WHITE, BLUE));
    // Zoomed out, the paper goes on.
    p.shot_mut(0).camera = crate::camera::Camera::new(Pose { zoom: 0.5, ..Pose::default() });
    let out = final_px(&p, &p.shots[0], 0, true);
    assert_eq!(out[2 * W as usize + 80], WHITE);
}

#[test]
fn previews_look_like_the_real_thing() {
    // All kinds of effects at once, at full and at half size.
    let mut p = setup(
        Node::new(Kind::Reroute, [0.0; 2]),
        vec![paint(
            "a",
            &[
                ([210, 120, 60, 255], rect(-60, -40, 240, 160)),
                (WHITE, BLOCK),
                ([20, 30, 90, 255], rect(20, 60, 90, 90)),
            ],
        )],
    );
    let id = p.looks[0].id;
    let look = p.look_mut(id).unwrap();
    let mut last = look.input(look.output().unwrap().id, 0).unwrap().from;
    for kind in [Kind::Adjust, Kind::Glow, Kind::Blur, Kind::LensBlur, Kind::Transform, Kind::Lens, Kind::Distort] {
        let mut n = Node::new(kind, [0.0; 2]);
        n.set_number("exposure", 0.3);
        n.set_number("size", if kind == Kind::Transform { 120.0 } else { 9.0 });
        n.set_number("turn", 12.0);
        n.set_number("dark", 40.0);
        n.set_number("bend", 20.0);
        let n = look.add(n);
        look.connect(last, n, 0);
        last = n;
    }
    let out = look.output().unwrap().id;
    look.connect(last, out, 0);
    let scene = Scene::new(&p, &p.shots[0], 7);
    let large = picture(&scene).unwrap();
    let small = picture(&Scene { scale: 0.5, ..scene }).unwrap();
    assert_eq!(small.rect, rect(0, 0, W / 2, H / 2));
    let mut off = 0.0f32;
    let half = large.half();
    for (a, b) in half.px.iter().zip(&small.px) {
        off = off.max((0..4).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max));
    }
    assert!(off < 0.06, "differs by {off}");
}

#[test]
fn previews_of_each_camera_and_light_node_do_too() {
    let paper = || {
        paint(
            "a",
            &[
                ([90, 60, 110, 255], rect(-60, -60, 240, 180)),
                ([210, 120, 60, 255], rect(-60, 60, 240, 180)),
                (WHITE, rect(70, 20, 90, 40)),
                ([20, 30, 90, 255], rect(20, 50, 60, 90)),
            ],
        )
    };
    let depth = || paint("d", &[([120, 120, 120, 255], rect(-60, 60, 240, 180)), (WHITE, rect(20, 50, 60, 90))]);
    let kinds: [(Kind, &[(&str, f32)]); 27] = [
        (Kind::Glow, &[("type", 2.0), ("size", 16.0)]),
        (Kind::Glare, &[("type", 0.0), ("length", 60.0)]),
        (Kind::Glare, &[("type", 1.0), ("length", 60.0)]),
        (Kind::Glare, &[("type", 2.0), ("disc", 24.0)]),
        (Kind::Rays, &[]),
        (Kind::LensBlur, &[("size", 16.0), ("shape", 7.0), ("rim", 50.0)]),
        (Kind::Focus, &[("size", 16.0)]),
        (Kind::Focus, &[("size", 16.0), ("type", 2.0), ("focus", 50.0)]),
        (Kind::Sharpen, &[("clarity", 40.0), ("size", 6.0)]),
        (Kind::Fringes, &[("size", 8.0)]),
        (Kind::Vignette, &[]),
        (Kind::Shake, &[("amount", 10.0), ("blur", 0.0)]),
        (Kind::Letterbox, &[("soft", 6.0)]),
        (Kind::Levels, &[("low", 10.0), ("middle", 1.4)]),
        (Kind::FilmGrain, &[("stock", 5.0), ("size", 1500.0), ("amount", 60.0)]),
        (Kind::OldFilm, &[("dust", 0.0), ("scratches", 0.0), ("weave", 4.0)]),
        (Kind::OldScreen, &[("line", 12.0), ("dots", 0.0), ("noise", 0.0), ("bend", 0.0)]),
        // Fine ones, and those in four colours, are nothing but edges: see `fine_dots_have_the_same_shades_in_a_preview`.
        (Kind::Halftone, &[("size", 72.0)]),
        (Kind::Posterise, &[("soft", 40.0)]),
        (Kind::Painterly, &[("size", 12.0), ("marks", 0.0)]),
        (Kind::Outline, &[("place", 1.0)]),
        (Kind::Haze, &[("type", 0.0), ("size", 60.0)]),
        (Kind::Haze, &[("type", 1.0), ("size", 60.0)]),
        (Kind::Haze, &[("type", 2.0), ("size", 60.0)]),
        (Kind::Sharpen, &[("amount", 100.0), ("size", 4.0)]),
        (Kind::CornerPin, &[("x1", 10.0), ("y1", 20.0), ("x3", 90.0), ("y4", 80.0)]),
        (Kind::Displace, &[("by", 1.0), ("x", 12.0), ("soft", 12.0)]),
    ];
    for (kind, set) in kinds {
        let mut n = Node::new(kind, [0.0; 2]);
        set.iter().for_each(|(k, v)| n.set_number(k, *v));
        let mut layers = vec![paper()];
        if matches!(kind, Kind::Focus | Kind::Haze | Kind::Displace) {
            layers.push(depth());
        }
        let p = setup(n, layers);
        let scene = Scene::new(&p, &p.shots[0], 7);
        let large = picture(&scene).unwrap().half();
        let small = picture(&Scene { scale: 0.5, ..scene }).unwrap();
        // Single pixels may differ where lines are fine. The whole may not.
        let off = |(a, b): (&[f32; 4], &[f32; 4])| (0..4).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max);
        let mut all: Vec<f32> = large.px.iter().zip(&small.px).map(off).collect();
        all.sort_by(f32::total_cmp);
        let (mean, most) = (all.iter().sum::<f32>() / all.len() as f32, all[all.len() * 98 / 100]);
        assert!(mean < 0.012 && most < 0.08, "{} {set:?}: {mean} on average, {most} at the worst", kind.spec().name);
    }
}

#[test]
fn odd_graphs_do_no_harm() {
    let mut p = setup(Node::new(Kind::Mix, [0.0; 2]), vec![paint("a", &[(RED, BLOCK)]), paint("b", &[(BLUE, BLOCK)])]);
    let id = p.looks[0].id;
    let (mix, a, out) = {
        let l = &p.looks[0];
        (l.nodes[0].id, l.nodes[1].id, l.output().unwrap().id)
    };
    // Muted: what is below passes.
    p.look_mut(id).unwrap().node_mut(mix).unwrap().muted = true;
    is(&at_frame(&p, 0), 80, 50, R);
    p.look_mut(id).unwrap().node_mut(a).unwrap().muted = true;
    is(&at_frame(&p, 0), 80, 50, CLEAR);
    p.look_mut(id).unwrap().nodes.iter_mut().for_each(|n| n.muted = false);
    // Looking at another node.
    let scene = Scene { paper: false, node: Some(a), ..Scene::new(&p, &p.shots[0], 0) };
    is(&picture(&scene).unwrap(), 80, 50, R);
    is(&picture(&Scene { node: Some(99_999_999), ..scene }).unwrap(), 80, 50, B);
    // Circles are refused, and survived if a file has them all the same.
    let look = p.look_mut(id).unwrap();
    let r1 = look.add(Node::new(Kind::Reroute, [0.0; 2]));
    let r2 = look.add(Node::new(Kind::Blur, [0.0; 2]));
    assert!(look.connect(r1, r2, 0) && !look.connect(r2, r1, 0) && !look.connect(r2, r2, 0));
    assert!(!look.connect(out, r1, 0) && !look.connect(mix, out, 1) && !look.connect(mix, 5, 0));
    look.links.push(Link { from: r2, to: r1, input: 0 });
    look.connect(r2, mix, 1);
    look.links.push(Link { from: mix, to: a, input: 0 });
    let _ = at_frame(&p, 0);
    let look = p.look_mut(id).unwrap();
    look.nodes.retain(|n| n.id != mix);
    is(&at_frame(&p, 0), 80, 50, CLEAR);
    p.look_mut(id).unwrap().nodes.retain(|n| n.id != out);
    is(&at_frame(&p, 0), 80, 50, B); // no output: simply the layers
}

#[test]
fn looks_are_edited_without_loose_ends() {
    let mut l = Look::new("l");
    let (src, out) = (l.nodes[0].id, l.nodes[1].id);
    let blur = l.add(Node::new(Kind::Blur, [0.0; 2]));
    assert!(l.insert_in(l.links[0], blur));
    assert_eq!((l.input(blur, 0).unwrap().from, l.input(out, 0).unwrap().from), (src, blur));
    assert!(!l.insert_in(l.links[0], blur), "already in use");
    let copies = l.insert(l.nodes.clone(), &l.links.clone(), vec![], [10.0, 0.0]);
    assert_eq!(copies.len(), 2, "never a second output");
    assert_eq!(l.input(copies[1], 0).unwrap().from, copies[0]);
    l.remove(&[blur], true);
    assert_eq!(l.input(out, 0).unwrap().from, src);
    l.remove(&[src], false);
    assert!(l.input(out, 0).is_none() && l.links.iter().all(|k| l.node(k.from).is_some() && l.node(k.to).is_some()));
    let again = l.duplicate("m");
    assert!(again.nodes.iter().all(|n| l.node(n.id).is_none()) && again.nodes.len() == l.nodes.len());
    assert_eq!(again.links.len(), l.links.len());
}

#[test]
fn values_have_keys() {
    let mut p = setup(Node::new(Kind::Transform, [0.0; 2]), block(RED));
    let id = p.looks[0].id;
    let mut x = Keyed::new(0.0);
    x.add_key(0, 0.0);
    x.add_key(10, 50.0);
    x.set_ease(0, Ease::Linear);
    let n = p.looks[0].nodes[0].id;
    let look = p.look_mut(id).unwrap();
    look.node_mut(n).unwrap().set("x", Value::Number(x));
    let mut flip = Keyed::new(0.0);
    flip.add_key(0, 0.0);
    flip.add_key(4, 1.0);
    look.node_mut(n).unwrap().set("flip", Value::Number(flip));
    assert_eq!(look.key_frames(&[]), [0, 4, 10]);
    assert_eq!(look.key_frames(&[n + 1000]), [0i32; 0]);
    let p = &p;
    is(&at_frame(p, 0), 98, 50, R);
    is(&at_frame(p, 10), 145, 50, R);
    is(&at_frame(p, 10), 98, 50, CLEAR);
    is(&at_frame(p, 5), 123, 50, R);
}

#[test]
fn keys_of_a_look_are_edited_together() {
    let mut l = Look::new("l");
    let a = l.add(Node::new(Kind::Blur, [0.0; 2]));
    let b = l.add(Node::new(Kind::Glow, [0.0; 2]));
    for id in [a, b] {
        let n = l.node_mut(id).unwrap();
        let i = n.kind.spec().params.iter().position(|p| p.key == "size").unwrap();
        n.values[i].toggle_key(3);
        n.values[i].toggle_key(8);
        assert!(n.values[i].has_key(3) && !n.values[i].has_key(4));
        n.values[i].toggle_key(8);
        assert!(!n.values[i].has_key(8));
        n.values[i].toggle_key(8);
    }
    assert_eq!(l.key_frames(&[]), [3, 8]);
    l.move_keys(&[a], 3, 5);
    assert_eq!((l.key_frames(&[a]), l.key_frames(&[b])), (vec![5, 8], vec![3, 8]));
    assert_eq!(l.key_frames(&[]), [3, 5, 8]);
    l.set_ease(&[], 8, Ease::Hold);
    assert_eq!((l.ease_at(&[a], 8), l.ease_at(&[b], 8)), (Some(Ease::Hold), Some(Ease::Hold)));
    l.set_ease(&[b], 8, Ease::In);
    assert_eq!((l.ease_at(&[a], 8), l.ease_at(&[b], 8), l.ease_at(&[], 7)), (Some(Ease::Hold), Some(Ease::In), None));
    // A key moved onto another takes its place.
    l.move_keys(&[a], 5, 8);
    assert_eq!(l.key_frames(&[a]), [8]);
    l.remove_keys(&[], 8);
    assert_eq!(l.key_frames(&[]), [3]);
    let n = l.node_mut(b).unwrap();
    n.values.iter_mut().for_each(|v| v.clear_keys(3));
    assert_eq!(l.key_frames(&[]), [0i32; 0]);
}

#[test]
fn equal_frames_are_recognised() {
    let stamp = |p: &Project, f: u32| eval::stamp(&Scene::new(p, &p.shots[0], f));
    let mut p = setup(Node::new(Kind::Blur, [0.0; 2]), block(RED));
    assert_eq!(stamp(&p, 0), stamp(&p, 50), "a hold");
    assert_ne!(stamp(&p, 0), stamp(&p, 100), "after the drawing");
    let before = stamp(&p, 0);
    let id = p.looks[0].id;
    p.look_mut(id).unwrap().nodes[0].set_number("size", 3.0);
    let after = stamp(&p, 0);
    assert_ne!(before, after);
    // Nodes that lead nowhere do not count.
    p.look_mut(id).unwrap().add(Node::new(Kind::Noise, [0.0; 2]));
    assert_eq!(stamp(&p, 0), after);
    p.shot_mut(0).camera.set(0, Pose { x: 1.0, ..Pose::default() });
    assert_ne!(stamp(&p, 0), after);
    let grain = setup(Node::new(Kind::Grain, [0.0; 2]), block(RED));
    assert_ne!(stamp(&grain, 0), stamp(&grain, 1));
    let scene = Scene::new(&p, &p.shots[0], 0);
    assert_ne!(eval::stamp(&scene), eval::stamp(&Scene { scale: 0.5, ..scene }));
}

#[test]
fn results_are_remembered_and_work_can_be_cancelled() {
    let p = setup(Node::new(Kind::Blur, [0.0; 2]), block(RED));
    let memo = Mutex::new(Memo::new(100 << 20));
    let scene = Scene { memo: Some(&memo), ..Scene::new(&p, &p.shots[0], 0) };
    let first = picture(&scene).unwrap();
    assert_eq!(picture(&scene).unwrap(), first);
    let small = Mutex::new(Memo::new(10));
    assert_eq!(picture(&Scene { memo: Some(&small), ..scene }).unwrap(), first);
    let stop = AtomicBool::new(true);
    assert_eq!(picture(&Scene { cancel: Some(&stop), memo: None, ..scene }), None);
}

#[test]
fn damaged_looks_are_repaired() {
    let mut l = Look::new("l");
    l.nodes[0].values.clear();
    l.nodes[1].values.push(Value::Palette(vec![]));
    let mut n = Node::new(Kind::Blur, [f32::NAN, 1e30]);
    n.values = vec![Value::Source(Source::Shot), Value::Number(Keyed::new(f32::INFINITY))];
    let n = l.add(n);
    l.add(Node::new(Kind::Output, [0.0; 2]));
    l.links.push(Link { from: n, to: n, input: 0 });
    l.links.push(Link { from: 1 << 60, to: n, input: 7 });
    l.backdrops.push(Backdrop { rect: [f32::NAN, 0.0, -5.0, f32::INFINITY], ..Backdrop::new("f") });
    let l = l.sane();
    assert_eq!(l.nodes.len(), 3, "one output");
    assert_eq!(l.links.len(), 1);
    assert!(l
        .nodes
        .iter()
        .all(|n| n.values.len() == n.kind.spec().params.len() && n.pos.iter().all(|v| v.is_finite())));
    assert_eq!(l.nodes[2].value("size"), Some(&Value::Number(Keyed::new(20.0))));
}

#[test]
fn groups_are_known_to_layers_and_looks() {
    let mut p = Project::new("p", 10, 10, 24.0);
    let id = p.groups[1].id;
    p.shot_mut(0).layer_mut(0).group = Some(id);
    // The paper, the group, both together, and the output.
    assert_eq!(Look::for_shot("x", &p.shots[0]).nodes.len(), 4);
    p.remove_group(id);
    assert_eq!((p.groups.len(), p.shots[0].layers[0].group), (3, None));
    assert!(Group::usual()[0].same_as(&p.groups[0]));
    let _ = render::paper_rgba(None);
}

/// Layers going through a blur and an adjustment, whose mask is a second layer.
/// Returns the ids of both.
fn chain() -> (Project, [u64; 2]) {
    let mut adjust = Node::new(Kind::Adjust, [600.0, 0.0]);
    adjust.set_number("exposure", -2.0);
    let layers = vec![paint("a", &[(RED, BLOCK)]), paint("m", &[(WHITE, rect(60, 30, 80, 70))])];
    let mut p = setup(adjust, layers);
    let l = p.graph_mut(p.looks[0].id).unwrap();
    let adjust = l.nodes[0].id;
    let mut blur = Node::new(Kind::Blur, [300.0, 0.0]);
    blur.set_number("size", 6.0);
    let blur = l.add(blur);
    let into = *l.input(adjust, 0).unwrap();
    assert!(l.insert_in(into, blur));
    (p, [blur, adjust])
}
fn inner(p: &Project, node: u64) -> &Look {
    let n = p.looks.iter().chain(&p.node_groups).find_map(|l| l.node(node)).unwrap();
    p.node_group(n.group.as_ref().unwrap().id).unwrap()
}

#[test]
fn a_node_group_does_what_its_nodes_did() {
    let (mut p, picked) = chain();
    let look = p.looks[0].id;
    let before = at_frame(&p, 0);
    let g = p.make_node_group(look, &picked, "Soft").unwrap();
    assert_eq!(at_frame(&p, 0), before);
    let l = &p.looks[0];
    assert_eq!((l.nodes.len(), l.links.len()), (4, 3), "two layers, the group and the output");
    let names: Vec<_> = group::sockets(l.node(g).unwrap(), &p.node_groups);
    assert_eq!(names, [(0, "Picture"), (1, "Mask")]);
    assert_eq!(group::title(l.node(g).unwrap(), &p.node_groups), "Soft");
    // One group in another, and all of it taken apart again.
    let outer = p.make_node_group(look, &[g], "Outer").unwrap();
    assert_eq!(at_frame(&p, 0), before);
    assert_eq!(p.undo_node_group(look, outer).unwrap().len(), 1);
    assert_eq!(at_frame(&p, 0), before);
    let g = p.looks[0].nodes.iter().find(|n| n.kind == Kind::Group).unwrap().id;
    assert_eq!(p.undo_node_group(look, g).unwrap().len(), 2);
    assert_eq!(at_frame(&p, 0), before);
    let l = &p.looks[0];
    assert_eq!((l.nodes.len(), l.links.len()), (5, 4), "as it was in the beginning");
    // Muted, it passes on what comes first.
    let picked: Vec<u64> =
        l.nodes.iter().filter(|n| [Kind::Blur, Kind::Adjust].contains(&n.kind)).map(|n| n.id).collect();
    let g = p.make_node_group(look, &picked, "Soft").unwrap();
    p.graph_mut(look).unwrap().node_mut(g).unwrap().muted = true;
    is(&at_frame(&p, 0), 80, 50, R);
}

#[test]
fn each_use_of_a_group_has_its_own_values() {
    let (mut p, [blur, adjust]) = chain();
    let look = p.looks[0].id;
    let g = p.make_node_group(look, &[blur, adjust], "Dark").unwrap();
    let id = inner(&p, g).id;
    let inside = p.graph_mut(id).unwrap();
    inside.show_value(adjust, "exposure", "How dark");
    inside.show_value(blur, "size", "How soft");
    assert!(inside.is_shown(blur, "size"));
    let keys: Vec<String> = inside.dials.iter().map(|d| d.key.clone()).collect();
    let red = |p: &Project| at_frame(p, 0).at(75, 50)[0];
    let first = red(&p);
    assert!(first < 0.7, "{first}");

    // A second shot with a look of its own uses the same group, but brighter.
    let mut other = p.looks[0].duplicate("Other");
    let use_ = other.nodes.iter_mut().find(|n| n.kind == Kind::Group).unwrap();
    use_.set_number(&keys[0], 0.0);
    use_.set_number(&keys[1], 0.0);
    let mut shot = Shot::clone(&p.shots[0]);
    (shot.id, shot.look) = (new_id(), Some(other.id));
    p.shots.push(Arc::new(shot));
    p.looks.push(Arc::new(other));
    let second = |p: &Project| picture(&Scene { paper: false, ..Scene::new(p, &p.shots[1], 0) }).unwrap().at(75, 50)[0];
    assert!(second(&p) > 0.99 && (red(&p) - first).abs() < 1e-6);
    assert_ne!(stamp(&Scene::new(&p, &p.shots[0], 0)), stamp(&Scene::new(&p, &p.shots[1], 0)));

    // A change inside shows wherever nothing else was set.
    p.graph_mut(id).unwrap().node_mut(adjust).unwrap().set_number("exposure", -8.0);
    assert!(red(&p) < 0.3 && second(&p) > 0.99);
    let n = p.looks[1].nodes.iter().find(|n| n.kind == Kind::Group).unwrap();
    let all = group::shown(n, &p.node_groups);
    let all: Vec<_> = all.iter().map(|s| (s.label, s.param.key, s.own)).collect();
    assert_eq!(all, [("How dark", "exposure", true), ("How soft", "size", true)]);
    let n = n.id;
    p.graph_mut(p.looks[1].id).unwrap().node_mut(n).unwrap().reset(&keys[0]);
    assert!(second(&p) < 0.3, "back to that of the group");

    // Keys of a use count like those of any other node.
    let l = p.graph_mut(p.looks[1].id).unwrap();
    let mut k = Keyed::new(0.0);
    k.add_key(0, -8.0);
    k.add_key(10, 0.0);
    l.node_mut(n).unwrap().set(&keys[0], Value::Number(k));
    assert_eq!(l.key_frames(&[n]), [0, 10]);
    let late = picture(&Scene { paper: false, ..Scene::new(&p, &p.shots[1], 10) }).unwrap().at(75, 50)[0];
    assert!(second(&p) < 0.3 && late > 0.99);

    // A copy for one use only.
    let own = p.own_node_group(p.looks[1].id, n).unwrap();
    assert_eq!((p.group_uses(id), p.group_uses(own)), (1, 1));
    let q = p.node_group(own).unwrap();
    assert_eq!(q.name, "Dark 2");
    let bright = q.nodes.iter().find(|n| n.kind == Kind::Blur).unwrap().id;
    assert!(q.is_shown(bright, "size"), "what is on show came along");
    assert!(late > 0.99 && second(&p) < 0.3);
}

#[test]
fn values_are_passed_on_through_groups_in_groups() {
    let (mut p, [blur, adjust]) = chain();
    let look = p.looks[0].id;
    let a = p.make_node_group(look, &[adjust], "A").unwrap();
    let ga = inner(&p, a).id;
    p.graph_mut(ga).unwrap().show_value(adjust, "exposure", "Light");
    let b = p.make_node_group(look, &[blur, a], "B").unwrap();
    let gb = inner(&p, b).id;
    let key = p.node_group(ga).unwrap().dials[0].key.clone();
    p.graph_mut(gb).unwrap().show_value(a, &key, "Light");
    let key = p.node_group(gb).unwrap().dials[0].key.clone();
    let n = p.looks[0].node(b).unwrap();
    let all = group::shown(n, &p.node_groups);
    assert_eq!((all.len(), all[0].param.key, all[0].own), (1, "exposure", false));
    assert_eq!(*all[0].value, Value::Number(Keyed::new(-2.0)));
    let red = |p: &Project| at_frame(p, 0).at(75, 50)[0];
    assert!(red(&p) < 0.7);
    p.graph_mut(look).unwrap().node_mut(b).unwrap().set_number(&key, 0.0);
    assert!(red(&p) > 0.95);

    // Put into one more group, what is on show stays on show.
    let before = at_frame(&p, 0);
    let c = p.make_node_group(gb, &[a], "C").unwrap();
    assert_eq!(at_frame(&p, 0), before);
    let n = p.looks[0].node(b).unwrap();
    assert_eq!(group::shown(n, &p.node_groups)[0].param.key, "exposure");
    assert!(p.undo_node_group(gb, c).is_some());
    assert_eq!(at_frame(&p, 0), before);

    // Any node inside can be looked at.
    let see = |id: u64| picture(&Scene { paper: false, node: Some(id), ..Scene::new(&p, &p.shots[0], 0) }).unwrap();
    let inside = group::inside(b, blur);
    assert!(see(inside).at(58, 50)[3] > 0.05, "blurred");
    let bare = &p.looks[0].nodes.iter().find(|n| n.kind == Kind::Layers).unwrap().id;
    assert_eq!(see(*bare).at(58, 50)[3], 0.0);
    assert_eq!(see(b), before, "the group itself");
}

#[test]
fn some_nodes_cannot_be_a_group() {
    let (mut p, [blur, adjust]) = chain();
    let look = p.looks[0].id;
    let layers: Vec<u64> = p.looks[0].nodes.iter().filter(|n| n.kind == Kind::Layers).map(|n| n.id).collect();
    let before = p.looks[0].clone();
    assert!(p.make_node_group(look, &[], "G").is_err());
    assert!(p.make_node_group(look, &[p.looks[0].output().unwrap().id], "G").is_err(), "the output stays where it is");
    assert!(p.make_node_group(look, &layers, "G").is_err(), "both lead out");
    assert!(p.make_node_group(look, &[layers[0], adjust], "G").is_err(), "the blur is between them");
    assert_eq!((&before, p.node_groups.len()), (&p.looks[0], 0), "nothing was changed");
    // Nothing leads out: the last one is the result.
    let l = p.graph_mut(look).unwrap();
    l.links.retain(|k| k.from != adjust);
    let g = p.make_node_group(look, &[blur, adjust], "G").unwrap();
    let inside = inner(&p, g);
    assert_eq!(inside.input(inside.output().unwrap().id, 0).unwrap().from, adjust);
}

#[test]
fn groups_are_mended_and_removed() {
    let (mut p, picked) = chain();
    let look = p.looks[0].id;
    let g = p.make_node_group(look, &picked, "G").unwrap();
    let id = inner(&p, g).id;
    p.graph_mut(id).unwrap().show_value(picked[0], "size", "Size");
    let key = p.node_group(id).unwrap().dials[0].key.clone();
    p.graph_mut(look).unwrap().node_mut(g).unwrap().set_number(&key, 40.0);
    // The mask goes, and the node with the value.
    let inside = p.graph_mut(id).unwrap();
    let mask = inside.nodes.iter().find(|n| n.name == "Mask").unwrap().id;
    inside.remove(&[mask, picked[0]], true);
    p.mend_group(id);
    let n = p.looks[0].node(g).unwrap();
    assert!(n.values.is_empty() && p.node_group(id).unwrap().dials.is_empty());
    assert_eq!(p.looks[0].links.iter().filter(|l| l.to == g).count(), 1);
    assert_eq!(group::free_slot(p.node_group(id).unwrap()), Some(1));

    // A group that has itself inside does no harm.
    let again = Node::group(id, [0.0; 2]);
    let inside = p.graph_mut(id).unwrap();
    let again = inside.add(again);
    let into = *inside.input(inside.output().unwrap().id, 0).unwrap();
    assert!(inside.insert_in(into, again));
    assert!(p.group_has(id, id));
    assert!(at_frame(&p, 0).at(90, 50)[3] > 0.9);

    p.remove_node_group(id);
    assert!(p.node_groups.is_empty() && p.looks[0].node(g).is_none());
    is(&at_frame(&p, 0), 80, 50, R);
    // One that is gone passes on what comes in.
    let l = p.graph_mut(look).unwrap();
    let into = *l.input(l.output().unwrap().id, 0).unwrap();
    let gone = l.add(Node::group(u64::MAX, [0.0; 2]));
    assert!(l.insert_in(into, gone));
    is(&at_frame(&p, 0), 80, 50, R);
}

#[test]
fn a_shot_is_cut_in_two_with_the_keys_in_its_groups() {
    let (mut p, picked) = chain();
    let g = p.make_node_group(p.looks[0].id, &picked, "G").unwrap();
    let id = inner(&p, g).id;
    let mut k = Keyed::new(0.0);
    k.add_key(0, 0.0);
    k.add_key(20, -8.0);
    p.graph_mut(id).unwrap().node_mut(picked[1]).unwrap().set("exposure", Value::Number(k));
    let whole = |p: &Project, shot: usize, f: u32| picture(&Scene::new(p, &p.shots[shot], f)).unwrap();
    let before = [0, 9, 10, 15].map(|f| whole(&p, 0, f));
    assert!(p.split_shot(0, 10));
    let after = [whole(&p, 0, 0), whole(&p, 0, 9), whole(&p, 1, 0), whole(&p, 1, 5)];
    assert!(before == after);
    assert_eq!((p.looks.len(), p.node_groups.len()), (2, 2));
}

#[test]
fn groups_and_looks_go_from_one_project_to_another() {
    let (mut p, picked) = chain();
    let look = p.looks[0].id;
    let extra = crate::doc::Group::new("Props", 3);
    let layers = p.looks[0].nodes.iter().find(|n| n.kind == Kind::Layers).unwrap().id;
    p.graph_mut(look).unwrap().node_mut(layers).unwrap().set("source", Value::Source(Source::Group(extra.id)));
    p.groups.push(extra);
    let a = p.make_node_group(look, &picked[..1], "A").unwrap();
    let b = p.make_node_group(look, &[a, picked[1], layers], "B").unwrap();
    let id = inner(&p, b).id;

    let mut q = Project::new("q", 80, 60, 24.0);
    let got = q.adopt_node_group(&p, id).unwrap();
    assert_eq!(q.node_groups.len(), 2, "with the one inside");
    assert_eq!(q.adopt_node_group(&p, id), Some(got), "a second time it is there already");
    assert_eq!((q.node_groups.len(), q.groups.last().unwrap().name.as_str()), (2, "Props"));
    let l = q.adopt_look(&p, look).unwrap();
    assert_eq!((q.looks.len(), q.node_groups.len()), (1, 2));
    assert!(q.look(l).unwrap().nodes.iter().any(|n| n.group.as_ref().is_some_and(|u| u.id == got)));
    // Changed since, it is another one.
    p.graph_mut(id).unwrap().node_mut(picked[1]).unwrap().set_number("exposure", 1.0);
    let other = q.adopt_node_group(&p, id).unwrap();
    assert_eq!((other != got, q.node_group(other).unwrap().name.as_str()), (true, "B 2"));
    assert_eq!(q.node_groups.len(), 3);
}

#[test]
fn colour_tables_change_colours() {
    let cube = "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n";
    let file = Arc::new(File::new("swap.cube", cube.as_bytes().to_vec()));
    let set = |n: &mut Node| n.set("file", Value::Pictures(vec![file.clone()]));
    is(&run(Kind::Lut, block(BLUE), set), 80, 50, [B[2], B[1], B[0], 1.0]);
    is(&run(Kind::Lut, block(BLUE), |_| {}), 80, 50, B);
}

/// A shot whose own look blurs, or a shot without one, in a film with a look.
fn film(own: Option<Look>, film: Look) -> Project {
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    p.shot_mut(0).layers = block(BLUE).into_iter().map(Arc::new).collect();
    p.film_look = Some(film.id);
    p.looks.push(Arc::new(film));
    if let Some(l) = own {
        p.shot_mut(0).look = Some(l.id);
        p.looks.push(Arc::new(l));
    }
    p
}
fn with(kind: Kind, f: impl Fn(&mut Node)) -> Look {
    let mut l = Look::new("l");
    let mut n = Node::new(kind, [0.0; 2]);
    f(&mut n);
    let id = l.add(n);
    let link = l.links[0];
    assert!(l.insert_in(link, id));
    l
}

#[test]
fn the_look_of_the_film_goes_on_top() {
    let red = || with(Kind::Flat, |n| n.set_colour("colour", [1.0, 0.0, 0.0]));
    let turn = || with(Kind::Adjust, |n| n.set_number("hue", 120.0));
    // Red, and then green, but not the other way round.
    let both = film(Some(red()), turn());
    let pic = at_frame(&both, 0);
    let c = pic.at(80, 50);
    assert!(c[1] > c[0] + 0.3 && c[1] > c[2] + 0.3, "{c:?}");
    let other = at_frame(&film(Some(turn()), red()), 0);
    is(&other, 80, 50, [1.0, 0.0, 0.0, 1.0]);
    // Without a look of its own the film's is the only one.
    is(&at_frame(&film(None, red()), 0), 80, 50, [1.0, 0.0, 0.0, 1.0]);
    assert!(!is_plain(&film(None, red()), &both.shots[0]));

    // The nodes of both can be looked at.
    let (own, top) = (both.looks[1].clone(), both.looks[0].clone());
    let node = |l: &Look, k: Kind| l.nodes.iter().find(|n| n.kind == k).unwrap().id;
    let at = |id: u64| picture(&Scene { node: Some(id), ..Scene::new(&both, &both.shots[0], 0) }).unwrap();
    is(&at(node(&own, Kind::Flat)), 80, 50, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(at(group::inside(group::FILM, node(&top, Kind::Adjust))).at(80, 50), c);
}

#[test]
fn a_look_can_be_that_of_a_shot_and_of_the_film() {
    let half = with(Kind::Levels, |n| n.set_number("high", 50.0));
    let mut p = film(None, half);
    let once = at_frame(&p, 0).at(80, 50);
    p.shot_mut(0).look = p.film_look;
    let twice = at_frame(&p, 0).at(80, 50);
    assert!(near(twice, [once[0] / 2.0, once[1] / 2.0, once[2] / 2.0, 1.0], 0.01), "{once:?} {twice:?}");
    p.remove_look(p.film_look.unwrap());
    assert_eq!((p.film_look, p.shots[0].look), (None, None));
}

#[test]
fn the_film_has_paper_under_looks_without_any() {
    let mut p = film(None, with(Kind::Levels, |n| n.set_number("high", 50.0)));
    p.background = Some([255; 3]);
    let mut l = Look::for_shot("own", &p.shots[0]);
    l.nodes.iter_mut().for_each(|n| n.set_number("paper", 0.0));
    p.shot_mut(0).look = Some(l.id);
    p.looks.push(Arc::new(l));
    // It reaches the paper as well.
    is(&picture(&Scene::new(&p, &p.shots[0], 0)).unwrap(), 2, 2, [0.5, 0.5, 0.5, 1.0]);
    let bare = at_frame(&p, 0);
    is(&bare, 2, 2, [0.0; 4]);
    assert!(bare.at(80, 50)[3] == 1.0 && bare.at(80, 50)[0] <= 0.5, "{:?}", bare.at(80, 50));
}

/// A yellow lamp and a white sheet of paper on a dark wall.
fn lamp_and_paper() -> Vec<Layer> {
    let wall = paint("wall", &[([30, 30, 40, 255], rect(-60, -60, 240, 180)), (WHITE, rect(110, 40, 130, 60))]);
    vec![wall, paint("lamp", &[([255, 200, 80, 255], rect(30, 40, 50, 60))])]
}

/// Layers, then the lamp alone made to shine, both together, and `kind`.
fn with_a_lamp(kind: Kind, times: f32, set: impl Fn(&mut Node)) -> Project {
    let mut p = setup(Node::new(Kind::Mix, [0.0; 2]), lamp_and_paper());
    let id = p.looks[0].id;
    let look = p.look_mut(id).unwrap();
    look.nodes.retain(|n| n.kind == Kind::Output);
    look.links.clear();
    let out = look.output().unwrap().id;
    let mut layer = |name: &str| {
        let mut n = Node::new(Kind::Layers, [0.0; 2]);
        n.set("source", Value::Source(Source::Layer(name.into())));
        n.set_number("paper", 0.0);
        look.add(n)
    };
    let (wall, lamp) = (layer("wall"), layer("lamp"));
    let mut n = Node::new(Kind::Lamps, [0.0; 2]);
    n.set_number("times", times);
    n.set_number("from", 0.0);
    let bright = look.add(n);
    let mix = look.add(Node::new(Kind::Mix, [0.0; 2]));
    let mut n = Node::new(kind, [0.0; 2]);
    set(&mut n);
    let last = look.add(n);
    for (from, to, input) in [(lamp, bright, 0), (wall, mix, 0), (bright, mix, 1), (mix, last, 0), (last, out, 0)] {
        assert!(look.connect(from, to, input));
    }
    p
}

#[test]
fn a_lamp_looks_the_same_until_light_does_something() {
    let (one, lamp) = (with_a_lamp(Kind::Reroute, 1.0, |_| {}), with_a_lamp(Kind::Reroute, 16.0, |_| {}));
    let (one, lamp) = (at_frame(&one, 0), at_frame(&lamp, 0));
    let off = one.px.iter().flatten().zip(lamp.px.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(off < 0.06, "yellow stays yellow: {off}");
    assert!(!lamp.shines(), "what is finished is as bright as a screen can be");
}

#[test]
fn lamps_do_more_than_white_paper() {
    let size = |by: f32| move |n: &mut Node| n.set_number("size", by);
    // How much is lit next to the lamp and next to the paper.
    let sides = |p: &Pic, far: i32| (p.at(50 + far, 50)[0], p.at(130 + far, 50)[0]);
    for (kind, by, far) in [(Kind::Glow, 40.0, 12), (Kind::LensBlur, 30.0, 8), (Kind::Blur, 16.0, 8)] {
        let (dim, lit) = (with_a_lamp(kind, 1.0, size(by)), with_a_lamp(kind, 16.0, size(by)));
        let (dim, lit) = (sides(&at_frame(&dim, 0), far), sides(&at_frame(&lit, 0), far));
        assert!(lit.0 > dim.0 + 0.08, "{kind:?}: {dim:?} {lit:?}");
        assert!((lit.1 - dim.1).abs() < 0.05, "{kind:?} leaves the paper alone: {dim:?} {lit:?}");
    }
    let stars = |times| with_a_lamp(Kind::Glare, times, |n| n.set_number("length", 30.0));
    let (dim, lit) = (sides(&at_frame(&stars(1.0), 0), 40), sides(&at_frame(&stars(16.0), 0), 40));
    assert!(lit.0 > dim.0 + 0.03, "{dim:?} {lit:?}");
}

#[test]
fn light_can_come_from_lamps_only() {
    for kind in [Kind::Glow, Kind::Glare, Kind::Rays] {
        let run = |from: f32| {
            let set = |n: &mut Node| {
                n.set_number("from", from);
                n.set_number("size", 20.0);
                n.set_number("length", 40.0);
                n.set_number("x", 90.0 / 1.6);
            };
            at_frame(&with_a_lamp(kind, 16.0, set), 0)
        };
        // Right of the paper, and left of the lamp.
        let (all, lamps) = (run(60.0), run(120.0));
        assert!(all.at(133, 50)[2] > 0.2, "{kind:?}: {:?}", all.at(133, 50));
        assert!(lamps.at(133, 50)[2] < 0.19 && lamps.at(27, 50)[0] > 0.2, "{kind:?}: {:?}", lamps.at(133, 50));
    }
}

#[test]
fn lamps_get_through_colour_nodes_and_moves() {
    // Colours are changed, and it still shines afterwards.
    for kind in [Kind::Adjust, Kind::Curves, Kind::Balance, Kind::FilmGrain, Kind::Grain, Kind::Transform, Kind::Shake]
    {
        let mut p = with_a_lamp(kind, 16.0, |n| n.set_number("turn", 3.0));
        let id = p.looks[0].id;
        let look = p.look_mut(id).unwrap();
        let out = look.output().unwrap().id;
        let last = look.input(out, 0).unwrap().from;
        let mut n = Node::new(Kind::Glow, [0.0; 2]);
        n.set_number("size", 40.0);
        let glow = look.add(n);
        look.connect(last, glow, 0);
        look.connect(glow, out, 0);
        let p = at_frame(&p, 0);
        let (lamp, paper) = (p.at(62, 50)[0], p.at(142, 50)[0]);
        assert!(lamp > paper + 0.06, "{kind:?}: {lamp} {paper}");
    }
}

#[test]
fn no_node_is_upset_by_a_lamp() {
    for s in SPECS.iter().filter(|s| !matches!(s.kind, Kind::Output | Kind::Group | Kind::Entry)) {
        let p = with_a_lamp_in_all(s.kind);
        let scene = Scene { paper: false, ..Scene::new(&p, &p.shots[0], 3) };
        let pic = picture(&scene).unwrap();
        for p in &pic.px {
            let fine = p.iter().all(|v| (-1e-4..=1.0001).contains(v)) && p[..3].iter().all(|v| *v <= p[3] + 1e-3);
            assert!(fine, "{}: {p:?}", s.name);
        }
    }
}

/// The lamp goes into every input there is.
fn with_a_lamp_in_all(kind: Kind) -> Project {
    let mut p = with_a_lamp(Kind::Reroute, 64.0, |_| {});
    let id = p.looks[0].id;
    let look = p.look_mut(id).unwrap();
    let out = look.output().unwrap().id;
    let last = look.input(out, 0).unwrap().from;
    let node = look.add(Node::new(kind, [0.0; 2]));
    for i in 0..kind.spec().inputs.len() {
        look.connect(last, node, i);
    }
    look.connect(node, out, 0);
    p
}

#[test]
fn a_moved_lamp_has_no_dark_edge() {
    // None but the little that makes any picture sharp.
    let least = |times: f32| {
        let p = at_frame(&with_a_lamp(Kind::Transform, times, |n| n.set_number("x", 0.5)), 0);
        (20..60).map(|x| p.at(x, 50)[0]).fold(1.0, f32::min)
    };
    let (dim, lit) = (least(1.0), least(32.0));
    assert!(dim > 0.0 && (lit - dim).abs() < 0.01, "{dim} {lit}");
}

/// All of the shot on white paper, going through one node, as in a new look.
fn on_paper(kind: Kind, layers: Vec<Layer>, f: impl Fn(&mut Node)) -> Pic {
    let (p, _) = paper_project(kind, layers, f);
    picture(&Scene::new(&p, &p.shots[0], 0)).unwrap()
}
fn paper_project(kind: Kind, layers: Vec<Layer>, f: impl Fn(&mut Node)) -> (Project, u64) {
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    p.background = Some([255; 3]);
    p.shot_mut(0).layers = layers.into_iter().map(Arc::new).collect();
    let mut look = Look::new("look");
    let mut n = Node::new(kind, [200.0, 0.0]);
    f(&mut n);
    let id = look.add(n);
    let (from, out) = (look.nodes[0].id, look.output().unwrap().id);
    assert!(look.connect(from, id, 0) && look.connect(id, out, 0));
    p.shot_mut(0).look = Some(look.id);
    p.looks.push(Arc::new(look));
    (p, id)
}

#[test]
fn paint_has_edges_on_paper_too() {
    let blue = |n: &mut Node| n.set_colour("colour", [0.0, 0.0, 1.0]);
    let p = on_paper(Kind::Outline, block(RED), blue);
    is(&p, 57, 50, B);
    is(&p, 80, 50, R);
    is(&p, 20, 20, [1.0; 4]);
    let p = on_paper(Kind::Flat, block(RED), blue);
    is(&p, 80, 50, B);
    is(&p, 20, 20, [1.0; 4]);
    let p = on_paper(Kind::Grow, block(RED), |n| n.set_number("size", 5.0));
    is(&p, 57, 50, R);
    is(&p, 20, 20, [1.0; 4]);
    let p = on_paper(Kind::Rim, block(BLUE), |n| {
        n.set_number("round", 1.0);
        n.set_colour("colour", [1.0; 3]);
    });
    assert!(p.at(61, 50)[0] > 0.5 && p.at(80, 50)[0] < 0.1, "{:?}", p.at(61, 50));
    let p = on_paper(Kind::Shadow, block(RED), |n| n.set_number("strength", 100.0));
    assert!(p.px.iter().any(|p| p[0] < 0.3 && p[2] < 0.4), "a dark shadow on the white paper");
    is(&p, 10, 10, [1.0; 4]);
}

#[test]
fn white_paper_is_no_lamp() {
    let lines = || vec![paint("a", &[([20, 20, 20, 255], rect(0, 48, 160, 52))])];
    let set = |n: &mut Node| {
        n.set_number("strength", 100.0);
        n.set_number("from", 50.0);
    };
    for kind in [Kind::Glow, Kind::Glare, Kind::Rays] {
        let p = on_paper(kind, lines(), set);
        assert!(p.at(80, 50)[0] < 0.1, "{kind:?} leaves the line alone: {:?}", p.at(80, 50));
        is(&p, 80, 20, [1.0; 4]);
    }
}

#[test]
fn paper_is_the_same_after_it_was_taken_apart() {
    let layers = || {
        let mut shade = paint("shade", &[([100, 90, 45, 130], rect(40, 20, 120, 90))]);
        shade.blend = BlendMode::Multiply;
        vec![paint("a", &[([60, 30, 110, 140], BLOCK), (RED, rect(0, 0, 30, 30))]), shade]
    };
    // An outline of no width needs the paint alone and does nothing with it.
    let nothing = |n: &mut Node| n.set_number("width", 0.0);
    let with = on_paper(Kind::Outline, layers(), nothing);
    let without = on_paper(Kind::Reroute, layers(), |_| {});
    for (a, b) in with.px.iter().zip(&without.px) {
        assert!(near(*a, *b, 0.003), "{a:?} {b:?}");
    }
    // Colours that change before that change the paper as well.
    for kind in [Kind::Levels, Kind::GradientMap, Kind::Vignette, Kind::Blur] {
        let set = |n: &mut Node| {
            n.set_number("low", 30.0);
            n.set_number("size", 3.0);
        };
        let plain = on_paper(kind, layers(), set);
        let (mut p, id) = paper_project(kind, layers(), set);
        let look = p.look_mut(p.looks[0].id).unwrap();
        let mut n = Node::new(Kind::Outline, [0.0; 2]);
        nothing(&mut n);
        let (line, out) = (look.add(n), look.output().unwrap().id);
        assert!(look.connect(id, line, 0) && look.connect(line, out, 0));
        let both = picture(&Scene::new(&p, &p.shots[0], 0)).unwrap();
        for (a, b) in both.px.iter().zip(&plain.px) {
            assert!(near(*a, *b, 0.004), "{kind:?}: {a:?} {b:?}");
        }
    }
}

#[test]
fn an_outline_follows_what_it_is_told_to() {
    // The outline of a box, 2 wide, with a line across and a gap at the right.
    let gap = |from: i32, to: i32| {
        let bars = [rect(40, 20, 120, 22), rect(40, 78, 120, 80), rect(40, 20, 42, 80), rect(60, 48, 100, 50)];
        let right = [rect(118, 20, 120, from), rect(118, to, 120, 80)];
        vec![paint("a", &bars.into_iter().chain(right).map(|r| (RED, r)).collect::<Vec<_>>())]
    };
    let go = |layers: Vec<Layer>, follow: f32, close: f32| {
        run(Kind::Outline, layers, |n| {
            n.set_number("follow", follow);
            n.set_number("gap", close);
            n.set_number("width", 5.0);
            n.set_colour("colour", [0.0, 0.0, 1.0]);
        })
    };
    let closed = go(gap(50, 50), 0.0, 0.0);
    is(&closed, 37, 50, B);
    for (x, y) in [(45, 50), (80, 45), (80, 25), (117, 50)] {
        is(&closed, x, y, CLEAR);
    }
    let every = go(gap(50, 50), 1.0, 0.0);
    is(&every, 37, 50, B);
    is(&every, 45, 50, B);
    is(&every, 80, 45, B);
    // Through a gap the line gets inside, unless it counts as closed.
    is(&go(gap(46, 54), 0.0, 0.0), 45, 50, B);
    let mended = go(gap(46, 54), 0.0, 16.0);
    is(&mended, 45, 50, CLEAR);
    is(&mended, 80, 45, CLEAR);
    is(&mended, 37, 50, B);

    // Where all is painted only the shapes in it are left to follow.
    let two = || vec![paint("a", &[(RED, rect(0, 0, 80, 100)), (GREEN, rect(80, 0, 160, 100))])];
    let (outer, shapes) = (go(two(), 0.0, 12.0), go(two(), 2.0, 12.0));
    is(&outer, 80, 50, [0.0, 1.0, 0.0, 1.0]);
    assert!(near(shapes.at(80, 50), B, 0.02) || near(shapes.at(79, 50), B, 0.02), "{:?}", shapes.at(80, 50));
    is(&shapes, 70, 50, R);
    is(&shapes, 90, 50, [0.0, 1.0, 0.0, 1.0]);
}

#[test]
fn pictures_without_anything_see_through_mask_by_brightness() {
    let go = |mask: Node| {
        let mut n = Node::new(Kind::Flat, [0.0; 2]);
        n.set_colour("colour", [0.0, 0.0, 1.0]);
        let mut p = setup(n, vec![paint("a", &[(RED, rect(0, 0, 160, 100))])]);
        let look = p.look_mut(p.looks[0].id).unwrap();
        let (flat, mask) = (look.nodes[0].id, look.add(mask));
        assert!(look.connect(mask, flat, 1));
        at_frame(&p, 0)
    };
    let colour = |a: f32, opacity: f32| {
        let mut n = Node::new(Kind::Colour, [0.0; 2]);
        n.set_colour("a", [a; 3]);
        n.set_number("a_opacity", opacity);
        n
    };
    is(&go(colour(0.0, 100.0)), 80, 50, R);
    is(&go(colour(1.0, 100.0)), 80, 50, B);
    is(&go(colour(0.5, 100.0)), 80, 50, [0.5, 0.0, 0.5, 1.0]);
    // As soon as one can see through it, that is what counts.
    is(&go(colour(0.0, 50.0)), 80, 50, [0.5, 0.0, 0.5, 1.0]);
    let mut n = colour(0.0, 100.0);
    n.set_number("type", 1.0);
    n.set_number("angle", 0.0);
    n.set_colour("b", [1.0; 3]);
    let fade = go(n);
    assert!(fade.at(3, 50)[2] < 0.1 && fade.at(156, 50)[2] > 0.9);
    // Also a file, and after something has been done to it.
    let mut n = Node::new(Kind::Picture, [0.0; 2]);
    n.set("files", Value::Pictures(vec![small_picture()]));
    let p = go(n);
    assert!((p.at(30, 50)[2] - 0.299).abs() < 0.03 && (p.at(130, 50)[2] - 0.114).abs() < 0.03, "{:?}", p.at(30, 50));
    let mut n = Node::new(Kind::Noise, [0.0; 2]);
    n.set_number("solid", 1.0);
    n.set_number("amount", 0.0);
    is(&go(n), 80, 50, R);
}

#[test]
fn new_looks_have_the_paper_in_them() {
    let mut p = Project::new("p", W as u32, H as u32, 24.0);
    p.background = Some([255; 3]);
    let id = p.groups[1].id;
    p.shot_mut(0).layers = block(RED).into_iter().map(Arc::new).collect();
    p.shot_mut(0).layer_mut(0).group = Some(id);
    let mut look = Look::for_shot("x", &p.shots[0]);
    let mut n = Node::new(Kind::Vignette, [0.0; 2]);
    n.set_number("strength", 100.0);
    n.set_number("open", 20.0);
    let (last, out) = (look.input(look.output().unwrap().id, 0).unwrap().from, look.output().unwrap().id);
    let dark = look.add(n);
    look.connect(last, dark, 0);
    look.connect(dark, out, 0);
    p.shot_mut(0).look = Some(look.id);
    p.looks.push(Arc::new(look));
    let pic = picture(&Scene::new(&p, &p.shots[0], 0)).unwrap();
    assert!(pic.at(1, 1)[0] < 0.3, "the corners of the paper are dark: {:?}", pic.at(1, 1));
    assert!(pic.at(80, 50)[0] > 0.8 && pic.at(80, 50)[1] == 0.0);
}

#[test]
fn nodes_say_why_they_do_nothing() {
    let full = || vec![paint("a", &[(RED, rect(0, 0, 160, 100))])];
    let said = |kind: Kind, layers: Vec<Layer>, f: &dyn Fn(&mut Node)| {
        let (p, id) = paper_project(kind, layers, f);
        let all = hints(&p, &p.shots[0], 0, None);
        all.into_iter().find(|h| h.0 == id).map_or("", |h| h.1).to_owned()
    };
    let has = |text: String, word: &str| assert!(text.contains(word), "“{text}” has no “{word}”");
    has(said(Kind::Outline, full(), &|_| {}), "Shapes in the picture");
    has(said(Kind::Rim, full(), &|_| {}), "no edge");
    has(said(Kind::Flat, full(), &|_| {}), "one colour");
    has(said(Kind::Glow, block([90, 0, 0, 255]), &|_| {}), "bright");
    has(said(Kind::Displace, full(), &|_| {}), "Map");
    has(said(Kind::LightWrap, full(), &|_| {}), "Background");
    for (kind, layers) in [(Kind::Outline, block(RED)), (Kind::Rim, block(RED)), (Kind::Glow, block(WHITE))] {
        assert_eq!(said(kind, layers, &|_| {}), "", "{kind:?} works");
    }
    assert_eq!(said(Kind::Outline, full(), &|n| n.set_number("follow", 2.0)), "");
    // Nobody has to be told what they did on purpose.
    assert_eq!(said(Kind::Adjust, full(), &|_| {}), "");
    assert_eq!(said(Kind::Outline, full(), &|n| n.muted = true), "");

    // Looks from before the paper was a node of its own.
    let (mut p, id) = paper_project(Kind::Vignette, block(RED), |_| {});
    let first = p.looks[0].nodes[0].id;
    assert_eq!(hints(&p, &p.shots[0], 0, None), []);
    p.look_mut(p.looks[0].id).unwrap().node_mut(first).unwrap().set_number("paper", 0.0);
    let all = hints(&p, &p.shots[0], 0, None);
    assert!(all.len() == 1 && all[0].0 == id && all[0].1.contains("Paper"), "{all:?}");

    // A mask with nothing in it.
    let look = p.look_mut(p.looks[0].id).unwrap();
    let empty = look.add(Node::layers(Source::Layer("gone".into()), [0.0; 2]));
    look.connect(empty, id, 1);
    let all = hints(&p, &p.shots[0], 0, None);
    assert!(all.len() == 1 && all[0].1.contains("mask is empty"), "{all:?}");
}

#[test]
fn a_depth_picture_is_used_once_it_is_connected() {
    let mut l = Look::empty("l");
    let depth = l.add(Node::new(Kind::Noise, [0.0; 2]));
    let focus = l.add(Node::new(Kind::Focus, [0.0; 2]));
    assert!(l.join(depth, focus, 2));
    assert_eq!(l.node(focus).unwrap().value("type"), Some(&Value::Number(Keyed::new(0.0))), "that was the mask");
    assert!(l.join(depth, focus, 1));
    assert_eq!(l.node(focus).unwrap().value("type"), Some(&Value::Number(Keyed::new(2.0))));
}

#[test]
fn sockets_of_groups_say_where_they_lead() {
    let mut p = setup(Node::new(Kind::Blur, [0.0; 2]), block(RED));
    let (look, blur) = (p.looks[0].id, p.looks[0].nodes[0].id);
    let id = p.make_node_group(look, &[blur], "Soft").unwrap();
    let n = p.looks[0].node(id).unwrap();
    let text = group::about(n, &p.node_groups, 0);
    assert_eq!(text, "Goes to Blur inside. What gets blurred");
    assert_eq!(group::about(&Node::new(Kind::Blur, [0.0; 2]), &p.node_groups, 0), "What gets blurred");
}

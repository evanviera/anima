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
        assert!(!s.fades || (s.params.iter().any(|p| p.key == "strength") && s.inputs.last() == Some(&"Mask")));
    }
    assert_eq!(SPECS.len(), 27, "26 and the reroute");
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
    is(&p, 20, 20, B);
    let p = run(Kind::LightWrap, layers(), |n| n.set_number("together", 0.0));
    is(&p, 20, 20, CLEAR);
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
    assert_eq!(Look::for_shot("x", &p.shots[0]).nodes.len(), 2);
    p.remove_group(id);
    assert_eq!((p.groups.len(), p.shots[0].layers[0].group), (3, None));
    assert!(Group::usual()[0].same_as(&p.groups[0]));
    let _ = render::paper_rgba(None);
}

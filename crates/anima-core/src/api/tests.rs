use super::*;
use crate::doc::{Instance, Mark};
use crate::film::Cut;
use crate::geom::IRect;
use crate::image::Image;
use std::sync::Arc;

/// Does something and returns what is said about it.
fn run(p: &mut Project, tool: &str, args: Value) -> Value {
    change(p, tool, args, &HashMap::new()).unwrap_or_else(|e| panic!("{tool}: {e}")).value
}

fn fails(p: &Project, tool: &str, args: Value) -> String {
    change(&mut p.clone(), tool, args, &HashMap::new()).expect_err("should not work")
}

fn see(p: &Project, tool: &str, args: Value) -> Value {
    look(p, tool, args).unwrap_or_else(|e| panic!("{tool}: {e}")).value
}

/// Two shots, A with a layer of three drawings (the last one empty) and B.
fn sample() -> Project {
    let mut p = Project::new("Test", 64, 36, 24.0);
    let drawn = |len, mark| {
        let image = Image::from_pixels(IRect::new(0, 0, 64, 36), &vec![[200, 0, 0, 255]; 64 * 36]);
        Instance { mark, ..Instance::new(Arc::new(image), len) }
    };
    let list = vec![drawn(4, Mark::Key), drawn(4, Mark::Fix), Instance::blank(4)];
    let mut a = Shot::new("A");
    a.set_layers(vec![Arc::new(Layer::with_instances("Line", 0, list))]);
    let mut b = Shot::new("B");
    b.set_layers(vec![Arc::new(Layer::with_instances("Line", 0, vec![Instance::blank(10)]))]);
    p.shots = vec![Arc::new(a), Arc::new(b)];
    p
}

fn id(v: &Value) -> &str {
    v["id"].as_str().expect("has an id")
}

#[test]
fn every_tool_is_described_and_can_be_called() {
    let p = sample();
    let mut seen = std::collections::HashSet::new();
    for t in tools() {
        assert!(seen.insert(t.name), "{} is there twice", t.name);
        assert!(t.about.len() > 40 && t.about.len() < 1500 && !t.about.contains("  "), "{}: {}", t.name, t.about);
        let schema = t.schema();
        for n in t.needs {
            assert!(schema["properties"][n].is_object(), "{} needs {n}, but does not say what it is", t.name);
        }
        // Whatever it says about nothing, it knows the action.
        let said = match t.kind {
            Kind::Looks => look(&p, t.name, json!({})).err(),
            _ => change(&mut p.clone(), t.name, json!({}), &HashMap::new()).err(),
        };
        assert!(!said.is_some_and(|e| e.starts_with("There is no action")), "{}", t.name);
    }
    assert!(look(&p, "delete", json!({})).is_err());
}

/// The names in the schemas are those that are understood.
#[test]
fn schemas_say_what_is_understood() {
    let p = sample();
    let mut with_all = Vec::new();
    fn fill(schema: &Value) -> Value {
        match &schema["type"] {
            Value::String(t) if t == "object" => {
                let all = schema["properties"].as_object().unwrap();
                Value::Object(all.iter().map(|(k, v)| (k.clone(), fill(v))).collect())
            }
            Value::String(t) if t == "array" => json!([fill(&schema["items"])]),
            Value::String(t) if t == "string" => schema["enum"].get(0).cloned().unwrap_or(json!("x")),
            Value::String(t) if t == "boolean" => json!(true),
            // Text or nothing.
            Value::Array(_) => Value::Null,
            _ => json!(20),
        }
    }
    for t in tools() {
        let args = fill(&t.schema());
        let r = match t.kind {
            Kind::Looks => look(&p, t.name, args).map(|_| ()),
            _ => change(&mut p.clone(), t.name, args, &HashMap::new()).map(|_| ()),
        };
        with_all.push((t.name, r));
    }
    for (name, r) in with_all {
        let said = r.err().unwrap_or_default();
        assert!(!said.starts_with("That could not be understood"), "{name}: {said}");
    }
    assert!(fails(&p, "add_shots", json!({ "shot": [] })).contains("unknown field"));
}

#[test]
fn the_project_and_its_shots_are_described() {
    let p = sample();
    let all = overview(&p);
    assert_eq!((&all["shots"][0]["name"], &all["shots"][0]["frames"]), (&json!("A"), &json!(12)));
    assert_eq!(all["shots"][0]["marked_to_fix"], 1);
    assert_eq!(all["all_shots"]["frames"], 22);
    assert_eq!(all["paper"], "#ffffff");
    let a = see(&p, "get_shot", json!({ "shot": "a" }));
    let list = a["layers"][0]["drawings"].as_array().unwrap();
    assert_eq!(list.iter().map(|d| d["frame"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 5, 9]);
    assert_eq!((&list[1]["mark"], &list[2]["empty"]), (&json!("To fix"), &json!(true)));
    let part = see(&p, "get_shot", json!({ "shot": id(&a), "from": 5, "to": 8 }));
    assert_eq!(part["layers"][0]["drawings"].as_array().unwrap().len(), 1);
    assert!(look(&p, "get_shot", json!({ "shot": "C" })).unwrap_err().contains("A, B"));
}

#[test]
fn drawings_are_found_by_mark_and_content() {
    let p = sample();
    assert_eq!(see(&p, "find_drawings", json!({ "marks": ["To fix"] }))["found"], 1);
    let empty = see(&p, "find_drawings", json!({ "empty": true }));
    assert_eq!(empty["found"], 2);
    assert_eq!(empty["drawings"][0]["shot"], "A");
    assert_eq!(see(&p, "find_drawings", json!({ "empty": true, "shots": ["B"] }))["found"], 1);
}

#[test]
fn shots_are_added_changed_and_moved() {
    let mut p = sample();
    let new = json!({ "shots": [{ "name": "C", "length": 30, "layers": ["Ink", "Paint"] }, {}], "after": "A" });
    let said = run(&mut p, "add_shots", new);
    let names = |p: &Project| p.shots.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&p)[..2], ["A", "C"]);
    assert_eq!(names(&p)[3], "B");
    let c = &p.shots[1];
    assert_eq!((c.len(), c.layers[1].name.as_str(), c.layers[0].name.as_str()), (30, "Ink", "Paint"));
    assert_eq!(p.shots[2].len(), 48);
    let c = id(&said["added"][0]).to_owned();
    run(
        &mut p,
        "change_shots",
        json!({ "shots": [{ "shot": c, "name": "A", "after": "B" }, { "shot": "B", "length": 4 }] }),
    );
    assert_eq!(names(&p)[3], "A");
    let b = p.shots.iter().find(|s| s.name == "B").unwrap();
    assert_eq!((b.range(), b.len()), (0..4, 10));
    // Two are called A now.
    assert!(fails(&p, "change_shots", json!({ "shots": [{ "shot": "A" }] })).contains("Use the id"));
    run(&mut p, "change_shots", json!({ "shots": [{ "shot": "B", "length": 40 }] }));
    let b = p.shots.iter().find(|s| s.name == "B").unwrap();
    assert_eq!((b.range(), b.marks), (0..40, None));
}

#[test]
fn layers_are_added_changed_and_moved() {
    let mut p = sample();
    let new = json!({ "shot": "A", "layers": [
        { "name": "Top", "opacity": 50, "blend": "Multiply", "group": "Effects" },
        { "name": "Under", "below": "Line", "colour": "Blue" },
    ] });
    let said = run(&mut p, "add_layers", new);
    let names = |p: &Project| p.shots[0].layers.iter().rev().map(|l| l.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&p), ["Top", "Line", "Under"]);
    assert_eq!((&said["added"][0]["opacity"], &said["added"][0]["group"]), (&json!(50.0), &json!("Effects")));
    let top = p.shots[0].layers.last().unwrap();
    assert_eq!((top.opacity, top.blend, top.end()), (0.5, BlendMode::Multiply, 12));
    let line = id(&see(&p, "get_shot", json!({ "shot": "A" }))["layers"][1]).to_owned();
    run(
        &mut p,
        "change_layers",
        json!({ "layers": [{ "layer": line, "above": "Top", "visible": false, "group": "" }] }),
    );
    assert_eq!(names(&p), ["Line", "Top", "Under"]);
    assert!(!p.shots[0].layers[2].visible);
    assert!(fails(&p, "change_layers", json!({ "layers": [{ "layer": "Top", "shot": "A", "opacity": 120 }] }))
        .contains("percent"));
    assert!(fails(&p, "change_layers", json!({ "layers": [{ "layer": "Top" }] })).contains("which shot"));
    assert!(fails(&p, "change_layers", json!({ "layers": [{ "layer": "Top", "shot": "A", "above": "Top" }] }))
        .contains("itself"));
}

#[test]
fn timing_is_laid_out_without_losing_drawings() {
    let mut p = sample();
    let a = see(&p, "get_shot", json!({ "shot": "A" }));
    let list = &a["layers"][0]["drawings"];
    let (one, two) = (id(&list[0]).to_owned(), id(&list[1]).to_owned());
    let lost =
        fails(&p, "set_timing", json!({ "layer": "Line", "shot": "A", "drawings": [{ "drawing": one, "length": 2 }] }));
    assert!(lost.contains(&two), "{lost}");
    let drawings = json!([
        { "drawing": two, "length": 2 },
        { "length": 3, "mark": "In-between" },
        { "drawing": one, "length": 1 },
        { "drawing": two, "length": 5 },
    ]);
    let said = run(&mut p, "set_timing", json!({ "layer": "Line", "shot": "A", "start": 3, "drawings": drawings }));
    assert_eq!(said["shot_frames"], 13);
    let l = &p.shots[0].layers[0];
    assert_eq!((l.start, l.instances.iter().map(|i| i.len).collect::<Vec<_>>()), (2, vec![2, 3, 1, 5]));
    assert_eq!(l.instances[0].image.rev(), l.instances[3].image.rev());
    assert_ne!(l.instances[0].id, l.instances[3].id);
    assert_eq!(l.instances[1].mark, Mark::Inbetween);
    run(&mut p, "change_drawings", json!({ "drawings": [{ "drawing": one, "mark": "No mark", "length": 6 }] }));
    let l = &p.shots[0].layers[0];
    assert_eq!((l.instances[2].len, l.instances[2].mark), (6, Mark::None));
    p.shot_mut(0).layer_mut(0).locked = true;
    assert!(fails(&p, "change_drawings", json!({ "drawings": [{ "drawing": one, "length": 6 }] })).contains("locked"));
}

#[test]
fn things_are_deleted() {
    let mut p = sample();
    let a = see(&p, "get_shot", json!({ "shot": "A" }));
    let d = id(&a["layers"][0]["drawings"][0]).to_owned();
    let b = format!("s{}", p.shots[1].id);
    let done = change(&mut p, "delete", json!({ "ids": [d, b] }), &HashMap::new()).unwrap();
    assert_eq!(done.label, "Delete 1 shot, 1 drawing");
    assert_eq!((p.shots.len(), p.shots[0].layers[0].instances.len()), (1, 2));
    assert!(fails(&p, "delete", json!({ "ids": ["A"] })).contains("not an id"));
    assert!(fails(&p, "delete", json!({ "ids": [b] })).contains("no shot"));
}

#[test]
fn an_animatic_is_laid_out() {
    let mut p = sample();
    // Before anybody edits it, the film has the shots in it.
    let film = see(&p, "get_film", json!({}));
    assert_eq!(film["tracks"][0]["clips"][1]["at"], 13);
    run(&mut p, "film_version", json!({ "action": "empty", "name": "Animatic" }));
    assert_eq!((p.cuts.len(), p.film().len()), (2, 0));
    let clips = json!([
        { "shot": "B" },
        { "shot": "A", "length": 20, "view": { "zoom": 100 }, "view_end": { "zoom": 200, "x": 25 } },
        { "title": { "text": "The end", "size": 20, "background": "#000000" }, "length": 24, "fade_in": 6 },
        { "title": { "text": "Meanwhile" }, "at": 3, "length": 5 },
    ]);
    let said = run(&mut p, "add_clips", json!({ "clips": clips }));
    let at =
        |v: &Value| (v["track"].as_str().unwrap().to_owned(), v["at"].as_u64().unwrap(), v["length"].as_u64().unwrap());
    let all: Vec<_> = said["added"].as_array().unwrap().iter().map(at).collect();
    assert_eq!(all, [("V1".into(), 1, 10), ("V1".into(), 11, 20), ("V1".into(), 31, 24), ("V2".into(), 3, 5)]);
    assert_eq!(said["film_frames"], 54);
    let a = &said["added"][1];
    assert_eq!((&a["view_end"]["zoom"], &a["view_end"]["x"]), (&json!(200.0), &json!(25.0)));
    // Something is there already.
    let more = json!({ "clips": [{ "shot": "B", "at": 5, "track": "V1" }] });
    assert!(fails(&p, "add_clips", more.clone()).contains("from frame 1 to 10"));
    let mut room = more;
    room["make_room"] = json!(true);
    assert_eq!(run(&mut p, "add_clips", room)["film_frames"], 64);
    assert!(
        fails(&p, "add_clips", json!({ "clips": [{ "shot": "B", "title": { "text": "x" } }] })).contains("exactly one")
    );
    run(&mut p, "film_version", json!({ "action": "switch", "name": "Edit 1" }));
    assert_eq!(p.film().len(), 22);
}

#[test]
fn clips_are_moved_trimmed_and_split() {
    let mut p = sample();
    let film = see(&p, "get_film", json!({}));
    let id_of = |i: usize| id(&film["tracks"][0]["clips"][i]).to_owned();
    let (a, b) = (id_of(0), id_of(1));
    // Shorter with the rest moving up.
    let said = run(&mut p, "change_clips", json!({ "clips": [{ "clip": a, "length": 8 }], "ripple": true }));
    assert_eq!((&said["changed"][0]["length"], &said["film_frames"]), (&json!(8), &json!(18)));
    let cut = |p: &Project| p.film().video[0].strips.iter().map(|s| (s.start, s.len, s.from)).collect::<Vec<_>>();
    run(&mut p, "change_clips", json!({ "clips": [{ "clip": a, "trim_start": 2 }] }));
    assert_eq!(cut(&p), [(2, 6, 2.0), (8, 10, 0.0)]);
    run(&mut p, "change_clips", json!({ "clips": [{ "clip": a, "source_start": 1 }] }));
    assert_eq!(cut(&p)[0], (2, 6, 0.0));
    // On another track, and not over something else.
    assert!(fails(&p, "change_clips", json!({ "clips": [{ "clip": b, "at": 1 }] })).contains("“A” is on V1"));
    let said = run(&mut p, "change_clips", json!({ "clips": [{ "clip": b, "at": 1, "track": "V2", "speed": 50 }] }));
    assert_eq!((&said["changed"][0]["track"], &said["changed"][0]["length"]), (&json!("V2"), &json!(20)));
    let said = run(&mut p, "change_clips", json!({ "clips": [{ "clip": b, "split_at": [5, 11] }] }));
    let parts: Vec<_> = said["changed"].as_array().unwrap().iter().map(|c| c["at"].as_u64().unwrap()).collect();
    assert_eq!(parts, [1, 5, 11]);
    assert_eq!(p.film().video[1].strips.len(), 3);
    assert!(fails(&p, "change_clips", json!({ "clips": [{ "clip": b, "split_at": [30] }] })).contains("not inside"));
    run(&mut p, "delete", json!({ "ids": [a] }));
    assert!(p.film().video[0].strips.is_empty());
}

#[test]
fn markers_are_set_and_removed() {
    let mut p = sample();
    let add = json!([{ "frame": 9, "name": "Music", "colour": "Red" }, { "frame": 3 }, { "frame": 9, "name": "Song" }]);
    let said = run(&mut p, "set_markers", json!({ "add": add }));
    assert_eq!(said["markers"], json!([{ "frame": 3, "name": "" }, { "frame": 9, "name": "Song" }]));
    run(&mut p, "set_markers", json!({ "remove": [3] }));
    assert_eq!(p.film().markers.len(), 1);
    assert!(fails(&p, "set_markers", json!({ "remove": [3] })).contains("no marker"));
}

#[test]
fn files_come_into_the_film_once() {
    let mut p = sample();
    let args = json!({ "clips": [{ "file": "/x/card.png" }, { "file": "/x/card.png", "length": 5 }] });
    assert_eq!(files_in("add_clips", &args).len(), 2);
    let mut png = Vec::new();
    let pic = image::RgbaImage::new(4, 4);
    pic.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let dir = std::env::temp_dir().join(format!("anima-api-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("card.png"), png).unwrap();
    let source = Source::read(&dir.join("card.png")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let files = HashMap::from([("/x/card.png".to_owned(), source)]);
    let done = change(&mut p, "add_clips", args.clone(), &files).unwrap();
    assert_eq!((&done.value["added"][0]["length"], &done.value["added"][1]["at"]), (&json!(72), &json!(95)));
    assert_eq!(p.media.len(), 1);
    assert!(fails(&p, "add_clips", args).contains("has not been read"));
}

#[test]
fn frames_are_shown() {
    let p = sample();
    let one = look(&p, "view_frames", json!({ "shot": "A", "frames": [2] })).unwrap();
    let pic = image::load_from_memory(&one.pictures[0]).unwrap().to_rgb8();
    assert_eq!((pic.dimensions(), pic.get_pixel(5, 5).0), ((64, 36), [200, 0, 0]));
    // With their numbers above them.
    let sheet = look(&p, "view_frames", json!({ "count": 4 })).unwrap();
    assert_eq!(sheet.value["frames"], json!([3, 9, 14, 20]));
    let pic = image::load_from_memory(&sheet.pictures[0]).unwrap().to_rgb8();
    assert_eq!(pic.dimensions(), (2 * 64 + 6, 2 * (36 + 26) + 6));
    assert_eq!((pic.get_pixel(5, 40).0, pic.get_pixel(80, 100).0), ([200, 0, 0], [255; 3]));
    assert!(pic.enumerate_pixels().any(|(x, y, c)| x < 64 && y < 26 && c.0[0] > 200), "the number is there");
    let layer = look(&p, "view_frames", json!({ "shot": "A", "frames": [9], "layer": "Line" })).unwrap();
    assert_eq!(image::load_from_memory(&layer.pictures[0]).unwrap().to_rgb8().get_pixel(5, 5).0, [255; 3]);
    assert!(look(&p, "view_frames", json!({ "shot": "A", "frames": [13] }))
        .unwrap_err()
        .contains("ends with frame 12"));
    let mut empty = p;
    empty.cuts.push(Arc::new(Cut::new("Empty")));
    assert!(look(&empty, "view_frames", json!({})).is_err());
}

#[test]
fn project_settings_change() {
    let mut p = sample();
    let said = run(&mut p, "change_project", json!({ "width": 128, "paper": null, "frames_per_second": 25 }));
    assert_eq!((p.width, p.height, p.fps, p.background), (128, 36, 25.0, None));
    assert_eq!(said["paper"], Value::Null);
    run(&mut p, "change_project", json!({ "paper": "#102030" }));
    assert_eq!(p.background, Some([16, 32, 48]));
    assert!(fails(&p, "change_project", json!({ "width": 0 })).contains("not possible"));
}

#[test]
fn layers_are_animated_with_keys() {
    let mut p = sample();
    let keys = json!([{ "frame": 1, "x": 0, "rotation": 0 }, { "frame": 11, "x": 20, "scale": 50, "rotation": 90, "easing": "Even speed" }]);
    let done = run(&mut p, "move_layers", json!({ "layers": [{ "layer": "Line", "shot": "A", "keys": keys }] }));
    let m = &p.shots[0].layers[0].motion;
    assert_eq!(m.pivot, Some((32.0, 18.0)), "the middle of what is drawn");
    assert_eq!((m.pose(0).x, m.pose(5).x, m.pose(10).x), (0.0, 10.0, 20.0));
    // The scale has one key only and is the same all the time.
    assert_eq!((m.pose(0).scale_x, m.pose(10).scale_y, m.pose(10).turn), (0.5, 0.5, 90.0));
    let said = &done["changed"][0]["motion"];
    let last =
        json!({ "frame": 11, "x": 20.0, "scale_x": 50.0, "scale_y": 50.0, "rotation": 90.0, "easing": "Even speed" });
    assert_eq!(said["keys"][1], last);
    assert_eq!(&see(&p, "get_shot", json!({ "shot": "A" }))["layers"][0]["motion"], said);

    // What was said can be done again, somewhere else.
    let again = json!([{ "layer": "Line", "shot": "B", "pivot": said["pivot"], "keys": said["keys"] }]);
    run(&mut p, "move_layers", json!({ "layers": again }));
    assert_eq!(p.shots[1].layers[0].motion, p.shots[0].layers[0].motion);

    let one = |change: Value| {
        let mut l = json!({ "layer": "Line", "shot": "A" });
        l.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        json!({ "layers": [l] })
    };
    // A key without values holds the pose there is.
    run(&mut p, "move_layers", one(json!({ "keys": [{ "frame": 6 }] })));
    assert!(p.shots[0].layers[0].motion.has_key(5));
    run(&mut p, "move_layers", one(json!({ "remove_keys": [6] })));
    assert!(!p.shots[0].layers[0].motion.has_key(5));
    assert!(fails(&p, "move_layers", one(json!({ "place": { "x": 5 } }))).contains("keys for x"));
    assert!(fails(&p, "move_layers", one(json!({ "keys": [{ "frame": 1, "opacity": 140 }] }))).contains("140"));
    assert!(fails(&p, "move_layers", one(json!({ "keys": [{ "x": 5 }] }))).contains("frame"));
    assert!(fails(&p, "move_layers", one(json!({ "clear": true, "after": "Cycle" }))).contains("keys"));
    let looped = run(&mut p, "move_layers", one(json!({ "after": "cycle and add up" })));
    assert_eq!(looped["changed"][0]["motion"]["after"], "Cycle and add up");
    assert_eq!((p.shots[0].layers[0].motion.pose(20).x, p.shots[0].layers[0].motion.pose(20).turn), (40.0, 180.0));
    p.shot_mut(0).layer_mut(0).motion.curve_mut(crate::motion::Channel::Turn).after = Default::default();
    let said = &see(&p, "get_shot", json!({ "shot": "A" }))["layers"][0]["motion"]["after"];
    assert_eq!((&said["x"], &said["rotation"]), (&json!("Cycle and add up"), &json!("Hold")));
    run(&mut p, "move_layers", one(json!({ "clear": true, "place": { "x": 5, "opacity": 50 } })));
    let m = &p.shots[0].layers[0].motion;
    assert_eq!((m.is_keyed(), m.pose(3).x, m.opacity(3)), (false, 5.0, 0.5));
}

#[test]
fn motion_becomes_drawings() {
    let mut p = sample();
    let a = json!({ "layers": ["Line"], "shot": "A", "every": 2 });
    assert!(fails(&p, "bake_motion", a.clone()).contains("do not move"));
    let keys = json!([{ "frame": 1, "x": 0 }, { "frame": 9, "x": 16 }]);
    run(&mut p, "move_layers", json!({ "layers": [{ "layer": "Line", "shot": "A", "keys": keys }] }));
    let id = p.shots[0].layers[0].id;
    let done = run(&mut p, "bake_motion", a);
    assert_eq!(done["drawings_made"], 5, "two for each drawing, and the empty one");
    let s = &p.shots[0];
    assert_eq!((s.layers.len(), s.layers[0].name.as_str(), s.layers[0].visible), (2, "Line (moving)", false));
    let l = &s.layers[1];
    assert_eq!((l.id, l.motion.is_still(), l.instances.len(), l.end()), (id, true, 5, 12));
    assert!(l.instances[2].image.content_bounds().x0 > 0, "painted where it had moved to");
    let mut p = sample();
    p.shot_mut(0).layer_mut(0).locked = true;
    let keys = json!([{ "frame": 1, "x": 5 }]);
    assert!(fails(&p, "move_layers", json!({ "layers": [{ "layer": "Line", "shot": "A", "keys": keys }] }))
        .contains("locked"));
}

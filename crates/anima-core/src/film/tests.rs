use super::*;
use crate::camera::Pose;
use crate::doc::{Instance, Layer, Shot};
use crate::sound::Clip;

fn shot(name: &str, len: u32) -> Arc<Shot> {
    let mut s = Shot::new(name);
    s.layers = vec![Arc::new(Layer::with_instances("L", 0, vec![Instance::blank(len)]))];
    Arc::new(s)
}

/// Shots a, b, c... of these lengths.
fn project(lens: &[u32]) -> Project {
    let mut p = Project::new("p", 64, 32, 24.0);
    p.shots = lens.iter().enumerate().map(|(i, l)| shot(&((b'a' + i as u8) as char).to_string(), *l)).collect();
    p
}

/// A silent sound of so many frames.
fn sound(frames: u32) -> Arc<Clip> {
    Arc::new(Clip::from_audio("s", crate::sound::Audio::new(2400, vec![[0; 2]; frames as usize * 100])))
}

fn show(p: &Project, c: &Cut) -> String {
    let strip = |s: &Arc<Strip>| {
        let from = if s.from == 0.0 { String::new() } else { format!("@{}", s.from) };
        format!("{}{}-{}{from}", s.title(p), s.start, s.end())
    };
    let track = |t: &Track| t.strips.iter().map(strip).collect::<Vec<_>>().join(" ");
    c.tracks().map(|(_, t)| track(t)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" | ")
}

/// The film of a project with shots of these lengths, and its strips.
fn film(lens: &[u32]) -> (Project, Cut, Vec<u64>) {
    let p = project(lens);
    let c = Cut::from_shots(&p);
    let ids = c.strips().map(|(_, s)| s.id).collect();
    (p, c, ids)
}

fn music(c: &mut Cut, start: u32, len: u32) -> u64 {
    let s = Strip::new(Source::Sound(sound(len)), start, len);
    let id = s.id;
    c.place(vec![(Place::audio(0), s)], false);
    id
}

#[test]
fn a_film_that_nobody_touched_is_all_shots_in_a_row() {
    let mut p = project(&[10, 20, 5]);
    p.shot_mut(1).marks = Some((3, 7));
    p.sounds.push(crate::sound::Sound::new(sound(100), -4));
    p.sounds.push(crate::sound::Sound::new(sound(8), 6));
    let c = Cut::from_shots(&p);
    assert_eq!(show(&p, &c), "a0-10 b10-15@3 c15-20 | s0-20@4 | s6-14");
    assert_eq!((c.len(), c.edges()), (20, vec![0, 6, 10, 14, 15, 20]));
    assert_eq!(p.film().strips().map(|s| s.1.id).collect::<Vec<_>>(), c.strips().map(|s| s.1.id).collect::<Vec<_>>());
    // Once it is changed, the sounds are part of it.
    p.film_mut().name = "mine".into();
    assert_eq!((p.sounds.len(), p.cuts.len(), show(&p, &p.film())), (0, 1, show(&p, &c)));
}

#[test]
fn whole_shots_follow_until_they_are_trimmed() {
    let mut p = project(&[10, 10, 10]);
    let c = p.film_mut();
    let ids: Vec<u64> = c.strips().map(|s| s.1.id).collect();
    music(c, 0, 24);
    music(c, 24, 6);
    c.markers.push(Marker { frame: 20, name: "m".into(), tag: 0 });
    let longer = |p: &mut Project, i: usize, len: u32| {
        p.shot_mut(i).layer_mut(0).instances[0].len = len;
        p.follow_shots()
    };
    assert!(!p.clone().follow_shots());
    assert!(longer(&mut p, 1, 14));
    assert_eq!(show(&p, &p.film()), "a0-10 b10-24 c24-34 | s0-24 s28-34", "music that runs on stays");
    assert_eq!(p.film().markers[0].frame, 24);
    assert!(longer(&mut p, 1, 10));
    assert_eq!(show(&p, &p.film()), "a0-10 b10-20 c20-30 | s0-24 s24-30");
    // Trimmed, it stays.
    let q = p.clone();
    assert_eq!(p.film_mut().trim(&q, ids[1], Edge::End, -4, Trim::Ripple), -4);
    assert!(!longer(&mut p, 1, 30));
    assert_eq!(show(&p, &p.film()).split(" |").next(), Some("a0-10 b10-16 c16-26"));
}

#[test]
fn whole_shots_follow_on_locked_tracks_too() {
    let mut p = project(&[10, 10]);
    let c = p.film_mut();
    music(c, 0, 5);
    music(c, 12, 5);
    c.tracks_mut().for_each(|t| t.locked = true);
    for (len, want) in [(15, "a0-15 b15-25 | s0-5 s17-22"), (4, "a0-4 b4-14 | s0-5 s6-11")] {
        p.shot_mut(0).layer_mut(0).instances[0].len = len;
        assert!(p.follow_shots());
        assert_eq!(show(&p, &p.film()), want);
    }
}

#[test]
fn sounds_of_whole_shots_follow_too() {
    let mut p = project(&[10, 10]);
    let c = p.film_mut();
    let id = c.video[0].strips[0].id;
    let sound = c.detach_sound(id).unwrap();
    assert!(c.strip(id).unwrap().silent && !c.strip(sound).unwrap().silent);
    for (len, want) in [(15, "a0-15 b15-25 | a0-15"), (4, "a0-4 b4-14 | a0-4"), (10, "a0-10 b10-20 | a0-10")] {
        p.shot_mut(0).layer_mut(0).instances[0].len = len;
        assert!(p.follow_shots());
        assert_eq!(show(&p, &p.film()), want);
    }
}

#[test]
fn trimming() {
    let (p, c, ids) = film(&[10, 10, 10]);
    let b = ids[1];
    let try_it = |edge, by, trim, want: &str, went: i64| {
        let mut c = c.clone();
        assert_eq!(c.trim(&p, b, edge, by, trim), went, "{want}");
        assert_eq!(show(&p, &c), want);
    };
    try_it(Edge::End, -4, Trim::Plain, "a0-10 b10-16 c20-30", -4);
    try_it(Edge::End, 4, Trim::Plain, "a0-10 b10-20 c20-30", 0);
    try_it(Edge::Start, 3, Trim::Plain, "a0-10 b13-20@3 c20-30", 3);
    try_it(Edge::Start, 99, Trim::Plain, "a0-10 b19-20@9 c20-30", 9);
    try_it(Edge::End, -4, Trim::Ripple, "a0-10 b10-16 c16-26", -4);
    try_it(Edge::End, 5, Trim::Ripple, "a0-10 b10-25 c25-35", 5); // holds the last drawing
    try_it(Edge::Start, 3, Trim::Ripple, "a0-10 b10-17@3 c17-27", 3);
    try_it(Edge::Start, -3, Trim::Ripple, "a0-10 b10-20 c20-30", 0); // nothing before it
    try_it(Edge::End, 4, Trim::Roll, "a0-10 b10-24 c24-30@4", 4);
    try_it(Edge::Start, 4, Trim::Roll, "a0-14 b14-20@4 c20-30", 4);
    try_it(Edge::End, 40, Trim::Roll, "a0-10 b10-29 c29-30@9", 9);
    // A sound ends where it ends.
    let mut c = c.clone();
    let m = music(&mut c, 0, 12);
    assert_eq!(c.trim(&p, m, Edge::End, 5, Trim::Plain), 0);
    assert_eq!(c.trim(&p, m, Edge::End, -5, Trim::Plain), -5);
    assert_eq!(c.trim(&p, m, Edge::End, 50, Trim::Plain), 5);
    c.audio[0].locked = true;
    assert_eq!(c.trim(&p, m, Edge::End, -5, Trim::Plain), 0);
}

#[test]
fn slip_slide_and_stretch() {
    let (p, mut c, ids) = film(&[10, 10, 10]);
    let b = ids[1];
    c.trim(&p, b, Edge::Start, 2, Trim::Plain);
    c.trim(&p, b, Edge::End, -3, Trim::Plain);
    assert_eq!(show(&p, &c), "a0-10 b12-17@2 c20-30");
    let mut d = c.clone();
    assert_eq!(d.slip(&p, &[b], 1), 1);
    assert_eq!(show(&p, &d), "a0-10 b12-17@1 c20-30");
    assert_eq!((d.slip(&p, &[b], 5), d.slip(&p, &[b], -99)), (1, -5));
    assert_eq!(show(&p, &d), "a0-10 b12-17@5 c20-30");
    assert_eq!((d.clone().slide(&p, &[b], 9), d.slide(&p, &[b], -9)), (3, -2), "as far as the gaps go");

    let (p, mut c, ids) = film(&[10, 10, 10]);
    c.trim(&p, ids[2], Edge::Start, 4, Trim::Ripple);
    assert_eq!(c.slide(&p, &[ids[1]], -3), -3);
    assert_eq!(show(&p, &c), "a0-7 b7-17 c17-26@1");
    assert_eq!(c.slide(&p, &[ids[1]], -99), -1, "c has no more to show");
    assert_eq!(c.trim(&p, ids[1], Edge::End, -5, Trim::Plain), -5);
    assert_eq!(c.stretch(ids[1], Edge::End, 5), 5);
    let s = c.strip(ids[1]).unwrap();
    assert_eq!((s.len, s.speed, s.source_frame(9), s.used()), (10, 0.5, 4, 0.0..5.0));
}

#[test]
fn speed_and_direction() {
    let (p, mut c, ids) = film(&[10, 10, 10]);
    c.set_speed(&[ids[1]], 2.0, true);
    assert_eq!(show(&p, &c), "a0-10 b10-15 c15-25");
    let frames = |c: &Cut, i: usize| {
        let s = c.strip(ids[i]).unwrap();
        (0..s.len as i64).map(|n| s.source_frame(n)).collect::<Vec<_>>()
    };
    assert_eq!(frames(&c, 1), [0, 2, 4, 6, 8]);
    c.set_speed(&[ids[1]], -1.0, true);
    assert_eq!(show(&p, &c).replace("@10", ""), "a0-10 b10-20 c20-30");
    assert_eq!(frames(&c, 1), [9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
    // Cut backwards strips go on where they were cut.
    let rest = c.split_at(Some(&[ids[1]]), 13);
    assert_eq!(frames(&c, 1), [9, 8, 7]);
    assert_eq!(c.strip(rest[0]).unwrap().source_frame(0), 6);
    c.set_speed(&[ids[1]], 1.0, true);
    assert_eq!(frames(&c, 1), [7, 8, 9]);
    c.set_speed(&[ids[0]], 0.5, false);
    assert_eq!((c.strip(ids[0]).unwrap().len, frames(&c, 0)[9]), (10, 4), "no room for more");

    let (p, mut c, ids) = film(&[10, 10]);
    let still = c.freeze(ids[0], 4).unwrap();
    assert_eq!(show(&p, &c), "a0-4 a4-10@4 b10-20");
    assert!((0..6).all(|n| c.strip(still).unwrap().source_frame(n) == 4));
}

#[test]
fn cutting_and_removing() {
    let (p, mut c, ids) = film(&[10, 10, 10]);
    let m = music(&mut c, 5, 10);
    assert_eq!(c.split_at(None, 10), [c.audio[0].strips[1].id], "a cut is there already");
    assert_eq!(c.split_at(Some(&[ids[1]]), 14).len(), 1);
    assert_eq!(show(&p, &c), "a0-10 b10-14 b14-20@4 c20-30 | s5-10 s10-15@5");
    let mut d = c.clone();
    assert!(d.remove(&[ids[1]], true));
    assert_eq!(show(&p, &d), "a0-10 b10-16@4 c16-26 | s5-10 s10-15@5", "the music has no room to move");
    let mut d = c.clone();
    d.remove(&[ids[1]], false);
    assert_eq!(show(&p, &d), "a0-10 b14-20@4 c20-30 | s5-10 s10-15@5");
    assert!(d.remove_gap(Place::video(0), 12) && !d.remove_gap(Place::video(0), 2));
    assert_eq!(show(&p, &d).split(" |").next(), Some("a0-10 b10-16@4 c16-26"));
    c.remove_range(8..22, true);
    assert_eq!(show(&p, &c), "a0-8 c8-16@2 | s5-8");
    c.audio[0].locked = true;
    assert!(!c.remove(&[m], false));
}

#[test]
fn placing_over_and_between() {
    let (p, c, ids) = film(&[10, 10, 10]);
    let new = |start, len| Strip::of_shot(&shot("x", len), start);
    let named = |mut c: Cut, insert| {
        c.place(vec![(Place::video(0), Strip { name: "x".into(), ..new(14, 3) })], insert);
        show(&p, &c)
    };
    assert_eq!(named(c.clone(), false), "a0-10 b10-14 x14-17 b17-20@7 c20-30");
    assert_eq!(named(c.clone(), true), "a0-10 b10-14 x14-17 b17-23@4 c23-33");
    // Moving over others, onto a new track, and between others.
    let mut d = c.clone();
    d.shift(&[ids[0]], 15, (0, 0), false);
    assert_eq!(show(&p, &d), "b10-15 a15-25 c25-30@5");
    let mut d = c.clone();
    d.shift(&[ids[1]], -2, (5, 0), false);
    assert_eq!((show(&p, &d), d.video.len()), ("a0-10 c20-30 | b8-18".into(), 2), "one new track at most");
    let mut d = c.clone();
    d.shift(&[ids[0]], 20, (0, 0), true);
    assert_eq!(show(&p, &d), "b0-10 a10-20 c20-30");
    let mut d = c.clone();
    d.shift(&[ids[2]], -20, (0, 0), true);
    assert_eq!(show(&p, &d), "c0-10 a10-20 b20-30");
    d.shift(&[ids[2]], -99, (0, 0), false);
    assert_eq!(show(&p, &d), "c0-10 a10-20 b20-30");
}

#[test]
fn linked_strips_stay_together() {
    let (p, mut c, ids) = film(&[10, 10]);
    let sound = c.detach_sound(ids[1]).unwrap();
    assert_eq!(show(&p, &c), "a0-10 b10-20 | b10-20");
    let rest = c.split_at(Some(&[sound]), 15);
    assert_eq!(rest.len(), 2);
    assert_eq!(c.linked(&rest[..1]), rest, "the halves are pairs of their own");
    assert_eq!(c.linked(&[ids[1]]), [ids[1], sound]);
    assert_eq!(c.trim(&p, sound, Edge::Start, 2, Trim::Ripple), 2);
    assert_eq!(show(&p, &c), "a0-10 b10-13@2 b13-18@5 | b10-13@2 b13-18@5");
    assert!(!c.toggle_link(&[sound]) && c.toggle_link(&[ids[0], sound]));
    assert_eq!(c.linked(&[ids[0]]), [ids[0], sound]);
}

#[test]
fn keys_stay_with_the_picture_and_pushes_with_the_ends() {
    let (p, mut c, ids) = film(&[20]);
    let zoom = |z| Pose { zoom: z, ..Pose::default() };
    let s = c.strip_mut(ids[0]).unwrap();
    s.view.add_key(0, zoom(1.0));
    s.view.add_key(19, zoom(2.0));
    s.opacity.add_key(5, 0.5);
    c.trim(&p, ids[0], Edge::Start, 4, Trim::Plain);
    c.trim(&p, ids[0], Edge::End, -6, Trim::Plain);
    let frames = |c: &Cut, id| c.strip(id).unwrap().view.keys().iter().map(|k| k.frame).collect::<Vec<_>>();
    assert_eq!((frames(&c, ids[0]), c.strip(ids[0]).unwrap().len), (vec![0, 9], 10));
    assert_eq!(c.strip(ids[0]).unwrap().opacity.keys()[0].frame, 1);
    let before = c.strip(ids[0]).unwrap().view.at(5);
    let rest = c.split_at(None, 7)[0];
    assert_eq!((frames(&c, rest), c.strip(rest).unwrap().view.at(2)), (vec![-3, 6], before));
}

#[test]
fn a_shot_that_is_cut_in_two_stays_in_the_film() {
    let mut p = project(&[10, 12, 10]);
    let c = p.film_mut();
    let b = c.video[0].strips[1].clone();
    c.place(
        vec![(Place::video(1), Strip { id: 77, from: 6.0, len: 4, whole: false, start: 0, ..(*b).clone() })],
        false,
    );
    assert!(p.split_shot(1, 5));
    p.shot_mut(2).name = "B".into();
    assert_eq!(show(&p, &p.film()), "a0-10 b10-15 B15-22 c22-32 | B0-4@1");
    assert!(!p.follow_shots());
    p.remove_shot(1);
    assert_eq!(show(&p, &p.film()), "a0-10 B15-22 c22-32 | B0-4@1");
}

#[test]
fn nothing_ever_overlaps() {
    // Many random edits, looking for a track that got out of order.
    let mut seed = 7u64;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for round in 0..60 {
        let mut p = project(&[8, 12, 5, 20, 9]);
        p.film_mut();
        let q = p.clone();
        for _ in 0..3 {
            let (at, len) = (rnd(50) as u32, 1 + rnd(20) as u32);
            music(p.film_mut(), at, len);
        }
        for step in 0..60 {
            let c = p.film_mut();
            let ids: Vec<u64> = c.strips().map(|s| s.1.id).collect();
            if ids.is_empty() {
                break;
            }
            let id = ids[rnd(ids.len() as u64) as usize];
            let (by, at, flag) = (rnd(31) as i64 - 15, rnd(70) as u32, rnd(2) == 0);
            let edge = if rnd(2) == 0 { Edge::Start } else { Edge::End };
            let kind = rnd(15);
            match kind {
                0 => _ = c.trim(&q, id, edge, by, Trim::Plain),
                1 => _ = c.trim(&q, id, edge, by, Trim::Ripple),
                2 => _ = c.trim(&q, id, edge, by, Trim::Roll),
                3 => _ = c.slip(&q, &[id], by),
                4 => _ = c.slide(&q, &[id], by),
                5 => _ = c.stretch(id, edge, by),
                6 => c.set_speed(&[id], [0.0, 0.5, 2.0, -1.0][rnd(4) as usize], flag),
                7 => _ = c.split_at((!flag).then_some(&[id][..]), at),
                8 => _ = c.remove(&[id], flag),
                9 => c.shift(&[id], by, (rnd(3) as i32 - 1, rnd(3) as i32 - 1), flag),
                10 => _ = c.detach_sound(id),
                11 => c.remove_range(at..at + 1 + rnd(9) as u32, flag),
                12 => _ = c.freeze(id, at),
                13 => {
                    let t = c.tracks_mut().nth(rnd(3) as usize);
                    t.into_iter().for_each(|t| t.locked = flag && !t.locked);
                }
                _ => {
                    let i = rnd(5) as usize;
                    p.shot_mut(i).layer_mut(0).instances[0].len = 1 + rnd(25) as u32;
                    p.follow_shots();
                }
            }
            for (_, t) in p.film().tracks() {
                for (i, s) in t.strips.iter().enumerate() {
                    let ok = s.len > 0 && s.from.is_finite() && (i == 0 || t.strips[i - 1].end() <= s.start);
                    assert!(ok, "round {round} step {step} kind {kind}: {}", show(&p, &p.film()));
                }
            }
        }
    }
}

/// How far the sound of each clip is from its picture.
fn sync(c: &Cut) -> Vec<(u64, f64)> {
    let at = |s: &Strip| s.start as f64 - s.from;
    let pictures = c.video.iter().flat_map(|t| &t.strips).filter(|s| s.speed == 1.0);
    let sound = |l: u64| c.audio.iter().flat_map(|t| &t.strips).find(|s| s.link == Some(l) && s.speed == 1.0);
    pictures.filter_map(|s| Some((s.link?, at(s) - at(sound(s.link?)?)))).collect()
}

#[test]
fn sounds_stay_with_their_pictures() {
    let mut seed = 7u64;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for round in 0..1500 {
        let mut p = project(&[12, 14, 9, 20, 11]);
        let q = p.clone();
        let c = p.film_mut();
        let ids: Vec<u64> = c.strips().map(|s| s.1.id).collect();
        ids.iter().for_each(|i| _ = c.detach_sound(*i));
        let pick = |c: &Cut, n: u64| c.strips().nth(n as usize % c.strips().count()).unwrap().1.id;
        // Sounds that begin before their picture or go on after it.
        for _ in 0..3 {
            let id = pick(c, rnd(99));
            let link = c.strip_mut(id).unwrap().link.take();
            c.trim(&q, id, if rnd(2) == 0 { Edge::Start } else { Edge::End }, rnd(9) as i64 - 4, Trim::Roll);
            c.strip_mut(id).unwrap().link = link;
        }
        let (start, before) = (show(&q, c), sync(c));
        let id = pick(c, rnd(99));
        let (link, with, kind, by) = (c.strip(id).unwrap().link, c.linked(&[id]), rnd(5), rnd(13) as i64 - 6);
        match kind {
            0 | 1 => _ = c.trim(&q, id, if kind == 0 { Edge::Start } else { Edge::End }, by, Trim::Ripple),
            2 => _ = c.remove(&with, true),
            3 => c.set_speed(&with, [0.5, 2.0][rnd(2) as usize], true),
            _ => {
                let i = rnd(5) as usize;
                p.shot_mut(i).layer_mut(0).instances[0].len = (q.shots[i].len() as i64 + by) as u32;
                p.follow_shots();
            }
        }
        let c = p.film();
        for (l, d) in sync(&c).iter().filter(|s| Some(s.0) != link) {
            let was = before.iter().find(|b| b.0 == *l).unwrap().1;
            assert_eq!(*d, was, "round {round} kind {kind}: {start} => {}", show(&p, &c));
        }
    }
}

#[test]
fn room_is_made_once_for_clips_that_end_together() {
    let mut p = project(&[10, 10]);
    let c = p.film_mut();
    let top = Strip { id: 77, ..(*c.video[0].strips[0]).clone() };
    c.place(vec![(Place::video(1), top)], false);
    for (len, want) in [(15, "a0-15 b15-25 | a0-15"), (6, "a0-6 b6-16 | a0-6")] {
        p.shot_mut(0).layer_mut(0).instances[0].len = len;
        assert!(p.follow_shots());
        assert_eq!(show(&p, &p.film()), want);
        assert!(!p.follow_shots());
    }
}

#[test]
fn clips_do_not_get_onto_locked_tracks() {
    let (p, mut c, ids) = film(&[10, 10]);
    c.add_track(true);
    c.video[1].locked = true;
    c.shift(&[ids[1]], 0, (1, 0), false);
    assert_eq!(show(&p, &c), "a0-10 b10-20");
}

#[test]
fn copies_go_to_the_tracks_of_the_first_ones() {
    let (p, mut c, ids) = film(&[10, 10]);
    let m = music(&mut c, 0, 10);
    [true, false].into_iter().for_each(|v| c.add_track(v));
    let copies = |c: &Cut, ids: &[u64]| -> Vec<(Place, Strip)> {
        let of = |id: &u64| {
            c.find(*id).map(|(at, i)| (at, Strip { id: crate::doc::new_id(), ..(*c.track(at).strips[i]).clone() }))
        };
        ids.iter().filter_map(of).collect()
    };
    // Up by one track there, and further on.
    let list = copies(&c, &[ids[0], m]);
    c.put_copies(list, 25, (1, 1), false);
    assert_eq!(show(&p, &c), "a0-10 b10-20 | a25-35 | s0-10 | s25-35");
    // Not more than one new track is made, and nothing gets before the start.
    let list = copies(&c, &[c.video[1].strips[0].id]);
    c.put_copies(list, -90, (5, 0), false);
    assert_eq!(show(&p, &c), "a0-10 b10-20 | a25-35 | a0-10 | s0-10 | s25-35");
    // They stay on their own track if the other one is locked.
    c.audio[1].locked = true;
    let list = copies(&c, &[m]);
    c.put_copies(list, 12, (0, 1), false);
    assert_eq!(show(&p, &c), "a0-10 b10-20 | a25-35 | a0-10 | s0-10 s12-22 | s25-35");
}

/// A shot whose every frame is filled with a colour of its own: the red goes up
/// by 10 per frame.
fn painted(name: &str, len: u32, colour: [u8; 3]) -> Arc<Shot> {
    let r = crate::geom::IRect::from_size(64, 32);
    let mut s = Shot::new(name);
    let one = |i: u32| {
        let c = [colour[0] + i as u8 * 10, colour[1], colour[2], 255];
        Instance::new(Arc::new(crate::image::Image::from_pixels(r, &vec![c; r.area()])), 1)
    };
    s.layers = vec![Arc::new(Layer::with_instances("L", 0, (0..len).map(one).collect()))];
    Arc::new(s)
}

/// Shots a (red from 0, 10 frames) and b (red from 100, blue, 10 frames).
fn colours() -> (Project, Cut) {
    let mut p = Project::new("p", 64, 32, 24.0);
    p.shots = vec![painted("a", 10, [0, 0, 0]), painted("b", 10, [100, 0, 200])];
    let c = Cut::from_shots(&p);
    (p, c)
}

fn pixel(p: &Project, c: &Cut, frame: u32, x: usize, y: usize) -> [u8; 4] {
    let shown = Moment::new(p, c, frame).picture().unwrap().to_px();
    let done = final_px(p, c, frame, true);
    let off = shown.iter().zip(&done).any(|(a, b)| (0..4).any(|i| a[i].abs_diff(b[i]) > 1));
    assert!(!off, "frame {frame} looks different when it is exported");
    done[y * 64 + x]
}

#[test]
fn the_picture_follows_the_cut() {
    let (p, mut c) = colours();
    let red = |c: &Cut| (0..c.len() + 1).map(|f| pixel(&p, c, f, 9, 9)[0]).collect::<Vec<_>>();
    let all: Vec<u8> = (0..10).map(|i| i * 10).chain((0..10).map(|i| 100 + i * 10)).chain([0]).collect();
    assert_eq!(red(&c), all, "black after the end");
    let b = c.video[0].strips[1].id;
    c.set_speed(&[b], -1.0, false);
    assert_eq!(red(&c)[10..20], (0..10).rev().map(|i| 100 + i * 10).collect::<Vec<u8>>()[..], "backwards");
    c.set_speed(&[b], 2.0, true);
    assert_eq!(red(&c)[10..], [100, 120, 140, 160, 180, 0], "twice as fast");
    // The last drawing stays if the strip is longer than its shot.
    let a = c.video[0].strips[0].id;
    c.trim(&p, a, Edge::End, 3, Trim::Ripple);
    assert_eq!(red(&c)[8..14], [80, 90, 90, 90, 90, 100]);
    c.strip_mut(a).unwrap().on = false;
    assert_eq!(red(&c)[..13], [0; 13]);
}

#[test]
fn dissolves_fades_and_layers_of_the_film() {
    let (p, mut c) = colours();
    let (a, b) = (c.video[0].strips[0].id, c.video[0].strips[1].id);
    c.trim(&p, a, Edge::End, -4, Trim::Ripple);
    c.trim(&p, b, Edge::Start, 4, Trim::Ripple);
    c.strip_mut(b).unwrap().dissolve = 4;
    let (from, len) = c.video[0].dissolve(1).unwrap();
    assert_eq!((from, len), (4, 4), "two frames on each side");
    // Both run on: a shows 40 50 60 70 and b 120 130 140 150 meanwhile.
    for (i, (x, y)) in [(40.0, 120.0), (50.0, 130.0), (60.0, 140.0), (70.0, 150.0)].into_iter().enumerate() {
        let k = (i + 1) as f32 / 5.0;
        let got = pixel(&p, &c, 4 + i as u32, 5, 5);
        let want = [x + (y - x) * k, 0.0, 200.0 * k, 255.0];
        assert!((0..4).all(|i| (got[i] as f32 - want[i]).abs() <= 1.0), "{i}: {got:?} {want:?}");
    }
    c.strip_mut(b).unwrap().dissolve = 0;
    c.strip_mut(b).unwrap().fade = [0, 3];
    let blue: Vec<u8> = (8..12).map(|f| pixel(&p, &c, f, 5, 5)[2]).collect();
    assert_eq!(blue, [200, 150, 100, 50], "it is gone in the frame after the last");
    // Half of a on top of b, in the top left quarter only: the camera is far
    // away and looks at the lower right corner.
    let (p, mut c) = colours();
    c.add_track(true);
    let mut top = Strip::of_shot(&p.shots[0], 10);
    top.opacity.value = 0.5;
    top.view.set(0, Pose { x: 32.0, y: 16.0, zoom: 0.5, turn: 0.0 });
    c.place(vec![(Place::video(1), top)], false);
    let frame = 10;
    let (inside, outside) = (pixel(&p, &c, frame, 8, 8), pixel(&p, &c, frame, 40, 25));
    assert_eq!(outside, [100, 0, 200, 255]);
    assert!(inside[0].abs_diff(50) <= 1 && inside[2].abs_diff(100) <= 1, "{inside:?}");
    c.video[1].on = false;
    assert_eq!(pixel(&p, &c, frame, 8, 8), [100, 0, 200, 255]);
}

#[test]
fn punching_in_enlarges_the_part_in_the_frame() {
    let mut p = Project::new("p", 64, 32, 24.0);
    let r = crate::geom::IRect::from_size(64, 32);
    // Left half green, right half blue.
    let px: Vec<_> = (0..r.area()).map(|i| if i % 64 < 32 { [0, 200, 0, 255] } else { [0, 0, 200, 255] }).collect();
    let l = Instance::new(Arc::new(crate::image::Image::from_pixels(r, &px)), 20);
    let mut s = Shot::new("a");
    s.layers = vec![Arc::new(Layer::with_instances("L", 0, vec![l]))];
    p.shots = vec![Arc::new(s)];
    let mut c = Cut::from_shots(&p);
    let a = c.video[0].strips[0].id;
    let view = &mut c.strip_mut(a).unwrap().view;
    // The middle of the left half, twice as large, until frame 10.
    view.add_key(0, Pose { x: -16.0, y: 0.0, zoom: 2.0, turn: 0.0 });
    view.add_key(10, Pose::default());
    assert!((0..60).all(|x| pixel(&p, &c, 0, x, 16) == [0, 200, 0, 255]));
    assert_eq!(pixel(&p, &c, 0, 0, 0), [0, 200, 0, 255], "up to the edge");
    assert_eq!((pixel(&p, &c, 10, 20, 16), pixel(&p, &c, 10, 40, 16)), ([0, 200, 0, 255], [0, 0, 200, 255]));
    let green = |f: u32| (0..64).filter(|x| pixel(&p, &c, f, *x, 16)[1] > 100).count();
    let widths: Vec<usize> = (0..=10).map(green).collect();
    assert!(widths.windows(2).all(|w| w[0] >= w[1]) && widths[5] < 60 && widths[5] > 36, "{widths:?}");
}

#[test]
fn a_stamp_changes_when_the_picture_does() {
    let (mut p, mut c) = colours();
    let stamp = |p: &Project, c: &Cut, f: u32| Moment::new(p, c, f).stamp();
    let all: std::collections::HashSet<u64> = (0..20).map(|f| stamp(&p, &c, f)).collect();
    assert_eq!(all.len(), 20);
    let before = stamp(&p, &c, 12);
    // Things that do not matter for the picture.
    c.video[0].name = "other".into();
    c.markers.push(Marker { frame: 3, name: "m".into(), tag: 1 });
    c.strip_mut(c.video[0].strips[1].id).unwrap().volume.value = 0.5;
    p.shot_mut(0).layer_mut(0).opacity = 0.5;
    assert_eq!(stamp(&p, &c, 12), before);
    // And things that do.
    p.shot_mut(1).layer_mut(0).opacity = 0.5;
    let changed = stamp(&p, &c, 12);
    assert_ne!(changed, before);
    c.strip_mut(c.video[0].strips[1].id).unwrap().fade = [5, 0];
    assert_ne!(stamp(&p, &c, 12), changed);
}

#[test]
fn stills_and_titles_fill_the_frame() {
    let (p, mut c) = colours();
    c.add_track(true);
    let mut png = Vec::new();
    let still = image::RgbaImage::from_pixel(10, 10, image::Rgba([10, 250, 10, 255]));
    still.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let file = Arc::new(crate::comp::File::new("still.png", png));
    c.place(vec![(Place::video(1), Strip::new(Source::Picture(file), 2, 3))], false);
    // Square in a frame twice as wide: it fits the height, in the middle.
    assert_eq!(pixel(&p, &c, 2, 32, 16), [10, 250, 10, 255]);
    assert_eq!((pixel(&p, &c, 2, 17, 1)[1], pixel(&p, &c, 2, 14, 16)), (250, [20, 0, 0, 255]));
    let title = Title { card: Some([255, 0, 0]), text: "I".into(), ..Title::default() };
    c.place(vec![(Place::video(1), Strip::new(Source::Title(Arc::new(title)), 6, 3))], false);
    assert_eq!(pixel(&p, &c, 7, 1, 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&p, &c, 9, 1, 1), [90, 0, 0, 255]);
}

#[test]
fn an_exported_film_is_what_was_edited() {
    let (mut p, mut c) = colours();
    c.shift(&[c.video[0].strips[0].id], 20, (0, 0), false);
    c.marks = Some((8, 21));
    *p.film_mut() = c;
    let dir = std::env::temp_dir().join(format!("anima-film-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let progress = crate::export::Progress::default();
    crate::export::export_sequence(&p, crate::export::Range::Film, true, &dir, "f", &progress).unwrap();
    let red = |n: u32| image::open(dir.join(format!("f.{n:04}.png"))).map(|i| i.to_rgba8().get_pixel(3, 3)[0]).ok();
    let got: Vec<Option<u8>> = (1..=15).map(red).collect();
    let want: Vec<Option<u8>> =
        [0, 0].into_iter().chain((0..10).map(|i| 100 + i * 10)).chain([0, 10]).map(Some).chain([None]).collect();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(got, want);
}

#[test]
fn files_are_kept_once() {
    let mut p = project(&[10]);
    let sound = |b: u8| Source::Sound(Arc::new(Clip::new("a.wav", vec![b; 20])));
    let first = p.add_media(sound(1));
    assert!(p.add_media(sound(1)) == first && p.add_media(sound(2)) != first && p.media.len() == 2);
    // Read from its file, it takes the place of the copy in the project.
    let dir = std::env::temp_dir().join(format!("anima-once-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.wav"), [1; 20]).unwrap();
    let Source::Sound(inside) = &first else { unreachable!() };
    p.shot_mut(0).sounds = vec![crate::sound::Sound::new(inside.clone(), 0)];
    p.film_mut().audio[0].strips = vec![Arc::new(Strip::new(first.clone(), 0, 5))];
    let read = |p: &mut Project| p.add_media(Source::Sound(Arc::new(Clip::at(&dir.join("a.wav")))));
    for _ in 0..2 {
        let new = read(&mut p);
        let Source::Sound(clip) = &new else { unreachable!() };
        assert!(clip.path().is_some() && p.media.len() == 2 && p.media[0] == new);
        assert_eq!((p.shots[0].sounds[0].clip.id, &p.cuts[0].audio[0].strips[0].source), (clip.id, &new));
        assert!(p.add_media(new.clone()) == new);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    p.film_mut().audio[0].strips.clear();
    let still = |b: u8| Source::Picture(Arc::new(crate::comp::File::new("a.png", vec![b; 20])));
    let first = p.add_media(still(1));
    assert!(p.add_media(still(1)) == first && p.add_media(still(2)) != first && p.media.len() == 4);

    // A movie that was made again is the new one in the film as well.
    let movie = |s: f64| Source::Movie(Arc::new(Movie::new("m.mp4".into(), "/m.mp4".into(), (64, 36), 24.0, s)));
    let old = p.add_media(movie(2.0));
    let strip = Strip::new(old.clone(), 100, 24);
    p.film_mut().place(vec![(Place::video(0), strip)], false);
    let new = p.add_media(movie(3.0));
    assert!(new != old && p.media.len() == 5 && p.movies().len() == 1);
    assert!(p.film().strips().any(|(_, s)| s.source == new) && !p.film().strips().any(|(_, s)| s.source == old));
}

#[test]
fn what_the_film_uses_of_a_shot() {
    let (p, mut c, ids) = film(&[20, 10]);
    let shot = p.shots[0].id;
    let uses = |c: &Cut| c.uses(shot).into_iter().map(|u| (u.range, u.seen)).collect::<Vec<_>>();
    assert_eq!(uses(&c), [(0..20, 0..20)]);
    c.trim(&p, ids[0], Edge::Start, 3, Trim::Ripple);
    c.trim(&p, ids[0], Edge::End, -5, Trim::Ripple);
    assert_eq!(uses(&c), [(3..15, 3..15)]);
    // Two frames of the dissolve come after its out point.
    c.strip_mut(ids[1]).unwrap().dissolve = 4;
    assert_eq!(uses(&c), [(3..15, 3..17)]);
    c.strip_mut(ids[1]).unwrap().dissolve = 0;
    // Backwards, twice as fast, and standing still.
    let s = c.strip_mut(ids[0]).unwrap();
    (s.from, s.speed, s.len) = (15.0, -1.0, 12);
    assert_eq!(uses(&c), [(3..15, 3..15)]);
    let s = c.strip_mut(ids[0]).unwrap();
    (s.from, s.speed, s.len) = (4.0, 2.0, 5);
    assert_eq!(uses(&c), [(4..13, 4..13)]);
    c.strip_mut(ids[0]).unwrap().speed = 0.0;
    assert_eq!(uses(&c), [(4..5, 4..5)]);
    // Nobody sees it.
    c.strip_mut(ids[0]).unwrap().on = false;
    assert!(uses(&c).is_empty() && c.parts_of(&p.shots[0]).is_empty() && !c.parts(&p).contains_key(&shot));
    // Several clips: every frame once, and in order.
    let s = c.strip_mut(ids[0]).unwrap();
    (s.on, s.from, s.speed, s.len) = (true, 12.0, 1.0, 30);
    let piece = |from: f64, start, len| Strip { from, ..Strip::new(Source::Shot(shot), start, len) };
    let more = vec![piece(1.0, 200, 4), piece(3.0, 100, 4), piece(5.0, 300, 1)];
    let (late, early) = (more[0].id, more[1].id);
    c.place(more.into_iter().map(|s| (Place::video(0), s)).collect(), false);
    assert_eq!(c.parts_of(&p.shots[0]), [1..7, 12..20], "no more than there is of the shot");
    assert_eq!(c.parts(&p)[&shot], [1..7, 12..20]);
    let with = |r: std::ops::Range<u32>, wanted| c.strip_with(shot, &r, wanted).map(|s| s.id);
    assert_eq!((with(1..7, None), with(1..7, Some(late)), with(8..11, None)), (Some(early), Some(late), None));
}

fn marks(c: &Cut) -> Vec<(u32, &str)> {
    c.markers.iter().map(|m| (m.frame, &*m.name)).collect()
}

#[test]
fn what_is_said_about_a_shot_stays_with_it() {
    let (p, mut c, ids) = film(&[10, 10, 10, 10]);
    for (frame, name) in [(0, "of a"), (10, "of b"), (14, "later in b"), (20, "of c"), (32, "in d")] {
        c.markers.push(Marker { frame, name: name.into(), tag: 0 });
    }
    let mut d = c.clone();
    d.remove(&[ids[1]], true);
    assert_eq!(show(&p, &d), "a0-10 c10-20 d20-30");
    assert_eq!(marks(&d), [(0, "of a"), (10, "of c"), (22, "in d")]);
    // If nothing is said about what comes next, the first of them stays.
    c.markers.remove(3);
    c.remove(&[ids[1]], true);
    assert_eq!(marks(&c), [(0, "of a"), (10, "of b"), (22, "in d")]);
}

/// A picture from 10 to 20 whose sound begins two frames sooner, and others
/// around them.
fn overlapping() -> (Project, Cut, [u64; 2]) {
    let mut p = project(&[]);
    p.shots = ["a", "b", "c"].iter().map(|n| shot(n, 40)).collect();
    let c = p.film_mut();
    c.video[0].strips.clear();
    let clip = |i: usize, from: f64, start, len| {
        let s = Strip { from, ..Strip::new(Source::Shot(0), start, len) };
        (i, s)
    };
    let list = [clip(0, 0.0, 0, 10), clip(1, 12.0, 10, 10), clip(2, 0.0, 30, 10)];
    let ids: Vec<u64> = p.shots.iter().map(|s| s.id).collect();
    let c = p.film_mut();
    let link = Some(crate::doc::new_id());
    let mut two = [0; 2];
    for (i, s) in list {
        let s = Strip { source: Source::Shot(ids[i]), link: link.filter(|_| i == 1), ..s };
        if i == 1 {
            two[0] = s.id;
        }
        c.place(vec![(Place::video(0), s)], false);
    }
    let s = Strip { from: 10.0, link, ..Strip::new(Source::Shot(ids[1]), 8, 12) };
    two[1] = s.id;
    c.place(vec![(Place::audio(0), s)], false);
    let c = (*p.film()).clone();
    (p, c, two)
}

/// The position in their source of a picture and its sound at a frame.
fn both(c: &Cut, ids: [u64; 2], frame: u32) -> [f64; 2] {
    ids.map(|id| c.strip(id).map(|s| s.position(frame as f64 - s.start as f64)).unwrap())
}

#[test]
fn a_sound_that_begins_sooner_stays_in_time_at_any_speed() {
    let (p, c, ids) = overlapping();
    assert_eq!(show(&p, &c), "a0-10 b10-20@12 c30-40 | b8-20@10");
    let same = |c: &Cut| {
        let [a, b] = both(c, ids, 14);
        assert!((a - b).abs() < 1e-6 && nothing_overlaps(c), "{a} {b}: {}", show(&p, c));
        assert_eq!(c.strip(ids[0]).unwrap().speed, c.strip(ids[1]).unwrap().speed);
    };
    // Drawn out at the end, which both have in common.
    let mut d = c.clone();
    assert_eq!(d.stretch(ids[0], Edge::End, 10), 10);
    assert_eq!(show(&p, &d), "a0-10 b10-30@12 c30-40 | b6-30@10");
    same(&d);
    // At the start, where only the picture is.
    let mut d = c.clone();
    d.remove(&[c.video[0].strips[0].id], false);
    assert_eq!(d.stretch(ids[0], Edge::Start, -5), -5);
    assert_eq!(show(&p, &d), "b5-20@12 c30-40 | b2-20@10");
    same(&d);
    assert_eq!(d.stretch(ids[0], Edge::Start, -99), -5, "it begins with the film");
    same(&d);
    for speed in [0.5, 0.8, 2.0, -1.0, -0.5] {
        for ripple in [false, true] {
            let mut d = c.clone();
            d.set_speed(&[ids[0]], speed, ripple);
            same(&d);
        }
    }
    let mut d = c.clone();
    d.set_speed(&[ids[0]], 0.5, true);
    assert_eq!(show(&p, &d), "a0-10 b10-30@12 c30-40 | b6-30@10");
    // Something else is in the way of the sound: it begins later.
    let mut d = c.clone();
    music(&mut d, 0, 7);
    d.set_speed(&[ids[0]], 0.5, false);
    assert_eq!(show(&p, &d), "a0-10 b10-30@12 c30-40 | s0-7 b7-30@10.5");
    same(&d);
}

fn nothing_overlaps(c: &Cut) -> bool {
    c.tracks().all(|(_, t)| t.strips.windows(2).all(|w| w[0].end() <= w[1].start))
}

#[test]
fn nothing_gets_faster_than_it_can_be_kept() {
    let (p, mut c, ids) = film(&[1000, 10]);
    assert_eq!(c.stretch(ids[0], Edge::End, -999), -990);
    let s = c.strip(ids[0]).unwrap();
    assert_eq!((s.len, s.speed), (10, Strip::MAX_SPEED));
    // Nor longer than a film can be.
    c.set_speed(&[ids[1]], 0.000_001, false);
    assert_eq!(c.strip(ids[1]).unwrap().end(), MAX_FRAME);
    let last = c.strip(ids[1]).unwrap().clone();
    assert_eq!(c.trim(&p, last.id, Edge::End, 50, Trim::Plain), 0);
}

#[test]
fn a_dissolve_ends_with_the_strip_it_came_from() {
    let (_, mut c, ids) = film(&[10, 10, 10, 10]);
    c.strip_mut(ids[2]).unwrap().dissolve = 6;
    let of = |c: &Cut, id: u64| {
        let (at, i) = c.find(id).unwrap();
        c.track(at).dissolve(i).is_some()
    };
    assert!(of(&c, ids[2]));
    // What it came from is gone, and another one comes up to it.
    let mut d = c.clone();
    d.remove(&[ids[1]], true);
    assert!(!of(&d, ids[2]));
    // It goes somewhere else.
    let mut d = c.clone();
    d.shift(&[ids[2]], -20, (0, 0), true);
    assert!(!of(&d, ids[2]));
    // Both go together, or not far enough to matter.
    let mut d = c.clone();
    d.shift(&[ids[1], ids[2]], 30, (0, 0), false);
    assert!(of(&d, ids[2]));
    let mut d = c.clone();
    d.shift(&[ids[1], ids[2]], 0, (0, 0), false);
    d.shift(&[ids[2]], 0, (0, 0), true);
    assert!(of(&d, ids[2]));
}

#[test]
fn a_fade_is_never_longer_than_its_strip_and_not_where_it_dissolves() {
    let (p, mut c) = colours();
    let b = c.video[0].strips[1].id;
    let all = |c: &Cut| (10..20).map(|f| pixel(&p, c, f, 5, 5)).collect::<Vec<_>>();
    c.strip_mut(b).unwrap().fade = [0, 10];
    let want = all(&c);
    // As it would be after it was saved and opened again.
    c.strip_mut(b).unwrap().fade = [0, 48];
    assert_eq!((all(&c), c.video[0].fades(1)), (want, [0, 10]));
    c.strip_mut(b).unwrap().fade = [5, 0];
    c.strip_mut(b).unwrap().dissolve = 4;
    let turning = all(&c);
    c.strip_mut(b).unwrap().fade = [0, 0];
    assert_eq!((all(&c), c.video[0].fades(1)), (turning, [0, 0]));
}

#[test]
fn many_strips_go_where_one_after_the_other_would() {
    let (p, c, ids) = film(&[4; 25]);
    let mut rnd = 7u64;
    for _ in 0..300 {
        rnd = rnd.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let pick: Vec<u64> =
            ids.iter().copied().enumerate().filter(|(i, _)| rnd >> (i + 8) & 1 == 1).map(|i| i.1).collect();
        let by = (rnd >> 50) as i64 % 60 - 20;
        let mut at_once = c.clone();
        at_once.shift(&pick, by, (0, 0), false);
        // The slow way.
        let mut slow = c.clone();
        let list = slow.take(&pick);
        let Some(first) = list.iter().map(|(_, s)| s.start).min() else { continue };
        for (at, mut s) in list {
            s.start = (s.start as i64 + by.max(-(first as i64))) as u32;
            slow.track_mut(at).put(s, &mut Default::default());
        }
        assert_eq!(show(&p, &at_once), show(&p, &slow));
        assert!(nothing_overlaps(&at_once));
    }
}

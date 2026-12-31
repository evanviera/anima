//! Films through the mixer.

use super::effects::{Effect, Kind};
use super::*;
use crate::doc::{Instance, Layer};
use crate::film::{Channel, Feed, Linked, MASTER};
use dsp::{db, from_db};

type Frame = [f32; 2];

/// A clip that always has the same value: whatever is done to it is easy to see.
fn flat(level: f32, seconds: f64) -> Arc<Clip> {
    let n = (seconds * 48_000.0) as usize;
    Arc::new(Clip::from_audio("flat", Audio::new(48_000, vec![[(level * 32768.0) as i16; 2]; n])))
}
fn tone(hz: f64, level: f64, seconds: f64) -> Arc<Clip> {
    let v = |i: usize| ((i as f64 / 48_000.0 * hz * std::f64::consts::TAU).sin() * level * 32767.0) as i16;
    let all = (0..(seconds * 48_000.0) as usize).map(|i| [v(i); 2]).collect();
    Arc::new(Clip::from_audio("tone", Audio::new(48_000, all)))
}

/// A film of 25 frames per second with these clips, each on a track of its own
/// from a frame on.
fn film(clips: &[(Arc<Clip>, u32, u32)]) -> Project {
    let mut p = Project::new("p", 8, 8, 25.0);
    p.shot_mut(0).layers = vec![Arc::new(Layer::with_instances("a", 0, vec![Instance::blank(100)]))];
    let cut = p.film_mut();
    while cut.audio.len() < clips.len() {
        cut.add_track(false);
    }
    for (t, (clip, start, len)) in cut.audio.iter_mut().zip(clips) {
        t.strips = vec![Arc::new(Strip::new(Source::Sound(clip.clone()), *start, *len))];
    }
    p
}
fn mix(p: &Project) -> Mix {
    Mix::film(p, &p.film())
}
fn render(m: &Mix, from: f64, seconds: f64) -> Vec<Frame> {
    m.prepare();
    let mut out = vec![[0.0; 2]; (seconds * 48_000.0).round() as usize];
    Engine::new(m.clone()).render(from, 1.0 / 48_000.0, 48_000, None, &mut out);
    out
}
/// What is heard at a moment if it plays since shortly before.
fn at(p: &Project, time: f64) -> Frame {
    *render(&mix(p), time - 0.1, 0.1).last().unwrap()
}
fn close(a: Frame, b: Frame) -> bool {
    (0..2).all(|c| (a[c] - b[c]).abs() < 1e-3)
}
fn effect(kind: Kind, values: &[(&str, f32)]) -> Effect {
    let mut e = Effect::new(kind);
    values.iter().for_each(|(k, v)| e.set(k, *v));
    e
}
fn peak(s: &[Frame]) -> f32 {
    s.iter().flatten().fold(0.0, |m, v| m.max(v.abs()))
}
fn power(s: &[Frame]) -> f32 {
    db((s.iter().flatten().map(|v| v * v).sum::<f32>() / (2 * s.len()) as f32).sqrt())
}

#[test]
fn tracks_go_through_groups_and_sends() {
    let mut p = film(&[(flat(0.1, 4.0), 0, 100), (flat(0.2, 4.0), 0, 100)]);
    assert!(close(at(&p, 1.0), [0.3; 2]));
    let c = p.film_mut();
    let (a, b) = (c.audio[0].id, c.audio[1].id);
    let [one, two] = ["One", "Two"].map(|n| c.add_group(n));
    c.channel_mut(a).unwrap().to = Some(one);
    c.channel_mut(b).unwrap().to = Some(one);
    assert!(close(at(&p, 1.0), [0.3; 2]), "a group changes nothing by itself");
    let c = p.film_mut();
    c.channel_mut(one).unwrap().volume = 0.5;
    c.channel_mut(b).unwrap().pan = 1.0;
    assert!(close(at(&p, 1.0), [0.05, 0.15]));
    // As much of it as there is after its fader, whatever the group does.
    let c = p.film_mut();
    c.channel_mut(a).unwrap().volume = 2.0;
    c.channel_mut(a).unwrap().sends = vec![Feed { to: two, amount: 0.25 }];
    assert!(close(at(&p, 1.0), [0.15, 0.25]));
    p.film_mut().channel_mut(one).unwrap().send(two, Some(1.0));
    assert!(close(at(&p, 1.0), [0.25, 0.45]));
    p.film_mut().master.volume = 2.0;
    assert!(close(at(&p, 1.0), [0.5, 0.9]));
    p.film_mut().set_muted(one, true);
    assert!(close(at(&p, 1.0), [0.1; 2]), "nothing of it is sent any more");
    let c = p.film_mut();
    c.set_muted(one, false);
    c.set_solo(b, true);
    assert!(close(at(&p, 1.0), [0.0, 0.4]), "{:?}", at(&p, 1.0));
    p.film_mut().set_muted(b, true);
    assert!(mix(&p).is_empty());
    // Alone, a group that is only sent to has what is sent to it: a quarter of
    // the first track, and all of the other group.
    let c = p.film_mut();
    c.set_muted(b, false);
    c.set_solo(b, false);
    c.set_solo(two, true);
    assert!(close(at(&p, 1.0), [0.3, 0.5]), "{:?}", at(&p, 1.0));
}

#[test]
fn the_sound_of_pictures_goes_through_the_mixer_as_well() {
    let mut p = film(&[(flat(0.1, 4.0), 0, 100)]);
    p.shot_mut(0).sounds = vec![Sound::new(flat(0.2, 4.0), 0)];
    let id = p.shots[0].id;
    let c = p.film_mut();
    c.video[0].strips = vec![Arc::new(Strip::new(Source::Shot(id), 0, 100))];
    let picture = c.video[0].id;
    let place = c.video[0].strips[0].clone();
    assert!(close(at(&p, 1.0), [0.3; 2]));
    p.film_mut().channel_mut(picture).unwrap().volume = 0.5;
    assert!(close(at(&p, 1.0), [0.2; 2]));
    // The same while the shot is drawn.
    let drawn = |p: &Project, place| *render(&Mix::shot(p, 0, place), 0.9, 0.1).last().unwrap();
    assert!(close(drawn(&p, Some(&place)), [0.2; 2]) && close(drawn(&p, None), [0.2; 2]));
    let all = Mix::project(&p, true, None);
    assert!(close(*render(&all, 0.9, 0.1).last().unwrap(), [0.2; 2]));
    // One who mutes it in the film still hears what is being drawn.
    p.film_mut().set_muted(picture, true);
    assert!(close(at(&p, 1.0), [0.1; 2]) && close(drawn(&p, Some(&place)), [0.3; 2]));
    let c = p.film_mut();
    c.set_muted(picture, false);
    let music = c.audio[0].id;
    c.set_solo(music, true);
    assert!(close(at(&p, 1.0), [0.1; 2]), "a solo is alone, also without the pictures");
}

#[test]
fn music_is_turned_down_while_somebody_speaks() {
    // Someone speaks from 1 s to 2 s.
    let mut p = film(&[(tone(200.0, 0.4, 1.0), 25, 25), (flat(0.1, 4.0), 0, 100)]);
    let c = p.film_mut();
    let speech = c.add_group("Dialogue");
    c.audio[0].sound.to = Some(speech);
    let mut duck = effect(Kind::Compressor, &[("threshold", -40.0), ("amount", 12.0), ("attack", 50.0)]);
    (duck.listens, c.audio[1].sound.pan) = (Some(speech), 1.0);
    c.audio[1].sound.effects.push(duck);
    // Only the music is on the right, and only speech on the left.
    c.audio[0].sound.pan = -1.0;
    assert!((at(&p, 0.9)[1] - 0.1).abs() < 1e-3);
    let sound = render(&mix(&p), 0.0, 4.0);
    let right = |s: f64| db(sound[(s * 48_000.0) as usize][1] / 0.1);
    assert!((right(1.9) + 12.0).abs() < 0.2 && right(0.99) == right(0.5) && right(3.9) > -0.1, "{}", right(1.9));
    // Nobody hears the speech, so the music stays.
    p.film_mut().set_muted(speech, true);
    assert!((db(at(&p, 1.9)[1] / 0.1)).abs() < 0.01);
}

#[test]
fn nothing_is_late_because_of_a_limiter() {
    // Something begins at exactly one second.
    let mut p = film(&[(flat(0.5, 1.0), 25, 25), (flat(0.25, 1.0), 25, 25)]);
    let c = p.film_mut();
    let group = c.add_group("One");
    c.audio[0].sound.to = Some(group);
    let limiter = || Effect::new(Kind::Limiter);
    c.channel_mut(group).unwrap().effects = vec![limiter(), limiter()];
    c.master.effects = vec![limiter()];
    let whole = render(&mix(&p), 0.99, 0.02);
    assert!(peak(&whole[..479]) < 1e-3 && close(whole[481], [0.75; 2]), "{:?}", &whole[478..482]);
    // Nor does the beginning get lost when it plays from there, or round and
    // round.
    let m = mix(&p);
    m.prepare();
    assert!(close(render(&m, 1.0, 0.01)[1], [0.75; 2]));
    let mut engine = Engine::new(m.clone());
    let (round, step) = (1.0..1.5, 1.0 / 48_000.0);
    let mut out = vec![[0.0; 2]; 24_000];
    for _ in 0..3 {
        engine.render(1.0, step, 48_000, Some(&round), &mut out);
        assert!(out.iter().skip(1).all(|v| close(*v, [0.75; 2])));
    }
    // Backwards it ends there instead.
    let mut engine = Engine::new(m);
    let mut out = vec![[0.0; 2]; 960];
    engine.render(1.01, -step, 48_000, None, &mut out);
    assert!(close(out[478], [0.75; 2]) && peak(&out[482..]) < 1e-3);
}

#[test]
fn a_change_is_heard_without_a_click() {
    let start = film(&[(tone(100.0, 0.3, 4.0), 0, 100), (tone(150.0, 0.3, 4.0), 0, 100)]);
    let steps: [&dyn Fn(&mut Cut); 13] = [
        &|c| c.audio[0].sound.volume = 2.0,
        &|c| c.audio[0].on = false,
        &|c| c.audio[0].on = true,
        &|c| _ = c.add_group("One"),
        &|c| c.audio[0].sound.to = Some(c.groups[0].id),
        &|c| c.groups[0].channel.effects.push(effect(Kind::Eq, &[("low", 9.0)])),
        &|c| c.audio[1].sound.effects.push(effect(Kind::Compressor, &[("gain", 9.0)])),
        &|c| c.audio[1].sound.to = Some(c.groups[0].id),
        &|c| c.audio[1].sound.effects.clear(),
        &|c| c.audio[1].solo = true,
        &|c| c.audio[1].sound.effects.push(effect(Kind::Reverb, &[("mix", 20.0)])),
        &|c| c.groups[0].channel.effects.clear(),
        &|c| c.audio[1].sound.to = None,
    ];
    // At all points of the waves, and also when the next change comes before
    // the last one is over, or right away.
    for (first, gap) in [(9601, 4801), (9721, 4843), (9661, 4920), (9700, 300), (9650, 7), (9660, 0)] {
        let mut p = start.clone();
        let m = mix(&p);
        m.prepare();
        let mut engine = Engine::new(m);
        let mut all = Vec::new();
        let mut play = |engine: &mut Engine, n: usize| {
            let mut out = vec![[0.0; 2]; n];
            engine.render(all.len() as f64 / 48_000.0, 1.0 / 48_000.0, 48_000, None, &mut out);
            all.extend(out);
        };
        play(&mut engine, first);
        for (i, step) in steps.iter().enumerate() {
            step(p.film_mut());
            // Told more than once, as it happens.
            for _ in 0..2 {
                let next = mix(&p);
                assert!(engine.can_become(&next), "{i}");
                engine.change(next);
            }
            play(&mut engine, gap);
        }
        play(&mut engine, 9600);
        let bend = |w: &[Frame]| (w[2][0] - 2.0 * w[1][0] + w[0][0]).abs();
        let (at, most) = all.windows(3).map(bend).enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        assert!(most < 0.012, "{most} at {at}, first {first}, every {gap}");
        // In the end it is as if it had always been like that.
        let mut other = Engine::new(mix(&p));
        let (mut a, mut b) = (vec![[0.0; 2]; 24_000], vec![[0.0; 2]; 24_000]);
        let time = all.len() as f64 / 48_000.0;
        engine.render(time, 1.0 / 48_000.0, 48_000, None, &mut a);
        other.render(time, 1.0 / 48_000.0, 48_000, None, &mut b);
        assert!((peak(&a[20_000..]) - peak(&b[20_000..])).abs() < 0.01);
    }
}

#[test]
fn some_changes_need_a_pause() {
    let mut p = film(&[(tone(100.0, 0.3, 4.0), 0, 100)]);
    let engine = |p: &Project| Engine::new(mix(p));
    let before = engine(&p);
    p.film_mut().master.effects.push(Effect::new(Kind::Limiter));
    assert!(!before.can_become(&mix(&p)), "that needs time to look ahead");
    let c = p.film_mut();
    let group = c.add_group("One");
    c.add_group("Two");
    let empty = engine(&p);
    p.film_mut().audio[0].sound.to = Some(group);
    let used = engine(&p);
    p.film_mut().remove_group(group);
    assert!(!used.can_become(&mix(&p)), "all of it went through there");
    assert!(empty.can_become(&mix(&p)));
}

#[test]
fn a_reverb_goes_on_after_the_sound() {
    let mut p = film(&[(tone(300.0, 0.5, 0.5), 0, 12)]);
    let c = p.film_mut();
    let reverb = c.add_reverb();
    let track = c.audio[0].id;
    c.channel_mut(track).unwrap().send(reverb, Some(0.5));
    let sound = render(&mix(&p), 0.0, 8.0);
    let loud = |s: f64| peak(&sound[(s * 48_000.0) as usize..][..4800]);
    assert!(loud(0.6) > 0.02 && loud(1.0) > 0.001 && loud(1.0) < loud(0.6) && loud(7.0) == 0.0);
    let meters = |s: f64| {
        let m = mix(&p);
        let mut e = Engine::new(m).measure();
        let mut out = vec![[0.0; 2]; (s * 48_000.0) as usize];
        e.render(0.0, 1.0 / 48_000.0, 48_000, None, &mut out);
        e.meters()
    };
    let m = meters(0.45);
    assert!((m.channels[&track].peak[0] - 0.5).abs() < 0.02 && m.channels[&reverb].peak[1] > 0.02);
    assert!(m.channels[&MASTER].peak[0] > 0.5 && m.loudness.0.is_some());
    let m = meters(0.7);
    assert!(m.channels[&track].peak[0] < 0.3 && m.channels[&reverb].peak[1] > 0.02);
}

#[test]
fn stems_add_up_to_the_whole() {
    let dir = std::env::temp_dir().join(format!("anima-stems-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clips = [(tone(200.0, 0.2, 2.0), 0, 50), (tone(500.0, 0.2, 2.0), 0, 50), (tone(900.0, 0.1, 2.0), 10, 30)];
    let mut p = film(&clips);
    let c = p.film_mut();
    let [speech, music] = ["Dialogue", "Music"].map(|n| c.add_group(n));
    c.add_group("Nothing");
    c.audio[0].sound.to = Some(speech);
    c.audio[1].sound.to = Some(music);
    let duck = Effect { listens: Some(speech), ..Effect::new(Kind::Compressor) };
    c.channel_mut(music).unwrap().effects.push(duck);
    c.master.volume = 0.8;
    c.master.effects.push(effect(Kind::Limiter, &[("gain", 12.0)]));
    let m = mix(&p);
    let names = m.stems();
    assert_eq!(names, [Some("Dialogue".into()), Some("Music".into()), None]);
    let path = |i: usize| dir.join(format!("{i}.wav"));
    let stems: Vec<Stem> = names.into_iter().enumerate().map(|(i, name)| Stem { name, path: path(i) }).collect();
    let mut told = 0.0;
    let mut step = |s: f64| {
        told = s;
        Ok(())
    };
    m.write_stems(&stems, 0.0, 2.0, Bits::TwentyFour, &mut step).unwrap();
    assert!(told > 1.99);
    // The mix without what the master does to it.
    p.film_mut().master.effects.clear();
    let whole = render(&mix(&p), 0.0, 2.0);
    let read: Vec<Clip> = stems.iter().map(|s| Clip::read(&s.path).unwrap()).collect();
    for i in (0..96_000).step_by(37) {
        let sum: f32 = read.iter().map(|c| c.audio().frames[i][0] as f32 / 32768.0).sum();
        assert!((sum - whole[i][0]).abs() < 1e-3, "{i}: {sum} {}", whole[i][0]);
    }
    // The music gives way to speech there as well.
    let music = read[1].audio().peak(1.0, 1.9).unwrap().1;
    assert!((0.03..0.08).contains(&music), "{music}");
    let stop = m.write(&path(9), 0.0, 2.0, Bits::Sixteen, &mut |_| Err(std::io::Error::other("stopped")));
    assert!(stop.is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A film with a scene in it that is a file of its own.
fn with_scene(name: &str, scene: &mut Project) -> (Project, Arc<Linked>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("anima-mixed-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Sounds have to be in files to be kept.
    let names: Vec<_> = scene.film().audio.iter().map(|t| t.strips[0].source.clone()).collect();
    for (i, s) in names.iter().enumerate() {
        let Source::Sound(c) = s else { continue };
        let path = dir.join(format!("{i}.wav"));
        let (gain, curves) = ([1.0; 2], Vec::new());
        let part = Part { clip: c.clone(), at: 0.0, begin: 0.0, speed: 1.0, from: 0.0, to: 9.0, gain, curves, node: 0 };
        let one = Mix { parts: vec![part], ..Mix::default() };
        one.write_wav(&path, 0.0, c.audio().seconds()).unwrap();
        let clip = Source::Sound(Arc::new(Clip::read(&path).unwrap()));
        Arc::make_mut(&mut scene.film_mut().audio[i].strips[0]).source = clip;
    }
    scene.media.clear();
    crate::file::save(scene, &dir.join("scene.anima")).unwrap();
    let l = Arc::new(Linked::open(&dir.join("scene.anima")).unwrap());
    let mut p = film(&[]);
    let len = scene.film().len();
    p.film_mut().video[0].strips = vec![Arc::new(Strip::new(Source::Linked(l.clone()), 0, len))];
    (p, l, dir)
}

#[test]
fn groups_of_a_scene_go_into_those_of_the_film() {
    let mut scene = film(&[(flat(0.1, 4.0), 0, 100), (flat(0.2, 4.0), 0, 100)]);
    let c = scene.film_mut();
    let speech = c.add_group("Dialogue");
    c.audio[0].sound.to = Some(speech);
    c.channel_mut(speech).unwrap().volume = 0.5;
    c.master.volume = 0.1;
    let (mut p, _, dir) = with_scene("groups", &mut scene);
    assert!(close(at(&p, 1.0), [0.25; 2]), "what its master does stays there");
    let c = p.film_mut();
    let (track, group) = (c.video[0].id, c.add_group("dialogue "));
    c.channel_mut(group).unwrap().pan = 1.0;
    assert!(close(at(&p, 1.0), [0.2, 0.25]), "{:?}", at(&p, 1.0));
    // The fader of the track turns down all of it.
    p.film_mut().channel_mut(track).unwrap().volume = 0.5;
    assert!(close(at(&p, 1.0), [0.1, 0.125]));
    p.film_mut().set_solo(group, true);
    assert!(close(at(&p, 1.0), [0.0, 0.025]));
    p.film_mut().set_solo(group, false);
    p.film_mut().set_solo(track, true);
    assert!(close(at(&p, 1.0), [0.1, 0.125]));
    p.film_mut().set_muted(track, true);
    assert!(mix(&p).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn effects_of_a_scene_come_along_and_a_cut_is_not_heard() {
    let mut scene = film(&[(tone(200.0, 0.4, 3.0), 0, 75), (tone(700.0, 0.2, 4.0), 0, 100)]);
    let c = scene.film_mut();
    let speech = c.add_group("Dialogue");
    c.audio[0].sound.to = Some(speech);
    let mut duck = Effect { listens: Some(speech), ..Effect::new(Kind::Compressor) };
    duck.set("attack", 300.0);
    c.audio[1].sound.effects = vec![duck, effect(Kind::Limiter, &[("ceiling", -6.0)])];
    c.master.effects.push(effect(Kind::Eq, &[("high_cut", 500.0)]));
    let alone = {
        let mut s = scene.clone();
        s.film_mut().master = Channel::default();
        render(&mix(&s), 0.0, 4.0)
    };
    let (mut p, l, dir) = with_scene("effects", &mut scene);
    let same = |p: &Project| {
        let sound = render(&mix(p), 0.0, 4.0);
        let off = sound.iter().zip(&alone).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
        assert!(off < 2e-3, "{off}");
    };
    same(&p);
    // Cut in two, and with a limiter at the end that has nothing to do.
    let c = p.film_mut();
    let part =
        |start: u32, len| Arc::new(Strip { from: start as f64, ..Strip::new(Source::Linked(l.clone()), start, len) });
    c.video[0].strips = vec![part(0, 20), part(20, 80)];
    c.add_group("Dialogue");
    c.master.effects.push(Effect::new(Kind::Limiter));
    same(&p);
    // A clip that fades does so with everything in it.
    let s = Arc::make_mut(&mut p.film_mut().video[0].strips[1]);
    s.fade = [0, 80];
    let sound = render(&mix(&p), 0.0, 4.0);
    let half = (2.4 * 48_000.0) as usize;
    let got = power(&sound[half - 2400..half + 2400]) - power(&alone[half - 2400..half + 2400]);
    assert!((got - db(0.5)).abs() < 0.2, "{got}");
    assert_eq!(mix(&p).stems(), [Some("Dialogue".into()), None]);
    // A clip that uses only the end of the scene, where one of the tracks has
    // nothing: what that would go through is not there, and sounds no different.
    let all = mix(&p).nodes.len();
    let c = p.film_mut();
    let end = Strip { from: 76.0, ..Strip::new(Source::Linked(l.clone()), 76, 24) };
    c.video[0].strips = vec![Arc::new(end)];
    c.master.effects.clear();
    let m = mix(&p);
    assert!(m.nodes.len() < all && m.parts.len() == 1, "{} {all}", m.nodes.len());
    // The compressor has long let go of it by then.
    let sound = render(&m, 3.7, 0.25);
    let want = &alone[(3.7 * 48_000.0) as usize..][..sound.len()];
    let (got, want) = (power(&sound[2400..]), power(&want[2400..]));
    assert!((got - want).abs() < 0.2, "{got} {want}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn how_loud_a_film_is() {
    let mut p = film(&[(tone(1000.0, from_db(-20.0) as f64, 4.0), 0, 100)]);
    let l = mix(&p).loudness(0.0, 4.0, &mut |_| Ok(())).unwrap();
    assert!((l.whole().unwrap() + 20.0).abs() < 0.1 && (l.peak() + 20.0).abs() < 0.1);
    p.film_mut().master.volume = from_db(6.0);
    let l = mix(&p).loudness(0.0, 4.0, &mut |_| Ok(())).unwrap();
    assert!((l.whole().unwrap() + 14.0).abs() < 0.1);
}

/// Two tracks, one of them in a group with a name that no file can have.
fn grouped() -> Project {
    let mut p = film(&[(flat(0.1, 2.0), 0, 50), (flat(0.2, 2.0), 0, 50)]);
    let c = p.film_mut();
    let group = c.add_group("Music/Mix?");
    c.audio[0].sound.to = Some(group);
    c.master.volume = 0.5;
    c.marks = Some((10, 34));
    p
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut all: Vec<String> =
        std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    all.sort();
    all
}

#[test]
fn groups_begin_where_the_film_does() {
    // Loud before the in point, and a limiter that knows what comes.
    let mut p = film(&[(flat(0.5, 1.0), 0, 24), (flat(0.1, 2.0), 24, 24)]);
    let c = p.film_mut();
    let group = c.add_group("One");
    c.audio.iter_mut().for_each(|t| t.sound.to = Some(group));
    c.groups[0].channel.effects.push(Effect::new(Kind::Limiter));
    c.marks = Some((24, 47));
    let dir = std::env::temp_dir().join(format!("anima-begin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let progress = crate::export::Progress::default();
    let of = crate::export::Range::Film;
    let (folder, _) = crate::export::export_groups(&p, of, &dir, "f", Bits::TwentyFour, &progress).unwrap();
    let [a, b] = ["f - Mix.wav", "f - One.wav"].map(|n| Clip::read(&folder.join(n)).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    let (a, b) = (&a.audio().frames[..], &b.audio().frames[..]);
    assert_eq!(a.len(), b.len());
    let far = a.iter().zip(b).map(|(a, b)| (a[0] as i32 - b[0] as i32).abs()).max().unwrap();
    assert!(far <= 1, "{far}");
}

#[test]
fn what_is_sent_arrives_together() {
    // A click that goes to the master and, with a limiter on the way, to two
    // groups. All three have to come at the same moment.
    let mut frames = vec![[0i16; 2]; 48_000];
    frames[24_000] = [6554; 2];
    let click = Arc::new(Clip::from_audio("click", Audio::new(48_000, frames)));
    let mut p = film(&[(click, 0, 24)]);
    let c = p.film_mut();
    let [slow, slower, quick] = ["A", "B", "C"].map(|n| c.add_group(n));
    for (id, n) in [(slow, 1), (slower, 2)] {
        c.channel_mut(id).unwrap().effects.extend((0..n).map(|_| Effect::new(Kind::Limiter)));
    }
    for to in [slow, slower, quick] {
        c.audio[0].sound.send(to, Some(1.0));
    }
    let out = render(&mix(&p), 0.0, 1.0);
    let heard: Vec<usize> = (0..out.len()).filter(|i| out[*i][0].abs() > 0.01).collect();
    assert_eq!(heard, [24_000]);
    assert!((out[24_000][0] - 0.8).abs() < 0.01, "{:?}", out[24_000]);
}

#[test]
fn a_fader_moves_while_nothing_is_heard() {
    let mut p = film(&[(flat(0.5, 1.0), 12, 24)]);
    p.film_mut().audio[0].sound.volume = 2.0;
    p.film_mut().add_group("One");
    let first = mix(&p);
    first.prepare();
    let mut engine = Engine::new(first);
    let mut out = vec![[0.0; 2]; 12_000];
    engine.render(0.0, 1.0 / 48_000.0, 48_000, None, &mut out);
    p.film_mut().audio[0].sound.volume = 0.1;
    engine.change(mix(&p));
    let mut out = vec![[0.0; 2]; 24_000];
    engine.render(0.25, 1.0 / 48_000.0, 48_000, None, &mut out);
    assert!((peak(&out) - 0.05).abs() < 0.005, "no pop: {}", peak(&out));
}

#[test]
fn music_also_gives_way_to_what_is_sent() {
    let mut p = film(&[(flat(0.5, 2.0), 0, 48), (flat(0.2, 2.0), 0, 48)]);
    let c = p.film_mut();
    let side = c.add_group("Side");
    c.audio[0].sound.send(side, Some(1.0));
    c.groups[0].channel.volume = 0.5;
    c.audio[1].sound.effects = vec![Effect { listens: Some(side), ..Effect::new(Kind::Compressor) }];
    // It takes a moment.
    let end = |p: &Project| render(&mix(p), 0.0, 1.5).last().unwrap()[0];
    let with = end(&p);
    p.film_mut().audio[1].sound.effects.clear();
    let without = end(&p);
    assert!(with < without - 0.05, "{with} {without}");
}

#[test]
fn music_that_begins_during_speech_is_down_at_once() {
    // Long after anything was heard on its track.
    let mut p = film(&[(flat(0.3, 8.0), 0, 200), (flat(0.2, 2.0), 150, 48)]);
    let c = p.film_mut();
    let speech = c.audio[0].id;
    c.audio[0].sound.to = Some(c.add_group("Speech"));
    c.audio[1].sound.effects = vec![Effect { listens: Some(speech), ..Effect::new(Kind::Compressor) }];
    let out = render(&mix(&p), 0.0, 7.5);
    let music = |time: f64| out[(time * 48_000.0) as usize][0] - 0.3;
    let (first, later) = (music(6.001), music(7.4));
    assert!(later < 0.15 && (first - later).abs() < 0.01, "{first} {later}");
}

#[test]
fn a_shot_is_heard_while_it_is_drawn() {
    // Its sound has a clip of its own on a track that is turned down.
    let mut p = film(&[]);
    let sound = flat(0.4, 1.0);
    p.shot_mut(0).sounds = vec![Sound::new(sound, 0)];
    let id = p.shots[0].id;
    let c = p.film_mut();
    c.video[0].strips = vec![Arc::new(Strip { silent: true, link: Some(7), ..Strip::new(Source::Shot(id), 0, 24) })];
    c.audio[0].strips = vec![Arc::new(Strip { link: Some(7), ..Strip::new(Source::Shot(id), 0, 24) })];
    c.audio[0].sound.volume = 0.5;
    let heard = |p: &Project| {
        let f = p.film();
        let m = Mix::shot(p, 0, f.first_of(id).map(|s| &**s));
        m.prepare();
        peak(&render(&m, 0.3, 0.1))
    };
    assert!((heard(&p) - 0.4).abs() < 0.01, "as always, as long as nothing is mixed: {}", heard(&p));
    let group = p.film_mut().add_group("Effects");
    p.film_mut().audio[0].sound.to = Some(group);
    assert!((heard(&p) - 0.2).abs() < 0.01, "{}", heard(&p));
    // One has to hear what one works on.
    p.film_mut().groups[0].channel.mute = true;
    assert!((heard(&p) - 0.4).abs() < 0.01, "{}", heard(&p));
}

#[test]
fn the_sound_can_be_exported_on_its_own() {
    use crate::export::{export_groups, export_sound, Progress, Range};
    let dir = std::env::temp_dir().join(format!("anima-only-sound-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = grouped();
    let progress = Progress::default();
    let is = |path: &Path, level: f32| {
        let c = Clip::read(path).unwrap();
        // From in to out: a second.
        assert_eq!(c.audio().frames.len(), 48_000, "{}", path.display());
        let (low, high) = c.audio().peak(0.01, 0.99).unwrap();
        assert!((low - level).abs() < 1e-3 && (high - level).abs() < 1e-3, "{low} {high} {level}");
    };
    let one = dir.join("one.wav");
    export_sound(&p, Range::Film, &one, Bits::Sixteen, &progress).unwrap();
    is(&one, 0.15);
    assert_eq!(names_in(&dir), ["one.wav"], "nothing else is left there");
    for n in ["film sound", "film sound 2"] {
        let (folder, notes) = export_groups(&p, Range::Film, &dir, "film", Bits::TwentyFour, &progress).unwrap();
        assert_eq!((folder.clone(), notes.len()), (dir.join(n), 0));
        let names = ["film - Everything else.wav", "film - Mix.wav", "film - Music-Mix-.wav"];
        assert_eq!(names_in(&folder), names);
        names.iter().zip([0.1, 0.15, 0.05]).for_each(|(n, level)| is(&folder.join(n), level));
    }
    let (done, total) = (&progress.done, &progress.total);
    done.store(0, std::sync::atomic::Ordering::Relaxed);
    export_groups(&p, Range::Film, &dir, "film", Bits::TwentyFour, &progress).unwrap();
    assert_eq!(done.load(std::sync::atomic::Ordering::Relaxed), total.load(std::sync::atomic::Ordering::Relaxed));
    // Whoever stops it finds nothing that is only half there.
    progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let before = names_in(&dir);
    assert!(export_groups(&p, Range::Film, &dir, "film", Bits::Sixteen, &progress).is_err());
    assert!(export_sound(&p, Range::Film, &dir.join("two.wav"), Bits::Sixteen, &progress).is_err());
    assert_eq!(names_in(&dir), before);
    let silent = film(&[]);
    assert!(export_sound(&silent, Range::Film, &one, Bits::Sixteen, &Progress::default()).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn other_programs_get_the_mix_beside_the_clips() {
    let dir = std::env::temp_dir().join(format!("anima-sent-mix-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = grouped();
    p.film_mut().video[0].strips.clear();
    let send = |p: &Project, name: &str| {
        let progress = crate::export::Progress::default();
        crate::film::xml::send(p, &p.film(), &dir, name, &progress).unwrap()
    };
    let sent = send(&p, "one");
    assert!(sent.notes.iter().any(|n| n.contains("folder Mix")));
    let folder = sent.file.parent().unwrap().join("Mix");
    assert_eq!(names_in(&folder).len(), 3);
    let whole = Clip::read(&folder.join("one - Mix.wav")).unwrap();
    assert_eq!(whole.audio().frames.len(), 96_000, "all of it, as the timeline");
    // Nothing is left of what was cancelled.
    let progress = crate::export::Progress::default();
    progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(crate::film::xml::send(&p, &p.film(), &dir, "three", &progress).unwrap_err(), "Export cancelled");
    assert_eq!(names_in(&dir), ["one"]);
    // Who has not used the mixer gets what they always got.
    let c = p.film_mut();
    (c.groups, c.master, c.audio[0].sound) = Default::default();
    let sent = send(&p, "two");
    assert!(!sent.file.parent().unwrap().join("Mix").exists() && sent.notes.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Somebody else's program measures the same.
#[test]
fn ffmpeg_agrees_about_the_loudness() {
    let Ok(ffmpeg) = crate::export::ffmpeg() else { return };
    let mut p = film(&[(tone(220.0, 0.5, 3.0), 0, 60), (tone(3300.0, 0.3, 4.0), 40, 60)]);
    let c = p.film_mut();
    c.audio[0].sound.effects.push(effect(Kind::Reverb, &[("mix", 40.0)]));
    c.audio[1].sound.pan = 0.4;
    c.master.effects.push(effect(Kind::Limiter, &[("gain", 9.0)]));
    let path = std::env::temp_dir().join(format!("anima-loud-{}.wav", std::process::id()));
    let m = mix(&p);
    m.write(&path, 0.0, 4.0, Bits::TwentyFour, &mut |_| Ok(())).unwrap();
    let mut cmd = crate::export::program(ffmpeg);
    cmd.args(["-hide_banner", "-nostats", "-i"]).arg(&path);
    let out = cmd.args(["-af", "ebur128=peak=true", "-f", "null", "-"]).output().unwrap();
    std::fs::remove_file(&path).unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    let end = &text[text.rfind("Summary:").expect("a summary")..];
    let read = |name: &str| -> f32 {
        let line = end.lines().find(|l| l.trim().starts_with(name)).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    };
    let l = m.loudness(0.0, 4.0, &mut |_| Ok(())).unwrap();
    let (whole, top) = (l.whole().unwrap(), l.peak());
    assert!((whole - read("I:")).abs() < 0.15, "{whole} {end}");
    assert!((top - read("Peak:")).abs() < 0.3 && read("Peak:") <= -0.8, "{top} {end}");
}

/// A wave file with these channels, each at a level of its own.
fn wave(levels: &[i16], mask: u32, n: usize) -> Vec<u8> {
    let (count, rate) = (levels.len() as u32, 48_000u32);
    let data: Vec<u8> = (0..n).flat_map(|_| levels.iter().flat_map(|v| v.to_le_bytes())).collect();
    let mut out = b"RIFF".to_vec();
    out.extend((60 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x28\0\0\0\xfe\xff");
    out.extend((count as u16).to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * count * 2).to_le_bytes());
    out.extend((count as u16 * 2).to_le_bytes());
    out.extend(b"\x10\0\x16\0\x10\0");
    out.extend(mask.to_le_bytes());
    out.extend(b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[test]
fn nothing_is_lost_of_a_file_with_many_channels() {
    let first = |levels: &[i16], mask: u32| {
        let clip = Clip::new("many.wav", wave(levels, mask, 4800));
        let v = clip.audio().frames[100];
        (v[0] as i32, v[1] as i32)
    };
    let near = |a: (i32, i32), b: (i32, i32)| assert!((a.0 - b.0).abs() < 4 && (a.1 - b.1).abs() < 4, "{a:?} {b:?}");
    assert_eq!(first(&[1000, -2000], 0x3), (1000, -2000));
    // Left, right, middle, low, and two from behind.
    let part = |v: f32| (v / (1.0 + 2.0 * std::f32::consts::FRAC_1_SQRT_2)) as i32;
    near(first(&[0, 0, 10_000, 0, 0, 0], 0x3f), (part(7071.0), part(7071.0)));
    near(first(&[10_000, 0, 0, 30_000, 0, 0], 0x3f), (part(10_000.0), 0));
    near(first(&[0, 0, 0, 0, 10_000, 0], 0x3f), (part(7071.0), 0));
    near(first(&[0, 0, 0, 0, 0, 10_000], 0x60f), (0, part(7071.0)));
    near(first(&[32_000; 6], 0x3f), (32_000, 32_000));
    // One microphone each, whatever it is called.
    for i in 0..4 {
        let mut levels = [0; 4];
        levels[i] = 10_000;
        assert!(first(&levels, 0xf) != (0, 0), "{i}");
    }
}

#[test]
fn a_file_is_read_once_for_all_that_use_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("music.wav");
    std::fs::write(&path, wave(&[1000, 1000], 3, 4800)).unwrap();
    let [a, b] = [Clip::at(&path), Clip::at(&path)];
    assert!(a.ready().is_none() && a.id != b.id);
    a.audio();
    b.audio();
    assert!(std::ptr::eq(a.audio(), b.audio()));
    // Another file is there now.
    std::fs::write(&path, wave(&[2000, 2000], 3, 9600)).unwrap();
    let c = Clip::at(&path);
    assert_eq!((c.audio().frames.len(), a.audio().frames.len()), (9600, 4800));
    // One that was not there may come.
    let path = dir.path().join("late.wav");
    let lost = Clip::at(&path);
    assert!(lost.audio().frames.is_empty() && lost.lost().is_some());
    std::fs::write(&path, wave(&[1, 1], 3, 480)).unwrap();
    assert!(Clip::read(&path).is_ok());
}

#[test]
fn a_clip_that_dissolves_does_not_fade_as_well() {
    let sound = flat(0.5, 4.0);
    let mut p = film(&[(sound.clone(), 0, 50)]);
    let t = &mut p.film_mut().audio[0];
    t.strips.push(Arc::new(Strip { dissolve: 12, ..Strip::new(Source::Sound(sound), 50, 50) }));
    let all = |p: &Project| render(&mix(p), 0.0, 4.0);
    let want = all(&p);
    for (i, side) in [(0, 1), (1, 0)] {
        let id = p.film().audio[0].strips[i].id;
        p.film_mut().strip_mut(id).unwrap().fade[side] = 10;
    }
    assert!(all(&p) == want);
    // One that is longer than its clip is as it will be after it was saved.
    let level = |fade: u32| {
        let mut p = film(&[(flat(0.5, 4.0), 0, 20)]);
        let id = p.film().audio[0].strips[0].id;
        p.film_mut().strip_mut(id).unwrap().fade = [0, fade];
        at(&p, 0.2)
    };
    assert_eq!(level(20), level(48));
}

#[test]
fn a_moment_sounds_like_it_does_in_the_film() {
    let mut p = film(&[(tone(300.0, 0.3, 4.0), 0, 40), (tone(500.0, 0.3, 4.0), 20, 60), (tone(90.0, 0.2, 4.0), 90, 9)]);
    let c = p.film_mut();
    c.audio[0].strips.push(Arc::new(Strip { dissolve: 10, ..Strip::new(Source::Sound(flat(0.2, 4.0)), 40, 40) }));
    let id = c.audio[1].strips[0].id;
    c.strip_mut(id).unwrap().fade = [10, 30];
    c.audio[1].sound.pan = 0.3;
    let whole = render(&mix(&p), 0.0, 4.0);
    for from in [0.0, 0.44, 1.5, 1.56, 2.9, 3.6] {
        let part = Mix::film_during(&p, &p.film(), from..from + 0.1);
        assert!(part.parts.len() <= 3 && part.parts.iter().flat_map(|p| &p.curves).all(|c| c.points.len() < 8));
        let i = (from * 48_000.0).round() as usize;
        let near = |(a, b): (&Frame, &Frame)| (0..2).all(|c| (a[c] - b[c]).abs() < 1e-5);
        assert!(render(&part, from, 0.1).iter().zip(&whole[i..]).all(near), "{from}");
    }
}

#[test]
fn what_runs_as_it_was_recorded_keeps_its_treble() {
    let m = mix(&film(&[(tone(15_000.0, 0.5, 2.0), 0, 50)]));
    m.prepare();
    // Whenever it begins between two samples, and at every rate of the film.
    for off in [0.0, 0.25, 0.5, 0.9] {
        for step in [1.0, -1.0] {
            let mut out = vec![[0.0; 2]; 4800];
            Engine::new(m.clone()).render(0.5 + off / 48_000.0, step / 48_000.0, 48_000, None, &mut out);
            assert!((power(&out) - db(0.5 / std::f32::consts::SQRT_2)).abs() < 0.05, "{off}: {}", power(&out));
        }
    }
}

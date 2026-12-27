//! The camera in the graph. A key of it holds the whole pose, so its curves
//! have their keys at the same frames, and those move in time together.

use super::act::{middle, moved, scaled};
use super::Spot;
use anima_core::camera::{Camera, Pose};
use anima_core::keyed::{self, Ease};
use anima_core::motion::{Channel, Curve, Key, Motion};

/// What there is of a camera. Its zoom takes the place of the scale.
pub const CHANNELS: [Channel; 4] = [Channel::X, Channel::Y, Channel::ScaleX, Channel::Turn];

pub fn label(c: Channel) -> &'static str {
    match c {
        Channel::ScaleX => "Zoom",
        Channel::Turn => "Turn",
        c => c.label(),
    }
}

pub fn value(p: &Pose, c: Channel) -> f32 {
    match c {
        Channel::X => p.x,
        Channel::Y => p.y,
        Channel::ScaleX => p.zoom,
        Channel::Turn => p.turn,
        c => c.still(),
    }
}

pub fn with(p: Pose, c: Channel, v: f32) -> Pose {
    match c {
        Channel::X => Pose { x: v, ..p },
        Channel::Y => Pose { y: v, ..p },
        Channel::ScaleX => Pose { zoom: v, ..p },
        Channel::Turn => Pose { turn: v, ..p },
        _ => p,
    }
}

/// The keys of a camera as curves.
pub fn motion_of(camera: &Camera) -> Motion {
    let mut m = Motion::default();
    for c in CHANNELS {
        let keys = camera.keys();
        let far = |a: usize, b: usize| Some(((keys.get(b)?.frame - keys.get(a)?.frame) as f32 / 3.0, 0.0));
        let level = keys.iter().enumerate().map(|(i, k)| Key {
            ease: k.ease,
            // A smooth camera comes to rest at every key.
            left: i.checked_sub(1).and_then(|p| far(i, p)),
            right: far(i, i + 1),
            ..Key::new(k.frame, value(&k.value, c))
        });
        *m.curve_mut(c) = Curve::with_keys(value(&camera.value, c), level);
    }
    m
}

/// The camera with these curves. Where only some of them have a key, the
/// others keep what was there `before`.
pub fn camera_of(m: &Motion, before: &Camera) -> Camera {
    let still = CHANNELS.into_iter().fold(before.value, |p, c| with(p, c, m.curve(c).value));
    let keys = m.key_frames(&CHANNELS).into_iter().map(|frame| {
        let here = CHANNELS.into_iter().filter_map(|c| Some((c, m.curve(c).key_at(frame)?)));
        let value = here.clone().fold(before.at(frame), |p, (c, k)| with(p, c, k.value)).sane();
        let ease = here.map(|k| k.1.ease).next().unwrap_or(Ease::Smooth);
        keyed::Key { frame, value, ease }
    });
    Camera::with_keys(still.sane(), keys.collect())
}

/// The same keys on all of the curves.
pub fn whole(list: &[Spot]) -> Vec<Spot> {
    let mut frames: Vec<i32> = list.iter().map(|s| s.1).collect();
    frames.sort_unstable();
    frames.dedup();
    CHANNELS.into_iter().flat_map(|c| frames.iter().map(move |f| (c, *f))).collect()
}

/// Like for a layer, but all curves go along in time, and only those that
/// were chosen in value.
pub fn moved_together(
    before: &Motion,
    list: &[Spot],
    by: i32,
    more: impl Fn(Channel) -> f32,
    copy: bool,
) -> (Motion, Vec<Spot>) {
    let (m, _) = moved(before, &whole(list), by, |_| 0.0, copy);
    let there: Vec<Spot> = list.iter().map(|s| (s.0, s.1 + by)).collect();
    moved(&m, &there, 0, more, false)
}

pub fn scaled_together(before: &Motion, list: &[Spot], by: (f32, f32)) -> (Motion, Vec<Spot>) {
    let (m, _) = scaled(before, &whole(list), (by.0, 1.0));
    let time = middle(list.iter().map(|s| s.1 as f32));
    let to = |f: i32| (time + (f as f32 - time) * by.0).round() as i32;
    let mut there: Vec<Spot> = list.iter().map(|s| (s.0, to(s.1))).collect();
    // Some may have come to lie on others.
    there.sort_unstable_by_key(|s| (s.0 as usize, s.1));
    there.dedup();
    scaled(&m, &there, (1.0, by.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Camera {
        let mut c = Camera::default();
        c.add_key(0, Pose { x: 10.0, ..Pose::default() });
        c.add_key(12, Pose { x: 100.0, y: 1627.0, zoom: 2.0, turn: 30.0 });
        c.add_key(24, Pose { x: 40.0, turn: -5.0, ..Pose::default() });
        c.set_ease(12, Ease::Bounce);
        c
    }

    #[test]
    fn a_camera_stays_the_same_as_curves() {
        for c in [camera(), Camera::default(), Camera::new(Pose { y: 7.0, zoom: 3.0, ..Pose::default() })] {
            assert_eq!(camera_of(&motion_of(&c), &Camera::default()), c);
        }
        let m = motion_of(&camera());
        assert_eq!(m.key_frames(&[Channel::Y]), [0, 12, 24]);
        assert!(!m.curve(Channel::Opacity).is_keyed() && !m.curve(Channel::ScaleY).is_keyed());
        // Turning does not depend on the zoom, and goes the way it is drawn.
        for e in Ease::ALL {
            let mut c = camera();
            [0, 12].iter().for_each(|f| c.set_ease(*f, e));
            let m = motion_of(&c);
            for f in 0..=24 {
                assert!((m.curve(Channel::Turn).at(f as f32) - c.at(f).turn).abs() < 0.01, "{e:?} at {f}");
            }
        }
    }

    #[test]
    fn keys_move_in_time_as_a_whole_and_in_value_alone() {
        let before = motion_of(&camera());
        let (m, now) = moved_together(&before, &[(Channel::X, 12)], 3, |_| 5.0, false);
        let c = camera_of(&m, &camera());
        assert_eq!(now, [(Channel::X, 15)]);
        assert_eq!(c.keys().iter().map(|k| k.frame).collect::<Vec<_>>(), [0, 15, 24]);
        let k = c.key_at(15).unwrap();
        assert_eq!((k.value, k.ease), (Pose { x: 105.0, y: 1627.0, zoom: 2.0, turn: 30.0 }, Ease::Bounce));

        let (m, _) = moved_together(&before, &[(Channel::Y, 12)], 30, |_| 1.0, true);
        let c = camera_of(&m, &camera());
        assert_eq!((c.keys().len(), c.at(12).y, c.at(42).y, c.at(42).x), (4, 1627.0, 1628.0, 100.0));

        // One key of each: only what was chosen changes its value.
        let two = [(Channel::X, 0), (Channel::Turn, 24)];
        let (m, _) = moved_together(&before, &two, 0, |_| 1.0, false);
        let c = camera_of(&m, &camera());
        assert_eq!((c.at(0).x, c.at(0).turn, c.at(24).x, c.at(24).turn), (11.0, 0.0, 40.0, -4.0));
    }

    #[test]
    fn keys_are_scaled_together() {
        let list = [(Channel::X, 0), (Channel::X, 24)];
        let (m, now) = scaled_together(&motion_of(&camera()), &list, (0.5, 2.0));
        let c = camera_of(&m, &camera());
        assert_eq!(now, [(Channel::X, 6), (Channel::X, 18)]);
        assert_eq!(c.keys().iter().map(|k| k.frame).collect::<Vec<_>>(), [6, 12, 18]);
        assert_eq!((c.at(6).x, c.at(18).x, c.at(18).turn), (-5.0, 55.0, -5.0));
    }

    #[test]
    fn a_single_value_leaves_the_others_as_they_were() {
        let mut m = motion_of(&camera());
        m.curve_mut(Channel::X).insert(Key::new(6, -3.0));
        m.curve_mut(Channel::ScaleX).insert(Key::new(24, -1.0));
        let c = camera_of(&m, &camera());
        assert_eq!(c.at(6), Pose { x: -3.0, ..camera().at(6) });
        assert_eq!(c.at(24).zoom, *Pose::ZOOM.start(), "a camera cannot mirror");
    }
}

//! Moves that somebody acted out by hand, as curves with few keys: smooth
//! enough to look good, and simple enough to change afterwards.

use crate::keyed::Ease;
use crate::motion::{Grip, Key};

/// Recorded values of one kind, one for every frame.
pub struct Track {
    pub values: Vec<f32>,
    /// The curve may be this far off, at most.
    pub tolerance: f32,
}

/// Brings values from any moments to one for every frame of `from..=to`.
/// `list` is in order of time and not empty.
pub fn per_frame(list: &[(f32, f32)], from: i32, to: i32) -> Vec<f32> {
    let at = |f: f32| {
        let i = list.partition_point(|(t, _)| *t <= f);
        match (i.checked_sub(1).map(|i| list[i]), list.get(i)) {
            (Some(a), Some(b)) => a.1 + (b.1 - a.1) * ((f - a.0) / (b.0 - a.0).max(1e-6)),
            (Some(a), None) => a.1,
            (None, b) => b.map_or(0.0, |b| b.1),
        }
    };
    (from..=to).map(|f| at(f as f32)).collect()
}

/// Takes the trembling out. `frames` is how far it looks around. The ends stay
/// where they are.
pub fn steady(values: &[f32], frames: f32) -> Vec<f32> {
    if frames < 0.05 || values.len() < 3 {
        return values.to_vec();
    }
    let reach = (frames * 3.0).ceil() as usize;
    let one = |i: usize| {
        // As far to one side as to the other, so that the ends stay.
        let r = reach.min(i).min(values.len() - 1 - i);
        let (mut sum, mut all) = (0.0, 0.0);
        for (j, v) in values.iter().enumerate().take(i + r + 1).skip(i - r) {
            let d = (j as f32 - i as f32) / frames;
            let w = (-0.5 * d * d).exp();
            (sum, all) = (sum + v * w, all + w);
        }
        sum / all
    };
    (0..values.len()).map(one).collect()
}

/// Curves through recorded values that begin at the frame `from`. All of them
/// have their keys at the same frames.
pub fn fit(tracks: &[Track], from: i32) -> Vec<Vec<Key>> {
    let n = tracks.iter().map(|t| t.values.len()).min().unwrap_or(0);
    if n < 2 {
        let one = |t: &Track| t.values.first().map(|v| Key::new(from, *v)).into_iter().collect();
        return tracks.iter().map(one).collect();
    }
    let mut at = vec![0, n - 1];
    loop {
        let curves: Vec<Vec<[f64; 2]>> = tracks.iter().map(|t| solve(&t.values[..n], &at)).collect();
        // The frame that is furthest from where it should be.
        let mut worst = (1.0, None);
        for (t, c) in tracks.iter().zip(&curves) {
            for (s, w) in at.windows(2).enumerate() {
                for i in w[0] + 1..w[1] {
                    let off = (value(&at, c, s, i) as f32 - t.values[i]).abs() / t.tolerance.max(1e-6);
                    if off > worst.0 {
                        worst = (off, Some((s, i)));
                    }
                }
            }
        }
        let Some((s, i)) = worst.1 else {
            return tracks.iter().zip(curves).map(|(_, c)| keys(&at, &c, from)).collect();
        };
        // Not right beside another key: that would be a kink.
        let (a, b) = (at[s], at[s + 1]);
        let rim = ((b - a) / 4).max(1);
        at.insert(s + 1, i.clamp(a + rim, (b - rim).max(a + rim)));
    }
}

/// How much the four numbers of a piece count at a place in it: value and slope
/// at its start, and at its end.
fn weights(t: f64, len: f64) -> [f64; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [2.0 * t3 - 3.0 * t2 + 1.0, (t3 - 2.0 * t2 + t) * len, 3.0 * t2 - 2.0 * t3, (t3 - t2) * len]
}

fn value(at: &[usize], c: &[[f64; 2]], piece: usize, i: usize) -> f64 {
    let (a, b) = (at[piece], at[piece + 1]);
    let w = weights((i - a) as f64 / (b - a) as f64, (b - a) as f64);
    c[piece][0] * w[0] + c[piece][1] * w[1] + c[piece + 1][0] * w[2] + c[piece + 1][1] * w[3]
}

/// Value and slope at each key, so that the curve is as near to all values as
/// it can be.
fn solve(values: &[f32], at: &[usize]) -> Vec<[f64; 2]> {
    const BAND: usize = 4;
    let n = at.len() * 2;
    // Only neighbours have to do with each other.
    let mut m = vec![[0.0f64; BAND]; n];
    let mut r = vec![0.0f64; n];
    let mut add = |first: usize, w: &[f64], v: f64, count: f64| {
        for (i, wi) in w.iter().enumerate() {
            r[first + i] += wi * v * count;
            for (j, wj) in w.iter().enumerate().skip(i) {
                m[first + i][j - i] += wi * wj * count;
            }
        }
    };
    for (s, w) in at.windows(2).enumerate() {
        let len = (w[1] - w[0]) as f64;
        let last = s + 2 == at.len();
        for i in w[0]..w[1] + last as usize {
            // It begins and ends exactly there.
            let count = if i == 0 || i + 1 == values.len() { 1000.0 } else { 1.0 };
            add(2 * s, &weights((i - w[0]) as f64 / len, len), values[i] as f64, count);
        }
        // Very short pieces say nothing about their slope. It is that of a line.
        let k = 1e-3 * len * len;
        add(2 * s, &[1.0 / len, 1.0, -1.0 / len, 0.0], 0.0, k);
        add(2 * s, &[1.0 / len, 0.0, -1.0 / len, 1.0], 0.0, k);
    }
    // Cholesky, for a matrix with a narrow band.
    for i in 0..n {
        let d = m[i][0].max(1e-12).sqrt();
        m[i].iter_mut().for_each(|v| *v /= d);
        m[i][0] = d;
        for j in 1..BAND.min(n - i) {
            let f = m[i][j];
            for k in j..BAND {
                m[i + j][k - j] -= f * m[i][k];
            }
        }
    }
    for i in 0..n {
        for j in 1..BAND.min(i + 1) {
            r[i] -= m[i - j][j] * r[i - j];
        }
        r[i] /= m[i][0];
    }
    for i in (0..n).rev() {
        for j in 1..BAND.min(n - i) {
            r[i] -= m[i][j] * r[i + j];
        }
        r[i] /= m[i][0];
    }
    r.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
}

fn keys(at: &[usize], c: &[[f64; 2]], from: i32) -> Vec<Key> {
    let handle = |a: usize, b: usize, slope: f64| {
        let len = (b as f32 - a as f32) / 3.0;
        Some((len, slope as f32 * len))
    };
    let key = |i: usize| {
        let slope = c[i][1];
        Key {
            ease: Ease::Smooth,
            left: i.checked_sub(1).and_then(|b| handle(at[i], at[b], slope)),
            right: at.get(i + 1).and_then(|b| handle(at[i], *b, slope)),
            grip: Grip::Joined,
            ..Key::new(from + at[i] as i32, c[i][0] as f32)
        }
    };
    (0..at.len()).map(key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::Curve;

    fn track(tolerance: f32, n: usize, f: impl Fn(f32) -> f32) -> Track {
        Track { values: (0..n).map(|i| f(i as f32)).collect(), tolerance }
    }

    #[test]
    fn a_swing_takes_a_handful_of_keys() {
        let x = track(4.0, 73, |f| 400.0 * (f / 24.0 * std::f32::consts::PI).sin());
        let y = track(4.0, 73, |f| 3.0 * f);
        let k = fit(&[Track { values: x.values.clone(), ..x }, y], 10);
        assert!((4..10).contains(&k[0].len()), "{}", k[0].len());
        assert_eq!(k[0].iter().map(|k| k.frame).collect::<Vec<_>>(), k[1].iter().map(|k| k.frame).collect::<Vec<_>>());
        let c = Curve::with_keys(0.0, k[0].clone());
        for f in 0..73 {
            let want = 400.0 * (f as f32 / 24.0 * std::f32::consts::PI).sin();
            assert!((c.at(10.0 + f as f32) - want).abs() < 4.5, "{f}: {} {want}", c.at(10.0 + f as f32));
        }
        assert_eq!((k[0][0].frame, k[0][k[0].len() - 1].frame), (10, 82));
    }

    #[test]
    fn straight_ways_need_two_keys() {
        let k = fit(&[track(1.0, 25, |f| 5.0 * f)], 0);
        assert_eq!(k[0].len(), 2);
        let c = Curve::with_keys(0.0, k[0].clone());
        assert!((c.at(12.0) - 60.0).abs() < 0.1);
        let still = fit(&[track(1.0, 25, |_| 7.0)], 0);
        assert!(still[0].iter().all(|k| (k.value - 7.0).abs() < 0.01));
    }

    #[test]
    fn it_begins_where_it_began() {
        let k = fit(&[track(30.0, 40, |f| if f < 1.0 { 0.0 } else { 100.0 + f })], 0);
        assert!(k[0][0].value.abs() < 5.0, "{}", k[0][0].value);
    }

    #[test]
    fn any_record_gives_curves() {
        for n in 0..6 {
            let k = fit(&[track(0.01, n, |f| (f * 7.3).sin() * 100.0)], 3);
            assert_eq!(k[0].is_empty(), n == 0);
            assert!(k[0].iter().all(|k| k.value.is_finite()));
            assert!(k[0].windows(2).all(|w| w[0].frame < w[1].frame));
        }
        let wild = fit(&[track(0.5, 300, |f| (f * 1.7).sin() * 100.0)], 0);
        assert!(wild[0].len() <= 300 && wild[0].windows(2).all(|w| w[0].frame < w[1].frame));
    }

    #[test]
    fn steady_hands_keep_their_ends() {
        let shaky: Vec<f32> = (0..50).map(|i| i as f32 * 4.0 + if i % 2 == 0 { 3.0 } else { -3.0 }).collect();
        let s = steady(&shaky, 2.0);
        assert_eq!((s[0], s[49]), (shaky[0], shaky[49]));
        assert!((5..45).all(|i| (s[i] - i as f32 * 4.0).abs() < 0.3));
        assert_eq!(steady(&shaky, 0.0), shaky);
    }

    #[test]
    fn moments_become_frames() {
        let v = per_frame(&[(0.5, 10.0), (2.5, 30.0)], 0, 4);
        assert_eq!(v, [10.0, 15.0, 25.0, 30.0, 30.0]);
    }
}

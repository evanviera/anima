//! How loud something sounds to people, as broadcasters and streaming services
//! measure it: ITU-R BS.1770 and EBU R 128, in LUFS.

use super::dsp::{db, Between, Filter, Frame, Shape};
use std::cell::Cell;
use std::collections::VecDeque;

/// Loudness is measured in steps of a tenth of a second.
const STEPS: f32 = 10.0;
/// Quieter than this does not count at all.
const SILENCE: f64 = -70.0;

pub struct Loudness {
    rate: u32,
    shapes: [Shape; 2],
    filters: [Filter; 2],
    between: Between,
    peak: f32,
    /// The power of the step so far, and how many samples it has.
    sum: f64,
    count: usize,
    /// Of the last three seconds.
    steps: VecDeque<f64>,
    /// Of every stretch of 0.4 seconds, as many as begin with a step.
    blocks: Vec<f32>,
    /// How loud all of it was with so many of them. It is asked for many times a
    /// second.
    told: Cell<(usize, Option<f32>)>,
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.max(1e-12).log10()
}

impl Loudness {
    pub fn new(rate: u32) -> Loudness {
        let r = rate as f64;
        // What the head does to a sound, and that nobody hears very low ones.
        let high = {
            let (k, q) = ((std::f64::consts::PI * 1681.974450955533 / r).tan(), 0.7071752369554196);
            let v = 10f64.powf(3.999843853973347 / 20.0);
            let half = v.powf(0.4996667741545416);
            let b = [v + half * k / q + k * k, 2.0 * (k * k - v), v - half * k / q + k * k];
            Shape::new(b, [1.0 + k / q + k * k, 2.0 * (k * k - 1.0), 1.0 - k / q + k * k])
        };
        let low = {
            let (k, q) = ((std::f64::consts::PI * 38.13547087602444 / r).tan(), 0.5003270373238773);
            let a = [1.0 + k / q + k * k, 2.0 * (k * k - 1.0), 1.0 - k / q + k * k];
            // Its top is one, whatever the rest is divided by.
            Shape::new([a[0], -2.0 * a[0], a[0]], a)
        };
        Loudness {
            rate,
            shapes: [high, low],
            filters: Default::default(),
            between: Between::new(),
            peak: 0.0,
            sum: 0.0,
            count: 0,
            steps: VecDeque::with_capacity(31),
            blocks: Vec::new(),
            told: Cell::new((0, None)),
        }
    }

    pub fn add(&mut self, sound: &[Frame]) {
        let whole = (self.rate as f32 / STEPS).round() as usize;
        for f in sound {
            self.peak = self.peak.max(self.between.run(*f));
            let x = f.map(f64::from);
            let y = self.filters[0].run(&self.shapes[0], x);
            let y = self.filters[1].run(&self.shapes[1], y);
            self.sum += y[0] * y[0] + y[1] * y[1];
            self.count += 1;
            if self.count == whole {
                self.steps.push_back(self.sum / whole as f64);
                (self.sum, self.count) = (0.0, 0);
                if self.steps.len() > 30 {
                    self.steps.pop_front();
                }
                if let Some(p) = self.last(4) {
                    self.blocks.push(p as f32);
                }
            }
        }
    }

    /// The power of the last steps, if there are so many.
    fn last(&self, n: usize) -> Option<f64> {
        let from = self.steps.len().checked_sub(n)?;
        Some(self.steps.range(from..).sum::<f64>() / n as f64)
    }

    /// Of the last three seconds, or of what there is of them.
    pub fn now(&self) -> Option<f32> {
        let n = self.steps.len().min(30);
        let v = lufs(self.last(n).filter(|_| n >= 4)?);
        (v > SILENCE).then_some(v as f32)
    }

    /// Of all of it. Pauses do not count.
    pub fn whole(&self) -> Option<f32> {
        if self.told.get().0 != self.blocks.len() {
            self.told.set((self.blocks.len(), self.measured()));
        }
        self.told.get().1
    }

    fn measured(&self) -> Option<f32> {
        let mean = |above: f64| {
            // Logarithms take longer, and it may be about hours.
            let least = 10f64.powf((above + 0.691) / 10.0);
            let all = self.blocks.iter().map(|p| *p as f64).filter(|p| *p > least);
            let (sum, n) = all.fold((0.0, 0), |(s, n), p| (s + p, n + 1));
            (n > 0).then_some(sum / n as f64)
        };
        let first = lufs(mean(SILENCE)?);
        Some(lufs(mean((first - 10.0).max(SILENCE))?) as f32)
    }

    /// The highest peak in dB, also of those between the samples.
    pub fn peak(&self) -> f32 {
        db(self.peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, level: f32, seconds: f64, rate: u32) -> impl Iterator<Item = Frame> {
        let v = move |i: usize| (i as f64 / rate as f64 * hz * std::f64::consts::TAU).sin() as f32 * level;
        (0..(seconds * rate as f64) as usize).map(move |i| [v(i); 2])
    }

    #[test]
    fn loudness_is_what_the_standards_say() {
        // From EBU Tech 3341: a tone of 1 kHz on both sides is as loud as its
        // peak.
        for rate in [44_100, 48_000, 96_000] {
            for level in [-23.0, -33.0] {
                let mut l = Loudness::new(rate);
                l.add(&tone(1000.0, 10f32.powf(level / 20.0), 5.0, rate).collect::<Vec<_>>());
                assert!((l.whole().unwrap() - level).abs() < 0.1, "{rate}: {:?}", l.whole());
                assert!((l.now().unwrap() - level).abs() < 0.1);
                assert!((l.peak() - level).abs() < 0.1);
            }
        }
        // Its third test: what is much quieter than the rest does not count.
        let mut l = Loudness::new(48_000);
        for (level, seconds) in [(-36.0, 10.0), (-23.0, 60.0), (-36.0, 10.0)] {
            l.add(&tone(1000.0, 10f32.powf(level / 20.0), seconds, 48_000).collect::<Vec<_>>());
        }
        assert!((l.whole().unwrap() + 23.0).abs() < 0.1, "{:?}", l.whole());
        l.add(&tone(1000.0, 0.7, 60.0, 48_000).collect::<Vec<_>>());
        assert!(l.whole().unwrap() > -10.0, "it goes on: {:?}", l.whole());
        let mut l = Loudness::new(48_000);
        l.add(&vec![[0.0; 2]; 96_000]);
        assert_eq!((l.whole(), l.now()), (None, None));
    }

    #[test]
    fn peaks_between_samples_count() {
        // Every sample is at 0.707 of the real height.
        let mut l = Loudness::new(48_000);
        let v = |i: usize| [(i as f32 * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4).sin(); 2];
        l.add(&(0..4800).map(v).collect::<Vec<_>>());
        assert!(l.peak().abs() < 0.2, "{}", l.peak());
    }
}

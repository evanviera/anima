//! Areas of a picture as single bits, so that 64 pixels are done at a time.

use rayon::prelude::*;

#[derive(Clone)]
pub struct Bits {
    pub w: usize,
    pub h: usize,
    /// Words in a row.
    row: usize,
    words: Vec<u64>,
}

/// Connected pixels in each row, from left to right.
pub struct Runs {
    /// Where each row begins in `all`.
    rows: Vec<usize>,
    pub all: Vec<(u32, u32)>,
}

impl Bits {
    pub fn new(w: usize, h: usize) -> Bits {
        let row = w.div_ceil(64);
        Bits { w, h, row, words: vec![0; row * h] }
    }

    /// A row at a time, by all cores together.
    pub fn from_rows(w: usize, h: usize, f: impl Fn(usize, &mut [u64]) + Sync) -> Bits {
        let mut out = Bits::new(w, h);
        out.words.par_chunks_mut(out.row.max(1)).enumerate().with_min_len(16).for_each(|(y, row)| f(y, row));
        out
    }

    pub fn row(&self, y: usize) -> &[u64] {
        &self.words[y * self.row..(y + 1) * self.row]
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.words[y * self.row + x / 64] >> (x % 64) & 1 != 0
    }

    /// Bits of the last word that are part of the picture.
    fn last(&self) -> u64 {
        u64::MAX >> ((64 - self.w % 64) % 64)
    }

    /// Changes a part of the pixels. `f` gets how many come before each.
    pub fn put(&mut self, x0: usize, y0: usize, w: usize, h: usize, f: impl Fn(usize) -> bool + Sync) {
        if w == 0 {
            return;
        }
        let row = self.row;
        let rows = self.words[y0 * row..(y0 + h) * row].par_chunks_mut(row).enumerate().with_min_len(16);
        rows.for_each(|(y, words)| {
            for (i, x) in (x0..x0 + w).enumerate() {
                let bit = 1 << (x % 64);
                let word = &mut words[x / 64];
                *word = if f(y * w + i) { *word | bit } else { *word & !bit };
            }
        });
    }

    pub fn not(&self) -> Bits {
        let last = self.last();
        Bits::from_rows(self.w, self.h, |y, out| {
            out.iter_mut().zip(self.row(y)).for_each(|(o, i)| *o = !i);
            if let Some(o) = out.last_mut() {
                *o &= last;
            }
        })
    }

    /// Grown by `r` pixels to all sides, as a square.
    pub fn dilate(&self, r: usize) -> Bits {
        let last = self.last();
        let wide = Bits::from_rows(self.w, self.h, |y, out| {
            out.copy_from_slice(self.row(y));
            if out.iter().all(|v| *v == 0) {
                return;
            }
            let mut right = out.to_vec();
            smear(out, r, false);
            smear(&mut right, r, true);
            out.iter_mut().zip(&right).for_each(|(o, i)| *o |= i);
            if let Some(o) = out.last_mut() {
                *o &= last;
            }
        });
        Bits::from_rows(self.w, self.h, |y, out| {
            for k in y.saturating_sub(r)..(y + r + 1).min(self.h) {
                out.iter_mut().zip(wide.row(k)).for_each(|(o, i)| *o |= i);
            }
        })
    }

    /// Grown by one pixel to the four sides, where it is allowed.
    pub fn grow(&self, allowed: Option<&Bits>) -> Bits {
        let last = self.last();
        Bits::from_rows(self.w, self.h, |y, out| {
            let me = self.row(y);
            let n = me.len();
            for i in 0..n {
                let mut v = me[i] << 1 | me[i] >> 1;
                v |= if i > 0 { me[i - 1] >> 63 } else { 0 } | if i + 1 < n { me[i + 1] << 63 } else { 0 };
                v |= if y > 0 { self.row(y - 1)[i] } else { 0 };
                v |= if y + 1 < self.h { self.row(y + 1)[i] } else { 0 };
                out[i] = me[i] | v & allowed.map_or(u64::MAX, |a| a.row(y)[i]);
            }
            if let Some(o) = out.last_mut() {
                *o &= last;
            }
        })
    }

    pub fn runs(&self) -> Runs {
        let rows: Vec<Vec<(u32, u32)>> = (0..self.h)
            .into_par_iter()
            .with_min_len(16)
            .map(|y| {
                let mut out: Vec<(u32, u32)> = Vec::new();
                for (i, word) in self.row(y).iter().enumerate() {
                    let (mut v, at) = (*word, i as u32 * 64);
                    while v != 0 {
                        let a = v.trailing_zeros();
                        let n = (v >> a).trailing_ones();
                        match out.last_mut() {
                            Some(l) if l.1 == at + a => l.1 += n,
                            _ => out.push((at + a, at + a + n)),
                        }
                        if a + n == 64 {
                            break;
                        }
                        v &= u64::MAX << (a + n);
                    }
                }
                out
            })
            .collect();
        let mut at = 0;
        let starts = std::iter::once(0).chain(rows.iter().map(|r| {
            at += r.len();
            at
        }));
        Runs { rows: starts.collect(), all: rows.concat() }
    }

    /// All that is connected with a pixel, to the four sides.
    pub fn connected(&self, x: usize, y: usize) -> Bits {
        let mut out = Bits::new(self.w, self.h);
        if !self.get(x, y) {
            return out;
        }
        let runs = self.runs();
        let mut done = vec![false; runs.all.len()];
        let first = runs.touching(y, (x as u32, x as u32 + 1)).start;
        done[first] = true;
        let mut todo = vec![(y, first)];
        while let Some((y, i)) = todo.pop() {
            let run = runs.all[i];
            out.set(y, run);
            for y in [y.wrapping_sub(1), y + 1] {
                if y >= self.h {
                    continue;
                }
                for k in runs.touching(y, run) {
                    if !std::mem::replace(&mut done[k], true) {
                        todo.push((y, k));
                    }
                }
            }
        }
        out
    }

    fn set(&mut self, y: usize, (a, b): (u32, u32)) {
        let row = &mut self.words[y * self.row..(y + 1) * self.row];
        let (first, last) = (a as usize / 64, (b as usize - 1) / 64);
        for (i, word) in row[first..=last].iter_mut().enumerate() {
            let from = if i == 0 { u64::MAX << (a % 64) } else { u64::MAX };
            let to = if first + i == last { u64::MAX >> (63 - (b - 1) % 64) } else { u64::MAX };
            *word |= from & to;
        }
    }

    /// The part with anything in it: x0, y0, x1, y1.
    pub fn bounds(&self) -> Option<[usize; 4]> {
        let full = |y: &usize| self.row(*y).iter().any(|v| *v != 0);
        let (y0, y1) = ((0..self.h).find(full)?, (0..self.h).rfind(full)? + 1);
        let mut all = vec![0u64; self.row];
        (y0..y1).for_each(|y| all.iter_mut().zip(self.row(y)).for_each(|(a, v)| *a |= v));
        let (a, b) = (all.iter().position(|v| *v != 0)?, all.iter().rposition(|v| *v != 0)?);
        let x0 = a * 64 + all[a].trailing_zeros() as usize;
        Some([x0, y0, b * 64 + 64 - all[b].leading_zeros() as usize, y1])
    }
}

impl Runs {
    pub fn row(&self, y: usize) -> std::ops::Range<usize> {
        self.rows[y]..self.rows[y + 1]
    }

    /// The runs of a row that share a column with this one.
    pub fn touching(&self, y: usize, (a, b): (u32, u32)) -> std::ops::Range<usize> {
        let row = self.row(y);
        let all = &self.all[row.clone()];
        let from = all.partition_point(|r| r.1 <= a);
        let n = all[from..].iter().take_while(|r| r.0 < b).count();
        row.start + from..row.start + from + n
    }
}

/// Every pixel spreads over the next `r` ones, to higher or lower columns.
fn smear(row: &mut [u64], r: usize, up: bool) {
    let n = row.len();
    let mut have = 0;
    while have < r {
        // Twice as many each time.
        let by = (have + 1).min(r - have);
        let (words, bits) = (by / 64, by % 64);
        let shifted = |row: &[u64], i: usize| {
            let at = |k: Option<usize>| k.and_then(|k| row.get(k)).copied().unwrap_or(0);
            match (up, bits) {
                (true, 0) => at(i.checked_sub(words)),
                (true, _) => at(i.checked_sub(words)) << bits | at(i.checked_sub(words + 1)) >> (64 - bits),
                (false, 0) => at(Some(i + words)),
                (false, _) => at(Some(i + words)) >> bits | at(Some(i + words + 1)) << (64 - bits),
            }
        };
        // In the order in which nothing is read that was already changed.
        match up {
            true => (0..n).rev().for_each(|i| row[i] |= shifted(row, i)),
            false => (0..n).for_each(|i| row[i] |= shifted(row, i)),
        }
        have += by;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(w: usize, h: usize, seed: u64, part: u64) -> (Bits, Vec<bool>) {
        let mut rng = crate::brush::Rng::new(seed);
        let v: Vec<bool> = (0..w * h).map(|_| rng.unit() * 100.0 < part as f32).collect();
        let mut b = Bits::new(w, h);
        b.put(0, 0, w, h, |i| v[i]);
        (b, v)
    }

    fn list(b: &Bits) -> Vec<bool> {
        (0..b.w * b.h).map(|i| b.get(i % b.w, i / b.w)).collect()
    }

    #[test]
    fn everything_is_as_with_single_pixels() {
        for (n, w) in [1, 63, 64, 65, 130, 200].into_iter().enumerate() {
            let h = 40;
            let (b, v) = some(w, h, n as u64 + 1, 4);
            let near = |x: usize, y: usize, r: i64, square: bool| {
                (0..w * h).any(|i| {
                    let (dx, dy) = ((i % w) as i64 - x as i64, (i / w) as i64 - y as i64);
                    v[i] && if square { dx.abs().max(dy.abs()) <= r } else { dx.abs() + dy.abs() <= r }
                })
            };
            let all = |f: &dyn Fn(usize, usize) -> bool| (0..w * h).map(|i| f(i % w, i / w)).collect::<Vec<_>>();
            assert_eq!(list(&b), v);
            assert_eq!(list(&b.not()), v.iter().map(|v| !v).collect::<Vec<_>>());
            for r in [0, 1, 2, 5, 30, 70] {
                assert!(list(&b.dilate(r)) == all(&|x, y| near(x, y, r as i64, true)), "{w} {r}");
            }
            assert!(list(&b.grow(None)) == all(&|x, y| near(x, y, 1, false)), "{w}");
            let (odd, o) = some(w, h, 99, 50);
            assert!(list(&b.grow(Some(&odd))) == all(&|x, y| v[y * w + x] || near(x, y, 1, false) && o[y * w + x]));
            let set: Vec<usize> = (0..w * h).filter(|i| v[*i]).collect();
            let of = |f: fn(usize, usize) -> usize| set.iter().map(|i| f(*i, w)).collect::<Vec<_>>();
            let (xs, ys) = (of(|i, w| i % w), of(|i, w| i / w));
            let ends = |v: &[usize]| Some((*v.iter().min()?, *v.iter().max()? + 1));
            let want = ends(&xs).zip(ends(&ys)).map(|(x, y)| [x.0, y.0, x.1, y.1]);
            assert_eq!(b.bounds(), want);
        }
    }

    #[test]
    fn connected_pixels_are_found() {
        for (n, w) in [1, 64, 65, 200].into_iter().enumerate() {
            let h = 50;
            let (b, v) = some(w, h, n as u64 + 5, 62);
            for seed in [0, w * 25 + w / 2, w * h - 1] {
                let mut want = vec![false; w * h];
                let mut todo = vec![seed];
                while let Some(i) = todo.pop() {
                    if !v[i] || std::mem::replace(&mut want[i], true) {
                        continue;
                    }
                    let x = i % w;
                    todo.extend((x > 0).then(|| i - 1));
                    todo.extend((x + 1 < w).then_some(i + 1));
                    todo.extend(i.checked_sub(w));
                    todo.extend(Some(i + w).filter(|i| *i < w * h));
                }
                assert!(list(&b.connected(seed % w, seed / w)) == want, "{w} {seed}");
            }
        }
    }
}

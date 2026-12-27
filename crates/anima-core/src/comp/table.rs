//! Tables that turn every colour into another one, known as LUTs: `.cube` files
//! and pictures of the "Hald" kind.

use super::{File, Value};
use std::sync::{Arc, LazyLock, Mutex};

/// The most values along one side. Files have 17, 33 or 65 as a rule.
const MOST: usize = 256;

pub struct Table {
    /// How many values there are along each side.
    size: usize,
    /// One curve for each colour instead of a cube.
    flat: bool,
    from: [f32; 3],
    to: [f32; 3],
    /// Red changes first, then green, then blue.
    values: Vec<[f32; 3]>,
}

/// Those used last.
static RECENT: LazyLock<Mutex<Vec<(u64, Option<Arc<Table>>)>>> = LazyLock::new(Default::default);

impl File {
    /// A table from disk.
    pub fn read_table(path: &std::path::Path) -> Result<Self, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let file = File::new(name, std::fs::read(path).map_err(|e| e.to_string())?);
        Table::parse(&file)?;
        Ok(file)
    }
}

/// The table in a value, if there is one.
pub fn of(v: Option<&Value>) -> Option<Arc<Table>> {
    let Some(Value::Pictures(files)) = v else { return None };
    let file = files.first()?;
    let mut recent = RECENT.lock().unwrap();
    if let Some(r) = recent.iter().find(|r| r.0 == file.id) {
        return r.1.clone();
    }
    let table = Table::parse(file).ok().map(Arc::new);
    recent.push((file.id, table.clone()));
    if recent.len() > 8 {
        recent.remove(0);
    }
    table
}

impl Table {
    fn parse(file: &File) -> Result<Table, String> {
        match std::str::from_utf8(&file.bytes) {
            Ok(text) => Table::cube(text),
            Err(_) => Table::hald(file),
        }
    }

    fn cube(text: &str) -> Result<Table, String> {
        let mut t = Table { size: 0, flat: false, from: [0.0; 3], to: [1.0; 3], values: Vec::new() };
        for (n, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default().trim();
            let Some(first) = line.split_whitespace().next() else { continue };
            let bad = || format!("line {} does not belong into a .cube file", n + 1);
            let rest: Vec<f32> = line.split_whitespace().skip(1).map_while(|v| v.parse().ok()).collect();
            let three = || <[f32; 3]>::try_from(rest.get(..3).unwrap_or_default()).map_err(|_| bad());
            match first {
                "TITLE" => {}
                "LUT_3D_SIZE" | "LUT_1D_SIZE" => {
                    let flat = first == "LUT_1D_SIZE";
                    let size = *rest.first().ok_or_else(bad)? as usize;
                    if size < 2 || size > if flat { 65536 } else { MOST } {
                        return Err(format!("a table of size {size} is not possible"));
                    }
                    if t.size != 0 {
                        return Err("it has two tables in one file, which Anima cannot read".into());
                    }
                    (t.size, t.flat) = (size, flat);
                }
                "DOMAIN_MIN" => t.from = three()?,
                "DOMAIN_MAX" => t.to = three()?,
                "LUT_3D_INPUT_RANGE" | "LUT_1D_INPUT_RANGE" => {
                    let [a, b] = *rest.get(..2).ok_or_else(bad)? else { return Err(bad()) };
                    (t.from, t.to) = ([a; 3], [b; 3]);
                }
                _ if first.parse::<f32>().is_ok() => {
                    let all: Vec<f32> = line.split_whitespace().map_while(|v| v.parse().ok()).collect();
                    let [r, g, b] = all[..] else { return Err(bad()) };
                    t.values.push([r, g, b].map(|v: f32| if v.is_finite() { v } else { 0.0 }));
                }
                // Programs add words of their own.
                _ if first.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') => {}
                _ => return Err(bad()),
            }
        }
        let want = if t.flat { t.size } else { t.size.pow(3) };
        match t.values.len() {
            _ if t.size == 0 => Err("this is not a .cube file".into()),
            n if n != want => Err(format!("it should have {want} colours and has {n}")),
            _ if (0..3).any(|c| t.to[c].partial_cmp(&t.from[c]) != Some(std::cmp::Ordering::Greater)) => {
                Err("its range of colours is empty".into())
            }
            _ => Ok(t),
        }
    }

    /// A square picture with every colour in it, in the order of a cube.
    fn hald(file: &File) -> Result<Table, String> {
        let pic = file.pixels();
        let (w, h, px) = &*pic;
        let level = (2..=16u32).find(|l| l.pow(3) == *w);
        let Some(level) = level.filter(|_| w == h) else {
            return Err("this is neither a .cube file nor a Hald picture".into());
        };
        let values = px.iter().map(|p| [p[0], p[1], p[2]].map(|v| v as f32 / 255.0)).collect();
        Ok(Table { size: level.pow(2) as usize, flat: false, from: [0.0; 3], to: [1.0; 3], values })
    }

    pub fn at(&self, v: [f32; 3]) -> [f32; 3] {
        let last = (self.size - 1) as f32;
        let at = |c: usize| ((v[c] - self.from[c]) / (self.to[c] - self.from[c])).clamp(0.0, 1.0) * last;
        let pos = [at(0), at(1), at(2)];
        let low = pos.map(|p| (p as usize).min(self.size - 2));
        let part: [f32; 3] = std::array::from_fn(|c| pos[c] - low[c] as f32);
        if self.flat {
            return std::array::from_fn(|c| {
                let (a, b) = (self.values[low[c]][c], self.values[low[c] + 1][c]);
                a + (b - a) * part[c]
            });
        }
        // From the lowest corner to the highest, along the longest side first.
        // This way greys only depend on greys.
        let step = [1, self.size, self.size * self.size];
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| part[*b].total_cmp(&part[*a]));
        let mut i = low[0] + low[1] * step[1] + low[2] * step[2];
        let mut out = self.values[i];
        for c in order {
            let (a, b) = (self.values[i], self.values[i + step[c]]);
            (0..3).for_each(|k| out[k] += (b[k] - a[k]) * part[c]);
            i += step[c];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: usize, f: impl Fn([f32; 3]) -> [f32; 3]) -> String {
        let mut s = format!("# made for a test\nTITLE \"x\"\nLUT_3D_SIZE {size}\n\n");
        for i in 0..size.pow(3) {
            let at = [i % size, i / size % size, i / size / size].map(|v| v as f32 / (size - 1) as f32);
            let [r, g, b] = f(at);
            s += &format!("{r:.6} {g:.6} {b:.6}\n");
        }
        s
    }
    fn near(a: [f32; 3], b: [f32; 3]) {
        assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.003), "{a:?} instead of {b:?}");
    }

    #[test]
    fn cubes_are_read_and_colours_between_are_mixed() {
        let same = Table::cube(&cube(5, |v| v)).unwrap();
        let turned = Table::cube(&cube(9, |[r, g, b]| [b, r, 1.0 - g])).unwrap();
        for v in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.21, 0.77, 0.4], [0.9, 0.1, 0.55]] {
            near(same.at(v), v);
            near(turned.at(v), [v[2], v[0], 1.0 - v[1]]);
        }
        near(same.at([-1.0, 2.0, 0.5]), [0.0, 1.0, 0.5]);
        let flat = Table::cube("LUT_1D_SIZE 3\n0 0 0\n0.2 0.5 0.8\n1 1 1\n").unwrap();
        near(flat.at([0.5, 0.5, 0.75]), [0.2, 0.5, 0.9]);
        let range = Table::cube("LUT_1D_SIZE 2\nDOMAIN_MAX 2 2 2\n0 0 0\n1 1 1\n").unwrap();
        near(range.at([1.0; 3]), [0.5; 3]);
    }

    #[test]
    fn what_is_not_a_table_says_why() {
        for bad in ["", "hello there", "LUT_3D_SIZE 2\n0 0 0\n", "LUT_3D_SIZE 9999\n", "LUT_1D_SIZE 2\n0 0\n1 1 1\n"] {
            assert!(Table::cube(bad).is_err(), "{bad:?}");
        }
        assert!(Table::parse(&File::new("x", vec![0xff, 0xd8, 0xff, 0])).is_err());
    }

    #[test]
    fn hald_pictures_are_tables_too() {
        let (level, side) = (4u32, 64u32);
        let n = level * level;
        let img = image::RgbImage::from_fn(side, side, |x, y| {
            let i = y * side + x;
            image::Rgb([i % n, i / n % n, i / n / n].map(|v| 255 - (v * 255 / (n - 1)) as u8))
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let t = Table::parse(&File::new("hald.png", bytes.into_inner())).unwrap();
        near(t.at([0.2, 0.6, 1.0]), [0.8, 0.4, 0.0]);
    }
}

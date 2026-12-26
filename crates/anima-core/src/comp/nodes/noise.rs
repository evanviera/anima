//! Noise that is the same every time it is worked out.

/// A number that looks random, 0..=1, for a place and a seed.
#[inline]
pub fn hash(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = seed.wrapping_mul(0x9E37_79B9);
    for v in [x as u32, y as u32, z as u32] {
        h ^= v.wrapping_mul(0x85EB_CA6B);
        h = h.rotate_left(13).wrapping_mul(0xC2B2_AE35);
        h ^= h >> 15;
    }
    h = h.wrapping_mul(0x27D4_EB2F);
    h ^= h >> 13;
    (h >> 8) as f32 / 0xFF_FFFF as f32
}

fn slope(h: f32, x: f32, y: f32, z: f32) -> f32 {
    // Directions to the edges of a cube, as in Perlin's noise.
    let h = (h * 16.0) as u32 & 15;
    let u = if h < 8 { x } else { y };
    let v = if h < 4 {
        y
    } else if h == 12 || h == 14 {
        x
    } else {
        z
    };
    (if h & 1 == 0 { u } else { -u }) + (if h & 2 == 0 { v } else { -v })
}

/// Smooth noise around 0, mostly within -1..=1, one bump per unit.
pub fn smooth(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let (fx, fy, fz) = (x.floor(), y.floor(), z.floor());
    let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
    let (x, y, z) = (x - fx, y - fy, z - fz);
    let ease = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v, w) = (ease(x), ease(y), ease(z));
    let at = |dx: i32, dy: i32, dz: i32| {
        let h = hash(ix.wrapping_add(dx), iy.wrapping_add(dy), iz.wrapping_add(dz), seed);
        slope(h, x - dx as f32, y - dy as f32, z - dz as f32)
    };
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let plane = |dz: i32| {
        let a = mix(at(0, 0, dz), at(1, 0, dz), u);
        let b = mix(at(0, 1, dz), at(1, 1, dz), u);
        mix(a, b, v)
    };
    // Between two moments only where time does not stand still.
    if z == 0.0 {
        plane(0)
    } else {
        mix(plane(0), plane(1), w)
    }
}

/// Smooth noise with finer layers added, each half as strong.
pub fn clouds(x: f32, y: f32, z: f32, layers: f32, seed: u32) -> f32 {
    let (mut sum, mut total, mut k, mut size) = (0.0, 0.0, 1.0, 1.0);
    let mut left = layers;
    let mut n = 0;
    while left > 0.0 && n < 8 {
        let part = left.min(1.0);
        sum += smooth(x * size + n as f32 * 17.3, y * size - n as f32 * 9.1, z * size.sqrt(), seed + n) * k * part;
        total += k * part;
        k *= 0.5;
        size *= 2.0;
        left -= 1.0;
        n += 1;
    }
    sum / total.max(1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_even_and_repeatable() {
        let v: Vec<f32> = (0..10_000).map(|i| hash(i % 100, i / 100, 3, 7)).collect();
        let mean = v.iter().sum::<f32>() / 1e4;
        assert!((mean - 0.5).abs() < 0.02 && v.iter().all(|v| (0.0..=1.0).contains(v)));
        assert_ne!(hash(1, 2, 3, 4), hash(2, 1, 3, 4));
        let v: Vec<f32> = (0..10_000).map(|i| clouds(i as f32 * 0.13, 5.5, 0.2, 5.0, 1)).collect();
        assert!(v.iter().all(|v| v.abs() < 1.1) && (v.iter().sum::<f32>() / 1e4).abs() < 0.05);
        assert!(v.windows(2).all(|w| (w[0] - w[1]).abs() < 0.8), "no jumps");
        assert_eq!(clouds(1.1, 2.2, 3.3, 4.0, 5), clouds(1.1, 2.2, 3.3, 4.0, 5));
        assert!(clouds(1e9, -1e9, 1e9, 8.0, 5).is_finite());
    }
}

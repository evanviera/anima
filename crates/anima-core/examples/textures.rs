//! `cargo run --example textures -- sheet.png`
//! Fills a shape with every texture that the lasso fill has, in a few colours.

use anima_core::varied::{Texture, Variation, Varied};
use anima_core::{IRect, Image, Mask, StrokeParams};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args().nth(1).unwrap_or("textures.png".into());
    let (w, h) = (420, 300);
    let textures: Vec<_> = Texture::ALL.into_iter().filter(|t| *t != Texture::Pattern).collect();
    let colors = [[0.78, 0.42, 0.24], [0.22, 0.42, 0.52], [0.38, 0.5, 0.24], [0.2, 0.2, 0.23]];
    let area = IRect::new(0, 0, w * textures.len() as i32 / 2, h * colors.len() as i32 * 2);
    let mut image = Image::new();
    for (i, texture) in textures.iter().enumerate() {
        for (j, color) in colors.iter().enumerate() {
            let (x, y) = (i as i32 % 4 * w, (i as i32 / 4 * colors.len() as i32 + j as i32) * h);
            let shape: Vec<_> = (0..200)
                .map(|k| {
                    let (s, c) = (k as f32 / 200.0 * std::f32::consts::TAU).sin_cos();
                    let r = 0.42 + 0.05 * (k as f32 * 0.19 + j as f32).sin();
                    ((x as f32) + w as f32 * (0.5 + r * c), (y as f32) + h as f32 * (0.5 + r * s))
                })
                .collect();
            let p = StrokeParams::new(*color, area);
            let how = Variation { texture: *texture, ..Default::default() };
            let varied = Varied::new(&how, &p, (i * 10 + j) as u64, None);
            image = varied.paint(&image, &Mask::enclosed(area, &shape), 1.0, &p);
        }
    }
    let px = image.read_rect(area).into_iter().flat_map(|p| [0, 1, 2].map(|c| p[c] + (255 - p[3])));
    image::save_buffer(
        &out,
        &px.collect::<Vec<u8>>(),
        area.width() as u32,
        area.height() as u32,
        image::ColorType::Rgb8,
    )?;
    println!("{} textures, from the left and down: {:?}", textures.len(), textures);
    Ok(())
}

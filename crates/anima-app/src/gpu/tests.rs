//! Runs the real shaders and compares them with the CPU compositor. Skipped
//! (with a message) on machines without any graphics adapter.

use super::*;
use anima_core::doc::{Instance, Layer, Project};
use anima_core::{render, BlendMode};

struct Rig {
    device: wgpu::Device,
    queue: wgpu::Queue,
    gpu: CanvasGpu,
}

impl Rig {
    fn new(budget: usize) -> Option<Rig> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).ok()?;
        let gpu = CanvasGpu::new(&device, FORMAT, budget);
        Some(Rig { device, queue, gpu })
    }

    fn draw(&mut self, job: &Job) -> Vec<[u8; 4]> {
        let (w, h) = (job.width, job.height);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.gpu.compose(&self.device, &self.queue, &mut enc, job);
        let stride = (w * 4).next_multiple_of(256);
        let out = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (stride * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            self.gpu.canvas_texture().unwrap().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &out,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        out.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        self.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = out.slice(..).get_mapped_range().unwrap();
        data.chunks(stride as usize).flat_map(|row| row[..w as usize * 4].as_chunks::<4>().0.to_vec()).collect()
    }
}

macro_rules! rig {
    ($budget:expr) => {
        match Rig::new($budget) {
            Some(r) => r,
            None => return eprintln!("skipped: no graphics adapter"),
        }
    };
}

/// Soft colourful picture with varying alpha.
fn picture(seed: u32, r: IRect) -> Arc<Image> {
    let px: Vec<_> = (0..r.area() as u32)
        .map(|i| {
            let (x, y) = (i % r.width() as u32, i / r.width() as u32);
            let a = (x * 3 + y * seed) % 256;
            [x * seed % 256, y * 5 % 256, (x + y) * 2 % 256, 255].map(|c| (c * a / 255) as u8)
        })
        .collect();
    Arc::new(Image::from_pixels(r, &px))
}

fn job(p: &Project) -> Job {
    let steps = render::steps(&p.shots[0].layers, 0, None, &|_| None);
    let paper = p.background.map_or([0.0; 4], |b| [b[0], b[1], b[2], 255].map(|c| c as f32 / 255.0));
    Job { width: p.width, height: p.height, paper, ops: steps.iter().map(Op::from).collect(), ..Default::default() }
}

/// Modes that divide or threshold blow up the rounding of the 8-bit canvas
/// below them for a few pixels, so those are judged as a whole.
fn assert_similar(gpu: &[[u8; 4]], cpu: &[[u8; 4]], what: &str) {
    assert_eq!(gpu.len(), cpu.len());
    let diff = |(g, c): (&[u8; 4], &[u8; 4])| (0..4).map(|k| g[k].abs_diff(c[k])).max().unwrap();
    let bad = gpu.iter().zip(cpu).filter(|p| diff(*p) > 4).count();
    assert!(bad * 100 < gpu.len(), "{what}: {bad} of {} pixels differ", gpu.len());
}

fn assert_close(gpu: &[[u8; 4]], cpu: &[[u8; 4]], tolerance: i32, what: &str) {
    assert_eq!(gpu.len(), cpu.len());
    for (i, (g, c)) in gpu.iter().zip(cpu).enumerate() {
        for k in 0..4 {
            assert!((g[k] as i32 - c[k] as i32).abs() <= tolerance, "{what}: pixel {i}: gpu {g:?} cpu {c:?}");
        }
    }
}

fn project(blend: BlendMode, background: Option<[u8; 3]>) -> Project {
    let mut p = Project::new("t", 300, 200, 24.0);
    p.background = background;
    let layer = |seed, r| Layer::with_instances("l", 0, vec![Instance::new(picture(seed, r), 1)]);
    let mut top = layer(7, IRect::new(40, -30, 290, 170));
    top.blend = blend;
    top.opacity = 0.8;
    let over = layer(5, IRect::new(200, 100, 310, 220));
    p.shot_mut(0).layers = vec![layer(3, IRect::new(-20, 10, 220, 190)), top, over].into_iter().map(Arc::new).collect();
    p
}

#[test]
fn gpu_matches_cpu_for_every_blend_mode() {
    let mut rig = rig!(64 << 20);
    use BlendMode::*;
    for mode in BlendMode::ALL {
        for bg in [Some([255, 255, 255]), Some([90, 140, 30])] {
            let p = project(mode, bg);
            let (gpu, cpu) = (rig.draw(&job(&p)), render::compose(&p, &p.shots[0], 0, true));
            let what = format!("{mode:?} {bg:?}");
            if matches!(
                mode,
                ColorDodge | ColorBurn | VividLight | HardMix | Divide | DarkerColor | LighterColor | Hue | Saturation
            ) {
                assert_similar(&gpu, &cpu, &what);
            } else {
                assert_close(&gpu, &cpu, 3, &what);
            }
        }
    }
    let p = project(BlendMode::Normal, None);
    assert_close(&rig.draw(&job(&p)), &render::compose(&p, &p.shots[0], 0, false), 3, "transparent");
}

#[test]
fn gpu_matches_cpu_for_folders_and_clipping() {
    let mut rig = rig!(64 << 20);
    use BlendMode::*;
    let mut checked = 0;
    for folder in [PassThrough, Normal, Multiply, Erase, Luminosity] {
        for (opacity, clip) in [(1.0, false), (0.6, false), (1.0, true), (0.5, true)] {
            for top in [Normal, Screen, Erase] {
                // bg, folder { inner folder { a, b clipped to a }, c }, d
                let mut p = project(top, Some([250, 240, 200]));
                let shot = p.shot_mut(0);
                let r = IRect::new(100, 40, 260, 180);
                let bg = Layer::with_instances("bg", 0, vec![Instance::new(picture(11, r), 1)]);
                shot.layers.insert(0, Arc::new(bg));
                shot.layer_mut(2).clip = true;
                let f = shot.group(1, "inner");
                shot.layer_mut(f).blend = Normal;
                shot.move_layer(2, f, 1);
                let f = shot.group(f, "outer");
                shot.layer_mut(f).blend = folder;
                shot.layer_mut(f).opacity = opacity;
                let last = shot.layers.len() - 1;
                shot.layer_mut(last).clip = clip;
                let (gpu, cpu) = (rig.draw(&job(&p)), render::compose(&p, &p.shots[0], 0, true));
                assert_similar(&gpu, &cpu, &format!("{folder:?} {opacity} {clip} {top:?}"));
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 60);
}

#[test]
fn partial_updates_equal_full_redraws() {
    let mut rig = rig!(64 << 20);
    let mut p = project(BlendMode::Multiply, Some([255; 3]));
    rig.draw(&job(&p));
    let full = rig.gpu.stats.dirty;
    let steps: [&dyn Fn(&mut Project); 8] = [
        &|p| {
            let img = Arc::make_mut(&mut p.shot_mut(0).layer_mut(0).instances[0].image);
            img.update_tiles(IRect::new(10, 20, 30, 40), |_, px| px.fill([9, 90, 9, 255]));
        },
        &|p| p.shot_mut(0).layer_mut(1).opacity = 0.3,
        &|p| {
            p.shot_mut(0).layers.pop();
        },
        &|p| {
            p.shot_mut(0).move_layer(0, 2, 0);
        },
        &|p| p.shot_mut(0).layer_mut(1).clip = true,
        &|p| {
            let shot = p.shot_mut(0);
            shot.group(1, "folder");
            shot.layer_mut(2).opacity = 0.4;
        },
        &|p| p.shot_mut(0).layer_mut(2).opacity = 0.6,
        &|p| p.shot_mut(0).layer_mut(0).instances[0].image = Arc::new(Image::new()),
    ];
    for (i, step) in steps.iter().enumerate() {
        step(&mut p);
        let partial = rig.draw(&job(&p));
        if i == 0 {
            assert!(rig.gpu.stats.dirty < full, "a one-tile edit must not redraw everything");
        }
        let mut fresh = Rig::new(64 << 20).unwrap();
        assert!(partial == fresh.draw(&job(&p)), "step {i}");
    }
    let same = rig.draw(&job(&p));
    assert_eq!((rig.gpu.stats.dirty, rig.gpu.stats.uploads), (0, 0), "nothing changed, nothing drawn");
    assert_eq!(same.len(), 60000);
}

#[test]
fn cache_evicts_and_recovers() {
    // One page holds 256 tiles; cycle through 40 drawings of 12 tiles each.
    let mut rig = rig!(1);
    let shots: Vec<_> = (0..40).map(|i| picture(i + 2, IRect::new(0, 0, 500, 380))).collect();
    for round in 0..2 {
        for (i, image) in shots.iter().enumerate() {
            let item =
                DrawItem { image: image.clone(), opacity: 1.0, blend: BlendMode::Normal, atop: false, tint: [0.0; 4] };
            let job = Job { width: 500, height: 380, ops: vec![Op::Draw(item)], ..Default::default() };
            let got = rig.draw(&job);
            assert_close(&got, &image.read_rect(IRect::from_size(500, 380)), 0, &format!("round {round} drawing {i}"));
        }
    }
    assert!(rig.gpu.stats.cache_bytes <= 2 * 2048 * 2048 * 4);
}

#[test]
fn tint_replaces_colour_but_keeps_alpha() {
    let mut rig = rig!(64 << 20);
    let image = Arc::new(Image::from_pixels(IRect::new(0, 0, 10, 10), &[[0, 0, 0, 200]; 100]));
    let item = DrawItem { image, opacity: 0.5, blend: BlendMode::Normal, atop: false, tint: [1.0, 0.0, 0.0, 1.0] };
    let px = rig.draw(&Job { width: 16, height: 16, ops: vec![Op::Draw(item)], ..Default::default() });
    assert_eq!((px[0], px[15]), ([100, 0, 0, 100], [0; 4]));
}

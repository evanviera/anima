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
        let gpu = CanvasGpu::new(&device, FORMAT, budget, 8 << 20);
        Some(Rig { device, queue, gpu })
    }

    fn draw(&mut self, job: &Job) -> Vec<[u8; 4]> {
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.gpu.compose(&self.device, &self.queue, &mut enc, job);
        let canvas = self.gpu.canvas_texture().unwrap().clone();
        self.read(enc, &canvas)
    }

    fn drop_picture(&mut self, c: &CanvasCallback) {
        self.gpu.prepare(&self.device, &self.queue, c);
    }

    /// What is on screen, `size` pixels large.
    fn screen(&mut self, c: &CanvasCallback, size: (u32, u32)) -> Vec<[u8; 4]> {
        self.gpu.prepare(&self.device, &self.queue, c);
        let mut enc = self.device.create_command_encoder(&Default::default());
        let to = texture(&self.device, "screen", size);
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &to.create_view(&Default::default()),
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        });
        self.gpu.show(&mut pass, c.finished.is_some());
        drop(pass);
        self.read(enc, &to)
    }

    fn read(&mut self, mut enc: wgpu::CommandEncoder, from: &wgpu::Texture) -> Vec<[u8; 4]> {
        let (w, h) = (from.width(), from.height());
        let stride = (w * 4).next_multiple_of(256);
        let out = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (stride * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            from.as_image_copy(),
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
    job_at(p, 0)
}

fn job_at(p: &Project, frame: u32) -> Job {
    let steps = render::steps(&p.shots[0].layers, frame, &[], &|_| None);
    let paper = p.background.map_or([0.0; 4], |b| [b[0], b[1], b[2], 255].map(|c| c as f32 / 255.0));
    Job { paper, ops: steps.iter().map(Op::from).collect(), ..Job::new(p.canvas()) }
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
            let job = Job { ops: vec![Op::Draw(item)], ..Job::new(IRect::from_size(500, 380)) };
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
    let px = rig.draw(&Job { ops: vec![Op::Draw(item)], ..Job::new(IRect::from_size(16, 16)) });
    assert_eq!((px[0], px[15]), ([100, 0, 0, 100], [0; 4]));
}

#[test]
fn paint_past_the_canvas_has_no_paper() {
    let mut rig = rig!(64 << 20);
    for mode in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Erase, BlendMode::Screen] {
        for opacity in [None, Some(0.5)] {
            let mut p = project(mode, Some([90, 140, 30]));
            if let Some(o) = opacity {
                // Folders have to end in the right place, too.
                let f = p.shot_mut(0).group(1, "folder");
                let blend = std::mem::replace(&mut p.shot_mut(0).layer_mut(1).blend, BlendMode::Normal);
                let folder = p.shot_mut(0).layer_mut(f);
                (folder.opacity, folder.blend) = (o, blend);
            }
            let area = IRect::new(-64, -40, 330, 250);
            let got = rig.draw(&Job { area, ..job(&p) });
            let steps = render::steps(&p.shots[0].layers, 0, &[], &|_| None);
            let (paper, bare) = (render::flatten(&steps, area, p.background), render::flatten(&steps, area, None));
            let mut want = Vec::new();
            for y in area.y0..area.y1 {
                for x in area.x0..area.x1 {
                    let from = if p.canvas().contains(x, y) { &paper } else { &bare };
                    want.push(from[want.len()]);
                }
            }
            assert_close(&got, &want, 3, &format!("{mode:?} {opacity:?}"));
        }
    }
}

/// The canvas on screen the way the app shows it.
fn view(p: &Project, m: &anima_core::geom::Affine, zoom: f32, size: (u32, u32)) -> ViewUniform {
    let (sx, sy) = (2.0 / size.0 as f32, -2.0 / size.1 as f32);
    let (w, h) = (p.width as f32, p.height as f32);
    let all = corners(p.canvas());
    ViewUniform {
        row0: [m.a * sx, m.c * sx, m.e * sx - 1.0, 0.0],
        row1: [m.b * sy, m.d * sy, m.f * sy + 1.0, 0.0],
        frame0: [1.0 / w, 0.0, 0.0, 1.0],
        frame1: [0.0, 1.0 / h, 0.0, 0.0],
        paper0: [w, 0.0, 0.0, 0.0],
        paper1: [0.0, h, 0.0, 0.0],
        quad: all,
        area: all,
        inner: all,
        zoom,
        frame_size: [1e6; 2],
        final_size: [w, h],
        final_zoom: if zoom >= 1.0 { -zoom } else { zoom },
        ..Default::default()
    }
}

#[test]
fn the_finished_picture_lies_exactly_on_the_canvas() {
    use anima_core::geom::Affine;
    let mut rig = rig!(64 << 20);
    let p = project(BlendMode::Normal, Some([250, 240, 200]));
    let px = render::compose(&p, &p.shots[0], 0, true);
    let finished = Some(Arc::new(Finished { id: 1, width: p.width, height: p.height, px: px.clone() }));
    let size = (300, 200);
    let plain = |view| CanvasCallback { job: job(&p), film: None, view, finished: None };
    // One to one, everything arrives as it is.
    let one = view(&p, &Affine::IDENTITY, 1.0, size);
    assert_close(&rig.screen(&plain(one), size), &px, 2, "as it is");
    for (zoom, turn, flip) in [(1.0, 0.0, 1.0), (0.37, 0.0, 1.0), (2.6, 0.5, 1.0), (0.8, -1.1, -1.0), (7.0, 0.1, -1.0)]
    {
        let m = Affine::translate(-150.0, -100.0)
            .then(&Affine::rotate(turn))
            .then(&Affine::scale(zoom * flip, zoom))
            // No edge runs through the middle of a pixel.
            .then(&Affine::translate(150.2, 100.3));
        let v = view(&p, &m, zoom, size);
        let a = rig.screen(&plain(v), size);
        let b = rig.screen(&CanvasCallback { finished: finished.clone(), ..plain(v) }, size);
        assert_close(&a, &b, 2, &format!("zoom {zoom}, turn {turn}, flip {flip}"));
    }
}

#[test]
fn new_paint_shows_on_an_older_finished_picture() {
    let mut rig = rig!(64 << 20);
    let mut p = project(BlendMode::Normal, Some([255; 3]));
    let size = (300, 200);
    let v = view(&p, &anima_core::geom::Affine::IDENTITY, 1.0, size);
    let grey = Arc::new(Finished { id: 5, width: 300, height: 200, px: vec![[128, 128, 128, 255]; 60000] });
    let show = |p: &Project, before| CanvasCallback {
        job: Job { before, ..job(p) },
        film: None,
        view: v,
        finished: Some(grey.clone()),
    };
    assert_eq!(rig.screen(&show(&p, None), size)[0], [128, 128, 128, 255]);
    let spot = IRect::new(130, 90, 150, 110);
    let red = Image::from_pixels(spot, &vec![[200, 0, 0, 255]; spot.area()]);
    p.shot_mut(0).layers.push(Arc::new(Layer::with_instances("new", 0, vec![Instance::new(Arc::new(red), 1)])));
    let at = |x: usize, y: usize| y * 300 + x;
    for _ in 0..2 {
        let px = rig.screen(&show(&p, Some(1)), size);
        assert_eq!((px[at(140, 100)], px[at(120, 100)]), ([200, 0, 0, 255], [128, 128, 128, 255]));
    }
    // The next finished picture has it.
    assert_eq!(rig.screen(&show(&p, None), size)[at(140, 100)], [128, 128, 128, 255]);
}

/// While nobody can see the window, egui drops the picture that it was making.
#[test]
fn a_dropped_picture_is_not_missing_later() {
    let size = (300, 200);
    let mut p = project(BlendMode::Normal, Some([255; 3]));
    let v = view(&p, &anima_core::geom::Affine::IDENTITY, 1.0, size);
    let show = |p: &Project| CanvasCallback { job: job(p), film: None, view: v, finished: None };
    let mut seen = rig!(64 << 20);
    let mut hidden = rig!(64 << 20);
    for step in 0..2 {
        hidden.drop_picture(&show(&p));
        let (a, b) = (hidden.screen(&show(&p), size), seen.screen(&show(&p), size));
        assert!(a == b, "step {step}");
        let red = Image::from_pixels(IRect::new(130, 90, 150, 110), &[[200, 0, 0, 255]; 400]);
        p.shot_mut(0).layers.push(Arc::new(Layer::with_instances("new", 0, vec![Instance::new(Arc::new(red), 1)])));
    }
}

#[test]
fn moved_layers_match_the_cpu() {
    use anima_core::motion::Pose;
    let mut rig = rig!(64 << 20);
    let soft = |seed, r| Layer::with_instances("l", 0, vec![Instance::new(picture(seed, r), 1)]);
    let poses = [
        Pose { x: 31.0, y: -12.0, ..Pose::default() },
        Pose { x: 10.5, y: 0.25, turn: 20.0, ..Pose::default() },
        Pose { scale_x: 2.3, scale_y: 1.7, turn: -70.0, ..Pose::default() },
        Pose { scale_x: 0.6, scale_y: 0.3, ..Pose::default() },
        Pose { scale_x: -0.21, scale_y: 0.9, turn: 33.0, x: 20.0, ..Pose::default() },
        Pose { scale_x: 0.09, scale_y: 0.11, turn: 5.0, opacity: 0.7, ..Pose::default() },
    ];
    let area = IRect::new(-128, -128, 512, 384);
    for (i, pose) in poses.iter().enumerate() {
        for blend in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Erase] {
            for inside in 0..4 {
                let mut p = project(BlendMode::Normal, Some([250, 240, 200]));
                let shot = p.shot_mut(0);
                let l = shot.layer_mut(1);
                (l.blend, l.motion.pivot) = (blend, Some((150.0, 90.0)));
                l.motion.set_pose(0, pose);
                match inside {
                    1 => shot.layer_mut(2).clip = true,
                    2 => shot.layer_mut(1).clip = true,
                    3 => {
                        shot.layers.insert(2, Arc::new(soft(9, IRect::new(60, 60, 190, 160))));
                        let f = shot.group(1, "folder");
                        shot.move_layer(3, f, 1);
                        let f = shot.layers.iter().position(|l| l.folder).unwrap();
                        let l = shot.layer_mut(f);
                        (l.opacity, l.motion.pivot) = (0.8, Some((100.0, 100.0)));
                        l.motion.set_pose(0, &Pose { x: -25.0, turn: 11.0, ..Pose::default() });
                    }
                    _ => {}
                }
                let steps = render::steps(&p.shots[0].layers, 0, &[], &|_| None);
                let got = rig.draw(&Job { area, sheet: area, ..job(&p) });
                let want = render::flatten(&steps, area, p.background);
                let what = format!("pose {i}, {blend:?}, {inside}");
                assert_similar(&got, &want, &what);
                assert_close(&got, &want, 6, &what);
            }
        }
    }
}

#[test]
fn painting_on_a_moved_layer_only_redraws_what_changed() {
    use anima_core::motion::Pose;
    let mut rig = rig!(64 << 20);
    let mut p = Project::new("t", 1024, 768, 24.0);
    let all = IRect::from_size(1024, 768);
    let layer = |seed| Layer::with_instances("l", 0, vec![Instance::new(picture(seed, all), 1)]);
    p.shot_mut(0).layers = vec![Arc::new(layer(3)), Arc::new(layer(5)), Arc::new(layer(7))];
    let shot = p.shot_mut(0);
    (shot.layer_mut(1).blend, shot.layer_mut(2).opacity) = (BlendMode::Multiply, 0.5);
    for (i, turn) in [(1, 30.0), (2, -200.0)] {
        let l = shot.layer_mut(i);
        l.motion.pivot = Some((500.0, 400.0));
        l.motion.set_pose(0, &Pose { turn, scale_x: 0.7, scale_y: 0.4, x: 13.3, ..Pose::default() });
    }
    rig.draw(&job(&p));
    let full = rig.gpu.stats.dirty;
    for (i, at) in [(1, 300), (2, 600), (0, 100), (1, 700)] {
        let img = Arc::make_mut(&mut p.shot_mut(0).layer_mut(i).instances[0].image);
        img.update_tiles(IRect::new(at, 300, at + 20, 330), |_, px| px.fill([9, 90, 9, 255]));
        let partial = rig.draw(&job(&p));
        assert!(rig.gpu.stats.dirty * 4 < full, "{} of {full}", rig.gpu.stats.dirty);
        let mut fresh = Rig::new(64 << 20).unwrap();
        assert_close(&partial, &fresh.draw(&job(&p)), 0, &format!("layer {i} at {at}"));
    }
}

/// What the transform tool does while a drawing is dragged around.
#[test]
fn a_moving_piece_only_redraws_where_it_was_and_is() {
    use anima_core::geom::Affine;
    let mut rig = rig!(64 << 20);
    let mut d = Dice(3);
    let area = IRect::from_size(1024, 768);
    let draw =
        |image| Op::Draw(DrawItem { image, opacity: 1.0, blend: BlendMode::Normal, atop: false, tint: [0.0; 4] });
    let (below, rest, above) = (picture(3, area), paint(&mut d), paint(&mut d));
    let small = picture(4, IRect::new(20, 30, 220, 170));
    for blend in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Erase] {
        let job = |place: Affine, opacity| Job {
            paper: [1.0; 4],
            ops: vec![
                draw(below.clone()),
                Op::Push { copy: false, place: None },
                draw(rest.clone()),
                Op::Push { copy: false, place: Some(place) },
                draw(small.clone()),
                Op::Pop { opacity: 1.0, blend: BlendMode::Normal, atop: false },
                Op::Pop { opacity, blend, atop: false },
                draw(above.clone()),
            ],
            ..Job::new(area)
        };
        rig.draw(&job(Affine::IDENTITY, 0.8));
        for i in 0..6 {
            let (x, y) = (d.roll(600) as f32, d.roll(500) as f32);
            let turn = Affine::rotate(if i % 2 == 0 { 0.0 } else { d.roll(6) as f32 });
            let now = job(turn.then(&Affine::translate(x, y)), if i == 4 { 0.5 } else { 0.8 });
            let partial = rig.draw(&now);
            let mut fresh = Rig::new(64 << 20).unwrap();
            assert_close(&partial, &fresh.draw(&now), 0, &format!("{blend:?}, move {i}"));
        }
        rig.draw(&job(Affine::translate(300.0, 300.0), 0.8));
        rig.draw(&job(Affine::translate(311.0, 296.0), 0.8));
        assert!(rig.gpu.stats.dirty * 4 < area.area(), "{} pixels", rig.gpu.stats.dirty);
        assert_eq!(rig.gpu.stats.uploads, 0);
    }
}

/// Numbers that are the same every time.
struct Dice(u32);

impl Dice {
    fn roll(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
        (self.0 >> 16) % n
    }
}

/// Paint of all kinds: flat, soft, with and without holes.
fn paint(d: &mut Dice) -> Arc<Image> {
    let (x, y) = (d.roll(400) as i32 - 60, d.roll(300) as i32 - 60);
    let r = IRect::new(x, y, x + 40 + d.roll(360) as i32, y + 40 + d.roll(300) as i32);
    let c = [d.roll(200) as u8, d.roll(200) as u8, d.roll(200) as u8];
    let flat = |a: u32| c.map(|c| (c as u32 * a / 255) as u8);
    let one = |[r, g, b]: [u8; 3], a: u32| [r, g, b, a as u8];
    match d.roll(4) {
        0 => Arc::new(Image::from_pixels(r, &vec![one(flat(255), 255); r.area()])),
        1 => Arc::new(Image::from_pixels(r, &vec![one(flat(140), 140); r.area()])),
        2 => {
            let shade = |i: usize| one([(i % 200) as u8, c[1], (i / 300 % 250) as u8], 255);
            Arc::new(Image::from_pixels(r, &(0..r.area()).map(shade).collect::<Vec<_>>()))
        }
        _ => picture(2 + d.roll(9), r),
    }
}

/// A stack of layers and folders, down to a few levels.
fn steps(d: &mut Dice, depth: u32, out: &mut Vec<Op>) {
    const MODES: [BlendMode; 6] = [
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Erase,
        BlendMode::Darken,
        BlendMode::Overlay,
        BlendMode::Difference,
    ];
    for _ in 0..2 + d.roll(4) {
        let blend = if d.roll(2) == 0 { BlendMode::Normal } else { MODES[d.roll(6) as usize] };
        let opacity = if d.roll(3) == 0 { 0.6 } else { 1.0 };
        let atop = d.roll(4) == 0;
        if depth < 3 && d.roll(3) == 0 {
            let copy = d.roll(4) == 0;
            out.push(Op::Push { copy, place: None });
            steps(d, depth + 1, out);
            let blend = if copy { BlendMode::PassThrough } else { blend };
            out.push(Op::Pop { opacity, blend, atop: atop && !copy });
        } else {
            out.push(Op::Draw(DrawItem { image: paint(d), opacity, blend, atop, tint: [0.0; 4] }));
        }
    }
}

fn on_cpu(job: &Job) -> Vec<Px> {
    let step = |o: &Op| match o {
        Op::Draw(d) => {
            Step::Draw { layer: 0, image: d.image.clone(), opacity: d.opacity, blend: d.blend, atop: d.atop }
        }
        Op::Push { copy, place } => Step::Push { copy: *copy, place: *place },
        Op::Pop { opacity, blend, atop } => Step::Pop { opacity: *opacity, blend: *blend, atop: *atop },
    };
    let paper = (job.paper[3] > 0.0).then(|| [job.paper[0], job.paper[1], job.paper[2]].map(|c| (c * 255.0) as u8));
    render::flatten(&job.ops.iter().map(step).collect::<Vec<_>>(), job.area, paper)
}

#[test]
fn any_stack_of_folders_looks_as_on_the_cpu() {
    let mut rig = rig!(64 << 20);
    let mut d = Dice(7);
    for n in 0..60 {
        let mut ops = Vec::new();
        steps(&mut d, 0, &mut ops);
        let paper = if n % 3 == 0 { [0.0; 4] } else { [1.0, 1.0, 0.6, 1.0] };
        let mut job = Job { ops, paper, ..Job::new(IRect::new(0, 0, 384, 256)) };
        assert_similar(&rig.draw(&job), &on_cpu(&job), &format!("stack {n}"));
        // And with one drawing changed, which only draws a part of it.
        let mut draws: Vec<_> =
            job.ops.iter_mut().filter_map(|o| if let Op::Draw(d) = o { Some(d) } else { None }).collect();
        let at = d.roll(draws.len() as u32) as usize;
        let mut image = (*draws[at].image).clone();
        image.update_tiles(IRect::new(130, 20, 140, 30), |_, px| px[..5000].fill([90, 0, 90, 255]));
        draws[at].image = Arc::new(image);
        assert_similar(&rig.draw(&job), &on_cpu(&job), &format!("stack {n}, changed"));
    }
}

#[test]
fn folders_that_do_not_overlap_take_a_few_passes() {
    let mut rig = rig!(64 << 20);
    let mut ops = Vec::new();
    let mut d = Dice(3);
    for n in 0..12 {
        ops.push(Op::Push { copy: false, place: None });
        for blend in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen] {
            // Each touches its neighbours.
            let r = IRect::new(n * 100, 10, n * 100 + 110, 100 + d.roll(50) as i32);
            let atop = blend != BlendMode::Normal;
            ops.push(Op::Draw(DrawItem { image: picture(5, r), opacity: 1.0, blend, atop, tint: [0.0; 4] }));
        }
        ops.push(Op::Pop { opacity: 0.8, blend: BlendMode::Normal, atop: false });
    }
    let job = Job { ops, paper: [1.0; 4], ..Job::new(IRect::new(0, 0, 1280, 256)) };
    assert_similar(&rig.draw(&job), &on_cpu(&job), "a row of folders");
    let s = rig.gpu.stats;
    assert!(s.passes <= 4, "{s:?}");
    assert_eq!(s.copied, 0, "{s:?}");
}

#[test]
fn what_cannot_be_seen_is_not_drawn() {
    let mut rig = rig!(64 << 20);
    let r = IRect::new(0, 0, 512, 512);
    let draw =
        |image| Op::Draw(DrawItem { image, opacity: 1.0, blend: BlendMode::Normal, atop: false, tint: [0.0; 4] });
    let noise = |k: usize| {
        let px: Vec<Px> = (0..r.area()).map(|i| [(i * k) as u8, (i / 7) as u8, 0, 255]).collect();
        Arc::new(Image::from_pixels(r, &px))
    };
    let mut ops: Vec<Op> = (1..10).map(|k| draw(noise(k))).collect();
    let job = Job { ops: ops.clone(), paper: [1.0; 4], ..Job::new(r) };
    assert_eq!(rig.draw(&job), on_cpu(&job));
    assert_eq!((rig.gpu.stats.uploads, rig.gpu.stats.tiles_drawn), (16, 16), "only the top one");
    // A flat colour needs nothing at all on the graphics card.
    ops.push(draw(Arc::new(Image::from_pixels(r, &vec![[9, 99, 9, 255]; r.area()]))));
    let job = Job { ops, ..job };
    assert_eq!(rig.draw(&job), on_cpu(&job));
    assert_eq!((rig.gpu.stats.uploads, rig.gpu.stats.tiles_drawn), (0, 16));
}

#[test]
fn played_frames_are_kept_as_they_are_on_screen() {
    let mut rig = rig!(64 << 20);
    let all = project(BlendMode::Multiply, None);
    let p = |n: u8| {
        let mut p = all.clone();
        p.shot_mut(0).layer_mut(1).opacity = n as f32 / 20.0;
        p
    };
    let (size, m) = ((320, 180), anima_core::geom::Affine::translate(-20.0, -30.0));
    let film = |n: u8, session, later: Option<u8>| {
        let v = |p: &Project| view(p, &m, 1.0, size);
        let later = later.map(|n| (job(&p(n)), v(&p(n))));
        let film = Some(Film { session, origin: (0.0, 0.0), size, later });
        CanvasCallback { job: job(&p(n)), film, view: v(&p(n)), finished: None }
    };
    let still = |n| CanvasCallback { film: None, ..film(n, 0, None) };
    let want: Vec<_> = (0..6).map(|n| rig.screen(&still(n), size)).collect();
    // The part of the screen without paper shows what was there before.
    let same = |a: &[[u8; 4]], b: &[[u8; 4]]| a.iter().zip(b).all(|(a, b)| b[3] == 0 || a == b);
    let passes = |rig: &Rig| rig.gpu.stats.passes;
    assert!(same(&rig.screen(&film(0, 1, None), size), &want[0]) && passes(&rig) > 0);
    // While it is shown again, the next one is made, and then it is there.
    assert!(same(&rig.screen(&film(0, 1, Some(1)), size), &want[0]) && passes(&rig) > 0);
    let got = rig.screen(&film(1, 1, None), size);
    assert_eq!(passes(&rig), 0);
    assert!(same(&got, &want[1]));
    // Changes in between do not matter.
    assert!(rig.screen(&still(4), size) == want[4]);
    assert!(same(&rig.screen(&film(0, 1, None), size), &want[0]) && passes(&rig) == 0);
    // There is only room for so many. They stay, and the others are shown all
    // the same.
    let small = (8 << 20) / (320 * 180 * 4);
    rig.gpu.frames = Frames::new(3 * 320 * 180 * 4);
    assert!(small > 3);
    for round in 0..2 {
        for n in 0..6 {
            assert!(same(&rig.screen(&film(n, 2, None), size), &want[n as usize]), "{n}");
            assert_eq!(passes(&rig) == 0, round == 1 && n < 3, "{round} {n}");
        }
    }
    assert!(rig.gpu.frames().lock().unwrap().full);
    // Until something else is played.
    for n in [5, 5, 4, 4] {
        assert!(same(&rig.screen(&film(n, 3, None), size), &want[n as usize]), "{n}");
    }
    assert_eq!(passes(&rig), 0);
}

/// What the processor does for each new frame of a large project. To run it:
/// `ANIMA_HEAVY=file cargo test --release -p anima-app heavy -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn heavy_project() {
    let mut rig = rig!(1 << 30);
    let file = std::env::var("ANIMA_HEAVY").expect("the project to measure");
    let p = anima_core::file::load(file.as_ref()).unwrap();
    let shot = &p.shots[0];
    for round in 0..3 {
        let mut all = Vec::new();
        for frame in 0..shot.range().end {
            let job = job_at(&p, frame);
            let mut enc = rig.device.create_command_encoder(&Default::default());
            let began = std::time::Instant::now();
            rig.gpu.compose(&rig.device, &rig.queue, &mut enc, &job);
            let ms = began.elapsed().as_secs_f32() * 1000.0;
            rig.queue.submit([enc.finish()]);
            rig.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            all.push((ms, rig.gpu.stats));
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (ms, s) = all[all.len() / 2];
        let up = s.uploads * anima_core::image::TILE_LEN * 4 / 1_000_000;
        println!("round {round}: {ms:.1} ms, worst {:.1}; {up} MB sent, {} passes", all[all.len() - 1].0, s.passes);
    }
}

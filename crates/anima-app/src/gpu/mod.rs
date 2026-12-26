//! GPU side of the viewport: composites the layer stack into a canvas-sized
//! texture and shows it through the view transform.
//!
//! Compositing is incremental. The previous frame's tile list is compared with
//! the new one and only the area that differs is redrawn, so painting costs
//! the same on one layer or fifty, at HD or 4K.

mod atlas;
mod frames;
mod plan;

use anima_core::geom::Affine;
use anima_core::render::Step;
use anima_core::{BlendMode, IRect, Image, Px};
use atlas::Atlas;
use bytemuck::{Pod, Zeroable};
use eframe::{egui_wgpu, wgpu};
use frames::Frames;
pub use frames::Kept;
pub use plan::needed;
use plan::{Inst, Pipe, Plan, Source, Start};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Tiles uploaded ahead of time per frame, to keep playback free of hitches.
const PREFETCH_TILES: usize = 96;

/// One drawing to composite.
#[derive(Clone)]
pub struct DrawItem {
    pub image: Arc<Image>,
    pub opacity: f32,
    pub blend: BlendMode,
    pub atop: bool,
    /// Colour and amount, used by the light table.
    pub tint: [f32; 4],
}

/// The owned version of [`Step`].
#[derive(Clone)]
pub enum Op {
    Draw(DrawItem),
    Push { copy: bool, place: Option<Affine> },
    Pop { opacity: f32, blend: BlendMode, atop: bool },
}

#[cfg(test)]
impl Job {
    /// An empty canvas without paper.
    pub fn new(area: IRect) -> Job {
        Job {
            area,
            sheet: area,
            paper: [0.0; 4],
            before: None,
            ops: Vec::new(),
            prefetch: Vec::new(),
            retired: Vec::new(),
        }
    }
}

impl From<&Step> for Op {
    fn from(s: &Step) -> Op {
        match *s {
            Step::Draw { ref image, opacity, blend, atop, .. } => {
                Op::Draw(DrawItem { image: image.clone(), opacity, blend, atop, tint: [0.0; 4] })
            }
            Step::Push { copy, place } => Op::Push { copy, place },
            Step::Pop { opacity, blend, atop } => Op::Pop { opacity, blend, atop },
        }
    }
}

/// A finished picture, worked out by the compositor.
pub struct Finished {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub px: Vec<Px>,
}

/// Everything needed to produce a canvas picture.
#[derive(Clone)]
pub struct Job {
    /// The part of the paper that is worked on: the canvas, and more if there
    /// is paint outside of it.
    pub area: IRect,
    /// Where the paper has a colour.
    pub sheet: IRect,
    /// Premultiplied paper colour.
    pub paper: [f32; 4],
    /// To see later what has changed: the canvas is copied before the first
    /// job that has a new number here, and the copy is kept as long as the
    /// number stays.
    pub before: Option<u64>,
    pub ops: Vec<Op>,
    /// Drawings that will be needed soon.
    pub prefetch: Vec<Arc<Image>>,
    /// Tile ids that will never be drawn again.
    pub retired: Vec<u64>,
}

impl Job {
    /// Tells pictures apart that look different, seen through `view` on
    /// `size` pixels.
    pub fn key(&self, view: &ViewUniform, size: (u32, u32)) -> u64 {
        let mut h = DefaultHasher::new();
        let corners = |r: IRect| (r.x0, r.y0, r.x1, r.y1);
        (corners(self.area), corners(self.sheet), size, self.paper.map(f32::to_bits)).hash(&mut h);
        bytemuck::bytes_of(view).hash(&mut h);
        for op in &self.ops {
            match op {
                Op::Draw(d) => {
                    (d.image.rev(), d.opacity.to_bits(), d.blend.index(), d.atop).hash(&mut h);
                    d.tint.map(f32::to_bits).hash(&mut h);
                }
                Op::Push { copy, place } => {
                    let place = place.map(|m| [m.a, m.b, m.c, m.d, m.e, m.f].map(f32::to_bits));
                    (1, copy, place).hash(&mut h);
                }
                Op::Pop { opacity, blend, atop } => (2, opacity.to_bits(), blend.index(), atop).hash(&mut h),
            }
        }
        h.finish()
    }
}

/// See the shader.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub struct ViewUniform {
    pub row0: [f32; 4],
    pub row1: [f32; 4],
    pub frame0: [f32; 4],
    pub frame1: [f32; 4],
    pub paper0: [f32; 4],
    pub paper1: [f32; 4],
    pub quad: [f32; 4],
    pub area: [f32; 4],
    pub inner: [f32; 4],
    pub before: [f32; 4],
    pub paper: [f32; 4],
    pub around: [f32; 4],
    pub zoom: f32,
    pub linear: f32,
    pub frame_size: [f32; 2],
    pub final_size: [f32; 2],
    pub final_zoom: f32,
    pub changes: f32,
}

pub fn corners(r: IRect) -> [f32; 4] {
    [r.x0, r.y0, r.x1, r.y1].map(|v| v as f32)
}

/// A canvas-sized texture that can be drawn to and sampled.
struct Level {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

struct Target {
    area: IRect,
    /// The canvas itself, and more for folders.
    levels: Vec<Level>,
    /// A copy of each level for blend modes to read, once one needs it. One
    /// would be enough if all drivers kept the order of copies and draws;
    /// Mesa 23's software renderer only does where one depends on the result
    /// of the other.
    backdrops: Vec<Option<Level>>,
    view_bind: wgpu::BindGroup,
}

/// The canvas as it was, and the finished picture.
struct Preview {
    before: Option<(u64, IRect, wgpu::Texture)>,
    finished: Option<(u64, wgpu::Texture)>,
    /// Joins the two with the shader. None if one has changed.
    bind: Option<wgpu::BindGroup>,
    /// Stands in for the one that is not there.
    nothing: wgpu::Texture,
}

/// What the last frame took. Only the tests look at it.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct Stats {
    pub uploads: usize,
    pub tiles_drawn: usize,
    pub dirty: usize,
    pub cache_bytes: usize,
    /// Pixels that are drawn, over and over for layers on top of each other.
    pub filled: usize,
    /// Pixels that are copied from one canvas to another.
    pub copied: usize,
    pub passes: usize,
    pub seconds: f32,
}

/// With `ANIMA_STATS=1`, says how much work the pictures were.
struct Report(Vec<Stats>, std::time::Instant);

impl Report {
    fn add(&mut self, s: Stats) {
        self.0.push(s);
        let n = self.0.len();
        if n < 120 && self.1.elapsed().as_secs() < 4 {
            return;
        }
        self.1 = std::time::Instant::now();
        let of = |f: &dyn Fn(&Stats) -> f32| {
            let mut all: Vec<f32> = self.0.iter().map(f).collect();
            all.sort_by(f32::total_cmp);
            (all.iter().sum::<f32>() / n as f32, all[n - 1])
        };
        let megapixels = |v: usize| v as f32 / 1e6;
        let ms = of(&|s| s.seconds * 1000.0);
        let new = self.0.iter().filter(|s| s.dirty > 0).count();
        let (up, fill) = (of(&|s| s.uploads as f32 / 16.0), of(&|s| megapixels(s.filled)));
        let (copy, passes) = (of(&|s| megapixels(s.copied)), of(&|s| s.passes as f32));
        eprintln!(
            "canvas, {new} of {n} new: {:.2} ms, worst {:.2}; upload {:.1} MB, worst {:.1}; draw {:.1} Mpx, worst {:.1}; \
             copy {:.1} Mpx, worst {:.1}; {:.1} passes, worst {:.0}; cache {} MB",
            ms.0, ms.1, up.0, up.1, fill.0, fill.1, copy.0, copy.1, passes.0, passes.1,
            s.cache_bytes >> 20,
        );
        self.0.clear();
    }
}

pub struct CanvasGpu {
    atlas: Atlas,
    view_layout: wgpu::BindGroupLayout,
    canvas_uniform: wgpu::Buffer,
    canvas_bind: wgpu::BindGroup,
    paper_uniform: wgpu::Buffer,
    paper_bind: wgpu::BindGroup,
    clear_bind: wgpu::BindGroup,
    view_uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    /// By [`Pipe`].
    pipes: [wgpu::RenderPipeline; Pipe::COUNT],
    /// For tiles that need no texture.
    nothing: wgpu::BindGroup,
    fill: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    show_final: wgpu::RenderPipeline,
    final_layout: wgpu::BindGroupLayout,
    linear_target: bool,
    target: Option<Target>,
    preview: Preview,
    show_kept: wgpu::RenderPipeline,
    frames: Frames,
    /// The one that is on screen.
    kept: Option<u64>,
    screen: wgpu::TextureFormat,
    last: Option<([f32; 4], IRect, Vec<Op>)>,
    /// Drawings that are known to be in the atlas.
    warm: HashSet<u64>,
    pub stats: Stats,
    report: Option<Report>,
}

pub fn texture_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn buffer(device: &wgpu::Device, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl CanvasGpu {
    /// The budgets are in bytes, for drawings and for frames that are played.
    pub fn new(device: &wgpu::Device, screen: wgpu::TextureFormat, budget: usize, frames: usize) -> Self {
        let atlas = Atlas::new(device, budget);
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
        };
        let canvas_layout = layout("canvas", &[uniform_entry(0)]);
        let backdrop_layout = atlas.layout().clone();
        let sampler_entry = wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let view_layout = layout("view", &[uniform_entry(0), texture_entry(1, true), sampler_entry]);
        let final_layout = layout("finished", &[texture_entry(0, true), texture_entry(1, true)]);

        let uniform = wgpu::BufferUsages::UNIFORM;
        let canvas_uniform = buffer(device, "canvas", 16, uniform);
        let paper_uniform = buffer(device, "paper", 16, uniform);
        let view_uniform = buffer(device, "view", size_of::<ViewUniform>() as u64, uniform);
        let bind = |buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &canvas_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
            })
        };
        let (canvas_bind, paper_bind) = (bind(&canvas_uniform), bind(&paper_uniform));
        // New buffers are full of zeros.
        let clear_bind = bind(&buffer(device, "clear", 16, uniform));

        let composite = device.create_shader_module(wgpu::include_wgsl!("composite.wgsl"));
        let view = device.create_shader_module(wgpu::include_wgsl!("view.wgsl"));
        let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32x4, 4 => Float32, 5 => Uint32, 6 => Float32x3, 7 => Float32x3];
        let tile_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Inst>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attributes,
        })];
        let pipeline = |label,
                        module: &wgpu::ShaderModule,
                        (vs, fs): (&str, &str),
                        buffers: &[Option<wgpu::VertexBufferLayout>],
                        groups: &[Option<&wgpu::BindGroupLayout>],
                        format,
                        blend| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vs),
                    buffers,
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        use wgpu::BlendFactor as F;
        let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let factors = |src_factor, dst_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        let state = |color, alpha| Some(wgpu::BlendState { color, alpha });
        let mix = factors(F::Constant, F::OneMinusConstant);
        let keep = factors(F::Zero, F::One);
        let below = factors(F::Zero, F::OneMinusSrcAlpha);
        let groups = [Some(&canvas_layout), Some(atlas.layout()), Some(&backdrop_layout)];
        // See the formulas in blend.rs.
        let pipes = Pipe::ALL.map(|p| {
            let (shader, blend) = match p {
                Pipe::Normal => ("fs_normal", over),
                Pipe::Atop => ("fs_normal", state(factors(F::DstAlpha, F::OneMinusSrcAlpha), keep)),
                Pipe::Multiply => ("fs_normal", state(factors(F::Dst, F::OneMinusSrcAlpha), keep)),
                Pipe::Screen => {
                    ("fs_normal", state(factors(F::One, F::OneMinusSrc), factors(F::One, F::OneMinusSrcAlpha)))
                }
                Pipe::ScreenAtop => ("fs_normal", state(factors(F::DstAlpha, F::OneMinusSrc), keep)),
                Pipe::Remove => ("fs_normal", state(below, below)),
                Pipe::Fade => ("fs_copy", state(mix, mix)),
                Pipe::Blend => ("fs_blend", None),
            };
            let groups = if p == Pipe::Blend { &groups[..] } else { &groups[..2] };
            pipeline("tiles", &composite, ("vs_tile", shader), &tile_buffers, groups, FORMAT, blend)
        });
        let groups = [Some(&canvas_layout), Some(&canvas_layout)];
        let fill = pipeline("paper", &composite, ("vs_fill", "fs_fill"), &[], &groups, FORMAT, None);
        let show = pipeline("view", &view, ("vs", "fs"), &[], &[Some(&view_layout)], screen, None);
        let groups = [Some(&view_layout), Some(&final_layout)];
        let show_final = pipeline("finished", &view, ("vs_final", "fs_final"), &[], &groups, screen, None);
        let show_kept = pipeline("kept", &view, ("vs_kept", "fs_kept"), &[], &groups, screen, None);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let nothing = texture(device, "nothing", (1, 1));
        let view = nothing.create_view(&Default::default());
        let entry = wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) };
        let nothing = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nothing"),
            layout: atlas.layout(),
            entries: &[entry],
        });
        Self {
            instances: buffer(device, "tiles", 4096 * size_of::<Inst>() as u64, wgpu::BufferUsages::VERTEX),
            atlas,
            view_layout,
            canvas_uniform,
            canvas_bind,
            paper_uniform,
            paper_bind,
            clear_bind,
            view_uniform,
            sampler,
            pipes,
            nothing,
            fill,
            show,
            show_final,
            final_layout,
            linear_target: screen.is_srgb(),
            target: None,
            preview: Preview { before: None, finished: None, bind: None, nothing: texture(device, "nothing", (1, 1)) },
            show_kept,
            frames: Frames::new(frames),
            kept: None,
            screen,
            last: None,
            warm: HashSet::new(),
            stats: Stats::default(),
            report: std::env::var_os("ANIMA_STATS").map(|_| Report(Vec::new(), std::time::Instant::now())),
        }
    }

    fn level(&self, device: &wgpu::Device, area: IRect) -> Level {
        let texture = texture(device, "canvas", (area.width() as u32, area.height() as u32));
        let view = texture.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas"),
            layout: self.atlas.layout(),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        Level { texture, view, bind }
    }

    fn resize(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, area: IRect) {
        if self.target.as_ref().is_some_and(|t| t.area == area) {
            return;
        }
        self.last = None;
        let canvas = self.level(device, area);
        let view_bind = self.view_bind(device, &self.view_uniform, &canvas);
        let size = [area.width() as f32, area.height() as f32, 0.0, 0.0];
        queue.write_buffer(&self.canvas_uniform, 0, bytemuck::bytes_of(&size));
        self.target = Some(Target { area, levels: vec![canvas], backdrops: vec![None], view_bind });
    }

    /// Keeps the canvas as it is before the changes of this job.
    fn remember(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, id: Option<u64>) {
        let p = &mut self.preview;
        if p.before.as_ref().map(|b| b.0) == id {
            return;
        }
        p.bind = None;
        let old = p.before.take();
        let (Some(id), Some(t)) = (id, &self.target) else { return };
        let from = &t.levels[0].texture;
        let copy = match old {
            Some((_, area, copy)) if area == t.area => copy,
            _ => texture(device, "before", (from.width(), from.height())),
        };
        encoder.copy_texture_to_texture(from.as_image_copy(), copy.as_image_copy(), from.size());
        p.before = Some((id, t.area, copy));
    }

    /// Sends a finished picture to the graphics card, if it is not there yet.
    fn finish(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, picture: Option<&Finished>) {
        let p = &mut self.preview;
        if p.finished.as_ref().map(|f| f.0) != picture.map(|f| f.id) {
            p.bind = None;
            let old = p.finished.take();
            if let Some(f) = picture {
                let fits = |t: &wgpu::Texture| (t.width(), t.height()) == (f.width, f.height);
                let to =
                    old.map(|o| o.1).filter(fits).unwrap_or_else(|| texture(device, "finished", (f.width, f.height)));
                queue.write_texture(
                    to.as_image_copy(),
                    f.px.as_flattened(),
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(f.width * 4), rows_per_image: None },
                    to.size(),
                );
                p.finished = Some((f.id, to));
            }
        }
        if let (None, Some((_, finished))) = (&p.bind, &p.finished) {
            let views =
                [finished, p.before.as_ref().map_or(&p.nothing, |b| &b.2)].map(|t| t.create_view(&Default::default()));
            p.bind = Some(pair(device, &self.final_layout, &views[0], &views[1]));
        }
    }

    /// Brings the canvas texture up to date with `job`.
    pub fn compose(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        job: &Job,
    ) {
        if job.area.is_empty() {
            return;
        }
        self.remember(device, encoder, job.before);
        self.resize(device, queue, job.area);
        self.atlas.begin();
        job.retired.iter().for_each(|id| self.atlas.release(*id));

        let dirty = match &self.last {
            Some((paper, sheet, last)) if *paper == job.paper && *sheet == job.sheet => {
                plan::changed_area(last, &job.ops, job.area)
            }
            _ => job.area,
        };
        self.stats = Stats { dirty: dirty.area(), ..Default::default() };
        let plan = (!dirty.is_empty()).then(|| plan::plan(job, dirty, &mut |t| self.atlas.get(device, t)));
        self.last = Some((job.paper, job.sheet, job.ops.clone()));

        self.warm_up(device, encoder, &job.prefetch);
        self.stats.uploads = self.atlas.uploads;
        self.stats.cache_bytes = self.atlas.bytes();
        if let Some(plan) = plan {
            plan.count(&mut self.stats);
            self.redraw(device, queue, encoder, job, dirty, &plan);
        }
    }

    /// Sends what is needed now, and what is needed soon with whatever time is
    /// left.
    fn warm_up(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, soon: &[Arc<Image>]) {
        let mut budget = PREFETCH_TILES.saturating_sub(self.atlas.uploads);
        for image in soon {
            if budget == 0 {
                break;
            }
            // Most of the time all of them are there already.
            if self.warm.contains(&image.rev()) {
                continue;
            }
            let new = image.tiles().filter(|(_, t)| t.color().is_none() && !self.atlas.contains(t.id()));
            let new: Vec<_> = new.take(budget).map(|(_, t)| t.clone()).collect();
            new.iter().for_each(|t| _ = self.atlas.get(device, t));
            budget -= new.len();
            if budget > 0 {
                self.warm.insert(image.rev());
            }
        }
        if self.atlas.upload(device, encoder) || soon.is_empty() {
            self.warm.clear();
        }
    }

    fn redraw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        job: &Job,
        dirty: IRect,
        plan: &Plan,
    ) {
        let bytes: &[u8] = bytemuck::cast_slice(&plan.inst);
        if bytes.len() as u64 > self.instances.size() {
            let size = (bytes.len() as u64).next_power_of_two();
            self.instances = buffer(device, "tiles", size, wgpu::BufferUsages::VERTEX);
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.instances, 0, bytes);
        }
        queue.write_buffer(&self.paper_uniform, 0, bytemuck::bytes_of(&job.paper));

        while self.target.as_ref().unwrap().levels.len() < plan.sheets {
            let level = self.level(device, job.area);
            let target = self.target.as_mut().unwrap();
            target.levels.push(level);
            target.backdrops.push(None);
        }
        for p in plan.passes.iter().filter(|p| matches!(p.start, Start::Backdrop(_))) {
            if self.target.as_ref().unwrap().backdrops[p.sheet].is_none() {
                let backdrop = self.level(device, job.area);
                self.target.as_mut().unwrap().backdrops[p.sheet] = Some(backdrop);
            }
        }

        let target = self.target.as_ref().unwrap();
        let backdrop = |sheet: usize| target.backdrops[sheet].as_ref().expect("it was made above");
        let origin = (job.area.x0, job.area.y0);
        let scissor =
            |r: IRect| ((r.x0 - origin.0) as u32, (r.y0 - origin.1) as u32, r.width() as u32, r.height() as u32);
        let copy = |encoder: &mut wgpu::CommandEncoder, from: &Level, to: &Level, part: IRect| {
            let (x, y, w, h) = scissor(part);
            let info = |texture| wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            };
            let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
            encoder.copy_texture_to_texture(info(&from.texture), info(&to.texture), extent);
        };
        for p in &plan.passes {
            let level = &target.levels[p.sheet];
            let clear = |c: [f32; 4]| {
                let [r, g, b, a] = c.map(|v| v as f64);
                wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a })
            };
            let mut paper = dirty.intersect(&job.sheet);
            let load = match p.start {
                Start::Paper if paper == job.area => {
                    paper = IRect::new(0, 0, 0, 0);
                    clear(job.paper)
                }
                Start::Paper if dirty == job.area => clear([0.0; 4]),
                Start::Clear => clear([0.0; 4]),
                Start::Copy(from, part) => {
                    copy(encoder, &target.levels[from], level, part);
                    wgpu::LoadOp::Load
                }
                Start::Backdrop(part) => {
                    copy(encoder, level, backdrop(p.sheet), part);
                    wgpu::LoadOp::Load
                }
                _ => wgpu::LoadOp::Load,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &level.view,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.canvas_bind, &[]);
            if p.start == Start::Paper {
                pass.set_pipeline(&self.fill);
                let bare = if load == wgpu::LoadOp::Load && paper != dirty { dirty } else { IRect::new(0, 0, 0, 0) };
                for (part, bind) in [(bare, &self.clear_bind), (paper, &self.paper_bind)] {
                    if !part.is_empty() {
                        let (x, y, w, h) = scissor(part);
                        pass.set_scissor_rect(x, y, w, h);
                        pass.set_bind_group(1, bind, &[]);
                        pass.draw(0..4, 0..1);
                    }
                }
            }
            pass.set_vertex_buffer(0, self.instances.slice(..));
            let mut last: Option<&plan::Draw> = None;
            for d in &p.draws {
                if last.is_none_or(|l| l.clip != d.clip) {
                    let (x, y, w, h) = scissor(d.clip);
                    pass.set_scissor_rect(x, y, w, h);
                }
                if last.is_none_or(|l| l.pipe != d.pipe) {
                    pass.set_pipeline(&self.pipes[d.pipe as usize]);
                    if d.pipe == Pipe::Blend {
                        pass.set_bind_group(2, &backdrop(p.sheet).bind, &[]);
                    }
                }
                if last.is_none_or(|l| l.source != d.source) {
                    let bind = match d.source {
                        Source::Any => &self.nothing,
                        Source::Page(n) => self.atlas.bind_group(n),
                        Source::Sheet(n) => &target.levels[n].bind,
                    };
                    pass.set_bind_group(1, bind, &[]);
                }
                if d.pipe == Pipe::Fade {
                    let k = d.fade as f64;
                    pass.set_blend_constant(wgpu::Color { r: k, g: k, b: k, a: k });
                }
                pass.draw(0..4, d.range.clone());
                last = Some(d);
            }
        }
    }

    /// Gets everything ready for [`CanvasGpu::show`]. Sends it off right away:
    /// what egui is asked to send is lost whenever the window cannot be seen,
    /// and macOS says so of every window that is new.
    fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, c: &CanvasCallback) {
        let began = std::time::Instant::now();
        self.kept = None;
        let mut encoder = device.create_command_encoder(&Default::default());
        match &c.film {
            Some(f) => self.play(device, queue, &mut encoder, c, f),
            None => {
                self.frames.rest();
                self.compose(device, queue, &mut encoder, &c.job);
            }
        }
        queue.submit([encoder.finish()]);
        self.stats.seconds = began.elapsed().as_secs_f32();
        if let Some(r) = &mut self.report {
            r.add(self.stats);
        }
        self.finish(device, queue, c.finished.as_deref());
        let mut view = ViewUniform { linear: self.linear_target as u32 as f32, ..c.view };
        if let Some((_, area, _)) = &self.preview.before {
            (view.before, view.changes) = (corners(*area), 1.0);
        }
        queue.write_buffer(&self.view_uniform, 0, bytemuck::bytes_of(&view));
    }

    /// Shows a frame that is kept, or makes it. Never makes more than one.
    fn play(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        c: &CanvasCallback,
        film: &Film,
    ) {
        self.frames.begin(film.session);
        let key = c.job.key(&c.view, film.size);
        let now = self.frames.touch(key);
        if !now {
            self.frames.time();
            self.compose(device, queue, encoder, &c.job);
            self.keep(device, encoder, key, &c.view, film);
        } else if let Some((job, view)) = film.later.as_ref().filter(|(j, v)| !self.frames.has(j.key(v, film.size))) {
            // What is written to buffers counts for all that is sent together,
            // so this has to go on its way first.
            let mut early = device.create_command_encoder(&Default::default());
            self.frames.time();
            self.compose(device, queue, &mut early, job);
            self.keep(device, &mut early, job.key(view, film.size), view, film);
            queue.submit([early.finish()]);
        } else {
            // There is time to send what the next ones need.
            self.atlas.begin();
            c.job.retired.iter().for_each(|id| self.atlas.release(*id));
            self.warm_up(device, encoder, &c.job.prefetch);
            let (uploads, cache_bytes) = (self.atlas.uploads, self.atlas.bytes());
            self.stats = Stats { uploads, cache_bytes, ..Default::default() };
        }
        self.kept = Some(key).filter(|k| self.frames.has(*k));
    }

    /// Keeps the canvas as it is on screen, if there is room for it.
    fn keep(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        key: u64,
        view: &ViewUniform,
        film: &Film,
    ) {
        let (Some(target), (w, h)) = (&self.target, film.size) else { return };
        if w == 0 || h == 0 || w.max(h) > device.limits().max_texture_dimension_2d {
            return;
        }
        let new = || {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("kept frame"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.screen,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let bind = pair(device, &self.final_layout, &view, &self.preview.nothing.create_view(&Default::default()));
            (view, bind)
        };
        if !self.frames.add(key, film.size, new) {
            return;
        }
        let mut view = ViewUniform { linear: self.linear_target as u32 as f32, ..*view };
        (view.row0[3], view.row1[3]) = film.origin;
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view of a kept frame"),
            size: size_of::<ViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: true,
        });
        uniform.slice(..).get_mapped_range_mut().expect("mapped").copy_from_slice(bytemuck::bytes_of(&view));
        uniform.unmap();
        let bind = self.view_bind(device, &uniform, &target.levels[0]);
        let frame = self.frames.get(key).expect("it was just added");
        // The colour around the paper, as the texture wants it.
        let [r, g, b, _] = view.around.map(|c| {
            let c = c as f64;
            match self.linear_target {
                true if c > 0.04045 => ((c + 0.055) / 1.055).powf(2.4),
                true => c / 12.92,
                false => c,
            }
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("kept frame"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &frame.view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.show);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..4, 0..1);
    }

    /// What is known about the frames that are kept.
    pub fn frames(&self) -> Arc<std::sync::Mutex<Kept>> {
        self.frames.kept.clone()
    }

    fn view_bind(&self, device: &wgpu::Device, uniform: &wgpu::Buffer, canvas: &Level) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &self.view_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&canvas.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    fn show(&self, pass: &mut wgpu::RenderPass, finished: bool) {
        let Some(target) = &self.target else { return };
        if let Some(frame) = self.kept.and_then(|k| self.frames.get(k)) {
            pass.set_pipeline(&self.show_kept);
            pass.set_bind_group(0, &target.view_bind, &[]);
            pass.set_bind_group(1, &frame.bind, &[]);
            pass.draw(0..4, 0..1);
            return;
        }
        pass.set_pipeline(&self.show);
        pass.set_bind_group(0, &target.view_bind, &[]);
        pass.draw(0..4, 0..1);
        if let (true, Some(bind)) = (finished, &self.preview.bind) {
            pass.set_pipeline(&self.show_final);
            pass.set_bind_group(1, bind, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    #[cfg(test)]
    pub fn canvas_texture(&self) -> Option<&wgpu::Texture> {
        self.target.as_ref().map(|t| &t.levels[0].texture)
    }
}

fn pair(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    a: &wgpu::TextureView,
    b: &wgpu::TextureView,
) -> wgpu::BindGroup {
    let entry = |binding, view| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) };
    let entries = &[entry(0, a), entry(1, b)];
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("finished"), layout, entries })
}

fn texture(device: &wgpu::Device, label: &str, size: (u32, u32)) -> wgpu::Texture {
    use wgpu::TextureUsages as U;
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC | U::COPY_DST,
        view_formats: &[],
    })
}

/// Says that frames are being played, and are worth keeping.
pub struct Film {
    /// Frames of an older session have to make room if necessary.
    pub session: u64,
    /// Where the canvas is on screen, and how large, in pixels.
    pub origin: (f32, f32),
    pub size: (u32, u32),
    /// A frame that will be needed soon, made if there is nothing else to do.
    pub later: Option<(Job, ViewUniform)>,
}

/// The egui paint callback that ties the above into the window.
pub struct CanvasCallback {
    pub job: Job,
    pub film: Option<Film>,
    pub view: ViewUniform,
    /// Shown over the canvas, in the frame.
    pub finished: Option<Arc<Finished>>,
}

impl egui_wgpu::CallbackTrait for CanvasCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(gpu) = resources.get_mut::<CanvasGpu>() {
            gpu.prepare(device, queue, self);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(gpu) = resources.get::<CanvasGpu>() {
            gpu.show(pass, self.finished.is_some());
        }
    }
}

#[cfg(test)]
mod tests;

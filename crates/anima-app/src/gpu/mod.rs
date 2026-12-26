//! GPU side of the viewport: composites the layer stack into a canvas-sized
//! texture and shows it through the view transform.
//!
//! Compositing is incremental. The previous frame's tile list is compared with
//! the new one and only the area that differs is redrawn, so painting costs
//! the same on one layer or fifty, at HD or 4K.

mod atlas;

use anima_core::image::{tile_rect, TileKey, TILE};
use anima_core::render::Step;
use anima_core::{BlendMode, IRect, Image};
use atlas::{Atlas, Slot};
use bytemuck::{Pod, Zeroable};
use eframe::{egui_wgpu, wgpu};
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
    Push { copy: bool },
    Pop { opacity: f32, blend: BlendMode, atop: bool },
}

impl From<&Step<'_>> for Op {
    fn from(s: &Step) -> Op {
        match *s {
            Step::Draw { image, opacity, blend, atop, .. } => {
                Op::Draw(DrawItem { image: image.clone(), opacity, blend, atop, tint: [0.0; 4] })
            }
            Step::Push { copy } => Op::Push { copy },
            Step::Pop { opacity, blend, atop } => Op::Pop { opacity, blend, atop },
        }
    }
}

/// Everything needed to produce a canvas picture.
#[derive(Clone, Default)]
pub struct Job {
    pub width: u32,
    pub height: u32,
    /// Premultiplied paper colour.
    pub paper: [f32; 4],
    pub ops: Vec<Op>,
    /// Drawings that will be needed soon.
    pub prefetch: Vec<Arc<Image>>,
    /// Tile ids that will never be drawn again.
    pub retired: Vec<u64>,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub struct ViewUniform {
    pub row0: [f32; 4],
    pub row1: [f32; 4],
    pub size: [f32; 2],
    pub zoom: f32,
    pub linear: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Inst {
    dst: [f32; 2],
    src: [f32; 2],
    size: [f32; 2],
    tint: [f32; 4],
    opacity: f32,
    mode: u32,
}

/// What was done for one op, to compare with the next frame.
#[derive(Clone, PartialEq)]
struct Done {
    /// Everything about the op except its tiles.
    params: (u8, f32, BlendMode, bool, [f32; 4]),
    tiles: Vec<(TileKey, u64)>,
}

impl Done {
    fn is_draw(&self) -> bool {
        self.params.0 == 0
    }
}

/// A canvas-sized texture that can be drawn to and sampled.
struct Level {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

struct Target {
    size: (u32, u32),
    /// The canvas itself, then one more per open folder.
    levels: Vec<Level>,
    /// A copy of each level for blend modes to read. One would be enough if
    /// all drivers kept the order of copies and draws; Mesa 23's software
    /// renderer only does where one depends on the result of the other.
    backdrops: Vec<Level>,
    view_bind: wgpu::BindGroup,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pipe {
    /// Premultiplied "over", done by the blend unit.
    Normal,
    /// The same, limited to where there is paint.
    Atop,
    /// Cross-fade by a constant.
    Fade,
    /// Everything else, computed in the shader from a copy of the target.
    Blend,
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Page(u32),
    Level(usize),
}

struct Draw {
    pipe: Pipe,
    source: Source,
    range: std::ops::Range<u32>,
    fade: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    /// First pass: fill the dirty area with paper.
    Paper,
    /// An empty folder canvas.
    Clear,
    /// Copy the parent canvas first.
    CopyParent,
    /// Copy this canvas to the backdrop first, for a `Blend` draw.
    CopyBackdrop,
    Load,
}

struct Pass {
    start: Start,
    level: usize,
    draws: Vec<Draw>,
}

/// What the last frame took. Only the tests look at it.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct Stats {
    pub uploads: usize,
    pub tiles_drawn: usize,
    pub dirty: usize,
    pub cache_bytes: usize,
}

pub struct CanvasGpu {
    atlas: Atlas,
    view_layout: wgpu::BindGroupLayout,
    canvas_uniform: wgpu::Buffer,
    canvas_bind: wgpu::BindGroup,
    paper_uniform: wgpu::Buffer,
    paper_bind: wgpu::BindGroup,
    view_uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    normal: wgpu::RenderPipeline,
    atop: wgpu::RenderPipeline,
    fade: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    linear_target: bool,
    target: Option<Target>,
    last: Option<([f32; 4], Vec<Done>)>,
    pub stats: Stats,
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
    pub fn new(device: &wgpu::Device, screen: wgpu::TextureFormat, budget_bytes: usize) -> Self {
        let atlas = Atlas::new(device, budget_bytes);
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

        let composite = device.create_shader_module(wgpu::include_wgsl!("composite.wgsl"));
        let view = device.create_shader_module(wgpu::include_wgsl!("view.wgsl"));
        let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32x4, 4 => Float32, 5 => Uint32];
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
        let within = Some(wgpu::BlendState {
            color: factors(F::DstAlpha, F::OneMinusSrcAlpha),
            alpha: factors(F::Zero, F::One),
        });
        let mix = factors(F::Constant, F::OneMinusConstant);
        let mix = Some(wgpu::BlendState { color: mix, alpha: mix });
        let groups = [Some(&canvas_layout), Some(atlas.layout())];
        let normal = pipeline("tiles", &composite, ("vs_tile", "fs_normal"), &tile_buffers, &groups, FORMAT, over);
        let atop =
            pipeline("clipped tiles", &composite, ("vs_tile", "fs_normal"), &tile_buffers, &groups, FORMAT, within);
        let fade = pipeline("fade", &composite, ("vs_tile", "fs_copy"), &tile_buffers, &groups, FORMAT, mix);
        let groups = [Some(&canvas_layout), Some(atlas.layout()), Some(&backdrop_layout)];
        let blend = pipeline("blend tiles", &composite, ("vs_tile", "fs_blend"), &tile_buffers, &groups, FORMAT, None);
        let groups = [Some(&canvas_layout), Some(&canvas_layout)];
        let fill = pipeline("paper", &composite, ("vs_fill", "fs_fill"), &[], &groups, FORMAT, None);
        let show = pipeline("view", &view, ("vs", "fs"), &[], &[Some(&view_layout)], screen, None);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            instances: buffer(device, "tiles", 4096 * size_of::<Inst>() as u64, wgpu::BufferUsages::VERTEX),
            atlas,
            view_layout,
            canvas_uniform,
            canvas_bind,
            paper_uniform,
            paper_bind,
            view_uniform,
            sampler,
            normal,
            atop,
            fade,
            blend,
            fill,
            show,
            linear_target: screen.is_srgb(),
            target: None,
            last: None,
            stats: Stats::default(),
        }
    }

    fn level(&self, device: &wgpu::Device, size: (u32, u32)) -> Level {
        use wgpu::TextureUsages as U;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC | U::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas"),
            layout: self.atlas.layout(),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        Level { texture, view, bind }
    }

    fn resize(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) {
        if self.target.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        self.last = None;
        let canvas = self.level(device, size);
        let backdrop = self.level(device, size);
        let view_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &self.view_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.view_uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&canvas.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        queue.write_buffer(&self.canvas_uniform, 0, bytemuck::bytes_of(&[size.0 as f32, size.1 as f32, 0.0, 0.0]));
        self.target = Some(Target { size, levels: vec![canvas], backdrops: vec![backdrop], view_bind });
    }

    /// Brings the canvas texture up to date with `job`.
    pub fn compose(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        job: &Job,
    ) {
        if job.width == 0 || job.height == 0 {
            return;
        }
        self.resize(device, queue, (job.width, job.height));
        self.atlas.begin();
        job.retired.iter().for_each(|id| self.atlas.release(*id));

        let canvas = IRect::from_size(job.width, job.height);
        let now: Vec<Done> = job
            .ops
            .iter()
            .map(|op| match op {
                Op::Draw(i) => Done {
                    params: (0, i.opacity, i.blend, i.atop, i.tint),
                    tiles: i
                        .image
                        .tiles()
                        .filter(|(k, _)| !tile_rect(*k).intersect(&canvas).is_empty())
                        .map(|(k, t)| (k, t.id()))
                        .collect(),
                },
                Op::Push { copy } => Done { params: (1, 0.0, BlendMode::Normal, *copy, [0.0; 4]), tiles: Vec::new() },
                Op::Pop { opacity, blend, atop } => {
                    Done { params: (2, *opacity, *blend, *atop, [0.0; 4]), tiles: Vec::new() }
                }
            })
            .collect();
        let dirty = match &self.last {
            Some((paper, last)) if *paper == job.paper => changed_area(last, &now, canvas).intersect(&canvas),
            _ => canvas,
        };
        self.stats = Stats { dirty: dirty.area(), ..Default::default() };
        if !dirty.is_empty() {
            self.redraw(device, queue, encoder, job, dirty);
        }
        self.last = Some((job.paper, now));

        // Warm the cache for upcoming frames with whatever time is left.
        let mut budget = PREFETCH_TILES.saturating_sub(self.atlas.uploads);
        'warm: for (_, t) in job.prefetch.iter().flat_map(|i| i.tiles()) {
            if budget == 0 {
                break 'warm;
            }
            if !self.atlas.contains(t.id()) {
                budget -= 1;
            }
            self.atlas.get(device, queue, t);
        }
        self.stats.uploads = self.atlas.uploads;
        self.stats.cache_bytes = self.atlas.bytes();
    }

    fn redraw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        job: &Job,
        dirty: IRect,
    ) {
        let mut inst: Vec<Inst> = Vec::new();
        let mut passes = vec![Pass { start: Start::Paper, level: 0, draws: Vec::new() }];
        // What erasing reveals on each open canvas.
        let mut floor = vec![job.paper];
        for op in &job.ops {
            let level = floor.len() - 1;
            match op {
                Op::Push { copy } => {
                    let start = if *copy { Start::CopyParent } else { Start::Clear };
                    passes.push(Pass { start, level: level + 1, draws: Vec::new() });
                    floor.push(if *copy { floor[level] } else { [0.0; 4] });
                }
                Op::Pop { opacity, blend, atop } => {
                    floor.pop();
                    let pipe = pipe_for(*blend, *atop);
                    let start = if pipe == Pipe::Blend { Start::CopyBackdrop } else { Start::Load };
                    let at = inst.len() as u32;
                    inst.push(Inst {
                        dst: [0.0; 2],
                        src: [0.0; 2],
                        size: [job.width as f32, job.height as f32],
                        tint: if *blend == BlendMode::Erase { floor[level - 1] } else { [0.0; 4] },
                        opacity: *opacity,
                        mode: blend.index() | if *atop { ATOP } else { 0 },
                    });
                    let draw = Draw { pipe, source: Source::Level(level), range: at..at + 1, fade: *opacity };
                    passes.push(Pass { start, level: level - 1, draws: vec![draw] });
                }
                Op::Draw(item) => {
                    let mut tiles: Vec<(Slot, TileKey)> = item
                        .image
                        .tiles()
                        .filter(|(k, _)| !tile_rect(*k).intersect(&dirty).is_empty())
                        .map(|(k, t)| (self.atlas.get(device, queue, t), k))
                        .collect();
                    if tiles.is_empty() {
                        continue;
                    }
                    tiles.sort_unstable_by_key(|(s, _)| s.page);
                    let pipe = pipe_for(item.blend, item.atop);
                    if pipe == Pipe::Blend {
                        passes.push(Pass { start: Start::CopyBackdrop, level, draws: Vec::new() });
                    }
                    let draws = &mut passes.last_mut().unwrap().draws;
                    for (slot, key) in tiles {
                        let at = inst.len() as u32;
                        let source = Source::Page(slot.page);
                        match draws.last_mut() {
                            Some(d) if d.source == source && d.pipe == pipe => d.range.end = at + 1,
                            _ => draws.push(Draw { pipe, source, range: at..at + 1, fade: 1.0 }),
                        }
                        inst.push(Inst {
                            dst: [(key.0 * TILE) as f32, (key.1 * TILE) as f32],
                            src: slot.origin(),
                            size: [TILE as f32; 2],
                            tint: if item.blend == BlendMode::Erase { floor[level] } else { item.tint },
                            opacity: item.opacity,
                            mode: item.blend.index() | if item.atop { ATOP } else { 0 },
                        });
                    }
                }
            }
        }
        self.stats.tiles_drawn = inst.len();
        let bytes: &[u8] = bytemuck::cast_slice(&inst);
        if bytes.len() as u64 > self.instances.size() {
            let size = (bytes.len() as u64).next_power_of_two();
            self.instances = buffer(device, "tiles", size, wgpu::BufferUsages::VERTEX);
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.instances, 0, bytes);
        }
        queue.write_buffer(&self.paper_uniform, 0, bytemuck::bytes_of(&job.paper));

        let size = (job.width, job.height);
        while self.target.as_ref().unwrap().levels.len() <= passes.iter().map(|p| p.level).max().unwrap_or(0) {
            let (level, backdrop) = (self.level(device, size), self.level(device, size));
            let target = self.target.as_mut().unwrap();
            target.levels.push(level);
            target.backdrops.push(backdrop);
        }

        let target = self.target.as_ref().unwrap();
        let (x, y) = (dirty.x0 as u32, dirty.y0 as u32);
        let (w, h) = (dirty.width() as u32, dirty.height() as u32);
        let copy = |encoder: &mut wgpu::CommandEncoder, from: &Level, to: &Level| {
            let info = |texture| wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            };
            let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
            encoder.copy_texture_to_texture(info(&from.texture), info(&to.texture), extent);
        };
        for p in &passes {
            if p.start == Start::Load && p.draws.is_empty() {
                continue;
            }
            let level = &target.levels[p.level];
            match p.start {
                Start::CopyParent => copy(encoder, &target.levels[p.level - 1], level),
                Start::CopyBackdrop => copy(encoder, level, &target.backdrops[p.level]),
                _ => {}
            }
            let load = match p.start {
                Start::Clear => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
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
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(0, &self.canvas_bind, &[]);
            if p.start == Start::Paper {
                pass.set_pipeline(&self.fill);
                pass.set_bind_group(1, &self.paper_bind, &[]);
                pass.draw(0..4, 0..1);
            }
            pass.set_vertex_buffer(0, self.instances.slice(..));
            for d in &p.draws {
                pass.set_pipeline(match d.pipe {
                    Pipe::Normal => &self.normal,
                    Pipe::Atop => &self.atop,
                    Pipe::Fade => &self.fade,
                    Pipe::Blend => &self.blend,
                });
                pass.set_bind_group(
                    1,
                    match d.source {
                        Source::Page(n) => self.atlas.bind_group(n),
                        Source::Level(n) => &target.levels[n].bind,
                    },
                    &[],
                );
                match d.pipe {
                    Pipe::Blend => pass.set_bind_group(2, &target.backdrops[p.level].bind, &[]),
                    Pipe::Fade => {
                        let k = d.fade as f64;
                        pass.set_blend_constant(wgpu::Color { r: k, g: k, b: k, a: k });
                    }
                    _ => {}
                }
                pass.draw(0..4, d.range.clone());
            }
        }
    }

    #[cfg(test)]
    pub fn canvas_texture(&self) -> Option<&wgpu::Texture> {
        self.target.as_ref().map(|t| &t.levels[0].texture)
    }
}

/// Must match the constant in the shader.
const ATOP: u32 = 256;

fn pipe_for(blend: BlendMode, atop: bool) -> Pipe {
    match blend {
        BlendMode::PassThrough => Pipe::Fade,
        BlendMode::Normal if atop => Pipe::Atop,
        BlendMode::Normal => Pipe::Normal,
        _ => Pipe::Blend,
    }
}

/// Union of all tiles that differ between two frames.
fn changed_area(a: &[Done], b: &[Done], canvas: IRect) -> IRect {
    let none = IRect::new(0, 0, 0, 0);
    let all = |d: &Done| d.tiles.iter().fold(none, |r, (k, _)| r.union(&tile_rect(*k)));
    let mut out = none;
    for i in 0..a.len().max(b.len()) {
        match (a.get(i), b.get(i)) {
            (Some(a), Some(b)) if a.params == b.params => {
                // Both lists are sorted by key: walk them together.
                let (mut i, mut j) = (0, 0);
                while i < a.tiles.len() || j < b.tiles.len() {
                    let (x, y) = (a.tiles.get(i), b.tiles.get(j));
                    let key = match (x, y) {
                        (Some(x), Some(y)) if x == y => {
                            i += 1;
                            j += 1;
                            continue;
                        }
                        (Some(x), Some(y)) => x.0.min(y.0),
                        (Some(x), None) => x.0,
                        (None, Some(y)) => y.0,
                        (None, None) => break,
                    };
                    i += x.is_some_and(|x| x.0 == key) as usize;
                    j += y.is_some_and(|y| y.0 == key) as usize;
                    out = out.union(&tile_rect(key));
                }
            }
            // A folder changed; its area is not tracked.
            (a, b) if [a, b].into_iter().flatten().any(|d| !d.is_draw()) => return canvas,
            (a, b) => out = [a, b].into_iter().flatten().fold(out, |r, d| r.union(&all(d))),
        }
    }
    out
}

/// The egui paint callback that ties the above into the window.
pub struct CanvasCallback {
    pub job: Job,
    pub view: ViewUniform,
}

impl egui_wgpu::CallbackTrait for CanvasCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(gpu) = resources.get_mut::<CanvasGpu>() {
            gpu.compose(device, queue, encoder, &self.job);
            let view = ViewUniform { linear: gpu.linear_target as u32 as f32, ..self.view };
            queue.write_buffer(&gpu.view_uniform, 0, bytemuck::bytes_of(&view));
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(gpu) = resources.get::<CanvasGpu>() else {
            return;
        };
        let Some(target) = &gpu.target else { return };
        pass.set_pipeline(&gpu.show);
        pass.set_bind_group(0, &target.view_bind, &[]);
        pass.draw(0..4, 0..1);
    }
}

#[cfg(test)]
mod tests;

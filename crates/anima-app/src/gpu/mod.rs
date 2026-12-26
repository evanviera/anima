//! GPU side of the viewport: composites the layer stack into a canvas-sized
//! texture and shows it through the view transform.
//!
//! Compositing is incremental. The previous frame's tile list is compared with
//! the new one and only the area that differs is redrawn, so painting costs
//! the same on one layer or fifty, at HD or 4K.

mod atlas;

use anima_core::geom::Affine;
use anima_core::image::{tile_rect, TileKey};
use anima_core::render::Step;
use anima_core::{BlendMode, IRect, Image, Px};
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

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Inst {
    dst: [f32; 2],
    src: [f32; 2],
    size: [f32; 2],
    tint: [f32; 4],
    opacity: f32,
    mode: u32,
    /// From the canvas to a source that is moved.
    back: [f32; 6],
}

/// What was done for one op, to compare with the next frame.
#[derive(Clone, PartialEq)]
struct Done {
    /// Everything about the op except its tiles.
    params: (u8, f32, BlendMode, bool, [f32; 4]),
    /// Where it takes what comes next.
    place: Option<Affine>,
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
    area: IRect,
    /// The canvas itself, then one more per open folder.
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
    /// The part of this level that is worked on.
    dirty: IRect,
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
    clear_bind: wgpu::BindGroup,
    view_uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    normal: wgpu::RenderPipeline,
    atop: wgpu::RenderPipeline,
    fade: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    show_final: wgpu::RenderPipeline,
    final_layout: wgpu::BindGroupLayout,
    linear_target: bool,
    target: Option<Target>,
    preview: Preview,
    last: Option<([f32; 4], IRect, Vec<Done>)>,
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
        let groups = [Some(&view_layout), Some(&final_layout)];
        let show_final = pipeline("finished", &view, ("vs_final", "fs_final"), &[], &groups, screen, None);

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
            clear_bind,
            view_uniform,
            sampler,
            normal,
            atop,
            fade,
            blend,
            fill,
            show,
            show_final,
            final_layout,
            linear_target: screen.is_srgb(),
            target: None,
            preview: Preview { before: None, finished: None, bind: None, nothing: texture(device, "nothing", (1, 1)) },
            last: None,
            stats: Stats::default(),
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
        let view_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &self.view_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.view_uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&canvas.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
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
            let entry = |binding: u32| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(&views[binding as usize]),
            };
            p.bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("finished"),
                layout: &self.final_layout,
                entries: &[entry(0), entry(1)],
            }));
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

        let canvas = job.area;
        let now: Vec<Done> = job
            .ops
            .iter()
            .map(|op| match op {
                Op::Draw(i) => Done {
                    params: (0, i.opacity, i.blend, i.atop, i.tint),
                    place: None,
                    tiles: i
                        .image
                        .tiles()
                        .filter(|(k, _)| !tile_rect(*k).intersect(&canvas).is_empty())
                        .map(|(k, t)| (k, t.id()))
                        .collect(),
                },
                Op::Push { copy, place } => {
                    let params = (1, 0.0, BlendMode::Normal, *copy, [0.0; 4]);
                    Done { params, place: *place, tiles: Vec::new() }
                }
                Op::Pop { opacity, blend, atop } => {
                    Done { params: (2, *opacity, *blend, *atop, [0.0; 4]), place: None, tiles: Vec::new() }
                }
            })
            .collect();
        let dirty = match &self.last {
            Some((paper, sheet, last)) if *paper == job.paper && *sheet == job.sheet => {
                changed_area(last, &now, canvas).intersect(&canvas)
            }
            _ => canvas,
        };
        self.stats = Stats { dirty: dirty.area(), ..Default::default() };
        if !dirty.is_empty() {
            self.redraw(device, queue, encoder, job, dirty);
        }
        self.last = Some((job.paper, job.sheet, now));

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
        let mut passes = vec![Pass { start: Start::Paper, level: 0, dirty, draws: Vec::new() }];
        let mut open = vec![Open { floor: job.paper, dirty, paint: job.area, place: None }];
        let origin = (job.area.x0, job.area.y0);
        let place =
            |r: IRect| ([(r.x0 - origin.0) as f32, (r.y0 - origin.1) as f32], [r.width() as f32, r.height() as f32]);
        for op in &job.ops {
            let level = open.len() - 1;
            let dirty = open[level].dirty;
            match op {
                Op::Push { copy, place } => {
                    let start = if *copy { Start::CopyParent } else { Start::Clear };
                    let floor = if *copy { open[level].floor } else { [0.0; 4] };
                    let none = IRect::new(0, 0, 0, 0);
                    let dirty = place.map_or(dirty, |m| m.invert().map_or(none, |b| source(&b, dirty)));
                    let dirty = dirty.intersect(&job.area);
                    passes.push(Pass { start, level: level + 1, dirty, draws: Vec::new() });
                    open.push(Open { floor, dirty, paint: if *copy { job.area } else { none }, place: *place });
                }
                Op::Pop { opacity, blend, atop } => {
                    let done = open.pop().expect("groups are complete");
                    let below = &mut open[level - 1];
                    let pipe = pipe_for(*blend, *atop);
                    let start = if pipe == Pipe::Blend { Start::CopyBackdrop } else { Start::Load };
                    let at = inst.len() as u32;
                    // Something moved only covers where it ends up.
                    let (mut to, mut back, mut mode) = (job.area, [0.0; 6], blend.index());
                    if *atop {
                        mode |= ATOP;
                    }
                    if let Some(m) = done.place {
                        to = target_of(&m, done.paint).intersect(&job.area);
                        let (x, y) = (origin.0 as f32, origin.1 as f32);
                        let local = Affine::translate(x, y).then(&m).then(&Affine::translate(-x, -y));
                        match local.invert() {
                            Some(b) => back = [b.a, b.c, b.e, b.b, b.d, b.f],
                            None => to = IRect::new(0, 0, 0, 0),
                        }
                        mode |= MOVED;
                    }
                    below.paint = below.paint.union(&if done.place.is_some() { to } else { done.paint });
                    if !to.is_empty() {
                        for (r, bare) in parts(to, job.sheet, *blend) {
                            let (dst, size) = place(r);
                            let tint = if *blend == BlendMode::Erase && !bare { below.floor } else { [0.0; 4] };
                            inst.push(Inst { dst, src: dst, size, tint, opacity: *opacity, mode, back });
                        }
                    }
                    let range = at..inst.len() as u32;
                    let draw = Draw { pipe, source: Source::Level(level), range, fade: *opacity };
                    passes.push(Pass { start, level: level - 1, dirty: below.dirty, draws: vec![draw] });
                }
                Op::Draw(item) => {
                    let paint = &mut open[level].paint;
                    *paint = paint.union(&item.image.tile_bounds().intersect(&job.area));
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
                        passes.push(Pass { start: Start::CopyBackdrop, level, dirty, draws: Vec::new() });
                    }
                    let draws = &mut passes.last_mut().unwrap().draws;
                    for (slot, key) in tiles {
                        let tile = tile_rect(key);
                        for (r, bare) in parts(tile, job.sheet, item.blend) {
                            let at = inst.len() as u32;
                            let source = Source::Page(slot.page);
                            match draws.last_mut() {
                                Some(d) if d.source == source && d.pipe == pipe => d.range.end = at + 1,
                                _ => draws.push(Draw { pipe, source, range: at..at + 1, fade: 1.0 }),
                            }
                            let ((dst, size), src) = (place(r), slot.origin());
                            inst.push(Inst {
                                dst,
                                src: [src[0] + (r.x0 - tile.x0) as f32, src[1] + (r.y0 - tile.y0) as f32],
                                size,
                                tint: match item.blend {
                                    BlendMode::Erase if bare => [0.0; 4],
                                    BlendMode::Erase => open[level].floor,
                                    _ => item.tint,
                                },
                                opacity: item.opacity,
                                mode: item.blend.index() | if item.atop { ATOP } else { 0 },
                                back: [0.0; 6],
                            });
                        }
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

        while self.target.as_ref().unwrap().levels.len() <= passes.iter().map(|p| p.level).max().unwrap_or(0) {
            let level = self.level(device, job.area);
            let target = self.target.as_mut().unwrap();
            target.levels.push(level);
            target.backdrops.push(None);
        }
        for p in passes.iter().filter(|p| p.start == Start::CopyBackdrop) {
            if self.target.as_ref().unwrap().backdrops[p.level].is_none() {
                let backdrop = self.level(device, job.area);
                self.target.as_mut().unwrap().backdrops[p.level] = Some(backdrop);
            }
        }

        let target = self.target.as_ref().unwrap();
        let backdrop = |level: usize| target.backdrops[level].as_ref().expect("it was made above");
        let scissor = |r: IRect| {
            // There has to be something.
            let r = if r.is_empty() { IRect::new(origin.0, origin.1, origin.0 + 1, origin.1 + 1) } else { r };
            ((r.x0 - origin.0) as u32, (r.y0 - origin.1) as u32, r.width() as u32, r.height() as u32)
        };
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
        for p in &passes {
            if p.start == Start::Load && p.draws.is_empty() {
                continue;
            }
            let level = &target.levels[p.level];
            match p.start {
                Start::CopyParent => copy(encoder, &target.levels[p.level - 1], level, p.dirty),
                Start::CopyBackdrop => copy(encoder, level, backdrop(p.level), p.dirty),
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
            let (x, y, w, h) = scissor(p.dirty);
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(0, &self.canvas_bind, &[]);
            if p.start == Start::Paper {
                pass.set_pipeline(&self.fill);
                let paper = dirty.intersect(&job.sheet);
                if paper != dirty {
                    pass.set_bind_group(1, &self.clear_bind, &[]);
                    pass.draw(0..4, 0..1);
                }
                if !paper.is_empty() {
                    let (x, y, w, h) = scissor(paper);
                    pass.set_scissor_rect(x, y, w, h);
                    pass.set_bind_group(1, &self.paper_bind, &[]);
                    pass.draw(0..4, 0..1);
                }
                pass.set_scissor_rect(x, y, w, h);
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
                    Pipe::Blend => pass.set_bind_group(2, &backdrop(p.level).bind, &[]),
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

    /// Gets everything ready for [`CanvasGpu::show`].
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        c: &CanvasCallback,
    ) {
        self.compose(device, queue, encoder, &c.job);
        self.finish(device, queue, c.finished.as_deref());
        let mut view = ViewUniform { linear: self.linear_target as u32 as f32, ..c.view };
        if let Some((_, area, _)) = &self.preview.before {
            (view.before, view.changes) = (corners(*area), 1.0);
        }
        queue.write_buffer(&self.view_uniform, 0, bytemuck::bytes_of(&view));
    }

    fn show(&self, pass: &mut wgpu::RenderPass, finished: bool) {
        let Some(target) = &self.target else { return };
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

/// A canvas that is being drawn on.
struct Open {
    /// What erasing reveals on it, where there is paper.
    floor: [f32; 4],
    /// The part that is worked on.
    dirty: IRect,
    /// Where there may be anything.
    paint: IRect,
    /// Where it goes when it is done.
    place: Option<Affine>,
}

/// Everything that counts for the pixels in `to`. `back` leads to the source.
fn source(back: &Affine, to: IRect) -> IRect {
    let shrink = back.a.hypot(back.c).max(back.b.hypot(back.d)).clamp(1.0, 1e4);
    back.map_rect(&to).inflate(4 * shrink.ceil() as i32 + 2)
}

/// Where the pixels in `from` end up, with all that they have an effect on.
fn target_of(m: &Affine, from: IRect) -> IRect {
    m.map_rect(&from.inflate(2)).inflate(3)
}

/// The part of the paper that has to be worked on for all that is drawn, and
/// for what is seen of it in `view`.
pub fn needed(ops: &[Op], view: IRect) -> IRect {
    let none = IRect::new(0, 0, 0, 0);
    let mut out = none;
    let mut open: Vec<(IRect, Option<Affine>)> = vec![(none, None)];
    for op in ops {
        match op {
            Op::Draw(d) => {
                let r = d.image.tile_bounds();
                let top = open.last_mut().expect("there is always one");
                top.0 = top.0.union(&r);
                out = out.union(&r);
            }
            Op::Push { place, .. } => open.push((none, *place)),
            Op::Pop { .. } => {
                let (r, place) = open.pop().expect("groups are complete");
                let last = open.last_mut().expect("groups are complete");
                let to = place.map_or(r, |m| target_of(&m, r).intersect(&view));
                last.0 = last.0.union(&to);
                out = out.union(&to);
            }
        }
    }
    out
}

/// Splits what is erased where the paper ends, as something else shows on the
/// other side. True for parts without paper.
fn parts(r: IRect, sheet: IRect, blend: BlendMode) -> Vec<(IRect, bool)> {
    let paper = r.intersect(&sheet);
    if blend != BlendMode::Erase || paper == r {
        return vec![(r, false)];
    }
    if paper.is_empty() {
        return vec![(r, true)];
    }
    let around = [
        IRect::new(r.x0, r.y0, r.x1, paper.y0),
        IRect::new(r.x0, paper.y1, r.x1, r.y1),
        IRect::new(r.x0, paper.y0, paper.x0, paper.y1),
        IRect::new(paper.x1, paper.y0, r.x1, paper.y1),
    ];
    let mut out: Vec<_> = around.into_iter().filter(|r| !r.is_empty()).map(|r| (r, true)).collect();
    out.push((paper, false));
    out
}

/// Must match the constants in the shader.
const ATOP: u32 = 256;
const MOVED: u32 = 512;

fn pipe_for(blend: BlendMode, atop: bool) -> Pipe {
    match blend {
        BlendMode::PassThrough => Pipe::Fade,
        BlendMode::Normal if atop => Pipe::Atop,
        BlendMode::Normal => Pipe::Normal,
        _ => Pipe::Blend,
    }
}

/// Union of all tiles that differ between two frames, where they are seen.
fn changed_area(a: &[Done], b: &[Done], canvas: IRect) -> IRect {
    let none = IRect::new(0, 0, 0, 0);
    let mut out = none;
    // The way from each open canvas to the lowest one.
    let mut open: Vec<Option<Affine>> = vec![None];
    for i in 0..a.len().max(b.len()) {
        let seen = |r: IRect| open[open.len() - 1].map_or(r, |m| target_of(&m, r));
        match (a.get(i), b.get(i)) {
            (Some(a), Some(b)) if a.params == b.params && a.place == b.place => {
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
                    out = out.union(&seen(tile_rect(key)));
                }
                match a.params.0 {
                    1 => open.push(anima_core::motion::join(a.place, open[open.len() - 1])),
                    2 => {
                        open.pop();
                    }
                    _ => {}
                }
            }
            // A folder changed; its area is not tracked.
            (a, b) if [a, b].into_iter().flatten().any(|d| !d.is_draw()) => return canvas,
            (a, b) => {
                let tiles = [a, b].into_iter().flatten().flat_map(|d| &d.tiles);
                out = tiles.fold(out, |r, (k, _)| r.union(&seen(tile_rect(*k))));
            }
        }
    }
    out
}

/// The egui paint callback that ties the above into the window.
pub struct CanvasCallback {
    pub job: Job,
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
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(gpu) = resources.get_mut::<CanvasGpu>() {
            gpu.prepare(device, queue, encoder, self);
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

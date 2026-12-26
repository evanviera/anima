//! GPU side of the viewport: composites the layer stack into a canvas-sized
//! texture and shows it through the view transform.
//!
//! Compositing is incremental. The previous frame's tile list is compared with
//! the new one and only the area that differs is redrawn, so painting costs
//! the same on one layer or fifty, at HD or 4K.

mod atlas;

use anima_core::image::{tile_rect, TileKey, TILE};
use anima_core::{IRect, Image};
use atlas::{Atlas, Slot};
use bytemuck::{Pod, Zeroable};
use eframe::{egui_wgpu, wgpu};
use std::sync::Arc;

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Tiles uploaded ahead of time per frame, to keep playback free of hitches.
const PREFETCH_TILES: usize = 96;

/// One drawing to composite, bottom to top.
#[derive(Clone)]
pub struct DrawItem {
    pub image: Arc<Image>,
    pub opacity: f32,
    /// `BlendMode::index()`
    pub mode: u32,
    /// Colour and amount, used by the light table.
    pub tint: [f32; 4],
}

/// Everything needed to produce a canvas picture.
#[derive(Clone, Default)]
pub struct Job {
    pub width: u32,
    pub height: u32,
    /// Premultiplied paper colour.
    pub paper: [f32; 4],
    pub items: Vec<DrawItem>,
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
    tint: [f32; 4],
    opacity: f32,
    mode: u32,
}

/// What was drawn for one item, to compare with the next frame.
#[derive(Clone, PartialEq)]
struct Drawn {
    opacity: f32,
    mode: u32,
    tint: [f32; 4],
    tiles: Vec<(TileKey, u64)>,
}

struct Target {
    size: (u32, u32),
    canvas: wgpu::Texture,
    canvas_view: wgpu::TextureView,
    backdrop: wgpu::Texture,
    backdrop_bind: wgpu::BindGroup,
    view_bind: wgpu::BindGroup,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub uploads: usize,
    pub tiles_drawn: usize,
    pub dirty: usize,
    pub cache_bytes: usize,
}

pub struct CanvasGpu {
    atlas: Atlas,
    canvas_layout: wgpu::BindGroupLayout,
    view_layout: wgpu::BindGroupLayout,
    canvas_uniform: wgpu::Buffer,
    canvas_bind: wgpu::BindGroup,
    paper_uniform: wgpu::Buffer,
    paper_bind: wgpu::BindGroup,
    view_uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    normal: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    linear_target: bool,
    target: Option<Target>,
    last: Option<([f32; 4], Vec<Drawn>)>,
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
        let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32, 4 => Uint32];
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
        let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let groups = [Some(&canvas_layout), Some(atlas.layout())];
        let normal = pipeline("tiles", &composite, ("vs_tile", "fs_normal"), &tile_buffers, &groups, FORMAT, over);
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
            canvas_layout,
            view_layout,
            canvas_uniform,
            canvas_bind,
            paper_uniform,
            paper_bind,
            view_uniform,
            sampler,
            normal,
            blend,
            fill,
            show,
            linear_target: screen.is_srgb(),
            target: None,
            last: None,
            stats: Stats::default(),
        }
    }

    fn resize(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) {
        if self.target.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        self.last = None;
        let make = |label, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let canvas = make("canvas", wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        let backdrop = make("backdrop", wgpu::TextureUsages::COPY_DST);
        let canvas_view = canvas.create_view(&Default::default());
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        let backdrop_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("backdrop"),
            layout: self.atlas.layout(),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view(&backdrop)),
            }],
        });
        let view_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &self.view_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.view_uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&canvas_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        let _ = &self.canvas_layout;
        queue.write_buffer(&self.canvas_uniform, 0, bytemuck::bytes_of(&[size.0 as f32, size.1 as f32, 0.0, 0.0]));
        self.target = Some(Target { size, canvas, canvas_view, backdrop, backdrop_bind, view_bind });
    }

    /// Brings the canvas texture up to date with `job`.
    pub fn compose(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, job: &Job) {
        if job.width == 0 || job.height == 0 {
            return;
        }
        self.resize(device, queue, (job.width, job.height));
        self.atlas.begin();
        job.retired.iter().for_each(|id| self.atlas.release(*id));

        let canvas = IRect::from_size(job.width, job.height);
        let now: Vec<Drawn> = job
            .items
            .iter()
            .map(|i| Drawn {
                opacity: i.opacity,
                mode: i.mode,
                tint: i.tint,
                tiles: i
                    .image
                    .tiles()
                    .filter(|(k, _)| !tile_rect(*k).intersect(&canvas).is_empty())
                    .map(|(k, t)| (k, t.id()))
                    .collect(),
            })
            .collect();
        let dirty = match &self.last {
            Some((paper, last)) if *paper == job.paper => changed_area(last, &now).intersect(&canvas),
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
        // Runs of instances that share a page; `blend` runs need a backdrop.
        struct Run {
            page: u32,
            range: std::ops::Range<u32>,
            blend: Option<usize>,
        }
        let mut inst: Vec<Inst> = Vec::new();
        let mut runs: Vec<Run> = Vec::new();
        for (n, item) in job.items.iter().enumerate() {
            let mut tiles: Vec<(Slot, TileKey)> = item
                .image
                .tiles()
                .filter(|(k, _)| !tile_rect(*k).intersect(&dirty).is_empty())
                .map(|(k, t)| (self.atlas.get(device, queue, t), k))
                .collect();
            tiles.sort_unstable_by_key(|(s, _)| s.page);
            let blend = (item.mode != 0).then_some(n);
            for (slot, key) in tiles {
                let at = inst.len() as u32;
                match runs.last_mut() {
                    Some(r) if r.page == slot.page && r.blend == blend => r.range.end = at + 1,
                    _ => runs.push(Run { page: slot.page, range: at..at + 1, blend }),
                }
                inst.push(Inst {
                    dst: [(key.0 * TILE) as f32, (key.1 * TILE) as f32],
                    src: slot.origin(),
                    tint: item.tint,
                    opacity: item.opacity,
                    mode: item.mode,
                });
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

        let target = self.target.as_ref().unwrap();
        let (x, y) = (dirty.x0 as u32, dirty.y0 as u32);
        let (w, h) = (dirty.width() as u32, dirty.height() as u32);
        let mut at = 0;
        let mut first = true;
        while first || at < runs.len() {
            let blend = if first && runs.first().is_none_or(|r| r.blend.is_some()) { None } else { runs[at].blend };
            if blend.is_some() {
                let info = |texture| wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                };
                encoder.copy_texture_to_texture(
                    info(&target.canvas),
                    info(&target.backdrop),
                    wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.canvas_view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(0, &self.canvas_bind, &[]);
            if first {
                pass.set_pipeline(&self.fill);
                pass.set_bind_group(1, &self.paper_bind, &[]);
                pass.draw(0..4, 0..1);
                first = false;
            }
            if at < runs.len() && runs[at].blend == blend {
                pass.set_vertex_buffer(0, self.instances.slice(..));
                if blend.is_some() {
                    pass.set_pipeline(&self.blend);
                    pass.set_bind_group(2, &target.backdrop_bind, &[]);
                } else {
                    pass.set_pipeline(&self.normal);
                }
                while at < runs.len() && runs[at].blend == blend {
                    pass.set_bind_group(1, self.atlas.bind_group(runs[at].page), &[]);
                    pass.draw(0..4, runs[at].range.clone());
                    at += 1;
                }
            }
        }
    }

    pub fn canvas_texture(&self) -> Option<&wgpu::Texture> {
        self.target.as_ref().map(|t| &t.canvas)
    }
}

/// Union of all tiles that differ between two frames.
fn changed_area(a: &[Drawn], b: &[Drawn]) -> IRect {
    let none = IRect::new(0, 0, 0, 0);
    let all = |d: &Drawn| d.tiles.iter().fold(none, |r, (k, _)| r.union(&tile_rect(*k)));
    let mut out = none;
    for i in 0..a.len().max(b.len()) {
        match (a.get(i), b.get(i)) {
            (Some(a), Some(b)) if (a.opacity, a.mode, a.tint) == (b.opacity, b.mode, b.tint) => {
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
        let Some(gpu) = resources.get::<CanvasGpu>() else { return };
        let Some(target) = &gpu.target else { return };
        pass.set_pipeline(&gpu.show);
        pass.set_bind_group(0, &target.view_bind, &[]);
        pass.draw(0..4, 0..1);
    }
}

#[cfg(test)]
mod tests;

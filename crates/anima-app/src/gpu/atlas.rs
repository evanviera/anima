//! Keeps drawing tiles on the GPU.
//!
//! Tiles live in 2048x2048 pages and are found by their unique id, so a tile
//! shared by many drawings is uploaded once and an unchanged drawing costs
//! nothing. When the memory budget is used up the least recently drawn tiles
//! make room.
//!
//! All tiles that a frame needs are sent at once, by all cores together.

use anima_core::image::{Tile, TILE_LEN, TILE_US};
use eframe::wgpu;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::StagingBelt;

const PAGE: u32 = 2048;
const PER_ROW: u32 = PAGE / TILE_US as u32;
const PER_PAGE: u32 = PER_ROW * PER_ROW;
const PAGE_BYTES: usize = (PAGE * PAGE * 4) as usize;
const TILE_BYTES: usize = TILE_LEN * 4;
/// Tiles that are sent as one piece.
const PIECE: usize = 64;
/// Frames without anything new until the memory for sending is given back.
const REST: u32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot {
    pub page: u32,
    index: u32,
}

impl Slot {
    pub fn origin(self) -> [f32; 2] {
        let t = TILE_US as u32;
        [(self.index % PER_ROW * t) as f32, (self.index / PER_ROW * t) as f32]
    }
}

struct Page {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

pub struct Atlas {
    layout: wgpu::BindGroupLayout,
    pages: Vec<Page>,
    free: Vec<Slot>,
    map: HashMap<u64, (Slot, u64)>,
    clock: u64,
    max_pages: usize,
    /// They have a slot, but are not there yet.
    new: Vec<(Slot, Arc<Tile>)>,
    belt: Option<StagingBelt>,
    idle: u32,
    pub uploads: usize,
    evicted: bool,
}

impl Atlas {
    pub fn new(device: &wgpu::Device, budget_bytes: usize) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("atlas"),
            entries: &[super::texture_entry(0, false)],
        });
        Self {
            layout,
            pages: Vec::new(),
            free: Vec::new(),
            map: HashMap::new(),
            clock: 0,
            max_pages: (budget_bytes / PAGE_BYTES).max(1),
            new: Vec::new(),
            belt: None,
            idle: 0,
            uploads: 0,
            evicted: false,
        }
    }

    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }
    pub fn bind_group(&self, page: u32) -> &wgpu::BindGroup {
        &self.pages[page as usize].bind_group
    }
    pub fn bytes(&self) -> usize {
        self.pages.len() * PAGE_BYTES
    }

    /// Starts a frame. Tiles used since then are never evicted.
    pub fn begin(&mut self) {
        self.clock += 1;
        self.uploads = 0;
    }

    pub fn contains(&self, id: u64) -> bool {
        self.map.contains_key(&id)
    }

    /// Drops a tile that will not be drawn again.
    pub fn release(&mut self, id: u64) {
        if let Some((slot, _)) = self.map.remove(&id) {
            self.free.push(slot);
        }
    }

    /// Returns where the tile is, or will be after [`Atlas::upload`].
    pub fn get(&mut self, device: &wgpu::Device, tile: &Arc<Tile>) -> Slot {
        if let Some((slot, used)) = self.map.get_mut(&tile.id()) {
            *used = self.clock;
            return *slot;
        }
        if self.free.is_empty() {
            self.make_room(device);
        }
        let slot = self.free.pop().expect("make_room frees at least one slot");
        self.uploads += 1;
        self.map.insert(tile.id(), (slot, self.clock));
        self.new.push((slot, tile.clone()));
        slot
    }

    /// Sends what is new, before anything that `encoder` gets from now on.
    /// True if something had to go for it.
    pub fn upload(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) -> bool {
        self.idle = if self.new.is_empty() { self.idle.saturating_add(1) } else { 0 };
        if self.idle == REST {
            self.belt = None;
        }
        if self.new.is_empty() {
            return false;
        }
        let size = (PIECE * TILE_BYTES) as u64;
        let belt = self.belt.get_or_insert_with(|| StagingBelt::new(device.clone(), size));
        let align = wgpu::BufferSize::new(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64).unwrap();
        let mut pieces = Vec::new();
        for tiles in self.new.chunks(PIECE) {
            let bytes = wgpu::BufferSize::new((tiles.len() * TILE_BYTES) as u64).unwrap();
            let part = belt.allocate(bytes, align);
            pieces.push((tiles, part.buffer().clone(), part.offset(), part.get_mapped_range_mut().expect("mapped")));
        }
        pieces.par_iter_mut().for_each(|(tiles, _, _, to)| {
            for (i, (_, t)) in tiles.iter().enumerate() {
                t.with(|px| to.slice(i * TILE_BYTES..(i + 1) * TILE_BYTES).copy_from_slice(px.as_flattened()));
            }
        });
        let n = TILE_US as u32;
        for (tiles, buffer, offset, to) in pieces {
            drop(to);
            for (i, (slot, _)) in tiles.iter().enumerate() {
                let [x, y] = slot.origin();
                encoder.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: offset + (i * TILE_BYTES) as u64,
                            bytes_per_row: Some(n * 4),
                            rows_per_image: Some(n),
                        },
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.pages[slot.page as usize].texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: x as u32, y: y as u32, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
                );
            }
        }
        belt.finish_and_recall_on_submit(encoder);
        self.new.clear();
        std::mem::take(&mut self.evicted)
    }

    fn make_room(&mut self, device: &wgpu::Device) {
        if self.pages.len() >= self.max_pages {
            let mut old: Vec<(u64, u64)> = self
                .map
                .iter()
                .filter(|(_, (_, used))| *used < self.clock)
                .map(|(id, (_, used))| (*used, *id))
                .collect();
            old.sort_unstable();
            let n = (self.map.len() / 8).max(1).min(old.len());
            old[..n].iter().for_each(|(_, id)| self.release(*id));
            self.evicted = true;
            if !self.free.is_empty() {
                return;
            }
            // Everything is in use this very frame: exceed the budget.
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas page"),
            size: wgpu::Extent3d { width: PAGE, height: PAGE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: super::FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("atlas page"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())),
            }],
        });
        let page = self.pages.len() as u32;
        self.pages.push(Page { texture, bind_group });
        self.free.extend((0..PER_PAGE).rev().map(|index| Slot { page, index }));
    }
}

//! Keeps drawing tiles on the GPU.
//!
//! Tiles live in 2048x2048 pages and are found by their unique id, so a tile
//! shared by many drawings is uploaded once and an unchanged drawing costs
//! nothing. When the memory budget is used up the least recently drawn tiles
//! make room.

use anima_core::image::{Tile, TILE_US};
use eframe::wgpu;
use std::collections::HashMap;

const PAGE: u32 = 2048;
const PER_ROW: u32 = PAGE / TILE_US as u32;
const PER_PAGE: u32 = PER_ROW * PER_ROW;
const PAGE_BYTES: usize = (PAGE * PAGE * 4) as usize;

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
    pub uploads: usize,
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
            uploads: 0,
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

    /// Returns where the tile is, uploading it first if necessary.
    pub fn get(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, tile: &Tile) -> Slot {
        if let Some((slot, used)) = self.map.get_mut(&tile.id()) {
            *used = self.clock;
            return *slot;
        }
        if self.free.is_empty() {
            self.make_room(device);
        }
        let slot = self.free.pop().expect("make_room frees at least one slot");
        let [x, y] = slot.origin();
        let n = TILE_US as u32;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.pages[slot.page as usize].texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: x as u32, y: y as u32, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            tile.px().as_flattened(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: Some(n) },
            wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        );
        self.uploads += 1;
        self.map.insert(tile.id(), (slot, self.clock));
        slot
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

//! Splits a page into tiles and draws only the ones that are visible.

use std::collections::HashMap;

/// One square of a rendered page, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tile {
    pub page: u32,
    pub x: u32,
    pub y: u32,
}

pub const TILE_SIZE: u32 = 256;

pub struct TileCache {
    bitmaps: HashMap<Tile, Vec<u8>>,
    budget_bytes: usize,
    used_bytes: usize,
}

impl TileCache {
    pub fn new(budget_mb: usize) -> Self {
        Self { bitmaps: HashMap::new(), budget_bytes: budget_mb << 20, used_bytes: 0 }
    }

    /// Tiles that cover the rectangle `(left, top, width, height)` on `page`.
    pub fn visible(page: u32, left: u32, top: u32, width: u32, height: u32) -> Vec<Tile> {
        let (x0, y0) = (left / TILE_SIZE, top / TILE_SIZE);
        let (x1, y1) = ((left + width) / TILE_SIZE, (top + height) / TILE_SIZE);
        (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| Tile { page, x, y })).collect()
    }

    pub fn insert(&mut self, tile: Tile, pixels: Vec<u8>) {
        self.used_bytes += pixels.len();
        if let Some(old) = self.bitmaps.insert(tile, pixels) {
            self.used_bytes -= old.len();
        }
        // Over budget: drop tiles from other pages first.
        if self.used_bytes > self.budget_bytes {
            let mut used = self.used_bytes;
            self.bitmaps.retain(|t, px| {
                let keep = t.page == tile.page;
                if !keep { used -= px.len(); }
                keep
            });
            self.used_bytes = used;
        }
    }
}

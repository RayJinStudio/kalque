//! 1:1 port of GIMP `app/core/gimpbuffer.c` & GEGL 64x64 Copy-on-Write (`Arc<Tile64>`) tiled surface buffer.

use crate::app::operations::layer_modes::{BlendMode, PremulRgba};
use std::sync::Arc;


pub const TILE_SIZE: usize = 64;
pub const TILE_PIXELS: usize = TILE_SIZE * TILE_SIZE;

#[derive(Clone)]
pub struct Tile64 {
    pub pixels: Box<[PremulRgba; TILE_PIXELS]>,
}

impl Default for Tile64 {
    fn default() -> Self {
        Self {
            pixels: Box::new([PremulRgba::TRANSPARENT; TILE_PIXELS]),
        }
    }
}

/// Sparse 64x64 tiled image buffer with O(1) structural clone and localized CoW mutation.
#[derive(Clone)]
pub struct TileSurface {
    pub width: u32,
    pub height: u32,
    pub tiles_x: usize,
    pub tiles_y: usize,
    pub tiles: Vec<Arc<Tile64>>,
    empty_tile: Arc<Tile64>,
}

impl std::fmt::Debug for TileSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileSurface")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("allocated_tiles", &self.allocated_tile_count())
            .finish()
    }
}

impl TileSurface {
    pub fn new(width: u32, height: u32) -> Self {
        let w = width.max(1) as usize;
        let h = height.max(1) as usize;
        let tiles_x = w.div_ceil(TILE_SIZE);
        let tiles_y = h.div_ceil(TILE_SIZE);
        let empty_tile = Arc::new(Tile64::default());
        let tiles = vec![Arc::clone(&empty_tile); tiles_x * tiles_y];
        Self {
            width: width.max(1),
            height: height.max(1),
            tiles_x,
            tiles_y,
            tiles,
            empty_tile,
        }
    }

    pub fn new_filled(width: u32, height: u32, fill: PremulRgba) -> Self {
        let mut surf = Self::new(width, height);
        if fill.0[3] <= 1e-6 {
            return surf;
        }
        let full_tile = Arc::new(Tile64 {
            pixels: Box::new([fill; TILE_PIXELS]),
        });
        for ty in 0..surf.tiles_y {
            for tx in 0..surf.tiles_x {
                let idx = ty * surf.tiles_x + tx;
                let max_x = ((tx + 1) * TILE_SIZE <= surf.width as usize)
                    && ((ty + 1) * TILE_SIZE <= surf.height as usize);
                if max_x {
                    surf.tiles[idx] = Arc::clone(&full_tile);
                } else {
                    let tile = Arc::make_mut(&mut surf.tiles[idx]);
                    let w_lim = (surf.width as usize - tx * TILE_SIZE).min(TILE_SIZE);
                    let h_lim = (surf.height as usize - ty * TILE_SIZE).min(TILE_SIZE);
                    for ly in 0..h_lim {
                        for lx in 0..w_lim {
                            tile.pixels[ly * TILE_SIZE + lx] = fill;
                        }
                    }
                }
            }
        }
        surf
    }

    /// Number of tiles that diverge from the shared zero-allocation transparent tile.
    pub fn allocated_tile_count(&self) -> usize {
        self.tiles
            .iter()
            .filter(|t| !Arc::ptr_eq(t, &self.empty_tile))
            .count()
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> PremulRgba {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return PremulRgba::TRANSPARENT;
        }
        let ux = x as usize;
        let uy = y as usize;
        let tx = ux / TILE_SIZE;
        let ty = uy / TILE_SIZE;
        let lx = ux & (TILE_SIZE - 1);
        let ly = uy & (TILE_SIZE - 1);
        self.tiles[ty * self.tiles_x + tx].pixels[ly * TILE_SIZE + lx]
    }

    #[inline]
    pub fn get_clamped(&self, x: i32, y: i32) -> PremulRgba {
        let cx = x.clamp(0, self.width as i32 - 1);
        let cy = y.clamp(0, self.height as i32 - 1);
        self.get(cx, cy)
    }

    /// Bilinear sample in linear premultiplied RGBA space (zero dark halo fringes).
    #[inline]
    pub fn sample_bilinear(&self, fx: f32, fy: f32) -> PremulRgba {
        if fx < -0.5 || fy < -0.5 || fx > self.width as f32 - 0.5 || fy > self.height as f32 - 0.5 {
            return PremulRgba::TRANSPARENT;
        }
        let sx = fx - 0.5;
        let sy = fy - 0.5;
        let x0 = sx.floor() as i32;
        let y0 = sy.floor() as i32;
        let tx = sx - x0 as f32;
        let ty = sy - y0 as f32;
        let c00 = self.get_clamped(x0, y0);
        let c10 = self.get_clamped(x0 + 1, y0);
        let c01 = self.get_clamped(x0, y0 + 1);
        let c11 = self.get_clamped(x0 + 1, y0 + 1);
        let top = c00.lerp(c10, tx);
        let bot = c01.lerp(c11, tx);
        top.lerp(bot, ty)
    }

    #[inline]
    pub fn set(&mut self, x: i32, y: i32, px: PremulRgba) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let ux = x as usize;
        let uy = y as usize;
        let idx = (uy / TILE_SIZE) * self.tiles_x + (ux / TILE_SIZE);
        if px.0[3] <= 1e-7 && Arc::ptr_eq(&self.tiles[idx], &self.empty_tile) {
            return;
        }
        let tile = Arc::make_mut(&mut self.tiles[idx]);
        tile.pixels[(uy & (TILE_SIZE - 1)) * TILE_SIZE + (ux & (TILE_SIZE - 1))] = px;
    }

    /// Paint-context pixel blend (`paint_composite_mode = GIMP_LAYER_COMPOSITE_UNION`).
    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, src: PremulRgba, mode: BlendMode) {
        if src.0[3] <= 1e-6 || x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let dst = self.get(x, y);
        let out = mode.composite_paint(src, dst);
        self.set(x, y, out);
    }

    /// Layer-context blit (`composite_mode` in `gimp-layer-modes.c`: `Normal` uses `UNION`,
    /// non-Normal blend modes use `CLIP_TO_BACKDROP`).
    pub fn composite_from(&mut self, other: &Self, ox: i32, oy: i32, mode: BlendMode, opacity: f32) {
        let op = opacity.clamp(0.0, 1.0);
        if op <= 1e-6 {
            return;
        }
        let x_start = 0.max(-ox);
        let y_start = 0.max(-oy);
        let x_end = (other.width as i32).min(self.width as i32 - ox);
        let y_end = (other.height as i32).min(self.height as i32 - oy);
        if x_start >= x_end || y_start >= y_end {
            return;
        }
        for sy in y_start..y_end {
            let sty = sy as usize / TILE_SIZE;
            for sx in x_start..x_end {
                let stx = sx as usize / TILE_SIZE;
                if Arc::ptr_eq(&other.tiles[sty * other.tiles_x + stx], &other.empty_tile) {
                    continue;
                }
                let src = other.get(sx, sy).scale_alpha(op);
                if src.0[3] > 1e-6 {
                    let dx = sx + ox;
                    let dy = sy + oy;
                    let dst = self.get(dx, dy);
                    self.set(dx, dy, mode.composite_layer(src, dst));
                }
            }
        }
    }

    /// Compute non-transparent pixel bounding box `[x, y, w, h]`.
    pub fn content_bbox(&self, alpha_threshold: f32) -> Option<[i32; 4]> {
        let mut min_x = self.width as i32;
        let mut min_y = self.height as i32;
        let mut max_x = -1_i32;
        let mut max_y = -1_i32;
        for ty in 0..self.tiles_y {
            for tx in 0..self.tiles_x {
                let t = &self.tiles[ty * self.tiles_x + tx];
                if Arc::ptr_eq(t, &self.empty_tile) {
                    continue;
                }
                let bx = tx * TILE_SIZE;
                let by = ty * TILE_SIZE;
                let w_lim = (self.width as usize - bx).min(TILE_SIZE);
                let h_lim = (self.height as usize - by).min(TILE_SIZE);
                for ly in 0..h_lim {
                    for lx in 0..w_lim {
                        if t.pixels[ly * TILE_SIZE + lx].0[3] > alpha_threshold {
                            let gx = (bx + lx) as i32;
                            let gy = (by + ly) as i32;
                            min_x = min_x.min(gx);
                            min_y = min_y.min(gy);
                            max_x = max_x.max(gx);
                            max_y = max_y.max(gy);
                        }
                    }
                }
            }
        }
        if max_x >= min_x && max_y >= min_y {
            Some([min_x, min_y, max_x - min_x + 1, max_y - min_y + 1])
        } else {
            None
        }
    }
}

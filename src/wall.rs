//! Composite multiple game screens into a single RGBA image so the desktop
//! window updates one surface instead of redrawing one widget per worker.

use crate::Result;
use std::sync::{Mutex, TryLockError};

/// Standard 1080p surface size.
pub const HD_1080P: (u32, u32) = (1920, 1080);
/// Standard 4K surface size.
pub const UHD_4K: (u32, u32) = (3840, 2160);
/// Maximum number of tiles composed into a single wall image.
pub const MAX_TILES: usize = 64;
/// Upper bound for the composed wall output surface.
pub const MAX_WALL_SURFACE: (u32, u32) = UHD_4K;

/// Cap `(width, height)` proportionally to fit inside `MAX_WALL_SURFACE`,
/// preserving aspect ratio with a minimum size of 1x1.
pub fn capped_surface(width: u32, height: u32) -> (u32, u32) {
    let w = width.max(1);
    let h = height.max(1);
    let (max_w, max_h) = MAX_WALL_SURFACE;
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let scale = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h));
    let out_w = ((f64::from(w) * scale).floor() as u32).clamp(1, max_w);
    let out_h = ((f64::from(h) * scale).floor() as u32).clamp(1, max_h);
    (out_w, out_h)
}

/// Grid geometry for a composed wall of equally sized game screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallLayout {
    pub columns: u32,
    pub rows: u32,
    pub count: usize,
    pub tile_width: u32,
    pub tile_height: u32,
    pub gap: u32,
    pub border: u32,
    pub width: u32,
    pub height: u32,
}

impl WallLayout {
    /// Choose a balanced widescreen grid for `count` tiles.
    pub fn for_count(
        count: usize,
        tile_width: u32,
        tile_height: u32,
        gap: u32,
        border: u32,
    ) -> Result<Self> {
        if count == 0 || count > MAX_TILES {
            return Err(format!("Wall tile count must be between 1 and {MAX_TILES}").into());
        }
        if tile_width == 0 || tile_height == 0 {
            return Err("Wall tile dimensions must be greater than zero".into());
        }
        let target_ratio = 1.5_f32;
        let count_u32 = count as u32;

        let mut best_exact: Option<(u32, u32, u32)> = None;
        let mut best_fallback: Option<(u32, u32, u32)> = None;

        for columns in 1..=count_u32 {
            let rows = count_u32.div_ceil(columns);
            if columns < rows {
                continue;
            }
            let ratio = columns as f32 / rows as f32;
            let ratio_score = ((ratio - target_ratio).abs() * 100.0) as u32;
            if columns * rows == count_u32 && columns <= rows.saturating_mul(2) {
                let candidate = (ratio_score, columns, rows);
                if best_exact.is_none_or(|best| candidate < best) {
                    best_exact = Some(candidate);
                }
            }
            let empty = columns * rows - count_u32;
            let score = empty.saturating_mul(1000).saturating_add(ratio_score);
            let candidate = (score, columns, rows);
            if best_fallback.is_none_or(|best| candidate < best) {
                best_fallback = Some(candidate);
            }
        }

        let (_, columns, rows) = best_exact
            .or(best_fallback)
            .ok_or("Could not compute a wall grid")?;
        Self::custom(columns, rows, count, tile_width, tile_height, gap, border)
    }

    /// Build a layout with an explicit grid size.
    pub fn custom(
        columns: u32,
        rows: u32,
        count: usize,
        tile_width: u32,
        tile_height: u32,
        gap: u32,
        border: u32,
    ) -> Result<Self> {
        if columns == 0 || rows == 0 {
            return Err("Wall grid columns and rows must be greater than zero".into());
        }
        if count == 0 || count > MAX_TILES {
            return Err(format!("Wall tile count must be between 1 and {MAX_TILES}").into());
        }
        if count > (columns as usize).saturating_mul(rows as usize) {
            return Err("Wall grid cannot hold the requested tile count".into());
        }
        if tile_width == 0 || tile_height == 0 {
            return Err("Wall tile dimensions must be greater than zero".into());
        }
        let border_twice = border
            .checked_mul(2)
            .ok_or("Wall border overflows dimension")?;
        let cell_w = tile_width
            .checked_add(border_twice)
            .ok_or("Wall cell width overflows")?;
        let cell_h = tile_height
            .checked_add(border_twice)
            .ok_or("Wall cell height overflows")?;
        let width = columns
            .checked_mul(cell_w)
            .and_then(|w| {
                columns
                    .checked_add(1)
                    .and_then(|gaps| gaps.checked_mul(gap))
                    .and_then(|g| w.checked_add(g))
            })
            .ok_or("Wall width overflows")?;
        let height = rows
            .checked_mul(cell_h)
            .and_then(|h| {
                rows.checked_add(1)
                    .and_then(|gaps| gaps.checked_mul(gap))
                    .and_then(|g| h.checked_add(g))
            })
            .ok_or("Wall height overflows")?;
        // Ensure the RGBA buffer size does not overflow usize.
        let _ = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or("Wall buffer size overflows")?;

        Ok(Self {
            columns,
            rows,
            count,
            tile_width,
            tile_height,
            gap,
            border,
            width,
            height,
        })
    }

    /// Top-left pixel coordinate of tile `index` inside its border.
    pub fn tile_origin(&self, index: usize) -> Option<(u32, u32)> {
        if index >= self.count {
            return None;
        }
        let col = (index as u32) % self.columns;
        let row = (index as u32) / self.columns;
        let cell_w = self.tile_width + 2 * self.border;
        let cell_h = self.tile_height + 2 * self.border;
        let x = self.gap + col * (cell_w + self.gap) + self.border;
        let y = self.gap + row * (cell_h + self.gap) + self.border;
        Some((x, y))
    }

    /// Byte length of one RGBA8 tile frame.
    pub fn tile_bytes(&self) -> usize {
        (self.tile_width as usize) * (self.tile_height as usize) * 4
    }
}

fn opaque(color: [u8; 4]) -> [u8; 4] {
    [color[0], color[1], color[2], 255]
}

fn fill_rect(
    pixels: &mut [u8],
    stride_width: u32,
    x: u32,
    y: u32,
    rect_width: u32,
    rect_height: u32,
    color: [u8; 4],
) {
    let row_stride = (stride_width as usize) * 4;
    let x_bytes = (x as usize) * 4;
    let width_bytes = (rect_width as usize) * 4;
    for dy in 0..rect_height {
        let start = ((y + dy) as usize) * row_stride + x_bytes;
        for px in pixels[start..start + width_bytes].as_chunks_mut::<4>().0 {
            *px = color;
        }
    }
}

/// Reusable RGBA8 framebuffer containing all tiles laid out as one image.
pub struct WallBuffer {
    layout: WallLayout,
    background: [u8; 4],
    default_border: [u8; 4],
    pixels: Vec<u8>,
}

impl WallBuffer {
    pub fn new(layout: WallLayout, background: [u8; 4], default_border: [u8; 4]) -> Self {
        let background = opaque(background);
        let default_border = opaque(default_border);
        let total_pixels = (layout.width as usize) * (layout.height as usize);
        let mut pixels = vec![0u8; total_pixels * 4];
        for px in pixels.as_chunks_mut::<4>().0 {
            *px = background;
        }
        let mut buffer = Self {
            layout,
            background,
            default_border,
            pixels,
        };
        for index in 0..layout.count {
            let _ = buffer.set_border(index, default_border);
        }
        buffer
    }

    pub fn layout(&self) -> WallLayout {
        self.layout
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Copy one RGBA8 tile frame into slot `index`.
    pub fn set_tile(&mut self, index: usize, rgba: &[u8]) -> Result<()> {
        let (x, y) = self
            .layout
            .tile_origin(index)
            .ok_or("Wall tile index is out of range")?;
        if rgba.len() != self.layout.tile_bytes() {
            return Err(format!(
                "Wall tile buffer length {} does not match expected {}",
                rgba.len(),
                self.layout.tile_bytes()
            )
            .into());
        }
        let dst_stride = (self.layout.width as usize) * 4;
        let src_stride = (self.layout.tile_width as usize) * 4;
        let x_bytes = (x as usize) * 4;
        for row in 0..self.layout.tile_height {
            let src_start = (row as usize) * src_stride;
            let dst_start = ((y + row) as usize) * dst_stride + x_bytes;
            self.pixels[dst_start..dst_start + src_stride]
                .copy_from_slice(&rgba[src_start..src_start + src_stride]);
        }
        Ok(())
    }

    /// Paint the border frame around slot `index` with an opaque color.
    pub fn set_border(&mut self, index: usize, color: [u8; 4]) -> Result<()> {
        let (x, y) = self
            .layout
            .tile_origin(index)
            .ok_or("Wall tile index is out of range")?;
        let border = self.layout.border;
        if border == 0 {
            return Ok(());
        }
        let color = opaque(color);
        let left = x - border;
        let top = y - border;
        let outer_w = self.layout.tile_width + 2 * border;
        let stride = self.layout.width;
        // Top and bottom strips cover the full outer width.
        fill_rect(&mut self.pixels, stride, left, top, outer_w, border, color);
        fill_rect(
            &mut self.pixels,
            stride,
            left,
            y + self.layout.tile_height,
            outer_w,
            border,
            color,
        );
        // Left and right strips cover the tile height between top and bottom.
        fill_rect(
            &mut self.pixels,
            stride,
            left,
            y,
            border,
            self.layout.tile_height,
            color,
        );
        fill_rect(
            &mut self.pixels,
            stride,
            x + self.layout.tile_width,
            y,
            border,
            self.layout.tile_height,
            color,
        );
        Ok(())
    }

    /// Clear tile `index` back to the background color and default border.
    pub fn clear_tile(&mut self, index: usize) -> Result<()> {
        let (x, y) = self
            .layout
            .tile_origin(index)
            .ok_or("Wall tile index is out of range")?;
        fill_rect(
            &mut self.pixels,
            self.layout.width,
            x,
            y,
            self.layout.tile_width,
            self.layout.tile_height,
            self.background,
        );
        self.set_border(index, self.default_border)
    }

    /// Convert the composed buffer into one premultiplied RGBA8 Slint image.
    #[cfg(feature = "desktop")]
    pub fn to_image(&self) -> slint::Image {
        let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &self.pixels,
            self.layout.width,
            self.layout.height,
        );
        slint::Image::from_rgba8_premultiplied(buffer)
    }
}

/// Latest frame and optional border color published by a worker for one tile.
#[derive(Debug, Clone)]
pub struct TileUpdate {
    pub pixels: Vec<u8>,
    pub border: Option<[u8; 4]>,
}

/// Lock-per-slot handoff from background workers to the UI thread.
/// Workers overwrite unread frames; the UI uses `try_lock` and never waits.
pub struct TileSlots {
    slots: Vec<Mutex<Option<TileUpdate>>>,
}

impl TileSlots {
    pub fn new(count: usize) -> Self {
        let slots = (0..count).map(|_| Mutex::new(None)).collect();
        Self { slots }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Store the newest frame for tile `index`, discarding any unread frame
    /// outside the slot lock.
    pub fn publish(&self, index: usize, pixels: Vec<u8>, border: Option<[u8; 4]>) {
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        let previous = {
            let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.replace(TileUpdate { pixels, border })
        };
        drop(previous);
    }

    /// Copy every immediately available tile update into `wall` without
    /// waiting for busy slots. Returns the number of tiles whose pixels updated.
    pub fn drain_into(&self, wall: &mut WallBuffer) -> usize {
        let mut updated = 0;
        let limit = wall.layout().count;
        for (index, slot) in self.slots.iter().enumerate().take(limit) {
            let update = match slot.try_lock() {
                Ok(mut guard) => guard.take(),
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().take(),
                Err(TryLockError::WouldBlock) => None,
            };
            let Some(update) = update else {
                continue;
            };
            if wall.set_tile(index, &update.pixels).is_ok() {
                updated += 1;
                if let Some(color) = update.border {
                    let _ = wall.set_border(index, color);
                }
            }
        }
        updated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn pixel_at(wall: &WallBuffer, x: u32, y: u32) -> [u8; 4] {
        let width = wall.layout().width as usize;
        let offset = ((y as usize) * width + (x as usize)) * 4;
        wall.pixels()[offset..offset + 4].try_into().unwrap()
    }

    #[test]
    fn layout_picks_clean_grids_for_standard_wall_sizes() {
        let expected = [
            (1, 1, 1),
            (2, 2, 1),
            (4, 2, 2),
            (6, 3, 2),
            (8, 4, 2),
            (9, 3, 3),
            (12, 4, 3),
            (16, 4, 4),
            (24, 6, 4),
            (48, 8, 6),
        ];
        for (count, cols, rows) in expected {
            let layout = WallLayout::for_count(count, 160, 144, 4, 2).unwrap();
            assert_eq!(
                (layout.columns, layout.rows),
                (cols, rows),
                "tile count {count}"
            );
            assert_eq!(layout.count, count);
        }
        assert!(WallLayout::for_count(0, 160, 144, 4, 2).is_err());
        assert!(WallLayout::for_count(MAX_TILES + 1, 160, 144, 4, 2).is_err());
        assert!(WallLayout::for_count(4, 0, 144, 4, 2).is_err());
        assert!(WallLayout::custom(2, 2, 5, 160, 144, 4, 2).is_err());
        assert!(WallLayout::custom(1, 1, 1, u32::MAX, 10, 4, 2).is_err());
    }

    #[test]
    fn wall_buffer_blits_each_tile_and_border_without_bleeding() {
        let bg = [10, 20, 30, 255];
        let default_border = [40, 50, 60, 255];
        let highlight = [240, 200, 80, 255];
        let layout = WallLayout::for_count(4, 4, 4, 2, 1).unwrap();
        // Each cell is 6x6 (4 + 2*1), gap is 2, so total is 2*6 + 3*2 = 18.
        assert_eq!((layout.width, layout.height), (18, 18));

        let mut wall = WallBuffer::new(layout, bg, default_border);
        let tile_colors = [
            [200, 10, 10, 255],
            [10, 200, 10, 255],
            [10, 10, 200, 255],
            [200, 200, 10, 255],
        ];
        for (index, color) in tile_colors.iter().enumerate() {
            let mut tile = Vec::with_capacity(layout.tile_bytes());
            for _ in 0..16 {
                tile.extend_from_slice(color);
            }
            wall.set_tile(index, &tile).unwrap();
        }
        wall.set_border(2, highlight).unwrap();

        // Outer gap remains background.
        assert_eq!(pixel_at(&wall, 0, 0), bg);
        assert_eq!(pixel_at(&wall, 9, 9), bg);

        // Tile interiors match their colors and borders stay isolated.
        for (index, color) in tile_colors.iter().enumerate() {
            let (ox, oy) = layout.tile_origin(index).unwrap();
            for dy in 0..4 {
                for dx in 0..4 {
                    assert_eq!(pixel_at(&wall, ox + dx, oy + dy), *color);
                }
            }
            let expected_border = if index == 2 {
                highlight
            } else {
                default_border
            };
            assert_eq!(pixel_at(&wall, ox - 1, oy - 1), expected_border);
            assert_eq!(pixel_at(&wall, ox + 4, oy + 4), expected_border);
            assert_eq!(pixel_at(&wall, ox - 1, oy + 2), expected_border);
            assert_eq!(pixel_at(&wall, ox + 4, oy + 2), expected_border);
        }

        // Clearing tile 2 restores background and default border.
        wall.clear_tile(2).unwrap();
        let (ox, oy) = layout.tile_origin(2).unwrap();
        assert_eq!(pixel_at(&wall, ox, oy), bg);
        assert_eq!(pixel_at(&wall, ox - 1, oy - 1), default_border);

        // Invalid index and buffer length fail cleanly.
        assert!(wall.set_tile(4, &[0u8; 64]).is_err());
        assert!(wall.set_tile(0, &[0u8; 60]).is_err());
        assert!(wall.set_border(4, highlight).is_err());
        assert!(wall.clear_tile(4).is_err());
    }

    #[test]
    fn tile_slots_never_block_ui_on_contended_or_slow_worker() {
        let layout = WallLayout::for_count(4, 2, 2, 1, 0).unwrap();
        let mut wall = WallBuffer::new(layout, [0, 0, 0, 255], [0, 0, 0, 255]);
        let slots = Arc::new(TileSlots::new(4));
        assert_eq!(slots.len(), 4);
        assert!(!slots.is_empty());

        let fill = |color: [u8; 4]| -> Vec<u8> { color.repeat(4) };

        // Publishing twice before draining keeps only the newest frame.
        slots.publish(1, fill([10, 10, 10, 255]), None);
        slots.publish(1, fill([111, 22, 33, 255]), None);
        slots.publish(2, fill([22, 111, 33, 255]), None);
        slots.publish(3, fill([22, 33, 111, 255]), None);
        // Out-of-bounds publish is ignored.
        slots.publish(99, fill([255, 255, 255, 255]), None);

        // Hold slot 0's lock to simulate a worker inside publish.
        let held = slots.slots[0].lock().unwrap();
        assert_eq!(slots.drain_into(&mut wall), 3);
        let (x1, y1) = layout.tile_origin(1).unwrap();
        assert_eq!(pixel_at(&wall, x1, y1), [111, 22, 33, 255]);
        drop(held);

        // Once slot 0 is released and publishes, the next drain applies it.
        slots.publish(0, fill([44, 55, 66, 255]), None);
        assert_eq!(slots.drain_into(&mut wall), 1);
        let (x0, y0) = layout.tile_origin(0).unwrap();
        assert_eq!(pixel_at(&wall, x0, y0), [44, 55, 66, 255]);

        // Mismatched frame sizes are ignored rather than panicking.
        slots.publish(0, vec![99u8; 4], None);
        assert_eq!(slots.drain_into(&mut wall), 0);
        assert_eq!(pixel_at(&wall, x0, y0), [44, 55, 66, 255]);
    }

    #[test]
    fn capped_surface_preserves_aspect_and_caps_above_limit() {
        assert_eq!(capped_surface(0, 0), (1, 1));
        assert_eq!(capped_surface(676, 612), (676, 612));
        assert_eq!(capped_surface(HD_1080P.0, HD_1080P.1), HD_1080P);
        let (w, h) = capped_surface(7680, 4320);
        assert!(w <= MAX_WALL_SURFACE.0 && h <= MAX_WALL_SURFACE.1);
        assert!(w >= 1 && h >= 1);
        let input_ratio = 7680.0_f64 / 4320.0;
        let output_ratio = f64::from(w) / f64::from(h);
        assert!((input_ratio - output_ratio).abs() < 0.01);
    }
}

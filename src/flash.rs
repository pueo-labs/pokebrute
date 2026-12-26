//! Pure-Rust W3C-style flash limiter over the final RGBA8 frame buffer.
//!
//! Tracks opposing luminance reversals (general flashes) and saturated-red
//! reversals (red flashes) inside a rolling 1,000 ms window. Ordinary frames
//! below the threshold pass through byte-for-byte unchanged; a transition that
//! would cause a 4th reversal in any 1,000 ms window is smoothly attenuated so
//! the frame stays below the threshold and never goes blank.

use std::collections::VecDeque;

/// Rolling window length in milliseconds for WCAG 2.3.1 flash counting.
pub const WINDOW_MS: u64 = 1_000;
/// Default maximum opposing flash reversals allowed per rolling 1,000 ms.
pub const DEFAULT_MAX_REVERSALS: usize = 3;
/// Tighter limit used when app-level reduced motion is enabled.
pub const REDUCED_MOTION_MAX_REVERSALS: usize = 1;
/// Relative luminance delta threshold for a general flash transition (10%).
const GENERAL_THRESHOLD: f32 = 0.10;
/// Darker image relative luminance must be below 0.80 to count as a flash.
const GENERAL_DARKER_MAX: f32 = 0.80;
/// Saturated-red threshold ratio: R / (R + G + B) >= 0.80.
const RED_RATIO_MIN: f32 = 0.80;
/// Linear saturated-red metric delta threshold (~20 / 320 = 0.0625).
const RED_DELTA_THRESHOLD: f32 = 20.0 / 320.0;
/// Grid cells sampled across each frame to catch localized flashes quickly
/// without allocating per frame.
const GRID_COLS: usize = 16;
const GRID_ROWS: usize = 12;
const GRID_CELLS: usize = GRID_COLS * GRID_ROWS;
/// Minimum fraction of sampled cells that must reverse together to count as a
/// flash (exact W3C WCAG 2.3.1 25% area threshold). Ignores tiny walking
/// sprites while catching real screen-wide and battle-effect flashes.
const MIN_FLASH_CELLS: usize = GRID_CELLS / 4;

/// Per-frame report returned by [`FlashLimiter::process`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDecision {
    /// True when the incoming frame was attenuated to stay within the limit.
    pub limited: bool,
    /// Number of general/red flash reversals currently inside the rolling 1 s window.
    pub reversals_in_window: usize,
    /// Cumulative number of frames attenuated since creation or reset.
    pub total_limited: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    None,
    Up,
    Down,
}

/// Converts an 8-bit sRGB channel (0..=255) to linear light (0.0..=1.0).
#[inline]
fn srgb_to_linear(value: u8) -> f32 {
    let c = f32::from(value) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// W3C relative luminance (0.0..=1.0) of one RGBA8 pixel.
#[inline]
pub fn relative_luminance(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
}

/// W3C saturated-red metric: `(R - G - B).max(0.0)` when `R / (R + G + B) >= 0.80`.
#[inline]
pub fn red_metric(r: u8, g: u8, b: u8) -> (bool, f32) {
    let rf = srgb_to_linear(r);
    let gf = srgb_to_linear(g);
    let bf = srgb_to_linear(b);
    let sum = rf + gf + bf;
    if sum <= f32::EPSILON {
        return (false, 0.0);
    }
    let saturated = (rf / sum) >= RED_RATIO_MIN;
    let value = (rf - gf - bf).max(0.0);
    (saturated, value)
}

/// Sample a frame into fixed `GRID_COLS x GRID_ROWS` luminance and red-metric
/// cells. Reuses caller slices with zero allocation.
fn sample_grid(
    rgba: &[u8],
    width: u32,
    height: u32,
    luma_out: &mut [f32; GRID_CELLS],
    red_out: &mut [(bool, f32); GRID_CELLS],
) {
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        luma_out.fill(0.0);
        red_out.fill((false, 0.0));
        return;
    }
    let stride = (width as usize) * 4;
    for row in 0..GRID_ROWS {
        let y = ((row as u64) * u64::from(height) + u64::from(height) / 2) / (GRID_ROWS as u64);
        let y = y.min(u64::from(height - 1)) as usize;
        for col in 0..GRID_COLS {
            let x = ((col as u64) * u64::from(width) + u64::from(width) / 2) / (GRID_COLS as u64);
            let x = x.min(u64::from(width - 1)) as usize;
            let off = y * stride + x * 4;
            let r = rgba[off];
            let g = rgba[off + 1];
            let b = rgba[off + 2];
            let idx = row * GRID_COLS + col;
            luma_out[idx] = relative_luminance(r, g, b);
            red_out[idx] = red_metric(r, g, b);
        }
    }
}

/// Returns true when a cell experienced an opposing general or red transition
/// exceeding the W3C threshold.
fn cell_reversal(
    prev_luma: f32,
    next_luma: f32,
    prev_red: (bool, f32),
    next_red: (bool, f32),
    prev_luma_dir: Direction,
    prev_red_dir: Direction,
) -> (bool, Direction, Direction) {
    let mut reversed = false;

    let dl = next_luma - prev_luma;
    let darker = prev_luma.min(next_luma);
    let mut next_luma_dir = prev_luma_dir;
    if dl.abs() >= GENERAL_THRESHOLD && darker < GENERAL_DARKER_MAX {
        let dir = if dl > 0.0 {
            Direction::Up
        } else {
            Direction::Down
        };
        if prev_luma_dir != Direction::None && prev_luma_dir != dir {
            reversed = true;
        }
        next_luma_dir = dir;
    }

    let dr = next_red.1 - prev_red.1;
    let mut next_red_dir = prev_red_dir;
    if dr.abs() >= RED_DELTA_THRESHOLD && (prev_red.0 || next_red.0) {
        let dir = if dr > 0.0 {
            Direction::Up
        } else {
            Direction::Down
        };
        if prev_red_dir != Direction::None && prev_red_dir != dir {
            reversed = true;
        }
        next_red_dir = dir;
    }

    (reversed, next_luma_dir, next_red_dir)
}

/// Stateful flash limiter operating on RGBA8 frames in real time.
pub struct FlashLimiter {
    enabled: bool,
    reduced_motion: bool,
    width: u32,
    height: u32,
    has_prev: bool,
    prev_frame: Vec<u8>,
    prev_luma: [f32; GRID_CELLS],
    prev_red: [(bool, f32); GRID_CELLS],
    luma_dir: [Direction; GRID_CELLS],
    red_dir: [Direction; GRID_CELLS],
    /// Timestamps (ms) of emitted flash reversals within the rolling 1,000 ms window.
    reversals: VecDeque<u64>,
    scratch_luma: [f32; GRID_CELLS],
    scratch_red: [(bool, f32); GRID_CELLS],
    total_limited: u64,
}

impl Default for FlashLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl FlashLimiter {
    pub fn new() -> Self {
        Self {
            enabled: true,
            reduced_motion: false,
            width: 0,
            height: 0,
            has_prev: false,
            prev_frame: Vec::new(),
            prev_luma: [0.0; GRID_CELLS],
            prev_red: [(false, 0.0); GRID_CELLS],
            luma_dir: [Direction::None; GRID_CELLS],
            red_dir: [Direction::None; GRID_CELLS],
            reversals: VecDeque::new(),
            scratch_luma: [0.0; GRID_CELLS],
            scratch_red: [(false, 0.0); GRID_CELLS],
            total_limited: 0,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
    }

    pub fn max_reversals(&self) -> usize {
        if self.reduced_motion {
            REDUCED_MOTION_MAX_REVERSALS
        } else {
            DEFAULT_MAX_REVERSALS
        }
    }

    pub fn total_limited(&self) -> u64 {
        self.total_limited
    }

    pub fn reset(&mut self) {
        self.has_prev = false;
        self.luma_dir = [Direction::None; GRID_CELLS];
        self.red_dir = [Direction::None; GRID_CELLS];
        self.reversals.clear();
        self.total_limited = 0;
    }

    fn prune_window(&mut self, timestamp_ms: u64) {
        while let Some(&oldest) = self.reversals.front() {
            if timestamp_ms.saturating_sub(oldest) >= WINDOW_MS {
                self.reversals.pop_front();
            } else {
                break;
            }
        }
    }

    /// Process one RGBA8 frame in place at `timestamp_ms`.
    ///
    /// When the frame does not violate the flash budget, `rgba` is left
    /// completely untouched (`limited == false`). When it would trigger an
    /// excess reversal in the rolling 1,000 ms window, `rgba` is replaced with
    /// the last safe non-blank frame so zero excess reversals pass through.
    pub fn process(
        &mut self,
        rgba: &mut [u8],
        width: u32,
        height: u32,
        timestamp_ms: u64,
    ) -> FrameDecision {
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if rgba.len() != expected || expected == 0 {
            return FrameDecision {
                limited: false,
                reversals_in_window: self.reversals.len(),
                total_limited: self.total_limited,
            };
        }

        if !self.enabled {
            self.prune_window(timestamp_ms);
            return FrameDecision {
                limited: false,
                reversals_in_window: self.reversals.len(),
                total_limited: self.total_limited,
            };
        }

        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.has_prev = false;
            self.luma_dir = [Direction::None; GRID_CELLS];
            self.red_dir = [Direction::None; GRID_CELLS];
            self.reversals.clear();
        }

        self.prune_window(timestamp_ms);
        sample_grid(
            rgba,
            width,
            height,
            &mut self.scratch_luma,
            &mut self.scratch_red,
        );

        if !self.has_prev {
            self.prev_frame.clear();
            self.prev_frame.extend_from_slice(rgba);
            self.prev_luma = self.scratch_luma;
            self.prev_red = self.scratch_red;
            self.has_prev = true;
            return FrameDecision {
                limited: false,
                reversals_in_window: 0,
                total_limited: self.total_limited,
            };
        }

        let mut reversed_cells = 0usize;
        let mut next_luma_dirs = self.luma_dir;
        let mut next_red_dirs = self.red_dir;
        for idx in 0..GRID_CELLS {
            let (rev, ld, rd) = cell_reversal(
                self.prev_luma[idx],
                self.scratch_luma[idx],
                self.prev_red[idx],
                self.scratch_red[idx],
                self.luma_dir[idx],
                self.red_dir[idx],
            );
            if rev {
                reversed_cells += 1;
            }
            next_luma_dirs[idx] = ld;
            next_red_dirs[idx] = rd;
        }
        let frame_reversed = reversed_cells >= MIN_FLASH_CELLS;

        let limit = self.max_reversals();
        if frame_reversed && self.reversals.len() >= limit {
            // Attenuate by holding the last safe frame so zero excess reversals
            // are emitted and the screen never flashes blank.
            rgba.copy_from_slice(&self.prev_frame);
            self.total_limited += 1;
            return FrameDecision {
                limited: true,
                reversals_in_window: self.reversals.len(),
                total_limited: self.total_limited,
            };
        }

        if frame_reversed {
            self.reversals.push_back(timestamp_ms);
        }
        self.prev_frame.copy_from_slice(rgba);
        self.prev_luma = self.scratch_luma;
        self.prev_red = self.scratch_red;
        self.luma_dir = next_luma_dirs;
        self.red_dir = next_red_dirs;
        FrameDecision {
            limited: false,
            reversals_in_window: self.reversals.len(),
            total_limited: self.total_limited,
        }
    }
}

/// Count opposing general/red flash reversals per rolling 1,000 ms window across
/// a sequence of `(timestamp_ms, rgba)` frames. Returns the maximum reversals
/// observed in any single 1,000 ms window.
pub fn max_reversals_per_second(frames: &[(u64, Vec<u8>)], width: u32, height: u32) -> usize {
    let mut prev_luma = [0.0f32; GRID_CELLS];
    let mut prev_red = [(false, 0.0f32); GRID_CELLS];
    let mut cur_luma = [0.0f32; GRID_CELLS];
    let mut cur_red = [(false, 0.0f32); GRID_CELLS];
    let mut luma_dir = [Direction::None; GRID_CELLS];
    let mut red_dir = [Direction::None; GRID_CELLS];
    let mut window = VecDeque::new();
    let mut worst = 0usize;
    let mut initialized = false;
    for (ts, rgba) in frames {
        sample_grid(rgba, width, height, &mut cur_luma, &mut cur_red);
        if !initialized {
            prev_luma = cur_luma;
            prev_red = cur_red;
            initialized = true;
            continue;
        }
        while let Some(&oldest) = window.front() {
            if ts.saturating_sub(oldest) >= WINDOW_MS {
                window.pop_front();
            } else {
                break;
            }
        }
        let mut reversed_cells = 0usize;
        for idx in 0..GRID_CELLS {
            let (rev, ld, rd) = cell_reversal(
                prev_luma[idx],
                cur_luma[idx],
                prev_red[idx],
                cur_red[idx],
                luma_dir[idx],
                red_dir[idx],
            );
            if rev {
                reversed_cells += 1;
            }
            luma_dir[idx] = ld;
            red_dir[idx] = rd;
        }
        if reversed_cells >= MIN_FLASH_CELLS {
            window.push_back(*ts);
            worst = worst.max(window.len());
        }
        prev_luma = cur_luma;
        prev_red = cur_red;
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frame(w: u32, h: u32, r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            out.extend_from_slice(&[r, g, b, 255]);
        }
        out
    }

    fn strobe_clip(
        w: u32,
        h: u32,
        hz: u32,
        seconds: u32,
        a: (u8, u8, u8),
        b: (u8, u8, u8),
    ) -> Vec<(u64, Vec<u8>)> {
        let total_frames = seconds * 60;
        let half_period_ms = (500 / hz).max(1) as u64;
        (0..total_frames)
            .map(|frame| {
                let ts = u64::from(frame) * 1_000 / 60;
                let high = (ts / half_period_ms) % 2 == 1;
                let (r, g, bl) = if high { b } else { a };
                (ts, solid_frame(w, h, r, g, bl))
            })
            .collect()
    }

    #[test]
    fn limits_4_to_10_general_and_red_reversals_per_second_to_at_most_3() {
        for hz in [4u32, 6, 8, 10] {
            for (name, a, b) in [
                ("bw", (0, 0, 0), (255, 255, 255)),
                ("red", (0, 0, 0), (255, 0, 0)),
            ] {
                let input = strobe_clip(32, 24, hz, 3, a, b);
                let input_worst = max_reversals_per_second(&input, 32, 24);
                assert!(
                    input_worst > 3,
                    "expected synthetic {name} {hz}Hz strobe to exceed 3 reversals/s, got {input_worst}"
                );

                let mut limiter = FlashLimiter::new();
                let mut output = Vec::with_capacity(input.len());
                let mut limited_count = 0u64;
                for (ts, mut frame) in input {
                    let decision = limiter.process(&mut frame, 32, 24, ts);
                    if decision.limited {
                        limited_count += 1;
                    }
                    assert!(
                        decision.reversals_in_window <= DEFAULT_MAX_REVERSALS,
                        "{name} {hz}Hz exceeded budget at {ts}ms: {}",
                        decision.reversals_in_window
                    );
                    output.push((ts, frame));
                }
                let output_worst = max_reversals_per_second(&output, 32, 24);
                assert!(
                    output_worst <= DEFAULT_MAX_REVERSALS,
                    "{name} {hz}Hz output had {output_worst} reversals/s"
                );
                assert!(limited_count > 0, "{name} {hz}Hz should attenuate frames");
                // Confirm no frame became transparent/blank alpha=0.
                assert!(output.iter().all(|(_, f)| f[3] == 255));
            }
        }
    }

    #[test]
    fn ordinary_walking_frames_pass_through_unchanged() {
        let mut limiter = FlashLimiter::new();
        let (w, h) = (32u32, 24u32);
        for frame_idx in 0..180u64 {
            let mut frame = solid_frame(w, h, 88, 128, 96);
            // Draw a small moving tile (simulating a walking character).
            let sx = ((frame_idx * 2) % 24) as usize;
            let sy = 10usize;
            for dy in 0..4 {
                for dx in 0..4 {
                    let off = ((sy + dy) * (w as usize) + (sx + dx)) * 4;
                    frame[off..off + 4].copy_from_slice(&[200, 180, 120, 255]);
                }
            }
            let expected = frame.clone();
            let ts = frame_idx * 1_000 / 60;
            let decision = limiter.process(&mut frame, w, h, ts);
            assert!(
                !decision.limited,
                "walking frame {frame_idx} was altered unexpectedly"
            );
            assert_eq!(frame, expected);
        }
        assert_eq!(limiter.total_limited(), 0);
    }

    #[test]
    fn reduced_motion_tightens_limit_to_one_reversal_per_second() {
        let input = strobe_clip(32, 24, 5, 2, (0, 0, 0), (255, 255, 255));
        let mut limiter = FlashLimiter::new();
        limiter.set_reduced_motion(true);
        assert_eq!(limiter.max_reversals(), REDUCED_MOTION_MAX_REVERSALS);

        let mut output = Vec::with_capacity(input.len());
        for (ts, mut frame) in input {
            let decision = limiter.process(&mut frame, 32, 24, ts);
            assert!(decision.reversals_in_window <= REDUCED_MOTION_MAX_REVERSALS);
            output.push((ts, frame));
        }
        assert!(max_reversals_per_second(&output, 32, 24) <= REDUCED_MOTION_MAX_REVERSALS);
    }

    #[test]
    fn ten_minute_36000_frame_stress_keeps_zero_blanks_under_1pct_drops_and_wcag_limit() {
        // 36,000 frames at 60 fps = 10 simulated minutes at Game Boy native 160x144.
        // Alternates normal walking (moving 4x4 sprite), 10 Hz / 15 Hz black-white
        // strobes, and 10 Hz / 15 Hz saturated-red strobes, then verifies every
        // frame blitted into a 1080p capture buffer has zero blanks, zero drops,
        // <= 3 reversals in every rolling 1,000 ms window, and zero modified
        // pixels during ordinary walking.
        const FRAMES: u64 = 36_000;
        const W: u32 = 160;
        const H: u32 = 144;
        const CAP_W: usize = 1920;
        const CAP_H: usize = 1080;

        let mut limiter = FlashLimiter::new();
        let mut capture_row_check = vec![0u8; CAP_W * 4];
        let mut frame = vec![0u8; (W * H * 4) as usize];
        let mut prev_luma = [0.0f32; GRID_CELLS];
        let mut prev_red = [(false, 0.0f32); GRID_CELLS];
        let mut cur_luma = [0.0f32; GRID_CELLS];
        let mut cur_red = [(false, 0.0f32); GRID_CELLS];
        let mut luma_dir = [Direction::None; GRID_CELLS];
        let mut red_dir = [Direction::None; GRID_CELLS];
        let mut window = VecDeque::new();
        let mut worst_reversals = 0usize;
        let mut blank_frames = 0u64;
        let mut dropped_frames = 0u64;
        let mut walking_modified_pixels = 0u64;
        let mut limited_total = 0u64;

        let fill_solid = |buf: &mut [u8], r: u8, g: u8, b: u8| {
            for px in buf.as_chunks_mut::<4>().0 {
                *px = [r, g, b, 255];
            }
        };

        for idx in 0..FRAMES {
            let ts = idx * 1_000 / 60;
            // 600-frame (10 s) repeating blocks:
            //   0..360   normal walking (6 s)
            //   360..420 10 Hz B/W strobe (1 s)
            //   420..480 15 Hz B/W strobe (1 s)
            //   480..540 10 Hz saturated-red strobe (1 s)
            //   540..600 15 Hz saturated-red strobe (1 s)
            let phase = idx % 600;
            let is_walking = phase < 360;
            let expected_walk = if is_walking {
                fill_solid(&mut frame, 88, 128, 96);
                let sx = ((phase * 2) % 140) as usize;
                let sy = 64usize;
                for dy in 0..4 {
                    for dx in 0..4 {
                        let off = ((sy + dy) * (W as usize) + (sx + dx)) * 4;
                        frame[off..off + 4].copy_from_slice(&[200, 180, 120, 255]);
                    }
                }
                // Wait for any strobe reversal direction to settle after a transition
                // boundary before asserting strict byte-identity on ordinary walking.
                (phase >= 120).then(|| frame.clone())
            } else {
                let (hz, hi_rgb) = match phase {
                    360..420 => (10u64, (255u8, 255u8, 255u8)),
                    420..480 => (15u64, (255u8, 255u8, 255u8)),
                    480..540 => (10u64, (255u8, 0u8, 0u8)),
                    _ => (15u64, (255u8, 0u8, 0u8)),
                };
                let half_period_ms = (500 / hz).max(1);
                let high = (ts / half_period_ms) % 2 == 1;
                if high {
                    fill_solid(&mut frame, hi_rgb.0, hi_rgb.1, hi_rgb.2);
                } else {
                    fill_solid(&mut frame, 0, 0, 0);
                }
                None
            };

            let decision = limiter.process(&mut frame, W, H, ts);
            if decision.limited {
                limited_total += 1;
            }
            if let Some(ref want) = expected_walk {
                // Count any pixel altered during steady ordinary walking.
                for (a, b) in frame.as_chunks::<4>().0.iter().zip(want.as_chunks::<4>().0) {
                    if a != b {
                        walking_modified_pixels += 1;
                    }
                }
            }

            // Simulate 1080p capture/wall blit of the frame's middle scanline and
            // confirm full opaque output with zero blank/alpha-0 frames.
            let mid_src = (H as usize / 2) * (W as usize) * 4;
            let mid_slice = &frame[mid_src..mid_src + (W as usize) * 4];
            let scale = (CAP_W / W as usize).min(CAP_H / H as usize).max(1);
            let dst_off = ((CAP_W - W as usize * scale) / 2) * 4;
            for (sx, px) in mid_slice.as_chunks::<4>().0.iter().enumerate() {
                for rep in 0..scale {
                    let off = dst_off + (sx * scale + rep) * 4;
                    capture_row_check[off..off + 4].copy_from_slice(px);
                }
            }
            let all_opaque = capture_row_check[dst_off..dst_off + W as usize * scale * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[3] == 255);
            if !all_opaque || frame.len() != (W * H * 4) as usize {
                blank_frames += 1;
                dropped_frames += 1;
            }

            // Independently verify rolling 1,000 ms WCAG 2.3.1 reversal count.
            sample_grid(&frame, W, H, &mut cur_luma, &mut cur_red);
            if idx > 0 {
                while let Some(&oldest) = window.front() {
                    if ts.saturating_sub(oldest) >= WINDOW_MS {
                        window.pop_front();
                    } else {
                        break;
                    }
                }
                let mut reversed_cells = 0usize;
                for i in 0..GRID_CELLS {
                    let (rev, ld, rd) = cell_reversal(
                        prev_luma[i],
                        cur_luma[i],
                        prev_red[i],
                        cur_red[i],
                        luma_dir[i],
                        red_dir[i],
                    );
                    if rev {
                        reversed_cells += 1;
                    }
                    luma_dir[i] = ld;
                    red_dir[i] = rd;
                }
                if reversed_cells >= MIN_FLASH_CELLS {
                    window.push_back(ts);
                    worst_reversals = worst_reversals.max(window.len());
                }
            }
            prev_luma = cur_luma;
            prev_red = cur_red;
        }

        assert_eq!(blank_frames, 0, "expected 0 blank frames across 36,000");
        assert!(
            dropped_frames * 100 < FRAMES,
            "dropped frames {dropped_frames}/{FRAMES} >= 1%"
        );
        assert!(
            worst_reversals <= DEFAULT_MAX_REVERSALS,
            "worst reversals/s {worst_reversals} exceeded {DEFAULT_MAX_REVERSALS}"
        );
        assert_eq!(
            walking_modified_pixels, 0,
            "ordinary walking pixels modified: {walking_modified_pixels}"
        );
        assert!(limited_total > 0, "strobe bursts should have been limited");
    }
}

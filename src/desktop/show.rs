//! Live starter-hunt presentation: dot-map RGBA renderer, sampled-games wall
//! using `pokebrute::wall`, near-miss tracking, odds baseline, non-flashing
//! celebration state, 1x winning-attempt replay via `pokebrute::replay`,
//! optional starter nickname validation, and keep-card formatting.

use super::{audio, theme::ThemeKind, thousands};
use crate::runtime::Runtime;
use pokebrute::{
    Result,
    client::Client,
    control::Owner,
    game::{Dvs, Game, gen2_shiny},
    observation::Observation,
    proof::Inputs,
    protocol::{Command, MAX_RUN_FRAMES, Segment},
    replay::{Cut, Marker, PlaybackMode, ReplaySession, ReplaySpeed, cut_caption, status_caption},
    routine::{self, A, B},
    search::{self, AttemptDot},
    session,
    wall::{TileSlots, WallBuffer, WallLayout},
};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Estimated seconds a player spends per soft-reset starter attempt by hand.
pub const HAND_SECONDS_PER_TRY: u64 = 45;
/// Maximum number of near-miss entries kept for display.
pub const MAX_NEAR_MISSES: usize = 5;
/// Default dot-map framebuffer dimensions.
pub const DOT_WIDTH: u32 = 640;
pub const DOT_HEIGHT: u32 = 420;
/// Plot margins inside the dot-map framebuffer.
const PAD_LEFT: u32 = 44;
const PAD_RIGHT: u32 = 18;
const PAD_TOP: u32 = 18;
const PAD_BOTTOM: u32 = 34;
/// Hover grid resolution (each cell spans 4x4 pixels of the dot map).
const HOVER_SCALE: u32 = 4;
const HOVER_COLS: usize = (DOT_WIDTH / HOVER_SCALE) as usize;
const HOVER_ROWS: usize = (DOT_HEIGHT / HOVER_SCALE) as usize;
/// Wall spacing and border width in pixels.
const WALL_GAP: u32 = 4;
const WALL_BORDER: u32 = 2;
/// Maximum nickname length supported by Gen 1 and Gen 2 games.
pub const MAX_NICKNAME_LEN: usize = 10;

/// Active view inside the hunt show stage. Dot map comes first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShowView {
    #[default]
    DotMap,
    Wall,
}

impl ShowView {
    pub fn index(self) -> i32 {
        match self {
            Self::DotMap => 0,
            Self::Wall => 1,
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Wall,
            _ => Self::DotMap,
        }
    }
}

/// Selectable sampled-game wall capacities. Default is 24 tiles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WallSize {
    S12 = 12,
    #[default]
    S24 = 24,
    S48 = 48,
}

impl WallSize {
    pub fn count(self) -> usize {
        self as usize
    }

    pub fn index(self) -> i32 {
        match self {
            Self::S12 => 0,
            Self::S24 => 1,
            Self::S48 => 2,
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            0 => Self::S12,
            2 => Self::S48,
            _ => Self::S24,
        }
    }
}

/// Visual phase of the starter hunt show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShowPhase {
    #[default]
    Idle,
    Hunting,
    Replay,
    KeepCard,
}

/// Classification for a real attempt dot or sampled wall tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DotKind {
    Regular = 0,
    NearMiss = 1,
    Best = 2,
    Hit = 3,
}

/// A real close attempt that missed the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearMiss {
    pub delay: u32,
    pub dvs: Dvs,
    pub shiny: bool,
    pub reason: String,
}

/// Summary card shown once a hunt ends or hits its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepCard {
    pub species: String,
    pub nickname: String,
    pub dvs: Dvs,
    pub shiny: bool,
    pub target_met: bool,
    pub tries: u64,
    pub delay: u32,
    pub elapsed: Duration,
    pub hand_estimate: String,
    pub rarity: String,
    pub proof_status: String,
}

/// RGBA8 palette derived from the active desktop theme. All colors are static
/// and opaque (no flashing or strobing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShowPalette {
    pub background: [u8; 4],
    pub plot_bg: [u8; 4],
    pub grid: [u8; 4],
    pub axis: [u8; 4],
    pub target_guide: [u8; 4],
    pub regular_dot: [u8; 4],
    pub near_miss: [u8; 4],
    pub best: [u8; 4],
    pub hit: [u8; 4],
    pub wall_border: [u8; 4],
}

impl ShowPalette {
    pub fn for_theme(theme: ThemeKind) -> Self {
        match theme {
            ThemeKind::Night => Self {
                background: [7, 11, 12, 255],
                plot_bg: [14, 20, 22, 255],
                grid: [32, 43, 46, 255],
                axis: [111, 130, 132, 255],
                target_guide: [92, 184, 92, 255],
                regular_dot: [92, 134, 178, 255],
                near_miss: [110, 159, 212, 255],
                best: [229, 193, 91, 255],
                hit: [92, 184, 92, 255],
                wall_border: [40, 53, 56, 255],
            },
            ThemeKind::Light => Self {
                background: [234, 229, 217, 255],
                plot_bg: [245, 242, 235, 255],
                grid: [210, 203, 189, 255],
                axis: [92, 104, 106, 255],
                target_guide: [46, 125, 50, 255],
                regular_dot: [64, 110, 158, 255],
                near_miss: [30, 90, 150, 255],
                best: [176, 130, 16, 255],
                hit: [46, 125, 50, 255],
                wall_border: [191, 183, 167, 255],
            },
            ThemeKind::GreenScreen => Self {
                background: [15, 56, 15, 255],
                plot_bg: [23, 63, 23, 255],
                grid: [48, 98, 48, 255],
                axis: [139, 172, 15, 255],
                target_guide: [155, 188, 15, 255],
                regular_dot: [72, 128, 48, 255],
                near_miss: [139, 172, 15, 255],
                best: [155, 188, 15, 255],
                hit: [155, 188, 15, 255],
                wall_border: [48, 98, 48, 255],
            },
        }
    }

    pub fn border_for(&self, kind: DotKind) -> [u8; 4] {
        match kind {
            DotKind::Regular => self.wall_border,
            DotKind::NearMiss => self.near_miss,
            DotKind::Best => self.best,
            DotKind::Hit => self.hit,
        }
    }
}

/// Format an elapsed search duration as `MM:SS` or `H:MM:SS`.
pub fn format_duration(elapsed: Duration) -> String {
    let total_secs = elapsed.as_secs();
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Estimate how long `tries` starter attempts would take by hand at 45 s each.
pub fn format_hand_estimate(tries: u64) -> String {
    let secs = tries.saturating_mul(HAND_SECONDS_PER_TRY);
    if secs < 60 {
        format!("~{secs} s by hand (est., {HAND_SECONDS_PER_TRY} s/try)")
    } else if secs < 3600 {
        format!(
            "~{:.1} min by hand (est., {HAND_SECONDS_PER_TRY} s/try)",
            secs as f64 / 60.0
        )
    } else if secs < 86_400 {
        format!(
            "~{:.1} hours by hand (est., {HAND_SECONDS_PER_TRY} s/try)",
            secs as f64 / 3600.0
        )
    } else {
        format!(
            "~{:.1} days by hand (est., {HAND_SECONDS_PER_TRY} s/try)",
            secs as f64 / 86_400.0
        )
    }
}

/// Exact per-attempt odds denominator and description for standard targets.
pub fn odds_denominator(target: Option<search::Target>, game: Game) -> Option<(u64, &'static str)> {
    let target = target?;
    if game == Game::Crystal && target.shiny {
        if target.attack >= 15 {
            Some((65_536, "the perfect shiny"))
        } else {
            Some((8_192, "a shiny"))
        }
    } else if target.attack == 15
        && target.defense == 15
        && target.speed == 15
        && target.special == 15
    {
        Some((65_536, "perfect DVs"))
    } else {
        None
    }
}

/// Cumulative baseline probability assuming independent uniform trials.
pub fn cumulative_odds(readable: u64, denominator: u64) -> f64 {
    if readable == 0 || denominator == 0 {
        return 0.0;
    }
    1.0 - (1.0 - 1.0 / denominator as f64).powf(readable as f64)
}

/// Plain-language rarity label for a found starter.
pub fn rarity_label(dvs: &Dvs, game: Game) -> String {
    let shiny = game == Game::Crystal && gen2_shiny(dvs);
    if shiny && dvs.attack == 15 {
        "1 in 65,536 (perfect shiny, max Attack)".into()
    } else if shiny {
        "1 in 8,192 (shiny)".into()
    } else if dvs.attack == 15 && dvs.defense == 15 && dvs.speed == 15 && dvs.special == 15 {
        "1 in 65,536 (perfect 15/15/15/15 DVs)".into()
    } else {
        let total = u32::from(dvs.attack)
            + u32::from(dvs.defense)
            + u32::from(dvs.speed)
            + u32::from(dvs.special);
        format!("DV total {total}/60 (not shiny)")
    }
}

/// Explain why an attempt counts as a near miss for `target`, or `None`.
pub fn near_miss_reason(dvs: &Dvs, target: Option<search::Target>, game: Game) -> Option<String> {
    if let Some(target) = target {
        if target.met(dvs) {
            return None;
        }
        if game == Game::Crystal && target.shiny {
            let shiny = gen2_shiny(dvs);
            if target.attack >= 15 && shiny && dvs.attack < 15 {
                return Some(format!(
                    "Shiny, Attack {} (needed {})",
                    dvs.attack, target.attack
                ));
            }
            if dvs.defense == 10 && dvs.speed == 10 && dvs.special == 10 {
                return Some(format!("10/10/10, Atk {} (no parity)", dvs.attack));
            }
            let exact_tens = u8::from(dvs.defense == 10)
                + u8::from(dvs.speed == 10)
                + u8::from(dvs.special == 10);
            let close_off =
                (dvs.defense.abs_diff(10) + dvs.speed.abs_diff(10) + dvs.special.abs_diff(10)) == 1;
            let shiny_attack = (dvs.attack & 0b0010) != 0;
            if exact_tens == 2 && close_off && shiny_attack {
                return Some("1 DV off shiny".into());
            }
            return None;
        }
        let target_total = u32::from(target.attack)
            + u32::from(target.defense)
            + u32::from(target.speed)
            + u32::from(target.special);
        let total = u32::from(dvs.attack)
            + u32::from(dvs.defense)
            + u32::from(dvs.speed)
            + u32::from(dvs.special);
        if total >= target_total.saturating_sub(4) && total >= 52 {
            return Some(format!("DV total {total}/60 (close to target)"));
        }
        return None;
    }
    let total = u32::from(dvs.attack)
        + u32::from(dvs.defense)
        + u32::from(dvs.speed)
        + u32::from(dvs.special);
    if game == Game::Crystal && gen2_shiny(dvs) {
        Some("Shiny starter".into())
    } else if total >= 56 {
        Some(format!("High DV total {total}/60"))
    } else {
        None
    }
}

/// Format a nickname input for Gen 1/2 starter naming. Empty returns empty
/// (meaning keep the game's default species name).
pub fn sanitize_nickname(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.chars().count() > MAX_NICKNAME_LEN {
        return Err(format!("Nickname must be at most {MAX_NICKNAME_LEN} characters").into());
    }
    for ch in trimmed.chars() {
        let supported =
            ch.is_ascii_alphabetic() || ch == ' ' || ch == '-' || ch == '!' || ch == '?';
        if !supported {
            return Err(format!(
                "Nickname character '{ch}' is not supported (use letters, spaces, -, !, or ?)"
            )
            .into());
        }
    }
    Ok(trimmed.to_owned())
}

/// Crystal's uppercase and lowercase naming keyboard pages (3 rows of 9 letters
/// plus symbol rows). Checked against the real Crystal 1.1 ROM by the ignored
/// `crystal_nickname_and_proof_round_trip` test.
pub fn crystal_name_cell(ch: char) -> Option<(bool, usize, usize)> {
    const UPPER: [&str; 3] = ["ABCDEFGHI", "JKLMNOPQR", "STUVWXYZ "];
    const LOWER: [&str; 3] = ["abcdefghi", "jklmnopqr", "stuvwxyz "];
    if ch == '-' {
        return Some((false, 3, 2));
    }
    if ch == '?' {
        return Some((false, 3, 0));
    }
    if ch == '!' {
        return Some((false, 3, 1));
    }
    for (row, line) in UPPER.iter().enumerate() {
        if let Some(col) = line.find(ch) {
            return Some((false, row, col));
        }
    }
    for (row, line) in LOWER.iter().enumerate() {
        if let Some(col) = line.find(ch) {
            return Some((true, row, col));
        }
    }
    None
}

/// Move cursor on the 9-column naming screen grid from `from` to `to` using
/// shortest wrapped steps. Each press + release is 16 frames.
pub fn naming_move_segments(from: (usize, usize), to: (usize, usize)) -> Vec<Segment> {
    let mut segments = Vec::new();
    let cols = 9usize;
    let dx = (to.1 + cols - from.1) % cols;
    let (h_key, h_steps) = if dx <= cols / 2 {
        (routine::RIGHT, dx)
    } else {
        (routine::LEFT, cols - dx)
    };
    let dy = to.0 as isize - from.0 as isize;
    let (v_key, v_steps) = if dy >= 0 {
        (routine::DOWN, dy as usize)
    } else {
        (routine::UP, (-dy) as usize)
    };
    for _ in 0..h_steps {
        segments.push(Segment {
            keys: u16::from(h_key),
            frames: 4,
        });
        segments.push(Segment {
            keys: 0,
            frames: 12,
        });
    }
    for _ in 0..v_steps {
        segments.push(Segment {
            keys: u16::from(v_key),
            frames: 4,
        });
        segments.push(Segment {
            keys: 0,
            frames: 12,
        });
    }
    segments
}

/// Whether the screen shows a Crystal naming keyboard.
fn on_naming_keyboard(observation: &Observation) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains("END")))
}

/// Whether the screen shows the YES/NO nickname prompt.
fn on_nickname_prompt(observation: &Observation) -> bool {
    observation
        .menu
        .as_ref()
        .is_some_and(|menu| menu.cursor_line.contains("YES"))
}

/// Answer YES to Crystal's nickname prompt and enter `name` through button
/// presses alone. Returns without changing anything if `name` is empty.
pub fn type_crystal_nickname(driver: &mut impl routine::Driver, name: &str) -> Result<bool> {
    let clean = sanitize_nickname(name)?;
    if clean.is_empty() {
        return Ok(false);
    }
    // Wait up to ~2000 frames for the nickname YES/NO prompt or keyboard.
    let mut prompt_found = false;
    for _ in 0..120 {
        let obs = driver.run(&[Segment { keys: 0, frames: 2 }])?;
        if on_naming_keyboard(&obs) {
            prompt_found = true;
            break;
        }
        if on_nickname_prompt(&obs) {
            driver.run(&[
                Segment {
                    keys: u16::from(A),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 24,
                },
            ])?;
            prompt_found = true;
            break;
        }
        if obs.scene == pokebrute::observation::Scene::Overworld {
            return Ok(false);
        }
        driver.run(&[
            Segment {
                keys: u16::from(B),
                frames: 4,
            },
            Segment {
                keys: 0,
                frames: 12,
            },
        ])?;
    }
    if !prompt_found {
        return Err("Nickname prompt did not appear".into());
    }
    // Wait for keyboard to open.
    let mut on_kb = false;
    for _ in 0..60 {
        let obs = driver.run(&[Segment {
            keys: 0,
            frames: 12,
        }])?;
        if on_naming_keyboard(&obs) {
            on_kb = true;
            break;
        }
    }
    if !on_kb {
        return Err("Naming keyboard did not open".into());
    }
    // Crystal's naming screen starts in uppercase at (0, 0). Pressing SELECT
    // toggles uppercase/lowercase. Pressing START jumps straight to END.
    let mut cursor = (0usize, 0usize);
    let mut lower = false;
    for ch in clean.chars() {
        let Some((want_lower, row, col)) = crystal_name_cell(ch) else {
            continue;
        };
        if want_lower != lower && ch.is_ascii_alphabetic() {
            driver.run(&[
                Segment {
                    keys: u16::from(routine::SELECT),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 12,
                },
            ])?;
            lower = want_lower;
        }
        let mut segs = naming_move_segments(cursor, (row, col));
        segs.push(Segment {
            keys: u16::from(A),
            frames: 4,
        });
        segs.push(Segment {
            keys: 0,
            frames: 12,
        });
        driver.run(&segs)?;
        cursor = (row, col);
    }
    // Confirm the name with START then A.
    driver.run(&[
        Segment {
            keys: u16::from(routine::START),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 12,
        },
        Segment {
            keys: u16::from(A),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 24,
        },
    ])?;
    Ok(true)
}

fn fill_rect(buf: &mut [u8], width: u32, x: u32, y: u32, w: u32, h: u32, color: [u8; 4]) {
    let stride = (width as usize) * 4;
    let max_h = (buf.len() / stride) as u32;
    let y_end = y.saturating_add(h).min(max_h);
    let x_end = x.saturating_add(w).min(width);
    for py in y..y_end {
        let row = (py as usize) * stride;
        for px in x..x_end {
            let off = row + (px as usize) * 4;
            buf[off..off + 4].copy_from_slice(&color);
        }
    }
}

fn stamp_ring(buf: &mut [u8], width: u32, cx: u32, cy: u32, radius: i32, color: [u8; 4]) {
    let max_h = (buf.len() / ((width as usize) * 4)) as i32;
    let max_w = width as i32;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx.abs() != radius && dy.abs() != radius {
                continue;
            }
            let x = cx as i32 + dx;
            let y = cy as i32 + dy;
            if x >= 0 && y >= 0 && x < max_w && y < max_h {
                let off = ((y as usize) * (width as usize) + (x as usize)) * 4;
                buf[off..off + 4].copy_from_slice(&color);
            }
        }
    }
}

/// RGBA dot map that plots every real attempt with zero faked points.
///
/// X axis: `DEF + SPD + SPC` (0..=45; Crystal shiny line sits at 30).
/// Y axis: `Attack DV` (0..=15, top is 15).
/// Within each cell, a deterministic hash of `(dvs, delay)` spreads points so
/// overlapping outcomes remain visible without inventing coordinates.
pub struct DotMapCanvas {
    width: u32,
    height: u32,
    palette: ShowPalette,
    target: Option<search::Target>,
    game: Game,
    /// Persistent base layer with grid lines and all regular dots.
    base_pixels: Vec<u8>,
    /// Final composited image including near-miss, best, and hit markers.
    frame_pixels: Vec<u8>,
    /// Highest-priority real attempt stored in each 4x4 hover bucket.
    hover: Vec<Option<(DotKind, AttemptDot)>>,
    pub total_plotted: u64,
    pub near_misses: Vec<NearMiss>,
    best_dot: Option<AttemptDot>,
    hit_dot: Option<AttemptDot>,
    dirty: bool,
}

impl DotMapCanvas {
    pub fn new(game: Game, target: Option<search::Target>, theme: ThemeKind) -> Self {
        let palette = ShowPalette::for_theme(theme);
        let bytes = (DOT_WIDTH as usize) * (DOT_HEIGHT as usize) * 4;
        let mut canvas = Self {
            width: DOT_WIDTH,
            height: DOT_HEIGHT,
            palette,
            target,
            game,
            base_pixels: vec![0; bytes],
            frame_pixels: vec![0; bytes],
            hover: vec![None; HOVER_COLS * HOVER_ROWS],
            total_plotted: 0,
            near_misses: Vec::new(),
            best_dot: None,
            hit_dot: None,
            dirty: true,
        };
        canvas.draw_backdrop();
        canvas
    }

    pub fn set_theme(&mut self, theme: ThemeKind) {
        let next = ShowPalette::for_theme(theme);
        if next != self.palette {
            let old = self.palette;
            let pairs = [
                (old.background, next.background),
                (old.plot_bg, next.plot_bg),
                (old.grid, next.grid),
                (old.axis, next.axis),
                (old.target_guide, next.target_guide),
                (old.regular_dot, next.regular_dot),
            ];
            for pixel in self.base_pixels.as_chunks_mut::<4>().0 {
                for &(from, to) in &pairs {
                    if *pixel == from {
                        *pixel = to;
                        break;
                    }
                }
            }
            self.palette = next;
            self.dirty = true;
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Return the RGBA buffer only when it changed since the last read.
    pub fn pixels_if_dirty(&mut self) -> Option<&[u8]> {
        self.dirty.then(|| self.pixels())
    }

    pub fn pixels(&mut self) -> &[u8] {
        if self.dirty {
            self.frame_pixels.copy_from_slice(&self.base_pixels);
            for miss in &self.near_misses {
                let (x, y) = self.dot_coords(&miss.dvs, miss.delay);
                fill_rect(
                    &mut self.frame_pixels,
                    self.width,
                    x.saturating_sub(2),
                    y.saturating_sub(2),
                    5,
                    5,
                    self.palette.near_miss,
                );
            }
            if let Some(best) = self.best_dot {
                let (x, y) = self.dot_coords(&best.dvs, best.delay);
                fill_rect(
                    &mut self.frame_pixels,
                    self.width,
                    x.saturating_sub(2),
                    y.saturating_sub(2),
                    5,
                    5,
                    self.palette.best,
                );
                stamp_ring(
                    &mut self.frame_pixels,
                    self.width,
                    x,
                    y,
                    4,
                    self.palette.best,
                );
            }
            if let Some(hit) = self.hit_dot {
                let (x, y) = self.dot_coords(&hit.dvs, hit.delay);
                fill_rect(
                    &mut self.frame_pixels,
                    self.width,
                    x.saturating_sub(3),
                    y.saturating_sub(3),
                    7,
                    7,
                    self.palette.hit,
                );
                stamp_ring(
                    &mut self.frame_pixels,
                    self.width,
                    x,
                    y,
                    6,
                    self.palette.best,
                );
                stamp_ring(
                    &mut self.frame_pixels,
                    self.width,
                    x,
                    y,
                    7,
                    self.palette.hit,
                );
            }
            self.dirty = false;
        }
        &self.frame_pixels
    }

    fn plot_rect(&self) -> (u32, u32, u32, u32) {
        let w = self.width - PAD_LEFT - PAD_RIGHT;
        let h = self.height - PAD_TOP - PAD_BOTTOM;
        (PAD_LEFT, PAD_TOP, w, h)
    }

    fn draw_backdrop(&mut self) {
        fill_rect(
            &mut self.base_pixels,
            self.width,
            0,
            0,
            self.width,
            self.height,
            self.palette.background,
        );
        let (px, py, pw, ph) = self.plot_rect();
        fill_rect(
            &mut self.base_pixels,
            self.width,
            px,
            py,
            pw,
            ph,
            self.palette.plot_bg,
        );
        // Subtle vertical grid lines every 10 DV points of DEF+SPD+SPC.
        for sum in [10u32, 20, 30, 40] {
            let x = px + (sum * (pw - 1)) / 45;
            fill_rect(
                &mut self.base_pixels,
                self.width,
                x,
                py,
                1,
                ph,
                self.palette.grid,
            );
        }
        // Subtle horizontal grid lines at Attack 0, 5, 10, 15.
        for atk in [0u32, 5, 10, 15] {
            let y = py + ((15 - atk) * (ph - 1)) / 15;
            fill_rect(
                &mut self.base_pixels,
                self.width,
                px,
                y,
                pw,
                1,
                self.palette.grid,
            );
        }
        // Target guide line for Crystal shiny hunts (DEF+SPD+SPC == 30) or perfect DVs.
        if let Some(target) = self.target {
            if self.game == Game::Crystal && target.shiny {
                let col_x = px + (30 * (pw - 1)) / 45;
                let cell_w = (pw / 46).max(6);
                let gx = col_x.saturating_sub(cell_w / 2);
                fill_rect(
                    &mut self.base_pixels,
                    self.width,
                    gx,
                    py,
                    1,
                    ph,
                    self.palette.target_guide,
                );
                fill_rect(
                    &mut self.base_pixels,
                    self.width,
                    gx + cell_w,
                    py,
                    1,
                    ph,
                    self.palette.target_guide,
                );
            } else {
                let min_other =
                    u32::from(target.defense) + u32::from(target.speed) + u32::from(target.special);
                let x = px + (min_other * (pw - 1)) / 45;
                let y = py + ((15 - u32::from(target.attack)) * (ph - 1)) / 15;
                fill_rect(
                    &mut self.base_pixels,
                    self.width,
                    x,
                    py,
                    1,
                    y.saturating_sub(py).saturating_add(1),
                    self.palette.target_guide,
                );
                fill_rect(
                    &mut self.base_pixels,
                    self.width,
                    x,
                    y,
                    (px + pw).saturating_sub(x),
                    1,
                    self.palette.target_guide,
                );
            }
        }
        // Crisp plot border axes.
        fill_rect(
            &mut self.base_pixels,
            self.width,
            px,
            py + ph - 1,
            pw,
            2,
            self.palette.axis,
        );
        fill_rect(
            &mut self.base_pixels,
            self.width,
            px,
            py,
            2,
            ph,
            self.palette.axis,
        );
        self.dirty = true;
    }

    fn dot_coords(&self, dvs: &Dvs, delay: u32) -> (u32, u32) {
        let (px, py, pw, ph) = self.plot_rect();
        let other = u32::from(dvs.defense) + u32::from(dvs.speed) + u32::from(dvs.special);
        let atk = u32::from(dvs.attack);
        let cell_w = (pw / 46).max(2);
        let cell_h = (ph / 16).max(2);
        let base_x = px + (other * (pw - cell_w)) / 45;
        let base_y = py + ((15 - atk) * (ph - cell_h)) / 15;
        let hash = delay
            .wrapping_mul(2_654_435_761)
            .wrapping_add(u32::from(dvs.defense) * 97)
            .wrapping_add(u32::from(dvs.speed) * 389)
            .wrapping_add(u32::from(dvs.special) * 1543);
        let jx = hash % cell_w;
        let jy = (hash >> 8) % cell_h;
        (
            (base_x + jx).clamp(px + 2, px + pw - 3),
            (base_y + jy).clamp(py + 2, py + ph - 3),
        )
    }

    fn record_hover(&mut self, x: u32, y: u32, kind: DotKind, dot: AttemptDot) {
        let col = (x / HOVER_SCALE) as usize;
        let row = (y / HOVER_SCALE) as usize;
        if col >= HOVER_COLS || row >= HOVER_ROWS {
            return;
        }
        let slot = &mut self.hover[row * HOVER_COLS + col];
        if slot.is_none_or(|(existing, _)| kind >= existing) {
            *slot = Some((kind, dot));
        }
    }

    /// Plot one real attempt and return its classification.
    pub fn plot(&mut self, dot: AttemptDot) -> DotKind {
        self.total_plotted += 1;
        let is_hit = self.target.is_some_and(|target| target.met(&dot.dvs));
        let mut kind = if is_hit {
            DotKind::Hit
        } else {
            DotKind::Regular
        };
        let rank_of = |candidate: &AttemptDot| {
            (
                search::Target::rank(self.target, &candidate.dvs),
                std::cmp::Reverse(candidate.delay),
            )
        };
        if is_hit {
            if self
                .hit_dot
                .is_none_or(|current| rank_of(&dot) > rank_of(&current))
            {
                self.hit_dot = Some(dot);
            }
            self.best_dot = self.hit_dot;
        } else if self
            .best_dot
            .is_none_or(|current| rank_of(&dot) > rank_of(&current))
        {
            self.best_dot = Some(dot);
            kind = DotKind::Best;
        }
        if let Some(reason) = near_miss_reason(&dot.dvs, self.target, self.game) {
            if kind == DotKind::Regular {
                kind = DotKind::NearMiss;
            }
            if !self
                .near_misses
                .iter()
                .any(|entry| entry.delay == dot.delay)
            {
                self.near_misses.push(NearMiss {
                    delay: dot.delay,
                    dvs: dot.dvs,
                    shiny: dot.shiny,
                    reason,
                });
                self.near_misses.sort_by(|a, b| {
                    let ra = (
                        search::Target::rank(self.target, &a.dvs),
                        std::cmp::Reverse(a.delay),
                    );
                    let rb = (
                        search::Target::rank(self.target, &b.dvs),
                        std::cmp::Reverse(b.delay),
                    );
                    rb.cmp(&ra)
                });
                self.near_misses.truncate(MAX_NEAR_MISSES);
            }
        }
        let (x, y) = self.dot_coords(&dot.dvs, dot.delay);
        fill_rect(
            &mut self.base_pixels,
            self.width,
            x.saturating_sub(1),
            y.saturating_sub(1),
            2,
            2,
            self.palette.regular_dot,
        );
        self.record_hover(x, y, kind, dot);
        self.dirty = true;
        kind
    }

    /// Look up the real attempt plotted under normalized pointer coordinates
    /// `(0.0..=1.0, 0.0..=1.0)`. Searches a small radius so dots feel easy to hit.
    pub fn inspect_at(&self, norm_x: f32, norm_y: f32, starter_name: &str) -> Option<String> {
        if !(0.0..=1.0).contains(&norm_x) || !(0.0..=1.0).contains(&norm_y) {
            return None;
        }
        let col = ((norm_x * HOVER_COLS as f32).floor() as isize).clamp(0, HOVER_COLS as isize - 1);
        let row = ((norm_y * HOVER_ROWS as f32).floor() as isize).clamp(0, HOVER_ROWS as isize - 1);
        let mut best: Option<(DotKind, AttemptDot)> = None;
        for dr in -1..=1 {
            for dc in -1..=1 {
                let c = col + dc;
                let r = row + dr;
                if c < 0 || r < 0 || c >= HOVER_COLS as isize || r >= HOVER_ROWS as isize {
                    continue;
                }
                if let Some(entry) = self.hover[r as usize * HOVER_COLS + c as usize]
                    && best.is_none_or(|(kind, _)| entry.0 > kind)
                {
                    best = Some(entry);
                }
            }
        }
        let (kind, dot) = best?;
        let tag = match (kind, self.game == Game::Crystal && dot.shiny) {
            (DotKind::Hit, true) => " (SHINY HIT)",
            (DotKind::Hit, false) => " (TARGET HIT)",
            (_, true) => " (shiny)",
            (DotKind::Best, false) => " (best so far)",
            (DotKind::NearMiss, false) => " (near miss)",
            _ => "",
        };
        Some(format!(
            "Try #{}: {starter_name}, DVs {}/{}/{}/{} (HP {}){tag}",
            thousands(u64::from(dot.delay)),
            dot.dvs.attack,
            dot.dvs.defense,
            dot.dvs.speed,
            dot.dvs.special,
            dot.dvs.hp
        ))
    }
}

/// Sampled-game wall backed by `pokebrute::wall::{WallBuffer, TileSlots}`.
pub struct HuntWall {
    size: WallSize,
    screen_w: u32,
    screen_h: u32,
    palette: ShowPalette,
    buffer: WallBuffer,
    slots: Arc<TileSlots>,
    generation: u64,
    populated_slots: Vec<bool>,
    populated: usize,
    next_slot: usize,
    dirty: bool,
}

impl HuntWall {
    pub fn new(size: WallSize, screen_w: u32, screen_h: u32, theme: ThemeKind) -> Self {
        let palette = ShowPalette::for_theme(theme);
        let layout = WallLayout::for_count(size.count(), screen_w, screen_h, WALL_GAP, WALL_BORDER)
            .expect("valid wall layout");
        let buffer = WallBuffer::new(layout, palette.background, palette.wall_border);
        let slots = Arc::new(TileSlots::new(size.count()));
        Self {
            size,
            screen_w,
            screen_h,
            palette,
            buffer,
            slots,
            generation: 0,
            populated_slots: vec![false; size.count()],
            populated: 0,
            next_slot: 0,
            dirty: true,
        }
    }

    pub fn size(&self) -> WallSize {
        self.size
    }

    pub fn slots(&self) -> Arc<TileSlots> {
        Arc::clone(&self.slots)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub fn populated(&self) -> usize {
        self.populated
    }

    pub fn layout(&self) -> WallLayout {
        self.buffer.layout()
    }

    pub fn pixels(&self) -> &[u8] {
        self.buffer.pixels()
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Truthful sampled label, e.g. `"4 of 43,118 tries"`.
    pub fn label(&self, total_tries: u64) -> String {
        let shown = self.populated.min(total_tries as usize);
        format!(
            "{} of {} tries",
            thousands(shown as u64),
            thousands(total_tries)
        )
    }

    fn copy_tile_out(&self, index: usize) -> Option<Vec<u8>> {
        let layout = self.buffer.layout();
        let (ox, oy) = layout.tile_origin(index)?;
        let src_stride = (layout.width as usize) * 4;
        let row_bytes = (layout.tile_width as usize) * 4;
        let src = self.buffer.pixels();
        let mut tile = Vec::with_capacity(layout.tile_bytes());
        for dy in 0..layout.tile_height {
            let start = ((oy + dy) as usize) * src_stride + (ox as usize) * 4;
            tile.extend_from_slice(&src[start..start + row_bytes]);
        }
        Some(tile)
    }

    fn copy_border_out(&self, index: usize) -> Option<[u8; 4]> {
        let layout = self.buffer.layout();
        if layout.border == 0 {
            return None;
        }
        let (ox, oy) = layout.tile_origin(index)?;
        let off = (((oy - 1) as usize) * (layout.width as usize) + (ox as usize)) * 4;
        let src = self.buffer.pixels();
        Some([src[off], src[off + 1], src[off + 2], 255])
    }

    /// Switch between 12, 24, and 48 tiles while preserving already-sampled
    /// real frames that still fit.
    pub fn resize(&mut self, size: WallSize) {
        if size == self.size {
            return;
        }
        let layout = WallLayout::for_count(
            size.count(),
            self.screen_w,
            self.screen_h,
            WALL_GAP,
            WALL_BORDER,
        )
        .expect("valid wall layout");
        let mut buffer = WallBuffer::new(layout, self.palette.background, self.palette.wall_border);
        let mut populated_slots = vec![false; size.count()];
        let mut populated = 0;
        let keep = self.populated_slots.len().min(size.count());
        for (index, slot_flag) in populated_slots.iter_mut().enumerate().take(keep) {
            if !self.populated_slots[index] {
                continue;
            }
            if let Some(tile) = self.copy_tile_out(index)
                && buffer.set_tile(index, &tile).is_ok()
            {
                if let Some(color) = self.copy_border_out(index) {
                    let _ = buffer.set_border(index, color);
                }
                *slot_flag = true;
                populated += 1;
            }
        }
        self.size = size;
        self.buffer = buffer;
        self.slots = Arc::new(TileSlots::new(size.count()));
        self.generation = self.generation.wrapping_add(1);
        self.populated_slots = populated_slots;
        self.populated = populated;
        self.next_slot %= size.count();
        self.dirty = true;
    }

    /// Apply one newly captured real frame directly and mark it populated.
    #[cfg(test)]
    pub fn put_tile(&mut self, index: usize, pixels: Vec<u8>, kind: DotKind) -> bool {
        if index >= self.size.count() {
            return false;
        }
        let border = self.palette.border_for(kind);
        if self.buffer.set_tile(index, &pixels).is_err() {
            return false;
        }
        let _ = self.buffer.set_border(index, border);
        if !self.populated_slots[index] {
            self.populated_slots[index] = true;
            self.populated += 1;
        }
        self.dirty = true;
        true
    }

    /// Choose the next tile index in round-robin order.
    pub fn next_slot(&mut self) -> usize {
        let index = self.next_slot % self.size.count();
        self.next_slot = (index + 1) % self.size.count();
        index
    }

    /// Drain lock-free frames published by background samplers into the buffer.
    pub fn drain_slots(&mut self) -> usize {
        let updated = self.slots.drain_into(&mut self.buffer);
        if updated > 0 {
            self.dirty = true;
        }
        updated
    }
}

/// Request sent to the single optional wall-sampler worker when Wall view is open.
#[derive(Clone)]
pub struct WallSample {
    pub generation: u64,
    pub slots: Arc<TileSlots>,
    pub slot: usize,
    pub delay: u32,
    pub dvs: Dvs,
    pub kind: DotKind,
}

/// Optional background video sampler that replays real completed attempts
/// from `base` into each sample's target `TileSlots` ONLY while the Wall view
/// is visible.
pub struct WallSampler {
    stop: Arc<AtomicBool>,
    pending: Arc<Mutex<Option<WallSample>>>,
    thread: Option<JoinHandle<()>>,
}

impl WallSampler {
    pub fn spawn(
        executable: &Path,
        backend: &Path,
        parent: &Path,
        base: &str,
        theme: ThemeKind,
        on_filled: Arc<Mutex<Vec<(u64, usize, DotKind)>>>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let pending: Arc<Mutex<Option<WallSample>>> = Arc::new(Mutex::new(None));
        let stop_flag = Arc::clone(&stop);
        let pending_slot = Arc::clone(&pending);
        let executable = executable.to_owned();
        let backend = backend.to_owned();
        let parent = parent.to_owned();
        let base = base.to_owned();
        let palette = ShowPalette::for_theme(theme);
        let thread = thread::spawn(move || {
            let Some(root) = parent.parent() else {
                return;
            };
            let Ok((directory, checkpoint)) = session::branch(&parent, &base, root) else {
                return;
            };
            let Ok(mut client) = Client::spawn(&executable, &directory, &backend) else {
                let _ = session::remove_branch(&directory);
                return;
            };
            let taken = client.request(Command::Control {
                owner: Owner::Agent,
            });
            let Ok(mut epoch) = taken.map(|reply| reply.header.epoch) else {
                let _ = client.stop();
                drop(client);
                let _ = session::remove_branch(&directory);
                return;
            };
            while !stop_flag.load(Ordering::Acquire) {
                let next = pending_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take();
                let Some(sample) = next else {
                    thread::sleep(Duration::from_millis(40));
                    continue;
                };
                if let Ok((new_epoch, Some(pixels))) = capture_attempt_frame(
                    &mut client,
                    &mut epoch,
                    &checkpoint,
                    sample.delay,
                    sample.dvs,
                ) {
                    epoch = new_epoch;
                    sample.slots.publish(
                        sample.slot,
                        pixels,
                        Some(palette.border_for(sample.kind)),
                    );
                    on_filled.lock().unwrap_or_else(|p| p.into_inner()).push((
                        sample.generation,
                        sample.slot,
                        sample.kind,
                    ));
                }
            }
            let _ = client.stop();
            drop(client);
            let _ = session::remove_branch(&directory);
        });
        Self {
            stop,
            pending,
            thread: Some(thread),
        }
    }

    pub fn submit(&self, sample: WallSample) {
        let mut slot = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let replace = slot
            .as_ref()
            .is_none_or(|current| sample.kind >= current.kind);
        if replace {
            *slot = Some(sample);
        }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WallSampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn capture_attempt_frame(
    client: &mut Client,
    epoch: &mut u64,
    checkpoint: &str,
    delay: u32,
    expected_dvs: Dvs,
) -> Result<(u64, Option<Vec<u8>>)> {
    let restored = client.request(Command::Restore {
        checkpoint: checkpoint.into(),
        epoch: *epoch,
        owner: Owner::Agent,
        instead_of: None,
    })?;
    if let Some(error) = restored.header.error {
        return Err(error.into());
    }
    *epoch = restored.header.epoch;
    let mut left = u64::from(delay);
    while left > 0 {
        let step = left.min(u64::from(MAX_RUN_FRAMES));
        let reply = client.request(Command::Run {
            segments: vec![Segment {
                keys: 0,
                frames: u16::try_from(step)?,
            }],
            epoch: *epoch,
            owner: Owner::Agent,
            video: false,
            observe: false,
        })?;
        *epoch = reply.header.epoch;
        if let Some(error) = reply.header.error {
            return Err(error.into());
        }
        left -= step;
    }
    // Play the starter dialogue and capture the rendered frame, publishing
    // ONLY once the party actually holds the sampled attempt's DVs.
    let mut last_pixels = None;
    for step in 0..48 {
        let observe = step >= 8;
        let reply = client.request(Command::Run {
            segments: vec![
                Segment {
                    keys: u16::from(B),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 12,
                },
            ],
            epoch: *epoch,
            owner: Owner::Agent,
            video: true,
            observe,
        })?;
        *epoch = reply.header.epoch;
        let matched = if observe && !reply.memory.is_empty() {
            routine::WorkerDriver::observation(&reply)
                .ok()
                .and_then(|obs| obs.party?.first().map(|member| member.dvs))
        } else {
            None
        };
        if !reply.pixels.is_empty() {
            last_pixels = Some(reply.pixels);
        }
        if let Some(dvs) = matched {
            if dvs != expected_dvs {
                return Ok((*epoch, None));
            }
            return Ok((*epoch, last_pixels));
        }
    }
    Ok((*epoch, None))
}

/// Shared playback state for the 1x winning-attempt replay shown on hit.
pub struct WinningReplayState {
    pub paused: bool,
    pub speed: ReplaySpeed,
    pub closed: bool,
    pub frame: u64,
    pub total_frames: u64,
    pub finished: bool,
    pub cut: Option<Cut>,
    pub pixels: Option<Vec<u8>>,
    pub error: Option<String>,
}

impl WinningReplayState {
    pub fn caption(&self) -> String {
        status_caption(self.speed, self.frame, self.total_frames, self.cut.as_ref())
    }

    pub fn mode_badge(&self) -> &'static str {
        PlaybackMode::Replay.badge()
    }
}

/// Handle to the background winning-attempt replay driven by `ReplaySession`.
pub struct WinningReplay {
    pub state: Arc<Mutex<WinningReplayState>>,
    thread: Option<JoinHandle<()>>,
}

impl WinningReplay {
    /// Start replaying the winning attempt at 1x speed using `ReplaySession`.
    /// When `start_frame` is non-zero (jumping past the walk to Elm's lab), the
    /// status caption explicitly shows the skipped game time via `Cut`.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        backend: &Path,
        game: Game,
        rom: Vec<u8>,
        start_save: Vec<u8>,
        inputs: Inputs,
        start_frame: u64,
        sink: Option<(u32, audio::Sink)>,
    ) -> Self {
        let total_frames = inputs.frames();
        let cut = (start_frame > 0).then(|| Cut {
            from_frame: 0,
            to_frame: start_frame,
            caption: cut_caption(start_frame),
        });
        let state = Arc::new(Mutex::new(WinningReplayState {
            paused: false,
            speed: ReplaySpeed::X1,
            closed: false,
            frame: start_frame,
            total_frames,
            finished: false,
            cut,
            pixels: None,
            error: None,
        }));
        let shared = Arc::clone(&state);
        let backend = backend.to_owned();
        let thread = thread::spawn(move || {
            if let Err(error) = replay_worker(
                &shared,
                &backend,
                game,
                &rom,
                &start_save,
                &inputs,
                start_frame,
                sink,
            ) {
                let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                guard.error = Some(error.to_string());
                guard.paused = true;
            }
        });
        Self {
            state,
            thread: Some(thread),
        }
    }

    pub fn stop(mut self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).closed = true;
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WinningReplay {
    fn drop(&mut self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).closed = true;
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn replay_worker(
    shared: &Arc<Mutex<WinningReplayState>>,
    backend: &Path,
    game: Game,
    rom: &[u8],
    start_save: &[u8],
    inputs: &Inputs,
    start_frame: u64,
    sink: Option<(u32, audio::Sink)>,
) -> Result<()> {
    let runtime = Runtime::open(backend, game.platform(), rom, start_save, false)?;
    let mut markers = vec![Marker {
        label: "Start".into(),
        frame: 0,
    }];
    if start_frame > 0 && start_frame < inputs.frames() {
        markers.push(Marker {
            label: "Before starter".into(),
            frame: start_frame,
        });
    }
    let mut session = ReplaySession::new(runtime, inputs, markers)?;
    if start_frame > 0 {
        let pixels = session.jump_to(start_frame)?;
        let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
        guard.frame = session.frame();
        if pixels.is_some() {
            guard.pixels = pixels;
        }
    }
    let mut audio_on = false;
    let frame_step = Duration::from_micros(16_743);
    let mut next_tick = Instant::now() + frame_step;
    loop {
        let (closed, paused, speed) = {
            let guard = shared.lock().unwrap_or_else(|p| p.into_inner());
            (guard.closed, guard.paused, guard.speed)
        };
        if closed {
            break;
        }
        let want_audio = sink.is_some() && !paused && speed.audio_enabled() && !session.finished();
        if want_audio != audio_on {
            if want_audio {
                if let Some((rate, audio_sink)) = &sink {
                    audio_sink.clear();
                    session.machine_mut().configure_audio(*rate)?;
                }
            } else {
                session.machine_mut().configure_audio(0)?;
                if let Some((_, audio_sink)) = &sink {
                    audio_sink.clear();
                }
            }
            audio_on = want_audio;
        }
        if paused || session.finished() {
            thread::sleep(Duration::from_millis(20));
            next_tick = Instant::now() + frame_step;
            continue;
        }
        let outcome = session.step(speed.factor() as usize, true, audio_on)?;
        if audio_on
            && !outcome.audio.is_empty()
            && let Some((_, audio_sink)) = &sink
        {
            audio_sink.push(&outcome.audio);
        }
        {
            let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
            guard.frame = outcome.frame;
            guard.finished = outcome.finished;
            if outcome.pixels.is_some() {
                guard.pixels = outcome.pixels;
            }
        }
        let now = Instant::now();
        if next_tick > now {
            thread::sleep(next_tick - now);
            next_tick += frame_step;
        } else {
            next_tick = now + frame_step;
        }
    }
    Ok(())
}

/// Self-contained state of the starter hunt show inside the desktop window.
pub struct ShowState {
    pub active: bool,
    pub view: ShowView,
    pub phase: ShowPhase,
    pub dot_map: DotMapCanvas,
    pub wall: HuntWall,
    pub hover_text: String,
    pub keep_card: Option<KeepCard>,
    pub replay_caption: String,
    pub replay_badge: &'static str,
    pub replay_speed: ReplaySpeed,
    pub replay_paused: bool,
    /// Pending dots drained off `search::Progress` on the UI timer thread.
    scratch_dots: Vec<AttemptDot>,
    /// Tiles pushed by the optional wall sampler: `(generation, slot, kind)`.
    pub wall_filled: Arc<Mutex<Vec<(u64, usize, DotKind)>>>,
    /// Optional newest real sample forwarded to the wall sampler by `tasks`.
    pub last_sample: Option<(u32, Dvs, DotKind)>,
}

impl ShowState {
    pub fn new(game: Game, target: Option<search::Target>, theme: ThemeKind) -> Self {
        let (screen_w, screen_h) = game.platform().screen();
        Self {
            active: true,
            view: ShowView::DotMap,
            phase: ShowPhase::Hunting,
            dot_map: DotMapCanvas::new(game, target, theme),
            wall: HuntWall::new(WallSize::S24, screen_w as u32, screen_h as u32, theme),
            hover_text: "Point at any dot to see which starter and try it was.".into(),
            keep_card: None,
            replay_caption: String::new(),
            replay_badge: PlaybackMode::Replay.badge(),
            replay_speed: ReplaySpeed::X1,
            replay_paused: false,
            scratch_dots: Vec::new(),
            wall_filled: Arc::new(Mutex::new(Vec::new())),
            last_sample: None,
        }
    }

    /// Drain queued real attempts from `progress` into the dot map without
    /// waiting on workers.
    pub fn absorb_dots(&mut self, progress: &search::Progress) -> usize {
        self.scratch_dots.clear();
        progress.drain_dots(&mut self.scratch_dots);
        let count = self.scratch_dots.len();
        let mut newest: Option<(u32, Dvs, DotKind)> = None;
        for dot in self.scratch_dots.drain(..) {
            let kind = self.dot_map.plot(dot);
            if newest.is_none_or(|(_, _, prev)| kind >= prev) {
                newest = Some((dot.delay, dot.dvs, kind));
            }
        }
        if let Some(sample) = newest {
            self.last_sample = Some(sample);
        }
        count
    }

    /// Drain finished wall tiles from `TileSlots` and track populated count,
    /// ignoring any stale notifications from before a resize.
    pub fn absorb_wall(&mut self) -> usize {
        let updated = self.wall.drain_slots();
        let current_gen = self.wall.generation();
        let filled: Vec<_> = self
            .wall_filled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
            .collect();
        for (generation, slot, _kind) in filled {
            if generation == current_gen
                && slot < self.wall.populated_slots.len()
                && !self.wall.populated_slots[slot]
            {
                self.wall.populated_slots[slot] = true;
                self.wall.populated += 1;
            }
        }
        updated
    }

    pub fn set_view(&mut self, view: ShowView) {
        self.view = view;
    }

    pub fn set_wall_size(&mut self, size: WallSize) {
        if size == self.wall.size() {
            return;
        }
        self.wall.resize(size);
        self.wall_filled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    pub fn set_theme(&mut self, theme: ThemeKind) {
        self.dot_map.set_theme(theme);
    }

    pub fn wall_label(&self, total_tries: u64) -> String {
        self.wall.label(total_tries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dv(a: u8, d: u8, s: u8, sp: u8) -> Dvs {
        Dvs::from_packed([(a << 4) | d, (s << 4) | sp])
    }

    #[test]
    fn dot_map_plots_real_attempts_tracks_near_misses_and_supports_hover() {
        let target = search::Target::perfect(Game::Crystal);
        let mut map = DotMapCanvas::new(Game::Crystal, Some(target), ThemeKind::Night);

        let regular = AttemptDot {
            delay: 42,
            dvs: dv(4, 3, 2, 1),
            shiny: false,
        };
        let near = AttemptDot {
            delay: 1001,
            dvs: dv(14, 10, 10, 10),
            shiny: true,
        };
        let parity_miss = AttemptDot {
            delay: 2002,
            dvs: dv(13, 10, 10, 10),
            shiny: false,
        };
        let hit = AttemptDot {
            delay: 16_090,
            dvs: dv(15, 10, 10, 10),
            shiny: true,
        };

        assert_eq!(map.plot(regular), DotKind::Best);
        assert_eq!(map.plot(near), DotKind::Best);
        assert_eq!(map.plot(parity_miss), DotKind::NearMiss);
        assert_eq!(map.plot(hit), DotKind::Hit);
        assert_eq!(map.total_plotted, 4);
        assert_eq!(map.near_misses.len(), 2);
        assert!(map.near_misses[0].reason.contains("Attack 14"));

        // Ensure pixel buffer actually renders non-background dots.
        let (hx, hy) = map.dot_coords(&hit.dvs, hit.delay);
        let pixels = map.pixels();
        assert_eq!(pixels.len(), (DOT_WIDTH * DOT_HEIGHT * 4) as usize);
        let off = ((hy * DOT_WIDTH + hx) * 4) as usize;
        assert_eq!(
            &pixels[off..off + 4],
            &ShowPalette::for_theme(ThemeKind::Night).hit
        );

        // Hovering over the hit's normalized coordinates names the starter and try.
        let text = map
            .inspect_at(
                hx as f32 / DOT_WIDTH as f32,
                hy as f32 / DOT_HEIGHT as f32,
                "Cyndaquil",
            )
            .expect("hover text");
        assert!(text.contains("16,090"), "{text}");
        assert!(text.contains("Cyndaquil"), "{text}");
        assert!(text.contains("SHINY HIT"), "{text}");
    }

    #[test]
    fn show_view_starts_on_dot_map_and_wall_resizes_between_12_24_48() {
        let mut show = ShowState::new(
            Game::Crystal,
            Some(search::Target::perfect(Game::Crystal)),
            ThemeKind::Night,
        );
        assert_eq!(show.view, ShowView::DotMap);
        assert_eq!(show.wall.size(), WallSize::S24);
        assert_eq!(show.wall.layout().count, 24);

        let tile = vec![120u8; 160 * 144 * 4];
        assert!(show.wall.put_tile(0, tile.clone(), DotKind::Regular));
        assert!(show.wall.put_tile(1, tile.clone(), DotKind::NearMiss));
        assert!(show.wall.put_tile(2, tile.clone(), DotKind::Best));
        assert!(show.wall.put_tile(3, tile, DotKind::Hit));
        assert_eq!(show.wall_label(43_118), "4 of 43,118 tries");

        show.set_view(ShowView::Wall);
        assert_eq!(show.view, ShowView::Wall);
        assert_eq!(show.view.index(), 1);

        show.set_wall_size(WallSize::S48);
        assert_eq!(show.wall.layout().count, 48);
        assert_eq!(show.wall.populated(), 4);
        assert_eq!(show.wall_label(43_118), "4 of 43,118 tries");

        show.set_wall_size(WallSize::S12);
        assert_eq!(show.wall.layout().count, 12);
        assert_eq!(show.wall.populated(), 4);
    }

    #[test]
    fn wall_resize_routes_new_samples_and_ignores_stale_generation() {
        let mut show = ShowState::new(
            Game::Crystal,
            Some(search::Target::perfect(Game::Crystal)),
            ThemeKind::Night,
        );
        let old_gen = show.wall.generation();
        let old_slots = show.wall.slots();
        let tile = vec![140u8; 160 * 144 * 4];

        // Resize before an in-flight old-generation sample completes.
        show.set_wall_size(WallSize::S12);
        let new_gen = show.wall.generation();
        assert_ne!(old_gen, new_gen);
        old_slots.publish(0, tile.clone(), None);
        show.wall_filled
            .lock()
            .unwrap()
            .push((old_gen, 0, DotKind::Regular));
        assert_eq!(show.absorb_wall(), 0);
        assert_eq!(show.wall.populated(), 0);

        // New-generation sample lands on the resized TileSlots and updates count.
        show.wall.slots().publish(1, tile, None);
        show.wall_filled
            .lock()
            .unwrap()
            .push((new_gen, 1, DotKind::Best));
        assert_eq!(show.absorb_wall(), 1);
        assert_eq!(show.wall.populated(), 1);
    }

    #[test]
    fn dot_map_set_theme_remaps_backdrop_and_existing_dots() {
        let mut map = DotMapCanvas::new(Game::Crystal, None, ThemeKind::Night);
        let dot = AttemptDot {
            delay: 7,
            dvs: dv(5, 5, 5, 5),
            shiny: false,
        };
        map.plot(dot);
        let (dx, dy) = map.dot_coords(&dot.dvs, dot.delay);
        let dot_off = ((dy * DOT_WIDTH + dx) * 4) as usize;
        assert_eq!(
            &map.base_pixels[0..4],
            &ShowPalette::for_theme(ThemeKind::Night).background
        );
        assert_eq!(
            &map.base_pixels[dot_off..dot_off + 4],
            &ShowPalette::for_theme(ThemeKind::Night).regular_dot
        );

        map.set_theme(ThemeKind::Light);
        assert_eq!(
            &map.base_pixels[0..4],
            &ShowPalette::for_theme(ThemeKind::Light).background
        );
        assert_eq!(
            &map.base_pixels[dot_off..dot_off + 4],
            &ShowPalette::for_theme(ThemeKind::Light).regular_dot
        );
    }

    #[test]
    fn odds_and_hand_time_estimates_match_expectations() {
        assert_eq!(
            odds_denominator(Some(search::Target::perfect(Game::Crystal)), Game::Crystal),
            Some((65_536, "the perfect shiny"))
        );
        assert_eq!(
            odds_denominator(Some(search::Target::parse("shiny").unwrap()), Game::Crystal),
            Some((8_192, "a shiny"))
        );
        assert_eq!(cumulative_odds(0, 8192), 0.0);
        assert!((cumulative_odds(8192, 8192) - 0.6321).abs() < 0.01);
        assert_eq!(
            format_hand_estimate(71_373),
            "~37.2 days by hand (est., 45 s/try)"
        );
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert!(rarity_label(&dv(15, 10, 10, 10), Game::Crystal).contains("1 in 65,536"));
        assert!(rarity_label(&dv(10, 10, 10, 10), Game::Crystal).contains("1 in 8,192"));
    }

    #[test]
    fn nickname_sanitization_accepts_blank_or_valid_and_rejects_invalid() {
        assert_eq!(sanitize_nickname("").unwrap(), "");
        assert_eq!(sanitize_nickname("   ").unwrap(), "");
        assert_eq!(sanitize_nickname("  Ember ").unwrap(), "Ember");
        assert!(sanitize_nickname("ABCDEFGHIJK").is_err());
        assert!(sanitize_nickname("Bad@Name").is_err());
    }

    #[test]
    fn naming_move_segments_wrap_shortest_way() {
        let segs = naming_move_segments((0, 0), (0, 8));
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].keys, u16::from(routine::LEFT));
        assert_eq!(crystal_name_cell('A'), Some((false, 0, 0)));
        assert_eq!(crystal_name_cell('z'), Some((true, 2, 7)));
    }

    #[test]
    fn drain_dots_transfers_every_real_attempt_from_progress() {
        let mut progress = search::Progress::default();
        assert!(!progress.dots_enabled());
        progress.enable_dots();
        assert!(progress.dots_enabled());
        let target = Some(search::Target::perfect(Game::Crystal));
        progress.offer(target, 5, dv(1, 2, 3, 4));
        progress.offer(target, 6, dv(15, 10, 10, 10));

        let mut show = ShowState::new(Game::Crystal, target, ThemeKind::Night);
        assert_eq!(show.absorb_dots(&progress), 2);
        assert_eq!(show.dot_map.total_plotted, 2);
        assert_eq!(show.absorb_dots(&progress), 0);
    }

    #[test]
    fn palettes_are_opaque_and_non_flashing_across_all_themes() {
        for theme in ThemeKind::ALL {
            let p = ShowPalette::for_theme(theme);
            for c in [
                p.background,
                p.plot_bg,
                p.grid,
                p.axis,
                p.target_guide,
                p.regular_dot,
                p.near_miss,
                p.best,
                p.hit,
                p.wall_border,
            ] {
                assert_eq!(c[3], 255);
            }
        }
    }
}

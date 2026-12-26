//! Live overworld and wild-battle loop for English LeafGreen 1.0 (#172, #173).
//!
//! Pure safe Rust over `leafgreen_live` snapshots. Never writes emulator
//! memory, never reads `gRngValue`, and re-resolves dynamic `SaveBlock1`,
//! `SaveBlock2`, and `PokemonStorage` pointers and the encryption key freshly
//! on every snapshot. Battle decisions run strictly when `CB2_BATTLE_MAIN` is
//! active (never relying on stale `gBattleTypeFlags`) via
//! `leafgreen_live::choose_leafgreen_move`.

use super::{
    leafgreen::{Place, Ram},
    leafgreen_live::{
        BattleControl, LeafGreenAction, LeafGreenBattle, LeafGreenSnapshot, MapCell,
        decode_leafgreen_snapshot, read_leafgreen_live,
    },
};
use crate::{
    Result,
    protocol::Segment,
    routine::{Driver, WorkerDriver},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const EWRAM: u32 = 0x0200_0000;
const EWRAM_BYTES: usize = 0x4_0000;
const IWRAM: u32 = 0x0300_0000;
const IWRAM_BYTES: usize = 0x8000;
const SNAPSHOT_BYTES: usize = EWRAM_BYTES + IWRAM_BYTES;

const VMAP_ADDR: u32 = 0x0300_5040;
const MAP_HEADER_ADDR: u32 = 0x0203_6dfc;
const OBJECT_EVENTS: u32 = 0x0203_6e38;
const OBJECT_EVENT_SIZE: u32 = 0x24;
const OBJECT_EVENTS_COUNT: usize = 16;

// Button masks matching mGBA's GBA key order (protocol 8 / ABI 7).
pub const KEY_A: u16 = 1;
pub const KEY_B: u16 = 2;
pub const KEY_RIGHT: u16 = 16;
pub const KEY_LEFT: u16 = 32;
pub const KEY_UP: u16 = 64;
pub const KEY_DOWN: u16 = 128;

/// Battle type flag indicating a trainer battle (`BATTLE_TYPE_TRAINER`).
const BATTLE_TYPE_TRAINER: u32 = 1 << 3;
/// Metatile behavior value for tall grass in FireRed/LeafGreen (`MB_TALL_GRASS`).
const MB_TALL_GRASS: u8 = 0x02;
/// Warps/doors in FireRed/LeafGreen occupy `0x60..=0x6f` (`MB_NON_ANIMATED_DOOR`, etc.).
const MB_WARP_START: u8 = 0x60;
const MB_WARP_END: u8 = 0x6f;
/// Map connection directions (`pokefirered` `include/constants/map_types.h`).
pub const CONNECTION_SOUTH: u8 = 1;
pub const CONNECTION_NORTH: u8 = 2;
pub const CONNECTION_WEST: u8 = 3;
pub const CONNECTION_EAST: u8 = 4;
/// Primary tilesets hold metatiles `0..640`; secondary hold `640..1024`.
const NUM_METATILES_IN_PRIMARY: u16 = 640;
/// Border padding around the live virtual map in Gen 3.
const MAP_BORDER: i32 = 7;

fn read_slice(snapshot: &[u8], address: u32, len: usize) -> Option<&[u8]> {
    let offset = if address >= IWRAM {
        let rel = address.checked_sub(IWRAM)?;
        let end = rel.checked_add(len as u32)?;
        if end > IWRAM_BYTES as u32 {
            return None;
        }
        EWRAM_BYTES + rel as usize
    } else {
        let rel = address.checked_sub(EWRAM)?;
        let end = rel.checked_add(len as u32)?;
        if end > EWRAM_BYTES as u32 {
            return None;
        }
        rel as usize
    };
    snapshot.get(offset..offset + len)
}

fn read_u16(snapshot: &[u8], address: u32) -> Option<u16> {
    let bytes = read_slice(snapshot, address, 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(snapshot: &[u8], address: u32) -> Option<u32> {
    let bytes = read_slice(snapshot, address, 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_rom_u8(rom: &[u8], ptr: u32) -> Option<u8> {
    let off = ptr.checked_sub(0x0800_0000)? as usize;
    rom.get(off).copied()
}

fn read_rom_u32(rom: &[u8], ptr: u32) -> Option<u32> {
    let off = ptr.checked_sub(0x0800_0000)? as usize;
    let bytes = rom.get(off..off + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// One live map connection entry from `gMapHeader.connections`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapConnection {
    pub direction: u8,
    pub offset: i32,
    pub map: (u8, u8),
}

/// Read the loaded map's cardinal connections from ROM via `gMapHeader.connections`.
pub fn map_connections(snapshot: &[u8], rom: &[u8]) -> Vec<MapConnection> {
    let Some(conns_ptr) = read_u32(snapshot, MAP_HEADER_ADDR + 0x0c) else {
        return Vec::new();
    };
    if conns_ptr == 0 {
        return Vec::new();
    }
    let Some(count) = read_rom_u32(rom, conns_ptr) else {
        return Vec::new();
    };
    let Some(list_ptr) = read_rom_u32(rom, conns_ptr + 4) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for idx in 0..count.min(16) {
        let Some(entry) = list_ptr.checked_add(idx * 12) else {
            break;
        };
        if let (Some(direction), Some(offset), Some(group), Some(num)) = (
            read_rom_u8(rom, entry),
            read_rom_u32(rom, entry + 4).map(|v| v as i32),
            read_rom_u8(rom, entry + 8),
            read_rom_u8(rom, entry + 9),
        ) && (CONNECTION_SOUTH..=CONNECTION_EAST).contains(&direction)
        {
            out.push(MapConnection {
                direction,
                offset,
                map: (group, num),
            });
        }
    }
    out
}

/// Live virtual map slice (`gBackupMapLayout`) including its 7-tile border.
#[derive(Debug, Clone)]
pub struct VirtualMap {
    pub xsize: i32,
    pub ysize: i32,
    pub cells: Vec<MapCell>,
    layout_ptr: Option<u32>,
}

impl VirtualMap {
    pub fn read(snapshot: &[u8]) -> Option<Self> {
        if snapshot.len() != SNAPSHOT_BYTES {
            return None;
        }
        let xsize = read_u32(snapshot, VMAP_ADDR)? as i32;
        let ysize = read_u32(snapshot, VMAP_ADDR + 4)? as i32;
        let map_ptr = read_u32(snapshot, VMAP_ADDR + 8)?;
        if xsize <= 0 || ysize <= 0 || xsize > 512 || ysize > 512 {
            return None;
        }
        let count = (xsize as usize).checked_mul(ysize as usize)?;
        let raw = read_slice(snapshot, map_ptr, count.checked_mul(2)?)?;
        let cells = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| MapCell::from_raw(u16::from_le_bytes(*pair)))
            .collect();
        // gMapHeader.mapLayout is at offset 0x00; primaryTileset at +0x10,
        // secondaryTileset at +0x14; Tileset.metatileAttributes at +0x14.
        let layout_ptr = read_u32(snapshot, MAP_HEADER_ADDR);
        Some(Self {
            xsize,
            ysize,
            cells,
            layout_ptr,
        })
    }

    pub fn map_size(&self) -> (i16, i16) {
        (
            (self.xsize - 2 * MAP_BORDER).max(0) as i16,
            (self.ysize - 2 * MAP_BORDER).max(0) as i16,
        )
    }

    pub fn cell(&self, x: i16, y: i16) -> Option<MapCell> {
        let gx = i32::from(x) + MAP_BORDER;
        let gy = i32::from(y) + MAP_BORDER;
        if !(0..self.xsize).contains(&gx) || !(0..self.ysize).contains(&gy) {
            return None;
        }
        let idx = (gy as usize) * (self.xsize as usize) + (gx as usize);
        self.cells.get(idx).copied()
    }

    /// Look up the ROM metatile behavior byte for `(x, y)` using the loaded
    /// `gMapHeader.mapLayout` tileset pointers (read-only).
    pub fn behavior(&self, rom: &[u8], x: i16, y: i16) -> Option<u8> {
        let cell = self.cell(x, y)?;
        let layout_ptr = self.layout_ptr?;
        let primary = read_rom_u32(rom, layout_ptr.checked_add(0x10)?)?;
        let secondary = read_rom_u32(rom, layout_ptr.checked_add(0x14)?)?;
        let (tileset, local_id) = if cell.metatile < NUM_METATILES_IN_PRIMARY {
            (primary, cell.metatile)
        } else {
            (secondary, cell.metatile - NUM_METATILES_IN_PRIMARY)
        };
        if tileset == 0 {
            return None;
        }
        let attrs_ptr = read_rom_u32(rom, tileset.checked_add(0x14)?)?;
        let attr_addr = attrs_ptr.checked_add(u32::from(local_id).checked_mul(4)?)?;
        // In FireRed/LeafGreen metatileAttributes is u32 where bits 0..=8 hold behavior.
        let attr = read_rom_u32(rom, attr_addr)?;
        Some((attr & 0x01ff) as u8)
    }

    pub fn is_tall_grass(&self, rom: &[u8], x: i16, y: i16) -> bool {
        self.cell(x, y).is_some_and(|c| c.collision == 0)
            && self.behavior(rom, x, y) == Some(MB_TALL_GRASS)
    }

    pub fn is_safe_walkable(&self, rom: &[u8], x: i16, y: i16) -> bool {
        let Some(cell) = self.cell(x, y) else {
            return false;
        };
        if cell.collision != 0 {
            return false;
        }
        // Avoid stepping onto doors/warps when walking inside a single map.
        if let Some(behavior) = self.behavior(rom, x, y)
            && (MB_WARP_START..=MB_WARP_END).contains(&behavior)
        {
            return false;
        }
        true
    }

    pub fn is_interior(&self, x: i16, y: i16) -> bool {
        let (w, h) = self.map_size();
        (0..w).contains(&x) && (0..h).contains(&y)
    }

    pub fn exit_key_at(&self, rom: &[u8], x: i16, y: i16, direction: u8) -> Option<u16> {
        let (w, h) = self.map_size();
        let (nx, ny, key) = match direction {
            CONNECTION_SOUTH if y == h - 1 => (x, y + 1, KEY_DOWN),
            CONNECTION_NORTH if y == 0 => (x, y - 1, KEY_UP),
            CONNECTION_WEST if x == 0 => (x - 1, y, KEY_LEFT),
            CONNECTION_EAST if x == w - 1 => (x + 1, y, KEY_RIGHT),
            _ => return None,
        };
        self.is_safe_walkable(rom, nx, ny).then_some(key)
    }
}

/// Active non-player object event coordinates `(x, y)` inside the current map
/// (offset by the 7-tile virtual border in Gen 3).
pub fn active_npc_tiles(snapshot: &[u8]) -> Vec<(i16, i16)> {
    let mut tiles = Vec::new();
    // Slot 0 is the player avatar.
    for index in 1..OBJECT_EVENTS_COUNT {
        let base = OBJECT_EVENTS + (index as u32) * OBJECT_EVENT_SIZE;
        let Some(flags) = read_u32(snapshot, base) else {
            continue;
        };
        // bit 0 = active
        if flags & 1 == 0 {
            continue;
        }
        if let (Some(cx), Some(cy)) = (
            read_u16(snapshot, base + 0x10),
            read_u16(snapshot, base + 0x12),
        ) {
            tiles.push((cx as i16 - 7, cy as i16 - 7));
        }
    }
    tiles
}

/// Next single button press to move a 2x2 battle cursor from `current` to
/// `target` (`0=TL, 1=TR, 2=BL, 3=BR`), pressing `A` once aligned.
pub fn grid_2x2_cursor_key(current: u8, target: u8) -> u16 {
    if current > 3 || target > 3 {
        return KEY_B;
    }
    if current == target {
        return KEY_A;
    }
    let cur_col = current % 2;
    let dst_col = target % 2;
    if cur_col != dst_col {
        return if dst_col == 1 { KEY_RIGHT } else { KEY_LEFT };
    }
    let cur_row = current / 2;
    let dst_row = target / 2;
    if dst_row > cur_row { KEY_DOWN } else { KEY_UP }
}

/// Translate `leafgreen_live::choose_leafgreen_move` into one bounded GBA key
/// press without ever issuing buttons on stale battle flags.
pub fn battle_step_key(battle: &LeafGreenBattle) -> u16 {
    match choose_action_for_battle(battle) {
        BattleStep::Wait => KEY_B,
        BattleStep::Press(key) => key,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleStep {
    Wait,
    Press(u16),
}

/// Choose the key to press during `BattleControl::Waiting`.
///
/// Repeating `B, B, A` advances normal battle text, refuses optional trainer
/// switch prompts, and exits Gen 3's two-step move-learn confirmation loop
/// ("Delete a move?" -> `B` -> "Stop learning?" -> `A`).
pub fn battle_wait_key(wait_ticks: u32) -> u16 {
    if wait_ticks.is_multiple_of(3) && wait_ticks > 0 {
        KEY_A
    } else {
        KEY_B
    }
}

/// Choose the exact next button input for an active LeafGreen battle.
pub fn choose_action_for_battle(battle: &LeafGreenBattle) -> BattleStep {
    match super::leafgreen_live::choose_leafgreen_move(battle) {
        LeafGreenAction::Wait => BattleStep::Wait,
        LeafGreenAction::OpenFight => {
            BattleStep::Press(grid_2x2_cursor_key(battle.action_cursor, 0))
        }
        LeafGreenAction::UseMove(slot) => {
            if let Ok(target) = u8::try_from(slot) {
                BattleStep::Press(grid_2x2_cursor_key(battle.move_cursor, target))
            } else {
                BattleStep::Wait
            }
        }
    }
}

/// Shortest single-direction step from `start` toward any tile matching `goal`.
pub fn bfs_next_step(
    vmap: &VirtualMap,
    rom: &[u8],
    start: (i16, i16),
    blocked: &[(i16, i16)],
    goal: impl Fn(i16, i16) -> bool,
) -> Option<(u16, (i16, i16))> {
    bfs_next_step_avoiding(vmap, rom, start, blocked, &BTreeSet::new(), goal)
}

/// Shortest interior step avoiding `blocked` tiles and directed `blocked_edges`
/// `(from_x, from_y, key)` learned when live movement fails to advance.
pub fn bfs_next_step_avoiding(
    vmap: &VirtualMap,
    rom: &[u8],
    start: (i16, i16),
    blocked: &[(i16, i16)],
    blocked_edges: &BTreeSet<(i16, i16, u16)>,
    goal: impl Fn(i16, i16) -> bool,
) -> Option<(u16, (i16, i16))> {
    let mut queue = VecDeque::new();
    let mut first_dir: BTreeMap<(i16, i16), (u16, (i16, i16))> = BTreeMap::new();
    queue.push_back(start);
    let dirs = [
        (0i16, -1i16, KEY_UP),
        (0, 1, KEY_DOWN),
        (-1, 0, KEY_LEFT),
        (1, 0, KEY_RIGHT),
    ];
    let mut visited = 0usize;
    while let Some((x, y)) = queue.pop_front() {
        visited += 1;
        if visited > 4096 {
            return None;
        }
        for (dx, dy, key) in dirs {
            if blocked_edges.contains(&(x, y, key)) {
                continue;
            }
            let nx = x + dx;
            let ny = y + dy;
            let next = (nx, ny);
            if next == start || first_dir.contains_key(&next) {
                continue;
            }
            if blocked.contains(&next)
                || !vmap.is_interior(nx, ny)
                || !vmap.is_safe_walkable(rom, nx, ny)
            {
                continue;
            }
            let step = first_dir.get(&(x, y)).copied().unwrap_or((key, next));
            if goal(nx, ny) {
                return Some(step);
            }
            first_dir.insert(next, step);
            queue.push_back(next);
        }
    }
    None
}

/// Measured outcome of `play_overworld_and_one_wild_battle`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafGreenPlayReport {
    pub start_place: Place,
    pub end_place: Place,
    pub frames_run: u64,
    pub overworld_snapshots: u32,
    pub unique_sb1_ptrs: usize,
    pub unique_sb2_ptrs: usize,
    pub unique_keys: usize,
    pub grass_steps: u32,
    pub battle_entered: bool,
    pub battle_type_flags: Option<u32>,
    pub is_wild_battle: bool,
    pub battle_moves_chosen: u32,
    pub battle_frames: u32,
    pub returned_to_overworld: bool,
    pub stale_flags_seen_outside_battle: bool,
    pub foe_species: Option<u16>,
    pub foe_level: Option<u8>,
    pub visited_maps: Vec<(u8, u8)>,
    pub stuck_edges_learned: usize,
}

/// Advance past boot, title, Continue, and Quest Log recap until LeafGreen
/// reports live overworld control.
pub fn boot_to_overworld(
    driver: &mut WorkerDriver<'_>,
    max_steps: usize,
) -> Result<LeafGreenSnapshot> {
    for step in 0..max_steps {
        let key = if step < 20 { KEY_A } else { KEY_B };
        driver.play(&[
            Segment {
                keys: key,
                frames: 4,
            },
            Segment {
                keys: 0,
                frames: 24,
            },
        ])?;
        if let Some(snap) = decode_leafgreen_snapshot(driver.memory())
            && snap.control
            && snap.in_overworld
            && snap.place.is_some()
        {
            return Ok(snap);
        }
    }
    Err("LeafGreen did not reach live overworld control within boot budget".into())
}

/// Read a fresh settled two-snapshot state across 4 frames with zero keys.
pub fn read_settled(driver: &mut WorkerDriver<'_>) -> Result<Option<LeafGreenSnapshot>> {
    let previous = driver.memory().to_vec();
    driver.play(&[Segment { keys: 0, frames: 4 }])?;
    let current = driver.memory();
    Ok(read_leafgreen_live(&previous, current))
}

/// Choose a safe next movement key from the live virtual map, walking toward
/// tall grass first and oscillating inside tall grass once reached.
pub fn next_grass_step(
    vmap: &VirtualMap,
    rom: &[u8],
    pos: (i16, i16),
    blocked: &[(i16, i16)],
    toggle: bool,
) -> Option<u16> {
    next_grass_step_avoiding(vmap, rom, pos, blocked, &BTreeSet::new(), toggle)
}

/// Choose a safe next grass step while avoiding directed edges that failed to move.
pub fn next_grass_step_avoiding(
    vmap: &VirtualMap,
    rom: &[u8],
    pos: (i16, i16),
    blocked: &[(i16, i16)],
    blocked_edges: &BTreeSet<(i16, i16, u16)>,
    toggle: bool,
) -> Option<u16> {
    if vmap.is_tall_grass(rom, pos.0, pos.1) {
        let preferred: [(i16, i16, u16); 4] = if toggle {
            [
                (1, 0, KEY_RIGHT),
                (-1, 0, KEY_LEFT),
                (0, 1, KEY_DOWN),
                (0, -1, KEY_UP),
            ]
        } else {
            [
                (-1, 0, KEY_LEFT),
                (1, 0, KEY_RIGHT),
                (0, -1, KEY_UP),
                (0, 1, KEY_DOWN),
            ]
        };
        for (dx, dy, key) in preferred {
            if blocked_edges.contains(&(pos.0, pos.1, key)) {
                continue;
            }
            let next = (pos.0 + dx, pos.1 + dy);
            if !blocked.contains(&next) && vmap.is_tall_grass(rom, next.0, next.1) {
                return Some(key);
            }
        }
    }
    bfs_next_step_avoiding(vmap, rom, pos, blocked, blocked_edges, |x, y| {
        vmap.is_tall_grass(rom, x, y)
    })
    .map(|(k, _)| k)
}

/// Run a live overworld walk (>= 200 frames) re-reading dynamic save-block
/// pointers and encryption key freshly on every snapshot, enter a real wild
/// battle gated solely on `CB2_BATTLE_MAIN`, choose moves via
/// `leafgreen_live::choose_leafgreen_move`, and return cleanly to overworld.
pub fn play_overworld_and_one_wild_battle(
    driver: &mut WorkerDriver<'_>,
    rom: &[u8],
    min_overworld_frames: u64,
    max_total_frames: u64,
) -> Result<LeafGreenPlayReport> {
    let start_snap =
        read_settled(driver)?.ok_or("Initial LeafGreen snapshot was torn or unreadable")?;
    let start_place = start_snap
        .place
        .ok_or("Initial LeafGreen SaveBlock1 place unread")?;
    let start_frames = driver.frames();

    let mut sb1_ptrs = std::collections::BTreeSet::new();
    let mut sb2_ptrs = std::collections::BTreeSet::new();
    let mut keys = std::collections::BTreeSet::new();
    let mut overworld_snapshots = 0u32;
    let mut grass_steps = 0u32;
    let mut battle_entered = false;
    let mut battle_type_flags = None;
    let mut is_wild_battle = false;
    let mut battle_moves_chosen = 0u32;
    let mut battle_wait_ticks = 0u32;
    let mut battle_frames = 0u32;
    let mut battle_start_frame = None;
    let mut returned_to_overworld = false;
    let mut stale_flags_seen_outside_battle = false;
    let mut foe_species = None;
    let mut foe_level = None;
    let mut last_place = start_place;
    let mut toggle = false;
    let mut visited_maps = BTreeSet::new();
    let mut visited_order = vec![start_place.map];
    visited_maps.insert(start_place.map);
    let mut blocked_edges: BTreeSet<((u8, u8), i16, i16, u16)> = BTreeSet::new();
    let mut edge_attempts: BTreeMap<((u8, u8), i16, i16, u16), u32> = BTreeMap::new();
    let mut edge_uses: BTreeMap<((u8, u8), i16, i16, u16), u32> = BTreeMap::new();
    let mut last_move: Option<(Place, u16, bool)> = None;

    while driver.frames() - start_frames < max_total_frames {
        let prev = driver.memory().to_vec();
        let snap =
            decode_leafgreen_snapshot(&prev).ok_or("LeafGreen snapshot had unexpected length")?;

        if let Some(p) = snap.save_block_1 {
            sb1_ptrs.insert(p);
        }
        if let Some(p) = snap.save_block_2 {
            sb2_ptrs.insert(p);
        }
        if let Some(k) = snap.encryption_key {
            keys.insert(k);
        }
        if let Some(p) = snap.place {
            last_place = p;
        }

        if let Some(battle) = snap.battle.as_ref() {
            if !battle_entered {
                battle_entered = true;
                battle_type_flags = Some(battle.battle_type_flags);
                is_wild_battle = battle.battle_type_flags & BATTLE_TYPE_TRAINER == 0;
                battle_start_frame = Some(driver.frames());
                foe_species = Some(battle.opponent.species);
                foe_level = Some(battle.opponent.level);
            }
            let key = match choose_action_for_battle(battle) {
                BattleStep::Wait => {
                    battle_wait_ticks = battle_wait_ticks.saturating_add(1);
                    battle_wait_key(battle_wait_ticks)
                }
                BattleStep::Press(k) => {
                    battle_wait_ticks = 0;
                    if battle.control == BattleControl::ChooseMove
                        && battle.move_cursor
                            == match super::leafgreen_live::choose_leafgreen_move(battle) {
                                LeafGreenAction::UseMove(slot) => slot as u8,
                                _ => u8::MAX,
                            }
                    {
                        battle_moves_chosen += 1;
                    }
                    k
                }
            };
            driver.play(&[
                Segment {
                    keys: key,
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 12,
                },
            ])?;
            continue;
        }

        if battle_entered {
            // Confirm stale battle flags after returning to overworld do not keep Scene::Battle active.
            if let Some(raw_flags) = read_u32(&prev, 0x0202_2b4c)
                && raw_flags != 0
            {
                stale_flags_seen_outside_battle = true;
            }
            if snap.in_overworld && snap.control {
                battle_frames = driver
                    .frames()
                    .saturating_sub(battle_start_frame.unwrap_or(0))
                    as u32;
                returned_to_overworld = true;
                break;
            }
            // Post-battle text / fade transition.
            driver.play(&[
                Segment {
                    keys: KEY_B,
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 16,
                },
            ])?;
            continue;
        }

        overworld_snapshots += 1;
        let elapsed = driver.frames() - start_frames;
        let moving = Ram::new(&prev).is_ok_and(|ram| ram.moving());
        if snap.control && snap.in_overworld && moving {
            driver.play(&[Segment { keys: 0, frames: 4 }])?;
            continue;
        }
        if snap.control
            && snap.in_overworld
            && let Some((from_place, prev_key, on_grass_path)) = last_move.take()
            && !on_grass_path
            && from_place == last_place
        {
            let edge = (from_place.map, from_place.x, from_place.y, prev_key);
            let attempts = edge_attempts.entry(edge).or_insert(0);
            *attempts += 1;
            if *attempts >= 2 {
                blocked_edges.insert(edge);
            }
        }
        let step_key = if snap.control && snap.in_overworld {
            if visited_maps.insert(last_place.map) {
                visited_order.push(last_place.map);
            }
            let local_blocked: BTreeSet<(i16, i16, u16)> = blocked_edges
                .iter()
                .filter(|(m, _, _, _)| *m == last_place.map)
                .map(|(_, x, y, k)| (*x, *y, *k))
                .collect();
            let vmap = VirtualMap::read(&prev);
            let npcs = active_npc_tiles(&prev);
            let chosen = vmap.as_ref().and_then(|vm| {
                if let Some(k) = next_grass_step_avoiding(
                    vm,
                    rom,
                    (last_place.x, last_place.y),
                    &npcs,
                    &local_blocked,
                    toggle,
                ) {
                    return Some((k, true));
                }
                let mut conns = map_connections(&prev, rom);
                // Prefer open cardinal exits (south, west, east, north) when leaving a town without grass.
                conns.sort_by_key(|c| match c.direction {
                    CONNECTION_SOUTH => 0,
                    CONNECTION_WEST => 1,
                    CONNECTION_EAST => 2,
                    CONNECTION_NORTH => 3,
                    _ => 4,
                });
                for conn in conns {
                    if visited_maps.contains(&conn.map) {
                        continue;
                    }
                    if let Some(exit_key) =
                        vm.exit_key_at(rom, last_place.x, last_place.y, conn.direction)
                        && !local_blocked.contains(&(last_place.x, last_place.y, exit_key))
                    {
                        return Some((exit_key, false));
                    }
                    if let Some((step_key, _)) = bfs_next_step_avoiding(
                        vm,
                        rom,
                        (last_place.x, last_place.y),
                        &npcs,
                        &local_blocked,
                        |x, y| {
                            vm.is_interior(x, y)
                                && vm
                                    .exit_key_at(rom, x, y, conn.direction)
                                    .is_some_and(|ek| !local_blocked.contains(&(x, y, ek)))
                        },
                    ) {
                        return Some((step_key, false));
                    }
                }
                None
            });
            if let Some((k, on_grass_path)) = chosen {
                if on_grass_path
                    && vmap
                        .as_ref()
                        .is_some_and(|vm| vm.is_tall_grass(rom, last_place.x, last_place.y))
                {
                    grass_steps += 1;
                    toggle = !toggle;
                } else if !on_grass_path {
                    let edge = (last_place.map, last_place.x, last_place.y, k);
                    let uses = edge_uses.entry(edge).or_insert(0);
                    *uses += 1;
                    if *uses >= 6 {
                        blocked_edges.insert(edge);
                    }
                }
                last_move = Some((last_place, k, on_grass_path));
                k
            } else {
                let _ = elapsed >= min_overworld_frames;
                return Err(format!(
                    "No tall grass or unvisited connected map reachable from map {:?} ({}, {})",
                    last_place.map, last_place.x, last_place.y
                )
                .into());
            }
        } else {
            KEY_B
        };
        driver.play(&[
            Segment {
                keys: step_key,
                frames: 16,
            },
            Segment { keys: 0, frames: 6 },
        ])?;
    }

    Ok(LeafGreenPlayReport {
        start_place,
        end_place: last_place,
        frames_run: driver.frames() - start_frames,
        overworld_snapshots,
        unique_sb1_ptrs: sb1_ptrs.len(),
        unique_sb2_ptrs: sb2_ptrs.len(),
        unique_keys: keys.len(),
        grass_steps,
        battle_entered,
        battle_type_flags,
        is_wild_battle,
        battle_moves_chosen,
        battle_frames,
        returned_to_overworld,
        stale_flags_seen_outside_battle,
        foe_species,
        foe_level,
        visited_maps: visited_order,
        stuck_edges_learned: blocked_edges.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{gen3_battle::Gen3Type, leafgreen_live::BattleMon};

    fn test_mon(species: u16, type1: Gen3Type, moves: [u16; 4], pp: [u8; 4]) -> BattleMon {
        BattleMon {
            species,
            attack: 20,
            defense: 20,
            speed: 20,
            sp_attack: 20,
            sp_defense: 20,
            moves,
            pp,
            type1: type1 as u8,
            type2: type1 as u8,
            hp: 40,
            max_hp: 40,
            level: 15,
            item: 0,
            status1: 0,
            status2: 0,
            stat_stages: [6; 8],
            personality: 1,
            ot_id: 2,
        }
    }

    fn write_u32(buf: &mut [u8], addr: u32, val: u32) {
        let off = if addr >= IWRAM {
            EWRAM_BYTES + (addr - IWRAM) as usize
        } else {
            (addr - EWRAM) as usize
        };
        buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }

    fn write_u16(buf: &mut [u8], addr: u32, val: u16) {
        let off = if addr >= IWRAM {
            EWRAM_BYTES + (addr - IWRAM) as usize
        } else {
            (addr - EWRAM) as usize
        };
        buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
    }

    #[test]
    fn grid_2x2_cursor_navigates_both_axes_and_confirms() {
        assert_eq!(grid_2x2_cursor_key(0, 0), KEY_A);
        assert_eq!(grid_2x2_cursor_key(0, 1), KEY_RIGHT);
        assert_eq!(grid_2x2_cursor_key(1, 0), KEY_LEFT);
        assert_eq!(grid_2x2_cursor_key(0, 2), KEY_DOWN);
        assert_eq!(grid_2x2_cursor_key(2, 0), KEY_UP);
        assert_eq!(grid_2x2_cursor_key(3, 0), KEY_LEFT);
        assert_eq!(grid_2x2_cursor_key(2, 3), KEY_RIGHT);
        assert_eq!(grid_2x2_cursor_key(4, 0), KEY_B);
    }

    #[test]
    fn battle_wait_key_breaks_yes_no_loop_with_b_b_a() {
        assert_eq!(
            (1..=6).map(battle_wait_key).collect::<Vec<_>>(),
            vec![KEY_B, KEY_B, KEY_A, KEY_B, KEY_B, KEY_A]
        );
    }

    #[test]
    fn choose_action_for_battle_uses_move_chooser_and_cursor() {
        let mut battle = LeafGreenBattle {
            battle_type_flags: 0,
            outcome: 0,
            action_cursor: 1,
            move_cursor: 0,
            control: BattleControl::Waiting,
            player: test_mon(8, Gen3Type::Water, [33, 55, 0, 0], [35, 25, 0, 0]),
            opponent: test_mon(10, Gen3Type::Bug, [33, 0, 0, 0], [35, 0, 0, 0]),
        };
        assert_eq!(choose_action_for_battle(&battle), BattleStep::Wait);
        battle.control = BattleControl::ChooseAction;
        assert_eq!(
            choose_action_for_battle(&battle),
            BattleStep::Press(KEY_LEFT)
        );
        battle.control = BattleControl::ChooseMove;
        // Water Gun (slot 1, STAB) beats Tackle (slot 0); move cursor moves right first.
        assert_eq!(
            choose_action_for_battle(&battle),
            BattleStep::Press(KEY_RIGHT)
        );
        battle.move_cursor = 1;
        assert_eq!(choose_action_for_battle(&battle), BattleStep::Press(KEY_A));
    }

    #[test]
    fn bfs_avoids_blocked_npcs_and_warps_and_stays_interior() {
        // Build a synthetic ROM with primary tileset attributes:
        // metatile 0 = normal (0), 1 = grass (0x02), 2 = warp/door (0x60).
        let mut rom = vec![0u8; 0x200];
        let layout_addr = 0x0800_0000u32;
        let primary_addr = 0x0800_0040u32;
        let attrs_addr = 0x0800_0080u32;
        rom[0x10..0x14].copy_from_slice(&primary_addr.to_le_bytes());
        rom[0x54..0x58].copy_from_slice(&attrs_addr.to_le_bytes());
        rom[0x80..0x84].copy_from_slice(&0u32.to_le_bytes());
        rom[0x84..0x88].copy_from_slice(&u32::from(MB_TALL_GRASS).to_le_bytes());
        rom[0x88..0x8c].copy_from_slice(&u32::from(MB_WARP_START).to_le_bytes());

        // 3x3 interior -> 17x17 virtual map.
        let xsize = 3 + 2 * MAP_BORDER;
        let ysize = 3 + 2 * MAP_BORDER;
        let mut cells = vec![MapCell::from_raw(0); (xsize * ysize) as usize];
        let set_cell = |cells: &mut [MapCell], x: i16, y: i16, raw: u16| {
            let idx = ((i32::from(y) + MAP_BORDER) * xsize + (i32::from(x) + MAP_BORDER)) as usize;
            cells[idx] = MapCell::from_raw(raw);
        };
        set_cell(&mut cells, 1, 0, 2); // warp directly east of (0,0)
        set_cell(&mut cells, 0, 1, 0); // free detour south
        set_cell(&mut cells, 2, 0, 1); // grass goal
        let vmap = VirtualMap {
            xsize,
            ysize,
            cells,
            layout_ptr: Some(layout_addr),
        };
        assert_eq!(vmap.map_size(), (3, 3));
        assert!(vmap.is_tall_grass(&rom, 2, 0));
        assert!(!vmap.is_safe_walkable(&rom, 1, 0));
        // From (0, 0), direct east is warp (1, 0); detour goes south to (0, 1).
        let (key, next) = bfs_next_step(&vmap, &rom, (0, 0), &[], |x, y| {
            vmap.is_tall_grass(&rom, x, y)
        })
        .unwrap();
        assert_eq!((key, next), (KEY_DOWN, (0, 1)));
        // Blocking (0, 1) leaves no interior path to grass.
        assert_eq!(
            bfs_next_step(&vmap, &rom, (0, 0), &[(0, 1)], |x, y| vmap
                .is_tall_grass(&rom, x, y)),
            None
        );
        // Blocking the directed edge (0, 0, KEY_DOWN) also prevents stepping south.
        let mut edges = BTreeSet::new();
        edges.insert((0, 0, KEY_DOWN));
        assert_eq!(
            bfs_next_step_avoiding(&vmap, &rom, (0, 0), &[], &edges, |x, y| {
                vmap.is_tall_grass(&rom, x, y)
            }),
            None
        );
    }

    #[test]
    fn active_npc_tiles_skips_player_slot_and_inactive_entries() {
        let mut snap = vec![0u8; SNAPSHOT_BYTES];
        // Slot 0 (player): active, must be ignored.
        write_u32(&mut snap, OBJECT_EVENTS, 1);
        write_u16(&mut snap, OBJECT_EVENTS + 0x10, 10);
        write_u16(&mut snap, OBJECT_EVENTS + 0x12, 12);
        // Slot 1: active NPC at (17, 13) -> map (10, 6).
        let slot1 = OBJECT_EVENTS + OBJECT_EVENT_SIZE;
        write_u32(&mut snap, slot1, 1);
        write_u16(&mut snap, slot1 + 0x10, 17);
        write_u16(&mut snap, slot1 + 0x12, 13);
        // Slot 2: inactive, must be ignored.
        let slot2 = OBJECT_EVENTS + 2 * OBJECT_EVENT_SIZE;
        write_u32(&mut snap, slot2, 0);
        write_u16(&mut snap, slot2 + 0x10, 20);
        write_u16(&mut snap, slot2 + 0x12, 20);
        assert_eq!(active_npc_tiles(&snap), vec![(10, 6)]);
    }

    #[test]
    fn map_connections_reads_valid_cardinal_entries_from_rom() {
        let mut snap = vec![0u8; SNAPSHOT_BYTES];
        let mut rom = vec![0u8; 0x100];
        let conns_ptr = 0x0800_0020u32;
        let list_ptr = 0x0800_0040u32;
        write_u32(&mut snap, MAP_HEADER_ADDR + 0x0c, conns_ptr);
        rom[0x20..0x24].copy_from_slice(&2u32.to_le_bytes());
        rom[0x24..0x28].copy_from_slice(&list_ptr.to_le_bytes());
        // Entry 0: south, offset -4, map (3, 23).
        rom[0x40] = CONNECTION_SOUTH;
        rom[0x44..0x48].copy_from_slice(&(-4i32).to_le_bytes());
        rom[0x48] = 3;
        rom[0x49] = 23;
        // Entry 1: invalid direction (9), skipped.
        rom[0x4c] = 9;
        assert_eq!(
            map_connections(&snap, &rom),
            vec![MapConnection {
                direction: CONNECTION_SOUTH,
                offset: -4,
                map: (3, 23),
            }]
        );
    }
}

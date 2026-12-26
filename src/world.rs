//! Crystal 1.1 world graph read directly from the player's validated ROM.
//!
//! Reads map group pointers, map headers, secondary map attributes (dimensions,
//! border block, directional connections), map event headers (warp coordinates
//! and destinations), tileset collision pointers, and block layouts directly
//! from English Crystal 1.1 bytes (verified by exact SHA-256). No game assets
//! are bundled in the repository.
//!
//! Limits: map collision bytes do not encode object events (Strength boulders,
//! NPC guards, Sudowoodo, Snorlax) or script gates (Radio Tower takeover,
//! Victory Road Gate badge check). Callers supply those constraints through
//! `Capabilities` (`blocked_maps`, `blocked_warps`, `blocked_edges`, and badge
//! requirements). Ice tiles are treated as passable for cross-map graph
//! reachability; exact ice sliding physics are left to intra-map movement.

use crate::{
    Result,
    game::{self, methods},
    routine::{DOWN, LEFT, RIGHT, UP},
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
};

/// Exact byte length of English Pokemon Crystal 1.1 (USA, Europe) Rev A.
pub const CRYSTAL_ROM_SIZE: usize = 2_097_152;
/// `MapGroupPointers` in Crystal 1.1: bank 0x25, address 0x4000 (ROM 0x94000).
pub const CRYSTAL_MAP_GROUP_POINTERS: (u8, u16) = (0x25, 0x4000);
/// `Tilesets` header table in Crystal 1.1: bank 0x13, address 0x5596.
pub const CRYSTAL_TILESETS_TABLE: (u8, u16) = (0x13, 0x5596);
/// Number of map groups in English Crystal 1.1.
pub const CRYSTAL_GROUP_COUNT: usize = 26;

const ROM_BANK_SIZE: usize = 0x4000;
const MAP_HEADER_BYTES: usize = 9;
const MAP_ATTRS_BYTES: usize = 12;
const MAP_CONNECTION_BYTES: usize = 12;
const WARP_EVENT_BYTES: usize = 5;
const TILESET_HEADER_BYTES: usize = 15;
const DYNAMIC_WARP_ID: u8 = 0xff;

const CONN_NORTH_BIT: u8 = 1 << 3;
const CONN_SOUTH_BIT: u8 = 1 << 2;
const CONN_WEST_BIT: u8 = 1 << 1;
const CONN_EAST_BIT: u8 = 1 << 0;

// Crystal collision byte constants (data/collision/collision_permissions.asm).
const COLL_CUT_TREE: u8 = 0x12;
const COLL_LONG_GRASS: u8 = 0x14;
const COLL_HEADBUTT_TREE: u8 = 0x15;
const COLL_TALL_GRASS: u8 = 0x18;
const COLL_WATER_21: u8 = 0x21;
const COLL_ICE: u8 = 0x23;
const COLL_WHIRLPOOL: u8 = 0x24;
const COLL_WATER: u8 = 0x29;
const COLL_WATERFALL: u8 = 0x33;
const COLL_PIT: u8 = 0x60;
const COLL_WARP_CARPET_DOWN: u8 = 0x70;
const COLL_DOOR: u8 = 0x71;
const COLL_STAIRCASE: u8 = 0x72;
const COLL_CAVE: u8 = 0x76;
const COLL_WARP_CARPET_UP: u8 = 0x78;
const COLL_WARP_PANEL: u8 = 0x7a;
const COLL_STAIRCASE_DOWN: u8 = 0x7b;
const COLL_WARP_CARPET_LEFT: u8 = 0x7c;
const COLL_WARP_CARPET_RIGHT: u8 = 0x7e;
const COLL_HOP_RIGHT: u8 = 0xa0;
const COLL_HOP_LEFT: u8 = 0xa1;
const COLL_HOP_UP: u8 = 0xa2;
const COLL_HOP_DOWN: u8 = 0xa3;
const COLL_HOP_DOWN_RIGHT: u8 = 0xa4;
const COLL_HOP_DOWN_LEFT: u8 = 0xa5;
const COLL_WALL_RIGHT: u8 = 0xb0;
const COLL_WALL_LEFT: u8 = 0xb1;
const COLL_WALL_UP: u8 = 0xb2;
const COLL_WALL_DOWN: u8 = 0xb3;

// Crystal Johto badge bits in `wJohtoBadges` (0xd857).
const BADGE_HIVE: u8 = 1 << 1;
const BADGE_PLAIN: u8 = 1 << 2;
const BADGE_FOG: u8 = 1 << 3;
const BADGE_GLACIER: u8 = 1 << 6;
const BADGE_RISING: u8 = 1 << 7;

/// Cost assigned to each map transition so routing minimizes map crossings
/// first and breaks ties by tile distance.
const TRANSITION_COST: u64 = 10_000;

/// A Crystal map identifier `(group, map_id)` (both 1-indexed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MapKey {
    pub group: u8,
    pub map_id: u8,
}

impl MapKey {
    pub const fn new(group: u8, map_id: u8) -> Self {
        Self { group, map_id }
    }

    pub const fn to_walk_key(self) -> crate::walk::MapKey {
        (Some(self.group), self.map_id)
    }

    pub const fn from_walk_key(key: crate::walk::MapKey) -> Option<Self> {
        match key {
            (Some(group), map_id) => Some(Self { group, map_id }),
            (None, _) => None,
        }
    }
}

impl From<(u8, u8)> for MapKey {
    fn from((group, map_id): (u8, u8)) -> Self {
        Self { group, map_id }
    }
}

impl From<MapKey> for (u8, u8) {
    fn from(key: MapKey) -> Self {
        (key.group, key.map_id)
    }
}

/// Cardinal map edge and movement direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Direction {
    North,
    South,
    West,
    East,
}

impl Direction {
    pub const ALL: [Direction; 4] = [
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
    ];

    pub const fn opposite(self) -> Self {
        match self {
            Direction::North => Direction::South,
            Direction::South => Direction::North,
            Direction::West => Direction::East,
            Direction::East => Direction::West,
        }
    }

    /// Button bitmask used by `routine` and `walk`.
    pub const fn key(self) -> u8 {
        match self {
            Direction::North => UP,
            Direction::South => DOWN,
            Direction::West => LEFT,
            Direction::East => RIGHT,
        }
    }

    pub const fn delta(self) -> (i32, i32) {
        match self {
            Direction::North => (0, -1),
            Direction::South => (0, 1),
            Direction::West => (-1, 0),
            Direction::East => (1, 0),
        }
    }
}

/// One-way ledge hop directions present in Crystal collision data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LedgeDirection {
    Right,
    Left,
    Up,
    Down,
    DownRight,
    DownLeft,
}

/// Classified overworld collision kind for a single movement tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TileKind {
    Floor,
    Grass,
    Wall,
    CutTree,
    HeadbuttTree,
    Water,
    Whirlpool,
    Waterfall,
    Ice,
    Pit,
    Warp,
    Ledge(LedgeDirection),
    SideWall(Direction),
}

/// Classify a raw Crystal collision byte into a `TileKind`.
pub fn classify_collision(collision: u8) -> TileKind {
    match collision {
        COLL_CUT_TREE => TileKind::CutTree,
        COLL_LONG_GRASS | COLL_TALL_GRASS => TileKind::Grass,
        COLL_HEADBUTT_TREE => TileKind::HeadbuttTree,
        COLL_ICE => TileKind::Ice,
        COLL_WHIRLPOOL => TileKind::Whirlpool,
        COLL_WATERFALL => TileKind::Waterfall,
        COLL_WATER_21 | COLL_WATER => TileKind::Water,
        COLL_PIT => TileKind::Pit,
        COLL_WARP_CARPET_DOWN
        | COLL_DOOR
        | COLL_STAIRCASE
        | COLL_CAVE
        | COLL_WARP_CARPET_UP
        | COLL_WARP_PANEL
        | COLL_STAIRCASE_DOWN
        | COLL_WARP_CARPET_LEFT
        | COLL_WARP_CARPET_RIGHT => TileKind::Warp,
        COLL_HOP_RIGHT => TileKind::Ledge(LedgeDirection::Right),
        COLL_HOP_LEFT => TileKind::Ledge(LedgeDirection::Left),
        COLL_HOP_UP => TileKind::Ledge(LedgeDirection::Up),
        COLL_HOP_DOWN => TileKind::Ledge(LedgeDirection::Down),
        COLL_HOP_DOWN_RIGHT => TileKind::Ledge(LedgeDirection::DownRight),
        COLL_HOP_DOWN_LEFT => TileKind::Ledge(LedgeDirection::DownLeft),
        COLL_WALL_RIGHT => TileKind::SideWall(Direction::East),
        COLL_WALL_LEFT => TileKind::SideWall(Direction::West),
        COLL_WALL_UP => TileKind::SideWall(Direction::North),
        COLL_WALL_DOWN => TileKind::SideWall(Direction::South),
        value if methods::is_crystal_land(value) => TileKind::Floor,
        _ => TileKind::Wall,
    }
}

/// A directional map connection read from a map's secondary header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapConnection {
    pub direction: Direction,
    pub dest_map: MapKey,
    /// Alignment offset added to `y` on West/East transitions.
    pub y_align: i8,
    /// Alignment offset added to `x` on North/South transitions.
    pub x_align: i8,
}

/// A warp event read from a map's event header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpEvent {
    /// 1-indexed warp id inside this map.
    pub warp_id: u8,
    pub x: u8,
    pub y: u8,
    pub dest_map: MapKey,
    /// 1-indexed warp id inside `dest_map`, or `0xff` for dynamic return warps.
    pub dest_warp_id: u8,
    /// Resolved landing coordinate inside `dest_map`, when static and valid.
    pub dest_xy: Option<(u8, u8)>,
    /// True when `dest_warp_id == 0xff` (`WARP_TO_PREVIOUS` such as elevators or
    /// Pokecenter 2F), which cannot be resolved from static ROM bytes alone.
    pub dynamic: bool,
}

/// A single Crystal map node in `WorldGraph`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapNode {
    pub key: MapKey,
    pub name: Option<String>,
    /// Map width in 2x2-step blocks (walkable width is `width_blocks * 2`).
    pub width_blocks: u8,
    /// Map height in 2x2-step blocks (walkable height is `height_blocks * 2`).
    pub height_blocks: u8,
    pub border_block: u8,
    pub tileset: u8,
    pub environment: u8,
    pub landmark: u8,
    pub connections: Vec<MapConnection>,
    pub warps: Vec<WarpEvent>,
    /// Row-major raw Crystal collision bytes of length
    /// `(width_blocks * 2) * (height_blocks * 2)`. May be empty for synthetic
    /// graphs constructed without tile collision grids.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collisions: Vec<u8>,
}

impl MapNode {
    pub const fn tile_width(&self) -> u8 {
        self.width_blocks.saturating_mul(2)
    }

    pub const fn tile_height(&self) -> u8 {
        self.height_blocks.saturating_mul(2)
    }

    pub fn raw_collision_at(&self, x: u8, y: u8) -> Option<u8> {
        let width = usize::from(self.tile_width());
        let height = usize::from(self.tile_height());
        let (x, y) = (usize::from(x), usize::from(y));
        if x >= width || y >= height || self.collisions.is_empty() {
            return None;
        }
        self.collisions.get(y * width + x).copied()
    }

    pub fn tile_at(&self, x: u8, y: u8) -> Option<TileKind> {
        self.raw_collision_at(x, y).map(classify_collision)
    }

    pub fn warp_by_id(&self, warp_id: u8) -> Option<&WarpEvent> {
        self.warps.iter().find(|warp| warp.warp_id == warp_id)
    }

    fn warp_at(&self, x: u8, y: u8) -> Option<&WarpEvent> {
        self.warps.iter().find(|warp| warp.x == x && warp.y == y)
    }
}

/// Progression gates and live overrides respected by `WorldGraph::plan_route`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub cut: bool,
    pub surf: bool,
    /// Tracked for callers and badge checks; note that Crystal boulders are
    /// object events rather than collision bytes, so boulder-blocked maps or
    /// warps must also be listed in `blocked_*` when Strength is missing.
    pub strength: bool,
    pub whirlpool: bool,
    pub waterfall: bool,
    /// Johto badge bitmask (`wJohtoBadges` at 0xd857).
    pub johto_badges: u8,
    /// Kanto badge bitmask (`wKantoBadges` at 0xd858).
    pub kanto_badges: u8,
    /// When true, field moves also require their Crystal badge bit.
    pub require_badges: bool,
    /// Maps closed to travel (including start or destination).
    pub blocked_maps: BTreeSet<MapKey>,
    /// Warp tiles `(from_map, (x, y))` closed to travel.
    pub blocked_warps: BTreeSet<(MapKey, (u8, u8))>,
    /// Directional map edge crossings `(from_map, direction)` closed to travel.
    pub blocked_edges: BTreeSet<(MapKey, Direction)>,
}

impl Capabilities {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn all() -> Self {
        Self {
            cut: true,
            surf: true,
            strength: true,
            whirlpool: true,
            waterfall: true,
            johto_badges: 0xff,
            kanto_badges: 0xff,
            require_badges: false,
            blocked_maps: BTreeSet::new(),
            blocked_warps: BTreeSet::new(),
            blocked_edges: BTreeSet::new(),
        }
    }

    pub const fn has_fog_badge(&self) -> bool {
        self.johto_badges & BADGE_FOG != 0
    }

    pub const fn badge_count(&self) -> u32 {
        self.johto_badges.count_ones() + self.kanto_badges.count_ones()
    }

    pub const fn can_cut(&self) -> bool {
        self.cut && (!self.require_badges || self.johto_badges & BADGE_HIVE != 0)
    }

    pub const fn can_surf(&self) -> bool {
        self.surf && (!self.require_badges || self.has_fog_badge())
    }

    pub const fn can_strength(&self) -> bool {
        self.strength && (!self.require_badges || self.johto_badges & BADGE_PLAIN != 0)
    }

    pub const fn can_whirlpool(&self) -> bool {
        self.whirlpool && (!self.require_badges || self.johto_badges & BADGE_GLACIER != 0)
    }

    pub const fn can_waterfall(&self) -> bool {
        self.waterfall && (!self.require_badges || self.johto_badges & BADGE_RISING != 0)
    }
}

/// One cross-map transition returned by `WorldGraph::plan_route`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorldStep {
    CrossEdge {
        from: MapKey,
        direction: Direction,
        to: MapKey,
    },
    UseWarp {
        from: MapKey,
        tile: (u8, u8),
        to: MapKey,
        landing: Option<(u8, u8)>,
    },
}

/// In-memory graph of Crystal maps, connections, warps, and tile collisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldGraph {
    maps: BTreeMap<MapKey, MapNode>,
}

impl WorldGraph {
    /// Parse the entire Crystal 1.1 world graph from verified ROM bytes.
    ///
    /// Refuses any input whose byte length or SHA-256 does not match English
    /// Crystal 1.1 exactly.
    pub fn from_crystal_rom(rom: &[u8]) -> Result<Self> {
        if rom.len() != CRYSTAL_ROM_SIZE || game::sha256(rom) != game::CRYSTAL_SHA256 {
            return Err(
                "Unsupported ROM: world map parsing requires English Crystal 1.1 (exact SHA-256 match)"
                    .into(),
            );
        }
        parse_crystal_maps(rom)
    }

    /// Build a `WorldGraph` from already constructed `MapNode`s (resolving
    /// static warp landing coordinates `dest_xy`).
    pub fn from_nodes(nodes: Vec<MapNode>) -> Result<Self> {
        let mut maps = BTreeMap::new();
        for node in nodes {
            let key = node.key;
            if maps.insert(key, node).is_some() {
                return Err(format!("Duplicate map node ({}, {})", key.group, key.map_id).into());
            }
        }
        resolve_warp_landings(&mut maps);
        Ok(Self { maps })
    }

    pub fn map(&self, key: MapKey) -> Option<&MapNode> {
        self.maps.get(&key)
    }

    pub fn map_by_name(&self, name: &str) -> Option<&MapNode> {
        let key = methods::map_key(name).map(MapKey::from)?;
        self.maps.get(&key)
    }

    pub fn maps(&self) -> impl Iterator<Item = &MapNode> {
        self.maps.values()
    }

    pub fn map_count(&self) -> usize {
        self.maps.len()
    }

    pub fn warp_count(&self) -> usize {
        self.maps.values().map(|node| node.warps.len()).sum()
    }

    pub fn connection_count(&self) -> usize {
        self.maps.values().map(|node| node.connections.len()).sum()
    }

    /// Count directional connections that have at least one aligned pair of
    /// potentially passable boundary tiles across the two maps.
    pub fn open_connection_count(&self, capabilities: &Capabilities) -> usize {
        let mut open = 0usize;
        for node in self.maps.values() {
            for connection in &node.connections {
                if self.connection_has_open_pair(node, connection, capabilities) {
                    open += 1;
                }
            }
        }
        open
    }

    /// Plan a cross-map route from any passable non-warp tile on `from` to
    /// `to`, minimizing map transitions first and tile steps second.
    pub fn plan_route(
        &self,
        from: MapKey,
        to: MapKey,
        capabilities: Capabilities,
    ) -> Option<Vec<WorldStep>> {
        self.plan_route_inner(from, None, to, &capabilities)
    }

    /// Plan a cross-map route starting from the player's exact tile `(x, y)` on
    /// `from`.
    pub fn plan_route_from_tile(
        &self,
        from: MapKey,
        start: (u8, u8),
        to: MapKey,
        capabilities: &Capabilities,
    ) -> Option<Vec<WorldStep>> {
        self.plan_route_inner(from, Some(start), to, capabilities)
    }

    /// Plan a cross-map route using Crystal map names from `CRYSTAL_MAPS`.
    pub fn plan_route_by_name(
        &self,
        from: &str,
        to: &str,
        capabilities: Capabilities,
    ) -> Option<Vec<WorldStep>> {
        let from_key = methods::map_key(from).map(MapKey::from)?;
        let to_key = methods::map_key(to).map(MapKey::from)?;
        self.plan_route(from_key, to_key, capabilities)
    }

    /// Follow a ROM-planned route from the player's live map and tile to `to`,
    /// re-planning on every hop so blackouts or unexpected detours recover
    /// cleanly. Unrelated warp tiles on the current map are avoided so
    /// doorways along the street are never entered by accident.
    pub fn follow_route(
        &self,
        driver: &mut impl crate::routine::Driver,
        to: MapKey,
        capabilities: &Capabilities,
        avoid: &[(MapKey, (u8, u8))],
        max_hops: usize,
    ) -> Result<crate::observation::Observation> {
        let mut observation = crate::errand::clear(driver, crate::errand::SCENE_BUDGET)?;
        for hop in 0..=max_hops {
            let loc = observation
                .location
                .as_ref()
                .ok_or("Player location is unread while following world route")?;
            let here = MapKey::from_walk_key(
                crate::walk::map_key(&observation)
                    .ok_or("Player map key is unread while following world route")?,
            )
            .ok_or("WorldGraph navigation requires grouped map keys")?;
            if here == to {
                return Ok(observation);
            }
            if hop == max_hops {
                break;
            }
            let steps = self
                .plan_route_from_tile(here, (loc.x, loc.y), to, capabilities)
                .ok_or_else(|| {
                    format!(
                        "No world route from ({}, {}) ({}, {}) to ({}, {})",
                        here.group, here.map_id, loc.x, loc.y, to.group, to.map_id
                    )
                })?;
            let Some(first) = steps.first().cloned() else {
                return Ok(observation);
            };
            let mut avoid_tiles: Vec<(u8, u8)> = avoid
                .iter()
                .filter_map(|&(map, tile)| (map == here).then_some(tile))
                .collect();
            let node = self.map(here).ok_or_else(|| {
                format!(
                    "Map ({}, {}) missing from WorldGraph",
                    here.group, here.map_id
                )
            })?;

            observation = match first {
                WorldStep::CrossEdge {
                    from, direction, ..
                } => {
                    for warp in &node.warps {
                        let skip_floor_dropin = capabilities
                            .blocked_warps
                            .contains(&(here, (warp.x, warp.y)))
                            && node.tile_at(warp.x, warp.y) == Some(TileKind::Floor);
                        if (warp.x, warp.y) != (loc.x, loc.y) && !skip_floor_dropin {
                            avoid_tiles.push((warp.x, warp.y));
                        }
                    }
                    crate::errand::leg(
                        driver,
                        from.to_walk_key(),
                        crate::walk::Goal::Edge(direction.key()),
                        &avoid_tiles,
                    )?
                }
                WorldStep::UseWarp {
                    from,
                    tile: (wx, wy),
                    to: next,
                    ..
                } => {
                    for warp in &node.warps {
                        let skip_floor_dropin = capabilities
                            .blocked_warps
                            .contains(&(here, (warp.x, warp.y)))
                            && node.tile_at(warp.x, warp.y) == Some(TileKind::Floor);
                        if (warp.x, warp.y) != (wx, wy)
                            && (warp.x, warp.y) != (loc.x, loc.y)
                            && !skip_floor_dropin
                        {
                            avoid_tiles.push((warp.x, warp.y));
                        }
                    }
                    let raw = node.raw_collision_at(wx, wy);
                    if raw == Some(COLL_DOOR) {
                        let south_y = wy.saturating_add(1);
                        let below_ok = south_y != wy
                            && node
                                .raw_collision_at(wx, south_y)
                                .is_some_and(|c| can_enter(c, Direction::North, capabilities))
                            && !avoid_tiles.contains(&(wx, south_y));
                        if below_ok {
                            let approached = crate::errand::leg(
                                driver,
                                from.to_walk_key(),
                                crate::walk::Goal::Tile(wx, south_y),
                                &avoid_tiles,
                            )?;
                            if crate::walk::map_key(&approached) == Some(from.to_walk_key())
                                && approached.scene == crate::observation::Scene::Overworld
                                && approached
                                    .location
                                    .as_ref()
                                    .is_some_and(|l| (l.x, l.y) == (wx, south_y))
                            {
                                crate::errand::through(driver, from.to_walk_key(), UP)?
                            } else {
                                approached
                            }
                        } else {
                            crate::errand::leg(
                                driver,
                                from.to_walk_key(),
                                crate::walk::Goal::Tile(wx, wy),
                                &avoid_tiles,
                            )?
                        }
                    } else {
                        let stepped = crate::errand::leg(
                            driver,
                            from.to_walk_key(),
                            crate::walk::Goal::Tile(wx, wy),
                            &avoid_tiles,
                        )?;
                        if crate::walk::map_key(&stepped) == Some(from.to_walk_key())
                            && stepped.scene == crate::observation::Scene::Overworld
                            && stepped
                                .location
                                .as_ref()
                                .is_some_and(|l| (l.x, l.y) == (wx, wy))
                        {
                            let carpet_dir = match raw {
                                Some(COLL_WARP_CARPET_DOWN) => Some(DOWN),
                                Some(COLL_WARP_CARPET_UP) => Some(UP),
                                // Crystal 1.1 uses 0x76 for left warp carpets
                                // (DAY_CARE (0, 5), ROUTE_36 (18, 9), gate exits).
                                Some(COLL_CAVE) => Some(LEFT),
                                Some(COLL_WARP_CARPET_LEFT) => Some(LEFT),
                                Some(COLL_WARP_CARPET_RIGHT) => Some(RIGHT),
                                _ => None,
                            };
                            if let Some(dir) = carpet_dir {
                                crate::errand::through(driver, from.to_walk_key(), dir)?
                            } else {
                                return Err(format!(
                                    "Warp ({wx}, {wy}) on ({}, {}) did not enter ({}, {})",
                                    from.group, from.map_id, next.group, next.map_id
                                )
                                .into());
                            }
                        } else {
                            stepped
                        }
                    }
                }
            };

            if observation.scene != crate::observation::Scene::Overworld {
                observation = crate::errand::clear(driver, crate::errand::SCENE_BUDGET)?;
            }
        }
        Err(format!(
            "World route to ({}, {}) exceeded {max_hops} hops",
            to.group, to.map_id
        )
        .into())
    }

    fn plan_route_inner(
        &self,
        from: MapKey,
        start_tile: Option<(u8, u8)>,
        to: MapKey,
        capabilities: &Capabilities,
    ) -> Option<Vec<WorldStep>> {
        let start_node = self.maps.get(&from)?;
        if !self.maps.contains_key(&to)
            || capabilities.blocked_maps.contains(&from)
            || capabilities.blocked_maps.contains(&to)
        {
            return None;
        }
        if from == to {
            return Some(Vec::new());
        }
        if start_node.collisions.is_empty() {
            return self.plan_map_level(from, to, capabilities);
        }
        self.plan_tile_level(start_node, start_tile, to, capabilities)
    }

    fn plan_map_level(
        &self,
        from: MapKey,
        to: MapKey,
        capabilities: &Capabilities,
    ) -> Option<Vec<WorldStep>> {
        let mut queue = BinaryHeap::new();
        let mut dist: BTreeMap<MapKey, u64> = BTreeMap::new();
        let mut prev: BTreeMap<MapKey, (MapKey, WorldStep)> = BTreeMap::new();
        dist.insert(from, 0);
        queue.push(Reverse((0u64, from)));

        while let Some(Reverse((cost, current))) = queue.pop() {
            if cost != *dist.get(&current).unwrap_or(&u64::MAX) {
                continue;
            }
            if current == to {
                return Some(reconstruct_steps(current, &prev));
            }
            let Some(node) = self.maps.get(&current) else {
                continue;
            };
            for connection in &node.connections {
                if capabilities
                    .blocked_edges
                    .contains(&(current, connection.direction))
                    || capabilities.blocked_maps.contains(&connection.dest_map)
                    || !self.maps.contains_key(&connection.dest_map)
                {
                    continue;
                }
                let next_cost = cost + 1;
                if next_cost < *dist.get(&connection.dest_map).unwrap_or(&u64::MAX) {
                    dist.insert(connection.dest_map, next_cost);
                    prev.insert(
                        connection.dest_map,
                        (
                            current,
                            WorldStep::CrossEdge {
                                from: current,
                                direction: connection.direction,
                                to: connection.dest_map,
                            },
                        ),
                    );
                    queue.push(Reverse((next_cost, connection.dest_map)));
                }
            }
            for warp in &node.warps {
                if warp.dynamic
                    || capabilities
                        .blocked_warps
                        .contains(&(current, (warp.x, warp.y)))
                    || capabilities.blocked_maps.contains(&warp.dest_map)
                    || !self.maps.contains_key(&warp.dest_map)
                {
                    continue;
                }
                let next_cost = cost + 1;
                if next_cost < *dist.get(&warp.dest_map).unwrap_or(&u64::MAX) {
                    dist.insert(warp.dest_map, next_cost);
                    prev.insert(
                        warp.dest_map,
                        (
                            current,
                            WorldStep::UseWarp {
                                from: current,
                                tile: (warp.x, warp.y),
                                to: warp.dest_map,
                                landing: warp.dest_xy,
                            },
                        ),
                    );
                    queue.push(Reverse((next_cost, warp.dest_map)));
                }
            }
        }
        None
    }

    fn plan_tile_level(
        &self,
        start_node: &MapNode,
        start_tile: Option<(u8, u8)>,
        to: MapKey,
        capabilities: &Capabilities,
    ) -> Option<Vec<WorldStep>> {
        let mut search = TileSearch::default();

        if let Some((sx, sy)) = start_tile {
            start_node.raw_collision_at(sx, sy)?;
            let state = (start_node.key, sx, sy);
            search.dist.insert(state, 0);
            search.queue.push(Reverse((0, state)));
        } else {
            let width = start_node.tile_width();
            let height = start_node.tile_height();
            for y in 0..height {
                for x in 0..width {
                    let Some(raw) = start_node.raw_collision_at(x, y) else {
                        continue;
                    };
                    if start_node.warp_at(x, y).is_some() {
                        continue;
                    }
                    if can_seed_tile(raw, capabilities) {
                        let state = (start_node.key, x, y);
                        search.dist.insert(state, 0);
                        search.queue.push(Reverse((0, state)));
                    }
                }
            }
        }

        while let Some(Reverse((cost, state @ (mk, x, y)))) = search.queue.pop() {
            if cost != *search.dist.get(&state).unwrap_or(&u64::MAX) {
                continue;
            }
            if mk == to {
                return Some(reconstruct_tile_steps(state, &search.prev));
            }
            let Some(node) = self.maps.get(&mk) else {
                continue;
            };
            let Some(here_raw) = node.raw_collision_at(x, y) else {
                continue;
            };
            let width = i32::from(node.tile_width());
            let height = i32::from(node.tile_height());

            for direction in Direction::ALL {
                if exit_blocked(here_raw, direction) {
                    continue;
                }
                let (dx, dy) = direction.delta();
                let step_len = if ledge_jump(here_raw, direction) {
                    2
                } else {
                    1
                };
                let nx = i32::from(x) + dx * step_len;
                let ny = i32::from(y) + dy * step_len;

                if (0..width).contains(&nx) && (0..height).contains(&ny) {
                    let (nx, ny) = (nx as u8, ny as u8);
                    let Some(next_raw) = node.raw_collision_at(nx, ny) else {
                        continue;
                    };
                    if !can_enter(next_raw, direction, capabilities) {
                        continue;
                    }
                    if let Some(warp) = node.warp_at(nx, ny) {
                        let blocked_floor_warp =
                            capabilities.blocked_warps.contains(&(mk, (nx, ny)))
                                && classify_collision(next_raw) == TileKind::Floor;
                        if !blocked_floor_warp {
                            self.enqueue_warp(
                                &mut search,
                                (state, cost),
                                node,
                                warp,
                                to,
                                capabilities,
                            );
                            // Stepping onto an active warp tile triggers the warp
                            // instead of walking past it on the same map.
                            continue;
                        }
                        // Blocked warps on plain floor (such as Burned Tower
                        // B1F drop-in landings) can still be walked across.
                    }
                    let next_state = (mk, nx, ny);
                    let next_cost = cost + 1;
                    if next_cost < *search.dist.get(&next_state).unwrap_or(&u64::MAX) {
                        search.dist.insert(next_state, next_cost);
                        search.prev.insert(next_state, (state, None));
                        search.queue.push(Reverse((next_cost, next_state)));
                    }
                } else if step_len == 1 {
                    if capabilities.blocked_edges.contains(&(mk, direction)) {
                        continue;
                    }
                    for connection in &node.connections {
                        if connection.direction != direction
                            || capabilities.blocked_maps.contains(&connection.dest_map)
                        {
                            continue;
                        }
                        let Some(dest_node) = self.maps.get(&connection.dest_map) else {
                            continue;
                        };
                        let Some((tx, ty)) = edge_target_tile(node, dest_node, connection, nx, ny)
                        else {
                            continue;
                        };
                        let Some(dest_raw) = dest_node.raw_collision_at(tx, ty) else {
                            continue;
                        };
                        if !can_enter(dest_raw, direction, capabilities) {
                            continue;
                        }
                        let next_state = (connection.dest_map, tx, ty);
                        let next_cost = cost + TRANSITION_COST;
                        if next_cost < *search.dist.get(&next_state).unwrap_or(&u64::MAX) {
                            search.dist.insert(next_state, next_cost);
                            search.prev.insert(
                                next_state,
                                (
                                    state,
                                    Some(WorldStep::CrossEdge {
                                        from: mk,
                                        direction,
                                        to: connection.dest_map,
                                    }),
                                ),
                            );
                            search.queue.push(Reverse((next_cost, next_state)));
                        }
                    }
                }
            }
        }
        None
    }

    fn enqueue_warp(
        &self,
        search: &mut TileSearch,
        (state, cost): (TileState, u64),
        from_node: &MapNode,
        warp: &WarpEvent,
        target_map: MapKey,
        capabilities: &Capabilities,
    ) {
        if warp.dynamic
            || capabilities
                .blocked_warps
                .contains(&(from_node.key, (warp.x, warp.y)))
            || capabilities.blocked_maps.contains(&warp.dest_map)
        {
            return;
        }
        let Some((lx, ly)) = warp.dest_xy else {
            return;
        };
        let Some(dest_node) = self.maps.get(&warp.dest_map) else {
            return;
        };
        // Doors and outdoor cave entrances exit one tile south so the player
        // cannot walk back behind the roof above the doorway.
        let (spawn_x, spawn_y) = if warp.dest_map != target_map {
            let outdoor = matches!(dest_node.environment, 1 | 2);
            match dest_node.raw_collision_at(lx, ly) {
                Some(raw)
                    if matches!(raw, COLL_DOOR | COLL_CAVE)
                        || (raw == COLL_STAIRCASE_DOWN && outdoor) =>
                {
                    let below_y = ly.saturating_add(1);
                    let Some(below_raw) = dest_node.raw_collision_at(lx, below_y) else {
                        return;
                    };
                    if below_y == ly || !can_enter(below_raw, Direction::South, capabilities) {
                        return;
                    }
                    (lx, below_y)
                }
                Some(_) => (lx, ly),
                None => return,
            }
        } else {
            (lx, ly)
        };
        let next_state = (warp.dest_map, spawn_x, spawn_y);
        let next_cost = cost + TRANSITION_COST;
        if next_cost < *search.dist.get(&next_state).unwrap_or(&u64::MAX) {
            search.dist.insert(next_state, next_cost);
            search.prev.insert(
                next_state,
                (
                    state,
                    Some(WorldStep::UseWarp {
                        from: from_node.key,
                        tile: (warp.x, warp.y),
                        to: warp.dest_map,
                        landing: Some((lx, ly)),
                    }),
                ),
            );
            search.queue.push(Reverse((next_cost, next_state)));
        }
    }

    fn connection_has_open_pair(
        &self,
        node: &MapNode,
        connection: &MapConnection,
        capabilities: &Capabilities,
    ) -> bool {
        let Some(dest_node) = self.maps.get(&connection.dest_map) else {
            return false;
        };
        if node.collisions.is_empty() || dest_node.collisions.is_empty() {
            return true;
        }
        let width = node.tile_width();
        let height = node.tile_height();
        match connection.direction {
            Direction::North => (0..width).any(|x| {
                let Some(src_raw) = node.raw_collision_at(x, 0) else {
                    return false;
                };
                let Some((tx, ty)) =
                    edge_target_tile(node, dest_node, connection, i32::from(x), -1)
                else {
                    return false;
                };
                let Some(dest_raw) = dest_node.raw_collision_at(tx, ty) else {
                    return false;
                };
                !exit_blocked(src_raw, Direction::North)
                    && can_enter(dest_raw, Direction::North, capabilities)
                    && can_seed_tile(src_raw, capabilities)
            }),
            Direction::South => (0..width).any(|x| {
                let y = height.saturating_sub(1);
                let Some(src_raw) = node.raw_collision_at(x, y) else {
                    return false;
                };
                let Some((tx, ty)) =
                    edge_target_tile(node, dest_node, connection, i32::from(x), i32::from(height))
                else {
                    return false;
                };
                let Some(dest_raw) = dest_node.raw_collision_at(tx, ty) else {
                    return false;
                };
                !exit_blocked(src_raw, Direction::South)
                    && can_enter(dest_raw, Direction::South, capabilities)
                    && can_seed_tile(src_raw, capabilities)
            }),
            Direction::West => (0..height).any(|y| {
                let Some(src_raw) = node.raw_collision_at(0, y) else {
                    return false;
                };
                let Some((tx, ty)) =
                    edge_target_tile(node, dest_node, connection, -1, i32::from(y))
                else {
                    return false;
                };
                let Some(dest_raw) = dest_node.raw_collision_at(tx, ty) else {
                    return false;
                };
                !exit_blocked(src_raw, Direction::West)
                    && can_enter(dest_raw, Direction::West, capabilities)
                    && can_seed_tile(src_raw, capabilities)
            }),
            Direction::East => (0..height).any(|y| {
                let x = width.saturating_sub(1);
                let Some(src_raw) = node.raw_collision_at(x, y) else {
                    return false;
                };
                let Some((tx, ty)) =
                    edge_target_tile(node, dest_node, connection, i32::from(width), i32::from(y))
                else {
                    return false;
                };
                let Some(dest_raw) = dest_node.raw_collision_at(tx, ty) else {
                    return false;
                };
                !exit_blocked(src_raw, Direction::East)
                    && can_enter(dest_raw, Direction::East, capabilities)
                    && can_seed_tile(src_raw, capabilities)
            }),
        }
    }
}

type TileState = (MapKey, u8, u8);

#[derive(Default)]
struct TileSearch {
    queue: BinaryHeap<Reverse<(u64, TileState)>>,
    dist: BTreeMap<TileState, u64>,
    prev: BTreeMap<TileState, (TileState, Option<WorldStep>)>,
}

fn reconstruct_steps(end: MapKey, prev: &BTreeMap<MapKey, (MapKey, WorldStep)>) -> Vec<WorldStep> {
    let mut steps = Vec::new();
    let mut current = end;
    while let Some((parent, step)) = prev.get(&current) {
        steps.push(step.clone());
        current = *parent;
    }
    steps.reverse();
    steps
}

fn reconstruct_tile_steps<S: Ord + Copy>(
    end: S,
    prev: &BTreeMap<S, (S, Option<WorldStep>)>,
) -> Vec<WorldStep> {
    let mut steps = Vec::new();
    let mut current = end;
    while let Some((parent, step)) = prev.get(&current) {
        if let Some(step) = step {
            steps.push(step.clone());
        }
        current = *parent;
    }
    steps.reverse();
    steps
}

fn edge_target_tile(
    _from: &MapNode,
    dest: &MapNode,
    connection: &MapConnection,
    nx: i32,
    ny: i32,
) -> Option<(u8, u8)> {
    let dw = i32::from(dest.tile_width());
    let dh = i32::from(dest.tile_height());
    let (tx, ty) = match connection.direction {
        Direction::North => (nx + i32::from(connection.x_align), dh - 1),
        Direction::South => (nx + i32::from(connection.x_align), 0),
        Direction::West => (dw - 1, ny + i32::from(connection.y_align)),
        Direction::East => (0, ny + i32::from(connection.y_align)),
    };
    if (0..dw).contains(&tx) && (0..dh).contains(&ty) {
        Some((tx as u8, ty as u8))
    } else {
        None
    }
}

fn can_seed_tile(raw: u8, capabilities: &Capabilities) -> bool {
    match classify_collision(raw) {
        TileKind::Floor
        | TileKind::Grass
        | TileKind::Ice
        | TileKind::Ledge(_)
        | TileKind::SideWall(_) => true,
        TileKind::CutTree => capabilities.can_cut(),
        TileKind::Water => capabilities.can_surf(),
        TileKind::Whirlpool => capabilities.can_surf() && capabilities.can_whirlpool(),
        TileKind::Waterfall => capabilities.can_surf() && capabilities.can_waterfall(),
        TileKind::Wall | TileKind::HeadbuttTree | TileKind::Pit | TileKind::Warp => false,
    }
}

fn can_enter(raw: u8, direction: Direction, capabilities: &Capabilities) -> bool {
    match classify_collision(raw) {
        TileKind::Floor | TileKind::Grass | TileKind::Ice | TileKind::Warp => true,
        TileKind::CutTree => capabilities.can_cut(),
        TileKind::Water => capabilities.can_surf(),
        TileKind::Whirlpool => capabilities.can_surf() && capabilities.can_whirlpool(),
        TileKind::Waterfall => capabilities.can_surf() && capabilities.can_waterfall(),
        TileKind::Ledge(ledge) => match ledge {
            LedgeDirection::Right => direction != Direction::West,
            LedgeDirection::Left => direction != Direction::East,
            LedgeDirection::Up => direction != Direction::South,
            LedgeDirection::Down => direction != Direction::North,
            LedgeDirection::DownRight => !matches!(direction, Direction::North | Direction::West),
            LedgeDirection::DownLeft => !matches!(direction, Direction::North | Direction::East),
        },
        TileKind::SideWall(wall_side) => direction != wall_side.opposite(),
        TileKind::Wall | TileKind::HeadbuttTree | TileKind::Pit => false,
    }
}

fn ledge_jump(raw: u8, direction: Direction) -> bool {
    matches!(
        (classify_collision(raw), direction),
        (TileKind::Ledge(LedgeDirection::Right), Direction::East)
            | (TileKind::Ledge(LedgeDirection::Left), Direction::West)
            | (TileKind::Ledge(LedgeDirection::Up), Direction::North)
            | (TileKind::Ledge(LedgeDirection::Down), Direction::South)
            | (
                TileKind::Ledge(LedgeDirection::DownRight),
                Direction::South | Direction::East
            )
            | (
                TileKind::Ledge(LedgeDirection::DownLeft),
                Direction::South | Direction::West
            )
    )
}

fn exit_blocked(raw: u8, direction: Direction) -> bool {
    matches!(classify_collision(raw), TileKind::SideWall(side) if side == direction)
}

fn rom_offset(rom: &[u8], bank: u8, addr: u16) -> Result<usize> {
    let offset = if bank == 0 {
        usize::from(addr)
    } else {
        if !(0x4000..0x8000).contains(&addr) {
            return Err(
                format!("ROM pointer {bank:02x}:{addr:04x} outside switchable bank").into(),
            );
        }
        usize::from(bank)
            .checked_mul(ROM_BANK_SIZE)
            .and_then(|base| base.checked_add(usize::from(addr - 0x4000)))
            .ok_or("ROM offset overflow")?
    };
    if offset >= rom.len() {
        return Err(format!("ROM pointer {bank:02x}:{addr:04x} past end of ROM").into());
    }
    Ok(offset)
}

fn read_u16_le(rom: &[u8], offset: usize) -> Result<u16> {
    let slice = rom
        .get(offset..offset + 2)
        .ok_or_else(|| format!("Truncated u16 at ROM offset 0x{offset:x}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn crystal_group_counts() -> Result<[u8; CRYSTAL_GROUP_COUNT]> {
    let mut counts = [0u8; CRYSTAL_GROUP_COUNT];
    for &(group, map_id, _) in methods::crystal_maps() {
        let index = usize::from(group)
            .checked_sub(1)
            .filter(|&index| index < CRYSTAL_GROUP_COUNT)
            .ok_or_else(|| format!("Invalid Crystal map group {group}"))?;
        if map_id > counts[index] {
            counts[index] = map_id;
        }
    }
    if counts.contains(&0) {
        return Err("Missing Crystal map group in table".into());
    }
    Ok(counts)
}

fn resolve_warp_landings(maps: &mut BTreeMap<MapKey, MapNode>) {
    let warp_positions: BTreeMap<(MapKey, u8), (u8, u8)> = maps
        .iter()
        .flat_map(|(&key, node)| {
            node.warps
                .iter()
                .map(move |warp| ((key, warp.warp_id), (warp.x, warp.y)))
        })
        .collect();
    for node in maps.values_mut() {
        for warp in &mut node.warps {
            if warp.dynamic {
                warp.dest_xy = None;
            } else {
                warp.dest_xy = warp_positions
                    .get(&(warp.dest_map, warp.dest_warp_id))
                    .copied();
            }
        }
    }
}

fn parse_crystal_maps(rom: &[u8]) -> Result<WorldGraph> {
    let counts = crystal_group_counts()?;
    let (ptr_bank, ptr_addr) = CRYSTAL_MAP_GROUP_POINTERS;
    let group_table = rom_offset(rom, ptr_bank, ptr_addr)?;
    let (ts_bank, ts_addr) = CRYSTAL_TILESETS_TABLE;
    let tilesets_offset = rom_offset(rom, ts_bank, ts_addr)?;

    let mut maps = BTreeMap::new();
    for (group_index, &count) in counts.iter().enumerate() {
        let group = (group_index + 1) as u8;
        let group_ptr = read_u16_le(rom, group_table + group_index * 2)?;
        let group_offset = rom_offset(rom, ptr_bank, group_ptr)?;

        for map_id in 1..=count {
            let header_offset = group_offset + usize::from(map_id - 1) * MAP_HEADER_BYTES;
            let header = rom
                .get(header_offset..header_offset + MAP_HEADER_BYTES)
                .ok_or_else(|| format!("Truncated header for map ({group}, {map_id})"))?;
            let attrs_bank = header[0];
            let tileset = header[1];
            let environment = header[2];
            let attrs_addr = u16::from_le_bytes([header[3], header[4]]);
            let landmark = header[5];

            let attrs_offset = rom_offset(rom, attrs_bank, attrs_addr)?;
            let attrs = rom
                .get(attrs_offset..attrs_offset + MAP_ATTRS_BYTES)
                .ok_or_else(|| format!("Truncated attributes for map ({group}, {map_id})"))?;
            let border_block = attrs[0];
            let height_blocks = attrs[1];
            let width_blocks = attrs[2];
            if width_blocks == 0 || height_blocks == 0 {
                return Err(format!(
                    "Invalid dimensions {width_blocks}x{height_blocks} for map ({group}, {map_id})"
                )
                .into());
            }
            let blocks_bank = attrs[3];
            let blocks_addr = u16::from_le_bytes([attrs[4], attrs[5]]);
            let scripts_bank = attrs[6];
            let events_addr = u16::from_le_bytes([attrs[9], attrs[10]]);
            let conn_mask = attrs[11];
            if conn_mask & !0x0f != 0 {
                return Err(format!(
                    "Unexpected connection bits 0x{conn_mask:02x} for map ({group}, {map_id})"
                )
                .into());
            }

            let mut connections = Vec::new();
            let mut conn_offset = attrs_offset + MAP_ATTRS_BYTES;
            for (bit, direction) in [
                (CONN_NORTH_BIT, Direction::North),
                (CONN_SOUTH_BIT, Direction::South),
                (CONN_WEST_BIT, Direction::West),
                (CONN_EAST_BIT, Direction::East),
            ] {
                if conn_mask & bit == 0 {
                    continue;
                }
                let raw = rom
                    .get(conn_offset..conn_offset + MAP_CONNECTION_BYTES)
                    .ok_or_else(|| format!("Truncated connection for map ({group}, {map_id})"))?;
                connections.push(MapConnection {
                    direction,
                    dest_map: MapKey::new(raw[0], raw[1]),
                    y_align: raw[8] as i8,
                    x_align: raw[9] as i8,
                });
                conn_offset += MAP_CONNECTION_BYTES;
            }

            let events_offset = rom_offset(rom, scripts_bank, events_addr)?;
            let warp_count_byte = *rom
                .get(events_offset + 2)
                .ok_or_else(|| format!("Truncated event header for map ({group}, {map_id})"))?;
            let mut warps = Vec::with_capacity(usize::from(warp_count_byte));
            for index in 0..usize::from(warp_count_byte) {
                let warp_offset = events_offset + 3 + index * WARP_EVENT_BYTES;
                let raw = rom
                    .get(warp_offset..warp_offset + WARP_EVENT_BYTES)
                    .ok_or_else(|| format!("Truncated warp event for map ({group}, {map_id})"))?;
                let y = raw[0];
                let x = raw[1];
                let dest_warp_id = raw[2];
                let dest_map = MapKey::new(raw[3], raw[4]);
                warps.push(WarpEvent {
                    warp_id: (index + 1) as u8,
                    x,
                    y,
                    dest_map,
                    dest_warp_id,
                    dest_xy: None,
                    dynamic: dest_warp_id == DYNAMIC_WARP_ID,
                });
            }

            let collisions = parse_map_collisions(
                rom,
                tilesets_offset,
                tileset,
                blocks_bank,
                blocks_addr,
                width_blocks,
                height_blocks,
            )?;

            let key = MapKey::new(group, map_id);
            maps.insert(
                key,
                MapNode {
                    key,
                    name: methods::map_name(group, map_id).map(str::to_owned),
                    width_blocks,
                    height_blocks,
                    border_block,
                    tileset,
                    environment,
                    landmark,
                    connections,
                    warps,
                    collisions,
                },
            );
        }
    }

    // Validate every connection and warp destination against the parsed map set.
    for node in maps.values() {
        for connection in &node.connections {
            if !maps.contains_key(&connection.dest_map) {
                return Err(format!(
                    "Map ({}, {}) connects to missing map ({}, {})",
                    node.key.group,
                    node.key.map_id,
                    connection.dest_map.group,
                    connection.dest_map.map_id
                )
                .into());
            }
        }
        let tw = node.tile_width();
        let th = node.tile_height();
        for warp in &node.warps {
            if warp.x >= tw || warp.y >= th {
                return Err(format!(
                    "Map ({}, {}) warp {} at ({}, {}) outside {}x{}",
                    node.key.group, node.key.map_id, warp.warp_id, warp.x, warp.y, tw, th
                )
                .into());
            }
            if !maps.contains_key(&warp.dest_map) {
                return Err(format!(
                    "Map ({}, {}) warp {} targets missing map ({}, {})",
                    node.key.group,
                    node.key.map_id,
                    warp.warp_id,
                    warp.dest_map.group,
                    warp.dest_map.map_id
                )
                .into());
            }
        }
    }

    resolve_warp_landings(&mut maps);
    Ok(WorldGraph { maps })
}

fn parse_map_collisions(
    rom: &[u8],
    tilesets_offset: usize,
    tileset: u8,
    blocks_bank: u8,
    blocks_addr: u16,
    width_blocks: u8,
    height_blocks: u8,
) -> Result<Vec<u8>> {
    let ts_offset = tilesets_offset + usize::from(tileset) * TILESET_HEADER_BYTES;
    let ts_header = rom
        .get(ts_offset..ts_offset + TILESET_HEADER_BYTES)
        .ok_or_else(|| format!("Truncated tileset header {tileset}"))?;
    let coll_bank = ts_header[6];
    let coll_addr = u16::from_le_bytes([ts_header[7], ts_header[8]]);
    let coll_offset = rom_offset(rom, coll_bank, coll_addr)?;
    let blocks_offset = rom_offset(rom, blocks_bank, blocks_addr)?;

    let width = usize::from(width_blocks);
    let height = usize::from(height_blocks);
    let tw = width * 2;
    let th = height * 2;
    let blocks = rom
        .get(blocks_offset..blocks_offset + width * height)
        .ok_or("Truncated map block data")?;

    let mut collisions = vec![0u8; tw * th];
    for y in 0..th {
        for x in 0..tw {
            let block = blocks[(y / 2) * width + (x / 2)];
            let index = coll_offset + usize::from(block) * 4 + (y % 2) * 2 + (x % 2);
            collisions[y * tw + x] = *rom
                .get(index)
                .ok_or_else(|| format!("Truncated tileset collision byte at 0x{index:x}"))?;
        }
    }
    Ok(collisions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_node(
        key: (u8, u8),
        name: &str,
        size_blocks: (u8, u8),
        connections: Vec<MapConnection>,
        warps: Vec<WarpEvent>,
        collisions: Vec<u8>,
    ) -> MapNode {
        MapNode {
            key: MapKey::new(key.0, key.1),
            name: Some(name.into()),
            width_blocks: size_blocks.0,
            height_blocks: size_blocks.1,
            border_block: 0,
            tileset: 1,
            environment: 1,
            landmark: 1,
            connections,
            warps,
            collisions,
        }
    }

    const fn idx4(x: usize, y: usize) -> usize {
        y * 4 + x
    }

    fn warp(id: u8, x: u8, y: u8, dest: MapKey, dest_warp_id: u8) -> WarpEvent {
        WarpEvent {
            warp_id: id,
            x,
            y,
            dest_map: dest,
            dest_warp_id,
            dest_xy: None,
            dynamic: dest_warp_id == DYNAMIC_WARP_ID,
        }
    }

    #[test]
    fn from_crystal_rom_rejects_wrong_size_and_wrong_hash() {
        let short = vec![0u8; 1024];
        assert!(WorldGraph::from_crystal_rom(&short).is_err());

        let wrong = vec![0xaa; CRYSTAL_ROM_SIZE];
        let error = WorldGraph::from_crystal_rom(&wrong).unwrap_err();
        assert!(error.to_string().contains("Crystal 1.1"));
    }

    #[test]
    fn map_key_and_direction_helpers_match_walk_contracts() {
        let key = MapKey::new(24, 4);
        assert_eq!(key.to_walk_key(), (Some(24), 4));
        assert_eq!(MapKey::from_walk_key((Some(24), 4)), Some(key));
        assert_eq!(MapKey::from_walk_key((None, 4)), None);
        assert_eq!(Direction::North.opposite(), Direction::South);
        assert_eq!(Direction::West.key(), LEFT);
        assert_eq!(Direction::East.delta(), (1, 0));
    }

    #[test]
    fn classifies_collision_bytes_accurately() {
        assert_eq!(classify_collision(0x00), TileKind::Floor);
        assert_eq!(classify_collision(0x07), TileKind::Wall);
        assert_eq!(classify_collision(0x12), TileKind::CutTree);
        assert_eq!(classify_collision(0x15), TileKind::HeadbuttTree);
        assert_eq!(classify_collision(0x18), TileKind::Grass);
        assert_eq!(classify_collision(0x23), TileKind::Ice);
        assert_eq!(classify_collision(0x24), TileKind::Whirlpool);
        assert_eq!(classify_collision(0x29), TileKind::Water);
        assert_eq!(classify_collision(0x33), TileKind::Waterfall);
        assert_eq!(classify_collision(0x60), TileKind::Pit);
        assert_eq!(classify_collision(0x71), TileKind::Warp);
        assert_eq!(
            classify_collision(0xa3),
            TileKind::Ledge(LedgeDirection::Down)
        );
        assert_eq!(
            classify_collision(0xb2),
            TileKind::SideWall(Direction::North)
        );
    }

    #[test]
    fn plan_route_respects_capabilities_blocked_sets_and_warps() {
        let town = MapKey::new(1, 1);
        let river = MapKey::new(1, 2);
        let lab = MapKey::new(1, 3);
        let island = MapKey::new(1, 4);

        // 2x2 blocks -> 4x4 tiles.
        let mut town_grid = vec![0x00u8; 16];
        town_grid[idx4(2, 1)] = COLL_DOOR; // (2, 1) -> lab
        town_grid[idx4(3, 2)] = COLL_CUT_TREE; // (3, 2) blocks east edge to river
        town_grid[idx4(3, 1)] = 0x07;
        town_grid[idx4(3, 0)] = 0x07;
        town_grid[idx4(3, 3)] = 0x07;

        let mut river_grid = vec![COLL_WATER; 16];
        river_grid[idx4(0, 2)] = 0x00; // landing from town
        river_grid[idx4(3, 0)] = 0x07;
        river_grid[idx4(3, 1)] = 0x07;
        river_grid[idx4(3, 2)] = COLL_WATERFALL; // only east exit needs waterfall
        river_grid[idx4(3, 3)] = 0x07;

        let island_grid = vec![0x00u8; 16];
        let mut lab_grid = vec![0x00u8; 16];
        lab_grid[idx4(1, 3)] = COLL_WARP_CARPET_DOWN;

        let graph = WorldGraph::from_nodes(vec![
            synthetic_node(
                (1, 1),
                "TOWN",
                (2, 2),
                vec![MapConnection {
                    direction: Direction::East,
                    dest_map: river,
                    y_align: 0,
                    x_align: 0,
                }],
                vec![warp(1, 2, 1, lab, 1)],
                town_grid,
            ),
            synthetic_node(
                (1, 2),
                "RIVER",
                (2, 2),
                vec![
                    MapConnection {
                        direction: Direction::West,
                        dest_map: town,
                        y_align: 0,
                        x_align: 0,
                    },
                    MapConnection {
                        direction: Direction::East,
                        dest_map: island,
                        y_align: 0,
                        x_align: 0,
                    },
                ],
                vec![],
                river_grid,
            ),
            synthetic_node(
                (1, 3),
                "LAB",
                (2, 2),
                vec![],
                vec![warp(1, 1, 3, town, 1)],
                lab_grid,
            ),
            synthetic_node(
                (1, 4),
                "ISLAND",
                (2, 2),
                vec![MapConnection {
                    direction: Direction::West,
                    dest_map: river,
                    y_align: 0,
                    x_align: 0,
                }],
                vec![],
                island_grid,
            ),
        ])
        .unwrap();

        // Direct warp route works with no field moves and resolves landing.
        let to_lab = graph
            .plan_route(town, lab, Capabilities::none())
            .expect("route to lab");
        assert_eq!(
            to_lab,
            vec![WorldStep::UseWarp {
                from: town,
                tile: (2, 1),
                to: lab,
                landing: Some((1, 3)),
            }]
        );

        // Blocking that warp closes the route.
        let mut blocked = Capabilities::none();
        blocked.blocked_warps.insert((town, (2, 1)));
        assert_eq!(graph.plan_route(town, lab, blocked), None);

        // River exit requires Cut + Surf + Waterfall.
        let cut_only = Capabilities {
            cut: true,
            ..Capabilities::none()
        };
        assert_eq!(graph.plan_route(town, island, cut_only), None);

        let cut_surf = Capabilities {
            cut: true,
            surf: true,
            ..Capabilities::none()
        };
        assert_eq!(graph.plan_route(town, island, cut_surf), None);

        // With require_badges enabled, missing Fog/Rising/Hive badges blocks access.
        let unbadged = Capabilities {
            cut: true,
            surf: true,
            waterfall: true,
            require_badges: true,
            ..Capabilities::none()
        };
        assert_eq!(graph.plan_route(town, island, unbadged), None);

        let full = Capabilities {
            cut: true,
            surf: true,
            waterfall: true,
            johto_badges: BADGE_HIVE | BADGE_FOG | BADGE_RISING,
            require_badges: true,
            ..Capabilities::none()
        };
        assert_eq!(
            graph.plan_route(town, island, full),
            Some(vec![
                WorldStep::CrossEdge {
                    from: town,
                    direction: Direction::East,
                    to: river,
                },
                WorldStep::CrossEdge {
                    from: river,
                    direction: Direction::East,
                    to: island,
                },
            ])
        );

        // Same-map route returns empty steps unless blocked.
        assert_eq!(
            graph.plan_route(town, town, Capabilities::none()),
            Some(Vec::new())
        );
        let mut closed_town = Capabilities::none();
        closed_town.blocked_maps.insert(town);
        assert_eq!(graph.plan_route(town, town, closed_town), None);
    }

    #[test]
    fn ledge_and_dynamic_warp_rules_prevent_illegal_routes() {
        let map = MapKey::new(1, 1);
        let upper = MapKey::new(1, 2);
        let elevator_dest = MapKey::new(1, 3);
        // 2x3 blocks -> 4x6 tiles.
        let mut grid = vec![0x00u8; 4 * 6];
        // Ledge barrier across y=2 with wall cliff at y=3.
        for x in 0..4 {
            grid[idx4(x, 2)] = COLL_HOP_DOWN;
            grid[idx4(x, 3)] = 0x07;
        }
        grid[idx4(1, 0)] = COLL_DOOR;
        grid[idx4(1, 5)] = COLL_DOOR;

        let graph = WorldGraph::from_nodes(vec![
            synthetic_node(
                (1, 1),
                "CLIFF",
                (2, 3),
                vec![],
                vec![
                    warp(1, 1, 0, upper, 1),
                    warp(2, 1, 5, elevator_dest, DYNAMIC_WARP_ID),
                ],
                grid,
            ),
            synthetic_node(
                (1, 2),
                "UPPER",
                (2, 2),
                vec![],
                vec![warp(1, 1, 2, map, 1)],
                vec![0x00u8; 16],
            ),
            synthetic_node(
                (1, 3),
                "ELEVATOR_DEST",
                (2, 2),
                vec![],
                vec![warp(1, 1, 2, map, 2)],
                vec![0x00u8; 16],
            ),
        ])
        .unwrap();

        // Jumping down from (1, 1) reaches bottom row (1, 4), so upper warp is
        // unreachable from below the ledge.
        assert_eq!(
            graph.plan_route_from_tile(map, (1, 4), upper, &Capabilities::none()),
            None
        );
        // From above the ledge, upper warp is reachable.
        assert!(
            graph
                .plan_route_from_tile(map, (1, 1), upper, &Capabilities::none())
                .is_some()
        );
        // Dynamic warp (0xff) is never used by static planning.
        assert_eq!(
            graph.plan_route_from_tile(map, (1, 4), elevator_dest, &Capabilities::none()),
            None
        );
    }

    #[test]
    fn duplicate_map_nodes_and_map_level_fallback_work() {
        let a = MapKey::new(1, 1);
        let b = MapKey::new(1, 2);
        let dup = synthetic_node((1, 1), "A", (1, 1), vec![], vec![], vec![]);
        assert!(WorldGraph::from_nodes(vec![dup.clone(), dup]).is_err());

        let graph = WorldGraph::from_nodes(vec![
            synthetic_node(
                (1, 1),
                "A",
                (1, 1),
                vec![MapConnection {
                    direction: Direction::East,
                    dest_map: b,
                    y_align: 0,
                    x_align: 0,
                }],
                vec![],
                vec![],
            ),
            synthetic_node((1, 2), "B", (1, 1), vec![], vec![], vec![]),
        ])
        .unwrap();
        assert_eq!(
            graph.plan_route(a, b, Capabilities::none()),
            Some(vec![WorldStep::CrossEdge {
                from: a,
                direction: Direction::East,
                to: b,
            }])
        );
    }

    #[test]
    fn parses_synthetic_rom_header_and_collision_table() {
        let counts = crystal_group_counts().unwrap();
        let mut rom = vec![0u8; 0x28 * ROM_BANK_SIZE];
        let ptr_table = rom_offset(
            &rom,
            CRYSTAL_MAP_GROUP_POINTERS.0,
            CRYSTAL_MAP_GROUP_POINTERS.1,
        )
        .unwrap();
        let ts_table =
            rom_offset(&rom, CRYSTAL_TILESETS_TABLE.0, CRYSTAL_TILESETS_TABLE.1).unwrap();

        // Point tileset 1 collision to bank 0x06, addr 0x4000.
        let ts1 = ts_table + TILESET_HEADER_BYTES;
        rom[ts1 + 6] = 0x06;
        rom[ts1 + 7..ts1 + 9].copy_from_slice(&0x4000u16.to_le_bytes());
        let coll_off = 0x06 * ROM_BANK_SIZE;
        // Block 0 = floor, block 1 = door in bottom-right corner.
        rom[coll_off + 4..coll_off + 8].copy_from_slice(&[0x00, 0x00, 0x00, COLL_DOOR]);

        // Place block data in bank 0x07 at 0x4000, scripts/events in bank 0x08 at 0x4000.
        let blocks_off = 0x07 * ROM_BANK_SIZE;
        rom[blocks_off] = 0;
        rom[blocks_off + 1] = 1; // (3, 1) is door on a 2x1 block map
        let events_off = 0x08 * ROM_BANK_SIZE;
        rom[events_off..events_off + 3].copy_from_slice(&[0x00, 0x00, 0x00]);

        // Shared attributes in bank 0x25 at 0x6000.
        let attrs_addr: u16 = 0x6000;
        let attrs_off = rom_offset(&rom, 0x25, attrs_addr).unwrap();
        rom[attrs_off] = 5; // border block
        rom[attrs_off + 1] = 1; // height blocks
        rom[attrs_off + 2] = 2; // width blocks
        rom[attrs_off + 3] = 0x07;
        rom[attrs_off + 4..attrs_off + 6].copy_from_slice(&0x4000u16.to_le_bytes());
        rom[attrs_off + 6] = 0x08;
        rom[attrs_off + 9..attrs_off + 11].copy_from_slice(&0x4000u16.to_le_bytes());
        rom[attrs_off + 11] = 0; // no connections

        // Fill all 388 group headers pointing at the shared attributes.
        let mut cursor = 0x4000u16 + (CRYSTAL_GROUP_COUNT * 2) as u16;
        for (index, &count) in counts.iter().enumerate() {
            let entry = ptr_table + index * 2;
            rom[entry..entry + 2].copy_from_slice(&cursor.to_le_bytes());
            for map_id in 0..usize::from(count) {
                let off = rom_offset(&rom, 0x25, cursor).unwrap() + map_id * MAP_HEADER_BYTES;
                rom[off] = 0x25;
                rom[off + 1] = 1; // tileset 1
                rom[off + 2] = 1;
                rom[off + 3..off + 5].copy_from_slice(&attrs_addr.to_le_bytes());
                rom[off + 5] = 1;
            }
            cursor += u16::from(count) * MAP_HEADER_BYTES as u16;
        }

        let graph = parse_crystal_maps(&rom).unwrap();
        assert_eq!(graph.map_count(), 388);
        let nbt = graph.map_by_name("NEW_BARK_TOWN").unwrap();
        assert_eq!(nbt.tile_width(), 4);
        assert_eq!(nbt.tile_height(), 2);
        assert_eq!(nbt.tile_at(3, 1), Some(TileKind::Warp));
        assert_eq!(nbt.tile_at(0, 0), Some(TileKind::Floor));
    }

    #[test]
    fn follow_route_accepts_zero_hops_at_goal_and_exact_hop_budget() {
        use crate::{
            observation::{AREA_BORDER, Location, Observation, Scene},
            protocol::Segment,
            routine::Driver,
        };

        let a = MapKey::new(24, 1);
        let b = MapKey::new(24, 2);
        let node_a = MapNode {
            key: a,
            name: Some("A".to_owned()),
            width_blocks: 1,
            height_blocks: 1,
            border_block: 0,
            tileset: 0,
            environment: 1,
            landmark: 0,
            connections: vec![MapConnection {
                direction: Direction::East,
                dest_map: b,
                x_align: 0,
                y_align: 0,
            }],
            warps: vec![],
            collisions: vec![0x00; 4],
        };
        let node_b = MapNode {
            key: b,
            name: Some("B".to_owned()),
            width_blocks: 1,
            height_blocks: 1,
            border_block: 0,
            tileset: 0,
            environment: 1,
            landmark: 0,
            connections: vec![],
            warps: vec![],
            collisions: vec![0x00; 4],
        };
        let graph = WorldGraph::from_nodes(vec![node_a, node_b]).unwrap();
        let make_obs = |map: MapKey, x: u8, y: u8| -> Observation {
            let mut obs = crate::testkit::overworld(vec![], 0);
            obs.scene = Scene::Overworld;
            obs.location = Some(Location {
                map_group: Some(map.group),
                map_id: map.map_id,
                map: None,
                x,
                y,
            });
            let dim = 2 + 2 * AREA_BORDER as usize;
            obs.area = Some(vec![".".repeat(dim); dim]);
            obs
        };
        struct EdgeDriver {
            obs: Observation,
            at_b: Observation,
            frames: u64,
        }
        impl Driver for EdgeDriver {
            fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
                self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
                if segments.iter().any(|s| s.keys == u16::from(RIGHT)) {
                    self.obs = self.at_b.clone();
                }
                Ok(self.obs.clone())
            }
            fn frames(&self) -> u64 {
                self.frames
            }
        }

        // Starting on `to` succeeds even with max_hops = 0.
        let mut at_goal = EdgeDriver {
            obs: make_obs(b, 0, 0),
            at_b: make_obs(b, 0, 0),
            frames: 0,
        };
        assert!(
            graph
                .follow_route(&mut at_goal, b, &Capabilities::none(), &[], 0)
                .is_ok()
        );

        // Arriving on `to` on the 1st hop succeeds with max_hops = 1.
        let mut one_hop = EdgeDriver {
            obs: make_obs(a, 1, 0),
            at_b: make_obs(b, 0, 0),
            frames: 0,
        };
        let arrived = graph
            .follow_route(&mut one_hop, b, &Capabilities::none(), &[], 1)
            .unwrap();
        assert_eq!(crate::walk::map_key(&arrived), Some(b.to_walk_key()));

        // Exceeding max_hops = 0 when not at `to` still returns an error.
        let mut no_budget = EdgeDriver {
            obs: make_obs(a, 1, 0),
            at_b: make_obs(b, 0, 0),
            frames: 0,
        };
        assert!(
            graph
                .follow_route(&mut no_budget, b, &Capabilities::none(), &[], 0)
                .is_err()
        );
    }

    #[test]
    fn blocked_floor_warp_is_walkable_but_blocked_door_warp_is_not() {
        let hall = MapKey::new(3, 14);
        let side = MapKey::new(3, 13);
        let goal = MapKey::new(4, 9);
        // 4x2 corridor: player at (0, 0), middle warp at (1, 0), east exit
        // warp at (3, 0) -> goal.
        let hall_node = |mid_coll: u8| MapNode {
            key: hall,
            name: Some("HALL".to_owned()),
            width_blocks: 2,
            height_blocks: 1,
            border_block: 0,
            tileset: 0,
            environment: 0,
            landmark: 0,
            connections: vec![],
            collisions: vec![0x00, mid_coll, 0x00, 0x00, 0x07, 0x07, 0x07, 0x07],
            warps: vec![
                WarpEvent {
                    warp_id: 1,
                    x: 1,
                    y: 0,
                    dest_map: side,
                    dest_warp_id: 1,
                    dest_xy: Some((0, 0)),
                    dynamic: false,
                },
                WarpEvent {
                    warp_id: 2,
                    x: 3,
                    y: 0,
                    dest_map: goal,
                    dest_warp_id: 1,
                    dest_xy: Some((0, 0)),
                    dynamic: false,
                },
            ],
        };
        let side_node = MapNode {
            key: side,
            name: Some("SIDE".to_owned()),
            width_blocks: 1,
            height_blocks: 1,
            border_block: 0,
            tileset: 0,
            environment: 0,
            landmark: 0,
            connections: vec![],
            collisions: vec![0x00; 4],
            warps: vec![WarpEvent {
                warp_id: 1,
                x: 0,
                y: 0,
                dest_map: hall,
                dest_warp_id: 1,
                dest_xy: Some((1, 0)),
                dynamic: false,
            }],
        };
        let goal_node = MapNode {
            key: goal,
            name: Some("GOAL".to_owned()),
            width_blocks: 1,
            height_blocks: 1,
            border_block: 0,
            tileset: 0,
            environment: 0,
            landmark: 0,
            connections: vec![],
            collisions: vec![0x00; 4],
            warps: vec![WarpEvent {
                warp_id: 1,
                x: 0,
                y: 0,
                dest_map: hall,
                dest_warp_id: 2,
                dest_xy: None,
                dynamic: false,
            }],
        };

        // 1. Blocked warp on COLL_FLOOR (0x00) is walked across to reach (3, 0).
        let floor_graph =
            WorldGraph::from_nodes(vec![hall_node(0x00), side_node.clone(), goal_node.clone()])
                .unwrap();
        let mut caps = Capabilities::none();
        caps.blocked_warps.insert((hall, (1, 0)));
        let steps = floor_graph
            .plan_route_from_tile(hall, (0, 0), goal, &caps)
            .expect("blocked floor warp must allow walking across");
        assert_eq!(steps.len(), 1);
        assert!(matches!(
            steps[0],
            WorldStep::UseWarp {
                tile: (3, 0),
                to,
                ..
            } if to == goal
        ));

        // 2. Unblocked floor warp at (1, 0) is still taken as a warp transition
        //    (so it cannot walk past (1, 0) on row 0 without routing around (1, 1)).
        let unblocked = floor_graph
            .plan_route_from_tile(hall, (0, 0), side, &Capabilities::none())
            .expect("unblocked floor warp still transitions");
        assert!(matches!(
            unblocked[0],
            WorldStep::UseWarp {
                tile: (1, 0),
                to,
                ..
            } if to == side
        ));

        // 3. Blocked warp on COLL_DOOR (0x71) is neither taken nor walked across.
        let door_hall = MapNode {
            width_blocks: 2,
            height_blocks: 1,
            collisions: vec![0x00, COLL_DOOR, 0x00, 0x00, 0x07, 0x07, 0x07, 0x07],
            ..hall_node(COLL_DOOR)
        };
        let door_graph = WorldGraph::from_nodes(vec![door_hall, side_node, goal_node]).unwrap();
        assert_eq!(
            door_graph.plan_route_from_tile(hall, (0, 0), goal, &caps),
            None
        );
    }
}

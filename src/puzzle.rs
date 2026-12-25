//! Game-neutral field-move helpers, ice-sliding BFS, Strength boulder-pushing
//! BFS (with single-push closed-loop execution), and switch-door puzzle BFS
//! (#165).
//!
//! Specific games (such as `game::crystal_puzzles` for English Crystal 1.1)
//! supply factual map IDs, starting boulder coordinates, holes, and switch
//! coordinates. All search routines operate directly on `world::MapNode`
//! collision grids and `world::Capabilities`.

use crate::{
    Result,
    world::{Capabilities, Direction, LedgeDirection, MapNode, TileKind},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Field moves tracked across puzzles and cross-map routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldMove {
    Cut,
    Surf,
    Strength,
    Whirlpool,
    Waterfall,
    Fly,
}

/// Check whether `capabilities` permits using `field_move` (reusing badge
/// checks in `world::Capabilities`). `Fly` requires both `has_fly` from caller
/// context and a game-specific gate; see `can_use_fly`.
pub const fn can_use_field_move(capabilities: &Capabilities, field_move: FieldMove) -> bool {
    match field_move {
        FieldMove::Cut => capabilities.can_cut(),
        FieldMove::Surf => capabilities.can_surf(),
        FieldMove::Strength => capabilities.can_strength(),
        FieldMove::Whirlpool => capabilities.can_whirlpool(),
        FieldMove::Waterfall => capabilities.can_waterfall(),
        FieldMove::Fly => false,
    }
}

/// Check Fly eligibility with caller-supplied HM/menu ownership and badge bit.
pub const fn can_use_fly(capabilities: &Capabilities, knows_fly: bool, fly_badge_bit: u8) -> bool {
    knows_fly && (!capabilities.require_badges || capabilities.johto_badges & fly_badge_bit != 0)
}

/// Return the field moves required to enter `tile` (empty for ordinary land).
pub fn required_moves_for_tile(tile: TileKind) -> &'static [FieldMove] {
    match tile {
        TileKind::CutTree => &[FieldMove::Cut],
        TileKind::Water => &[FieldMove::Surf],
        TileKind::Whirlpool => &[FieldMove::Surf, FieldMove::Whirlpool],
        TileKind::Waterfall => &[FieldMove::Surf, FieldMove::Waterfall],
        _ => &[],
    }
}

/// Return the subset of `required_moves_for_tile(tile)` missing from
/// `capabilities`.
pub fn missing_moves_for_tile(tile: TileKind, capabilities: &Capabilities) -> Vec<FieldMove> {
    required_moves_for_tile(tile)
        .iter()
        .copied()
        .filter(|&mv| !can_use_field_move(capabilities, mv))
        .collect()
}

fn step_coord(node: &MapNode, pos: (u8, u8), dir: Direction) -> Option<(u8, u8)> {
    let (dx, dy) = dir.delta();
    let nx = i32::from(pos.0) + dx;
    let ny = i32::from(pos.1) + dy;
    let w = i32::from(node.tile_width());
    let h = i32::from(node.tile_height());
    if (0..w).contains(&nx) && (0..h).contains(&ny) {
        Some((nx as u8, ny as u8))
    } else {
        None
    }
}

fn tile_exit_blocked(tile: TileKind, dir: Direction) -> bool {
    matches!(tile, TileKind::SideWall(side) if side == dir)
}

fn tile_enterable(tile: TileKind, dir: Direction, capabilities: &Capabilities) -> bool {
    match tile {
        TileKind::Floor | TileKind::Grass | TileKind::Ice | TileKind::Warp => true,
        TileKind::CutTree => capabilities.can_cut(),
        TileKind::Water => capabilities.can_surf(),
        TileKind::Whirlpool => capabilities.can_surf() && capabilities.can_whirlpool(),
        TileKind::Waterfall => capabilities.can_surf() && capabilities.can_waterfall(),
        TileKind::Ledge(ledge) => match ledge {
            LedgeDirection::Right => dir != Direction::West,
            LedgeDirection::Left => dir != Direction::East,
            LedgeDirection::Up => dir != Direction::South,
            LedgeDirection::Down => dir != Direction::North,
            LedgeDirection::DownRight => !matches!(dir, Direction::North | Direction::West),
            LedgeDirection::DownLeft => !matches!(dir, Direction::North | Direction::East),
        },
        TileKind::SideWall(side) => dir != side.opposite(),
        TileKind::Wall | TileKind::HeadbuttTree | TileKind::Pit => false,
    }
}

fn tile_is_ledge_jump(tile: TileKind, dir: Direction) -> bool {
    matches!(
        (tile, dir),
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

/// Simulate one directional input from `start` on `node` with ice sliding,
/// ledges, side walls, and dynamic `blocked` tiles (such as boulders or NPCs).
///
/// Stepping onto `TileKind::Ice` keeps sliding in `dir` until either landing
/// on a non-Ice tile or stopping just before an obstacle, map edge, pit, or
/// blocked tile. Returns `None` if the first step itself is blocked.
pub fn slide_step(
    node: &MapNode,
    start: (u8, u8),
    dir: Direction,
    capabilities: &Capabilities,
    blocked: &BTreeSet<(u8, u8)>,
    allow_pits: bool,
) -> Option<(u8, u8)> {
    let start_tile = node.tile_at(start.0, start.1)?;
    if tile_exit_blocked(start_tile, dir) {
        return None;
    }
    // Crystal ledges jump 2 tiles over the adjacent cliff wall from the ledge tile itself.
    let next = if tile_is_ledge_jump(start_tile, dir) {
        let mid = step_coord(node, start, dir)?;
        step_coord(node, mid, dir)?
    } else {
        step_coord(node, start, dir)?
    };
    if blocked.contains(&next) {
        return None;
    }
    let next_tile = node.tile_at(next.0, next.1)?;
    if allow_pits && next_tile == TileKind::Pit {
        return Some(next);
    }
    if !tile_enterable(next_tile, dir, capabilities) {
        return None;
    }

    let mut cur = next;
    let mut cur_tile = next_tile;
    while cur_tile == TileKind::Ice {
        if tile_exit_blocked(cur_tile, dir) {
            break;
        }
        let Some(ahead) = step_coord(node, cur, dir) else {
            break;
        };
        if blocked.contains(&ahead) {
            break;
        }
        let Some(ahead_tile) = node.tile_at(ahead.0, ahead.1) else {
            break;
        };
        if ahead_tile == TileKind::Pit {
            if allow_pits {
                return Some(ahead);
            }
            break;
        }
        if !tile_enterable(ahead_tile, dir, capabilities) {
            break;
        }
        cur = ahead;
        cur_tile = ahead_tile;
    }
    Some(cur)
}

/// Shortest-input BFS on `node` supporting ice sliding, field-move gates, and
/// blocked tiles (such as NPCs or boulders). Returns the directional inputs.
///
/// Note: in `Crystal`, a single directional input slides across an entire ice
/// run; `solve_ice_walk` minimizes the number of directional inputs (with
/// `count_slide_tiles` available when comparing total tiles traveled).
pub fn solve_ice_walk(
    node: &MapNode,
    start: (u8, u8),
    goals: &[(u8, u8)],
    capabilities: &Capabilities,
    blocked: &BTreeSet<(u8, u8)>,
    allow_pits: bool,
) -> Option<Vec<Direction>> {
    if goals.contains(&start) {
        return Some(Vec::new());
    }
    let goal_set: BTreeSet<(u8, u8)> = goals.iter().copied().collect();
    let mut queue = VecDeque::new();
    let mut prev: BTreeMap<(u8, u8), ((u8, u8), Direction)> = BTreeMap::new();
    let mut visited = BTreeSet::new();
    visited.insert(start);
    queue.push_back(start);

    while let Some(cur) = queue.pop_front() {
        for dir in Direction::ALL {
            let Some(next) = slide_step(node, cur, dir, capabilities, blocked, allow_pits) else {
                continue;
            };
            if !visited.insert(next) {
                continue;
            }
            prev.insert(next, (cur, dir));
            if goal_set.contains(&next) {
                return Some(reconstruct_dirs(next, &prev));
            }
            queue.push_back(next);
        }
    }
    None
}

/// Sum the actual Manhattan tile length of an input plan on `node` (helpful
/// for comparing ice-sliding routes against tile-step benchmarks).
pub fn count_slide_tiles(
    node: &MapNode,
    start: (u8, u8),
    inputs: &[Direction],
    capabilities: &Capabilities,
    blocked: &BTreeSet<(u8, u8)>,
    allow_pits: bool,
) -> Option<usize> {
    let mut pos = start;
    let mut total = 0usize;
    for &dir in inputs {
        let next = slide_step(node, pos, dir, capabilities, blocked, allow_pits)?;
        total += pos.0.abs_diff(next.0) as usize + pos.1.abs_diff(next.1) as usize;
        pos = next;
    }
    Some(total)
}

type DirPrev = BTreeMap<(u8, u8), ((u8, u8), Direction)>;

fn reconstruct_dirs(end: (u8, u8), prev: &DirPrev) -> Vec<Direction> {
    let mut path = Vec::new();
    let mut cur = end;
    while let Some(&(from, dir)) = prev.get(&cur) {
        path.push(dir);
        cur = from;
    }
    path.reverse();
    path
}

/// Canonical state for a Strength boulder-pushing puzzle.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BoulderState {
    pub player: (u8, u8),
    /// Sorted active boulder coordinates still on this floor.
    pub boulders: Vec<(u8, u8)>,
    /// Sorted hole coordinates that already received a dropped boulder.
    pub filled_holes: Vec<(u8, u8)>,
}

impl BoulderState {
    pub fn new(
        player: (u8, u8),
        mut boulders: Vec<(u8, u8)>,
        mut filled_holes: Vec<(u8, u8)>,
    ) -> Self {
        boulders.sort_unstable();
        boulders.dedup();
        filled_holes.sort_unstable();
        filled_holes.dedup();
        Self {
            player,
            boulders,
            filled_holes,
        }
    }
}

/// One action returned by the Strength boulder solver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoulderStep {
    Walk {
        direction: Direction,
        to: (u8, u8),
    },
    Push {
        direction: Direction,
        boulder_from: (u8, u8),
        boulder_to: (u8, u8),
        dropped_into_hole: bool,
    },
}

impl BoulderStep {
    pub const fn direction(self) -> Direction {
        match self {
            Self::Walk { direction, .. } | Self::Push { direction, .. } => direction,
        }
    }

    pub const fn is_push(self) -> bool {
        matches!(self, Self::Push { .. })
    }
}

/// Goal condition for a Strength boulder puzzle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoulderGoal {
    /// Player reaches any coordinate in `tiles` (optionally falling into a pit).
    ReachTile {
        tiles: Vec<(u8, u8)>,
        allow_pits: bool,
    },
    /// Every coordinate in `holes` has received a dropped boulder.
    FillHoles { holes: Vec<(u8, u8)> },
}

impl BoulderGoal {
    pub fn is_met(&self, state: &BoulderState) -> bool {
        match self {
            Self::ReachTile { tiles, .. } => tiles.contains(&state.player),
            Self::FillHoles { holes } => holes.iter().all(|hole| state.filled_holes.contains(hole)),
        }
    }

    fn allows_player_pits(&self) -> bool {
        matches!(
            self,
            Self::ReachTile {
                allow_pits: true,
                ..
            }
        )
    }
}

/// Static constraints for a Strength boulder puzzle on one map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoulderPuzzle {
    /// Pit coordinates that swallow a pushed boulder (removing it from play).
    pub holes: BTreeSet<(u8, u8)>,
    /// Tiles boulders and players cannot pass (e.g. NPCs, trainers, items).
    pub static_obstacles: BTreeSet<(u8, u8)>,
    /// Tiles where a boulder may not be pushed (even if walkable for the player).
    pub no_boulder_tiles: BTreeSet<(u8, u8)>,
    /// Hard cap on explored BFS states to bound memory/time cleanly.
    pub max_states: usize,
}

impl BoulderPuzzle {
    pub fn new(holes: impl IntoIterator<Item = (u8, u8)>) -> Self {
        Self {
            holes: holes.into_iter().collect(),
            static_obstacles: BTreeSet::new(),
            no_boulder_tiles: BTreeSet::new(),
            max_states: 200_000,
        }
    }

    pub fn with_obstacles(mut self, obstacles: impl IntoIterator<Item = (u8, u8)>) -> Self {
        self.static_obstacles.extend(obstacles);
        self
    }

    pub fn with_no_boulder_tiles(mut self, tiles: impl IntoIterator<Item = (u8, u8)>) -> Self {
        self.no_boulder_tiles.extend(tiles);
        self
    }
}

fn boulder_destination_valid(
    node: &MapNode,
    puzzle: &BoulderPuzzle,
    state: &BoulderState,
    from: (u8, u8),
    to: (u8, u8),
    dir: Direction,
) -> Option<bool> {
    if puzzle.static_obstacles.contains(&to) || state.boulders.contains(&to) {
        return None;
    }
    let from_tile = node.tile_at(from.0, from.1)?;
    if tile_exit_blocked(from_tile, dir) {
        return None;
    }
    if puzzle.holes.contains(&to) && !state.filled_holes.contains(&to) {
        return Some(true);
    }
    if puzzle.no_boulder_tiles.contains(&to) {
        return None;
    }
    let tile = node.tile_at(to.0, to.1)?;
    if matches!(tile, TileKind::Floor | TileKind::Grass | TileKind::Ice) {
        Some(false)
    } else {
        None
    }
}

/// Apply a single directional step to `state` using the real boulder/ice rules.
pub fn apply_boulder_input(
    node: &MapNode,
    puzzle: &BoulderPuzzle,
    state: &BoulderState,
    dir: Direction,
    capabilities: &Capabilities,
    allow_player_pits: bool,
) -> Option<(BoulderState, BoulderStep)> {
    let adj = step_coord(node, state.player, dir)?;
    if state.boulders.contains(&adj) {
        if !capabilities.can_strength() {
            return None;
        }
        let player_tile = node.tile_at(state.player.0, state.player.1)?;
        if tile_exit_blocked(player_tile, dir) {
            return None;
        }
        let target = step_coord(node, adj, dir)?;
        let dropped = boulder_destination_valid(node, puzzle, state, adj, target, dir)?;
        let mut boulders = state.boulders.clone();
        boulders.retain(|&b| b != adj);
        let mut filled_holes = state.filled_holes.clone();
        if dropped {
            filled_holes.push(target);
        } else {
            boulders.push(target);
        }
        let next = BoulderState::new(state.player, boulders, filled_holes);
        return Some((
            next,
            BoulderStep::Push {
                direction: dir,
                boulder_from: adj,
                boulder_to: target,
                dropped_into_hole: dropped,
            },
        ));
    }

    let mut blocked = puzzle.static_obstacles.clone();
    blocked.extend(state.boulders.iter().copied());
    // Unfilled holes only allow entry when the goal permits falling.
    let next_player = slide_step(
        node,
        state.player,
        dir,
        capabilities,
        &blocked,
        allow_player_pits,
    )?;
    if puzzle.holes.contains(&next_player)
        && !state.filled_holes.contains(&next_player)
        && !allow_player_pits
    {
        return None;
    }
    let next = BoulderState::new(
        next_player,
        state.boulders.clone(),
        state.filled_holes.clone(),
    );
    Some((
        next,
        BoulderStep::Walk {
            direction: dir,
            to: next_player,
        },
    ))
}

/// BFS over `(player, boulders, filled_holes)` finding the fewest inputs
/// meeting `goal`. Returns `None` if unreachable or if `puzzle.max_states` is
/// hit before finding a solution.
pub fn solve_boulders(
    node: &MapNode,
    puzzle: &BoulderPuzzle,
    start: &BoulderState,
    goal: &BoulderGoal,
    capabilities: &Capabilities,
) -> Option<Vec<BoulderStep>> {
    if goal.is_met(start) {
        return Some(Vec::new());
    }
    let allow_pits = goal.allows_player_pits();
    let mut queue = VecDeque::new();
    let mut visited = BTreeSet::new();
    let mut prev: BTreeMap<BoulderState, (BoulderState, BoulderStep)> = BTreeMap::new();
    visited.insert(start.clone());
    queue.push_back(start.clone());

    while let Some(cur) = queue.pop_front() {
        for dir in Direction::ALL {
            let Some((next, step)) =
                apply_boulder_input(node, puzzle, &cur, dir, capabilities, allow_pits)
            else {
                continue;
            };
            if !visited.insert(next.clone()) {
                continue;
            }
            if visited.len() > puzzle.max_states {
                return None;
            }
            prev.insert(next.clone(), (cur.clone(), step));
            if goal.is_met(&next) {
                return Some(reconstruct_boulder_steps(next, &prev));
            }
            queue.push_back(next);
        }
    }
    None
}

fn reconstruct_boulder_steps(
    end: BoulderState,
    prev: &BTreeMap<BoulderState, (BoulderState, BoulderStep)>,
) -> Vec<BoulderStep> {
    let mut steps = Vec::new();
    let mut cur = end;
    while let Some((from, step)) = prev.get(&cur) {
        steps.push(*step);
        cur = from.clone();
    }
    steps.reverse();
    steps
}

/// Plan from live state and return ONLY the next single step/push.
pub fn next_boulder_action(
    node: &MapNode,
    puzzle: &BoulderPuzzle,
    live_state: &BoulderState,
    goal: &BoulderGoal,
    capabilities: &Capabilities,
) -> Option<BoulderStep> {
    solve_boulders(node, puzzle, live_state, goal, capabilities)?
        .into_iter()
        .next()
}

/// Closed-loop execution rule (#165): before every single walk or push, read
/// the live state, re-plan using the real rules, execute one step, and re-read
/// before pushing again.
///
/// Refuses immediately when `read_state()` returns `None`, when no plan exists
/// from live state, when two consecutive actions produce no state change, or
/// when `max_actions` is reached.
pub fn run_boulder_closed_loop(
    node: &MapNode,
    puzzle: &BoulderPuzzle,
    goal: &BoulderGoal,
    capabilities: &Capabilities,
    max_actions: usize,
    mut read_state: impl FnMut() -> Option<BoulderState>,
    mut press_dir: impl FnMut(Direction) -> Result<()>,
) -> Result<Vec<BoulderStep>> {
    let mut executed = Vec::new();
    let mut stalled = 0u8;
    let mut previous = read_state().ok_or("Live boulder state unreadable at start")?;

    for _ in 0..max_actions {
        if goal.is_met(&previous) {
            return Ok(executed);
        }
        let step = next_boulder_action(node, puzzle, &previous, goal, capabilities)
            .ok_or("No boulder solution from live state")?;
        press_dir(step.direction())?;
        executed.push(step);

        let after = read_state().ok_or("Live boulder state unreadable after step")?;
        if after == previous {
            stalled += 1;
            if stalled >= 2 {
                return Err("Boulder step stalled twice with unchanged live state".into());
            }
        } else {
            stalled = 0;
        }
        previous = after;
    }

    if goal.is_met(&previous) {
        return Ok(executed);
    }
    Err(format!("Boulder puzzle did not finish within {max_actions} actions").into())
}

/// One switch interaction inside a `SwitchPuzzle`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchRule {
    pub id: u8,
    pub position: (u8, u8),
    /// Door bits toggled when this switch flips.
    pub toggles_doors: u32,
}

/// Generic switch-and-door puzzle solved by BFS over `(switch_mask, door_mask)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchPuzzle {
    pub switches: Vec<SwitchRule>,
    pub initial_switches: u32,
    pub initial_doors: u32,
    pub required_open_doors: u32,
}

/// Solve for the shortest sequence of switch IDs opening every bit in
/// `required_open_doors`. Returns `None` when more than 32 switches are given
/// or when no sequence reaches `required_open_doors`.
pub fn solve_switches(puzzle: &SwitchPuzzle) -> Option<Vec<u8>> {
    if puzzle.switches.len() > 32 {
        return None;
    }
    let start = (puzzle.initial_switches, puzzle.initial_doors);
    if start.1 & puzzle.required_open_doors == puzzle.required_open_doors {
        return Some(Vec::new());
    }
    let mut queue = VecDeque::new();
    let mut visited = BTreeSet::new();
    let mut prev: BTreeMap<(u32, u32), ((u32, u32), u8)> = BTreeMap::new();
    visited.insert(start);
    queue.push_back(start);

    while let Some(cur) = queue.pop_front() {
        for (idx, rule) in puzzle.switches.iter().enumerate() {
            let bit = 1u32 << idx;
            let next = (cur.0 ^ bit, cur.1 ^ rule.toggles_doors);
            if !visited.insert(next) {
                continue;
            }
            prev.insert(next, (cur, rule.id));
            if next.1 & puzzle.required_open_doors == puzzle.required_open_doors {
                let mut seq = Vec::new();
                let mut state = next;
                while let Some(&(from, id)) = prev.get(&state) {
                    seq.push(id);
                    state = from;
                }
                seq.reverse();
                return Some(seq);
            }
            queue.push_back(next);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::MapKey;
    use std::cell::RefCell;

    fn grid_node(width: u8, height: u8, rows: &[&[u8]]) -> MapNode {
        let mut collisions = Vec::with_capacity(usize::from(width) * usize::from(height));
        for row in rows {
            collisions.extend_from_slice(row);
        }
        MapNode {
            key: MapKey::new(1, 1),
            name: Some("SYNTHETIC".into()),
            width_blocks: width / 2,
            height_blocks: height / 2,
            border_block: 0,
            tileset: 0,
            environment: 3,
            landmark: 0,
            connections: Vec::new(),
            warps: Vec::new(),
            collisions,
        }
    }

    #[test]
    fn ice_sliding_stops_on_walls_boulders_and_non_ice() {
        let w = 0x07u8; // wall
        let f = 0x00u8; // floor
        let i = 0x23u8; // COLL_ICE
        let node = grid_node(
            6,
            4,
            &[
                &[w, w, w, w, w, w],
                &[w, f, i, i, i, w],
                &[w, w, w, w, f, w],
                &[w, w, w, w, w, w],
            ],
        );
        let caps = Capabilities::all();
        let none = BTreeSet::new();
        assert_eq!(
            slide_step(&node, (1, 1), Direction::East, &caps, &none, false),
            Some((4, 1))
        );
        let boulder = BTreeSet::from([(3, 1)]);
        assert_eq!(
            slide_step(&node, (1, 1), Direction::East, &caps, &boulder, false),
            Some((2, 1))
        );
        let path = solve_ice_walk(&node, (1, 1), &[(4, 2)], &caps, &none, false).unwrap();
        assert_eq!(path, vec![Direction::East, Direction::South]);
        assert_eq!(
            count_slide_tiles(&node, (1, 1), &path, &caps, &none, false),
            Some(4)
        );
    }

    #[test]
    fn field_move_helpers_reuse_world_badge_gates() {
        let mut caps = Capabilities {
            cut: true,
            surf: true,
            strength: true,
            whirlpool: true,
            waterfall: true,
            johto_badges: 0,
            kanto_badges: 0,
            require_badges: true,
            ..Capabilities::default()
        };
        assert!(!can_use_field_move(&caps, FieldMove::Surf));
        assert_eq!(
            missing_moves_for_tile(TileKind::Waterfall, &caps),
            vec![FieldMove::Surf, FieldMove::Waterfall]
        );
        caps.johto_badges = (1 << 3) | (1 << 7); // Fog + Rising
        assert!(can_use_field_move(&caps, FieldMove::Surf));
        assert!(can_use_field_move(&caps, FieldMove::Waterfall));
        assert!(missing_moves_for_tile(TileKind::Waterfall, &caps).is_empty());
        assert!(!can_use_fly(&caps, true, 1 << 5)); // Storm badge bit 5 not yet set
        caps.johto_badges |= 1 << 5;
        assert!(can_use_fly(&caps, true, 1 << 5));
    }

    #[test]
    fn boulder_solver_drops_into_hole_and_re_reads_live_state_each_step() {
        let w = 0x07u8;
        let f = 0x00u8;
        let p = 0x60u8; // COLL_PIT
        let node = grid_node(
            6,
            4,
            &[
                &[w, w, w, w, w, w],
                &[w, f, f, f, p, w],
                &[w, f, f, f, f, w],
                &[w, w, w, w, w, w],
            ],
        );
        let puzzle = BoulderPuzzle::new([(4, 1)]);
        let start = BoulderState::new((1, 1), vec![(2, 1)], Vec::new());
        let goal = BoulderGoal::FillHoles {
            holes: vec![(4, 1)],
        };
        let caps = Capabilities::all();

        let plan = solve_boulders(&node, &puzzle, &start, &goal, &caps).unwrap();
        assert_eq!(plan.len(), 3);
        assert!(plan[0].is_push());
        assert!(plan[2].is_push());

        // Refuses without Strength capability.
        let mut no_strength = caps.clone();
        no_strength.strength = false;
        assert!(solve_boulders(&node, &puzzle, &start, &goal, &no_strength).is_none());

        // Closed-loop runner reads live state before every action and recovers
        // when a single push slips/stalls once.
        let live = RefCell::new(start);
        let reads = RefCell::new(0usize);
        let slipped_once = RefCell::new(false);
        let executed = run_boulder_closed_loop(
            &node,
            &puzzle,
            &goal,
            &caps,
            10,
            || {
                *reads.borrow_mut() += 1;
                Some(live.borrow().clone())
            },
            |dir| {
                if !*slipped_once.borrow() {
                    *slipped_once.borrow_mut() = true;
                    return Ok(());
                }
                let cur = live.borrow().clone();
                let (next, _) = apply_boulder_input(&node, &puzzle, &cur, dir, &caps, false)
                    .ok_or("invalid move")?;
                *live.borrow_mut() = next;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(executed.len(), 4);
        assert_eq!(*reads.borrow(), 5);
        assert!(goal.is_met(&live.borrow()));
    }

    #[test]
    fn switch_puzzle_bfs_finds_shortest_sequence() {
        let puzzle = SwitchPuzzle {
            switches: vec![
                SwitchRule {
                    id: 1,
                    position: (16, 1),
                    toggles_doors: 0b0011,
                },
                SwitchRule {
                    id: 2,
                    position: (10, 1),
                    toggles_doors: 0b0101,
                },
                SwitchRule {
                    id: 3,
                    position: (2, 1),
                    toggles_doors: 0b1001,
                },
            ],
            initial_switches: 0,
            initial_doors: 0,
            required_open_doors: 0b1111,
        };
        let seq = solve_switches(&puzzle).unwrap();
        assert_eq!(seq.len(), 3);

        // Over 32 switches returns None instead of overflowing the shift mask.
        let too_many = SwitchPuzzle {
            switches: (0..33u8)
                .map(|id| SwitchRule {
                    id,
                    position: (id, 0),
                    toggles_doors: 1,
                })
                .collect(),
            initial_switches: 0,
            initial_doors: 0,
            required_open_doors: 1,
        };
        assert_eq!(solve_switches(&too_many), None);
    }

    #[test]
    fn slide_step_hops_crystal_ledges_one_way_from_start_tile() {
        let w = 0x07u8; // cliff/wall
        let f = 0x00u8; // floor
        let l = 0xa3u8; // COLL_HOP_DOWN
        let node = grid_node(
            4,
            6,
            &[
                &[w, w, w, w],
                &[w, f, w, w],
                &[w, l, w, w],
                &[w, w, w, w],
                &[w, f, w, w],
                &[w, w, w, w],
            ],
        );
        let caps = Capabilities::all();
        let none = BTreeSet::new();

        // Step south onto the ledge tile itself, then jump 2 tiles south over the wall.
        assert_eq!(
            slide_step(&node, (1, 1), Direction::South, &caps, &none, false),
            Some((1, 2))
        );
        assert_eq!(
            slide_step(&node, (1, 2), Direction::South, &caps, &none, false),
            Some((1, 4))
        );
        // Going back north is blocked by both the cliff wall and the one-way ledge.
        assert_eq!(
            slide_step(&node, (1, 4), Direction::North, &caps, &none, false),
            None
        );
        assert_eq!(
            solve_ice_walk(&node, (1, 1), &[(1, 4)], &caps, &none, false),
            Some(vec![Direction::South, Direction::South])
        );
        assert_eq!(
            solve_ice_walk(&node, (1, 4), &[(1, 1)], &caps, &none, false),
            None
        );
    }
}

//! Factual English Crystal 1.1 puzzle definitions verified against the ROM
//! event headers and `docs/roads.md` (#165).
//!
//! Only factual map IDs, coordinates, and ordered sequences are stored here;
//! no upstream code or text is copied.

use crate::{
    puzzle::{BoulderGoal, BoulderPuzzle, BoulderState},
    world::MapKey,
};

// Crystal 1.1 map keys (`tables::CRYSTAL_MAPS`).
pub const ICE_PATH_1F: MapKey = MapKey::new(3, 61);
pub const ICE_PATH_B1F: MapKey = MapKey::new(3, 62);
pub const ICE_PATH_B2F_MAHOGANY_SIDE: MapKey = MapKey::new(3, 63);
pub const CIANWOOD_GYM: MapKey = MapKey::new(22, 5);
pub const BLACKTHORN_GYM_2F: MapKey = MapKey::new(5, 2);
pub const UNDERGROUND_SWITCH_ROOMS: MapKey = MapKey::new(3, 54);

// Ice Path 1F factual coordinates (ROM-verified warps and item balls).
pub const ICE_PATH_1F_ENTRANCE: (u8, u8) = (4, 19);
pub const ICE_PATH_1F_WATERFALL_ITEM: (u8, u8) = (31, 7);
pub const ICE_PATH_1F_STAIRS_TO_B1F: (u8, u8) = (37, 5);

// Ice Path B1F factual coordinates (ROM-verified ladder, holes, and boulders).
pub const ICE_PATH_B1F_LADDER_FROM_1F: (u8, u8) = (3, 15);
pub const ICE_PATH_B1F_STAIRS_TO_B2F: (u8, u8) = (17, 3);
pub const ICE_PATH_B1F_HOLES: &[(u8, u8)] = &[(11, 2), (4, 7), (5, 12), (12, 13)];
pub const ICE_PATH_B1F_BOULDERS: &[(u8, u8)] = &[(11, 7), (7, 8), (8, 9), (17, 7)];
/// Boulders 2 and 3 in the central room interact before reaching hole 2 and hole 3.
pub const ICE_PATH_B1F_CENTRAL_BOULDERS: &[(u8, u8)] = &[(7, 8), (8, 9)];
/// Hole 3 jump shortcut noted in `docs/roads.md`.
pub const ICE_PATH_B1F_HOLE_3: (u8, u8) = (5, 12);

// Cianwood Gym factual coordinates (ROM-verified entrance, Chuck, and boulders).
pub const CIANWOOD_GYM_ENTRANCE: (u8, u8) = (4, 17);
pub const CIANWOOD_GYM_CHUCK_TILE: (u8, u8) = (4, 2);
pub const CIANWOOD_GYM_ROW_BOULDERS: &[(u8, u8)] = &[(3, 7), (4, 7), (5, 7)];
/// Static boulder beside Chuck (`obj 6`, movement `STRENGTH_BOULDER`).
pub const CIANWOOD_GYM_TOP_BOULDER: (u8, u8) = (5, 1);

// Blackthorn Gym 2F factual coordinates (ROM-verified stairs, holes, boulders).
// Crystal spawns 6 Strength boulders on 2F; flags 1798-1800 hide the three
// droppable ones once they fall into their matching holes.
pub const BLACKTHORN_GYM_2F_STAIRS_WEST: (u8, u8) = (1, 7);
pub const BLACKTHORN_GYM_2F_STAIRS_EAST: (u8, u8) = (7, 9);
pub const BLACKTHORN_GYM_2F_HOLES: &[(u8, u8)] = &[(2, 5), (8, 7), (8, 3)];
pub const BLACKTHORN_GYM_2F_WEST_BOULDERS: &[(u8, u8)] = &[(2, 3), (3, 3)];
pub const BLACKTHORN_GYM_2F_TOP_BOULDERS: &[(u8, u8)] = &[(8, 2), (6, 1)];
pub const BLACKTHORN_GYM_2F_SOUTH_BOULDERS: &[(u8, u8)] = &[(6, 16), (8, 14)];
pub const BLACKTHORN_GYM_2F_ALL_BOULDERS: &[(u8, u8)] =
    &[(8, 2), (2, 3), (6, 16), (3, 3), (6, 1), (8, 14)];
/// Holes needed to cross to Clair on 1F (`docs/roads.md`).
pub const BLACKTHORN_GYM_2F_REQUIRED_HOLES: &[(u8, u8)] = &[(2, 5), (8, 7)];

// Goldenrod Underground switch room factual coordinates (ROM-verified bg events).
pub const UNDERGROUND_SWITCH_1: (u8, u8) = (16, 1);
pub const UNDERGROUND_SWITCH_2: (u8, u8) = (10, 1);
pub const UNDERGROUND_SWITCH_3: (u8, u8) = (2, 1);
pub const UNDERGROUND_EMERGENCY_SWITCH: (u8, u8) = (20, 11);
/// From all switches off, press switch 3, then 2, then 1 (`docs/roads.md`).
pub const UNDERGROUND_SWITCH_ORDER: &[u8] = &[3, 2, 1];

/// Construct the Ice Path B1F boulder puzzle and initial state.
pub fn ice_path_b1f_puzzle() -> (BoulderPuzzle, BoulderState) {
    let puzzle = BoulderPuzzle::new(ICE_PATH_B1F_HOLES.iter().copied());
    let state = BoulderState::new(
        ICE_PATH_B1F_LADDER_FROM_1F,
        ICE_PATH_B1F_BOULDERS.to_vec(),
        Vec::new(),
    );
    (puzzle, state)
}

/// Construct the Cianwood Gym boulder puzzle, initial state, and goal tile.
pub fn cianwood_gym_puzzle() -> (BoulderPuzzle, BoulderState, BoulderGoal) {
    let puzzle = BoulderPuzzle::new([]).with_obstacles([
        (4, 1),  // Chuck
        (2, 12), // Gym trainers
        (7, 12),
        (3, 9),
        (5, 5),
        CIANWOOD_GYM_TOP_BOULDER,
    ]);
    let state = BoulderState::new(
        CIANWOOD_GYM_ENTRANCE,
        CIANWOOD_GYM_ROW_BOULDERS.to_vec(),
        Vec::new(),
    );
    let goal = BoulderGoal::ReachTile {
        tiles: vec![CIANWOOD_GYM_CHUCK_TILE],
        allow_pits: false,
    };
    (puzzle, state, goal)
}

/// Construct a Blackthorn Gym 2F puzzle section for `boulders` into `target_hole`.
pub fn blackthorn_gym_2f_boulder_puzzle(
    start_player: (u8, u8),
    boulders: &[(u8, u8)],
    target_hole: (u8, u8),
) -> (BoulderPuzzle, BoulderState, BoulderGoal) {
    let puzzle = BoulderPuzzle::new(BLACKTHORN_GYM_2F_HOLES.iter().copied()).with_obstacles([
        (4, 1), // Trainers on 2F
        (4, 11),
    ]);
    let state = BoulderState::new(start_player, boulders.to_vec(), Vec::new());
    let goal = BoulderGoal::FillHoles {
        holes: vec![target_hole],
    };
    (puzzle, state, goal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crystal_puzzle_descriptors_match_verified_coordinates() {
        let (ice_puzzle, ice_state) = ice_path_b1f_puzzle();
        assert_eq!(ice_puzzle.holes.len(), 4);
        assert_eq!(ice_state.boulders.len(), 4);
        assert_eq!(UNDERGROUND_SWITCH_ORDER, &[3, 2, 1]);

        let (cianwood_puzzle, cianwood_state, cianwood_goal) = cianwood_gym_puzzle();
        assert_eq!(cianwood_state.boulders.len(), 3);
        assert!(cianwood_puzzle.static_obstacles.contains(&(4, 1)));
        assert!(!cianwood_goal.is_met(&cianwood_state));

        let (bt_puzzle, bt_state, bt_goal) = blackthorn_gym_2f_boulder_puzzle(
            BLACKTHORN_GYM_2F_STAIRS_WEST,
            BLACKTHORN_GYM_2F_WEST_BOULDERS,
            BLACKTHORN_GYM_2F_REQUIRED_HOLES[0],
        );
        assert_eq!(bt_puzzle.holes.len(), 3);
        assert_eq!(bt_state.boulders, vec![(2, 3), (3, 3)]);
        assert!(!bt_goal.is_met(&bt_state));
        assert_eq!(BLACKTHORN_GYM_2F_ALL_BOULDERS.len(), 6);
    }
}

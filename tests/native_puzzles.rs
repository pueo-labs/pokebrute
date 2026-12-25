//! Real-ROM verification of Crystal 1.1 ice-sliding and Strength boulder
//! puzzles using `WorldGraph` and `puzzle` (#165).
//!
//! Run locally with:
//! `cargo test --locked --test native_puzzles -- --ignored --nocapture`

use std::{collections::BTreeSet, path::PathBuf};

use pokebrute::{
    game::crystal_puzzles::{
        BLACKTHORN_GYM_2F, BLACKTHORN_GYM_2F_REQUIRED_HOLES, BLACKTHORN_GYM_2F_SOUTH_BOULDERS,
        BLACKTHORN_GYM_2F_STAIRS_EAST, BLACKTHORN_GYM_2F_STAIRS_WEST,
        BLACKTHORN_GYM_2F_WEST_BOULDERS, CIANWOOD_GYM, ICE_PATH_1F, ICE_PATH_1F_ENTRANCE,
        ICE_PATH_1F_STAIRS_TO_B1F, ICE_PATH_1F_WATERFALL_ITEM, ICE_PATH_B1F,
        ICE_PATH_B1F_CENTRAL_BOULDERS, ICE_PATH_B1F_HOLE_3, ICE_PATH_B1F_HOLES,
        blackthorn_gym_2f_boulder_puzzle, cianwood_gym_puzzle, ice_path_b1f_puzzle,
    },
    puzzle::{
        BoulderGoal, BoulderPuzzle, BoulderState, apply_boulder_input, count_slide_tiles,
        solve_boulders, solve_ice_walk,
    },
    world::{Capabilities, WorldGraph},
};

fn crystal_rom() -> Vec<u8> {
    let path = std::env::var_os("POKEBRUTE_CRYSTAL_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".local/fixtures/crystal/crystal.gbc"));
    std::fs::read(&path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

#[test]
#[ignore = "Requires the private Crystal 1.1 ROM under .local/fixtures/crystal"]
fn crystal_puzzles_solve_directly_from_rom_collisions() {
    let rom = crystal_rom();
    let graph = WorldGraph::from_crystal_rom(&rom).expect("valid Crystal 1.1 ROM");
    let caps = Capabilities::all();
    let none = BTreeSet::new();

    // 1. Ice Path 1F: entrance -> Waterfall item adjacent tile and -> B1F stairs.
    let ice_1f = graph.map(ICE_PATH_1F).expect("ICE_PATH_1F");
    let wf_goals = [
        (
            ICE_PATH_1F_WATERFALL_ITEM.0,
            ICE_PATH_1F_WATERFALL_ITEM.1 + 1,
        ),
        (
            ICE_PATH_1F_WATERFALL_ITEM.0,
            ICE_PATH_1F_WATERFALL_ITEM.1 - 1,
        ),
        (
            ICE_PATH_1F_WATERFALL_ITEM.0 + 1,
            ICE_PATH_1F_WATERFALL_ITEM.1,
        ),
        (
            ICE_PATH_1F_WATERFALL_ITEM.0 - 1,
            ICE_PATH_1F_WATERFALL_ITEM.1,
        ),
    ];
    let wf_inputs = solve_ice_walk(ice_1f, ICE_PATH_1F_ENTRANCE, &wf_goals, &caps, &none, false)
        .expect("Ice Path 1F Waterfall route");
    let wf_tiles = count_slide_tiles(
        ice_1f,
        ICE_PATH_1F_ENTRANCE,
        &wf_inputs,
        &caps,
        &none,
        false,
    )
    .unwrap();
    let b1f_inputs = solve_ice_walk(
        ice_1f,
        ICE_PATH_1F_ENTRANCE,
        &[ICE_PATH_1F_STAIRS_TO_B1F],
        &caps,
        &none,
        false,
    )
    .expect("Ice Path 1F -> B1F stairs route");
    let b1f_tiles = count_slide_tiles(
        ice_1f,
        ICE_PATH_1F_ENTRANCE,
        &b1f_inputs,
        &caps,
        &none,
        false,
    )
    .unwrap();

    // 2. Ice Path B1F: central room boulders 2 and 3 -> drop boulder 2 into hole 2 (4, 7),
    //    replay the steps, then confirm the player reaches hole 3 (5, 12).
    let ice_b1f = graph.map(ICE_PATH_B1F).expect("ICE_PATH_B1F");
    let (full_ice_puzzle, full_ice_state) = ice_path_b1f_puzzle();
    assert_eq!(full_ice_puzzle.holes.len(), ICE_PATH_B1F_HOLES.len());
    let b2_puzzle = BoulderPuzzle::new(ICE_PATH_B1F_HOLES.iter().copied());
    let b2_state = BoulderState::new(
        full_ice_state.player,
        ICE_PATH_B1F_CENTRAL_BOULDERS.to_vec(),
        Vec::new(),
    );
    let b2_goal = BoulderGoal::FillHoles {
        holes: vec![ICE_PATH_B1F_HOLES[1]],
    };
    let b2_plan = solve_boulders(ice_b1f, &b2_puzzle, &b2_state, &b2_goal, &caps)
        .expect("Ice Path B1F central boulders -> hole 2");
    let mut after_b2 = b2_state.clone();
    for step in &b2_plan {
        let (next, _) = apply_boulder_input(
            ice_b1f,
            &b2_puzzle,
            &after_b2,
            step.direction(),
            &caps,
            false,
        )
        .expect("planned Ice Path B1F step stays legal");
        after_b2 = next;
    }
    assert!(b2_goal.is_met(&after_b2));
    let b2_pushes = b2_plan.iter().filter(|step| step.is_push()).count();
    let blocked_after: BTreeSet<(u8, u8)> = after_b2.boulders.iter().copied().collect();
    let hole3_walk = solve_ice_walk(
        ice_b1f,
        after_b2.player,
        &[ICE_PATH_B1F_HOLE_3],
        &caps,
        &blocked_after,
        true,
    )
    .expect("Ice Path B1F player reaches hole 3 after dropping boulder 2");

    // 3. Cianwood Gym: row of 3 boulders -> Chuck's front tile (4, 2).
    let cianwood = graph.map(CIANWOOD_GYM).expect("CIANWOOD_GYM");
    let (cw_puzzle, cw_state, cw_goal) = cianwood_gym_puzzle();
    let cw_plan = solve_boulders(cianwood, &cw_puzzle, &cw_state, &cw_goal, &caps)
        .expect("Cianwood Gym solution");
    let cw_pushes = cw_plan.iter().filter(|step| step.is_push()).count();
    assert_eq!(cw_pushes, 3, "Cianwood Gym takes 3 pushes");

    // 4. Blackthorn Gym 2F: west and south boulder pairs dropped into holes (2, 5) and (8, 7).
    let bt_2f = graph.map(BLACKTHORN_GYM_2F).expect("BLACKTHORN_GYM_2F");
    let (bt1_puzzle, bt1_state, bt1_goal) = blackthorn_gym_2f_boulder_puzzle(
        BLACKTHORN_GYM_2F_STAIRS_WEST,
        BLACKTHORN_GYM_2F_WEST_BOULDERS,
        BLACKTHORN_GYM_2F_REQUIRED_HOLES[0],
    );
    let bt1_plan = solve_boulders(bt_2f, &bt1_puzzle, &bt1_state, &bt1_goal, &caps)
        .expect("Blackthorn Gym 2F boulder 1 solution");
    let bt1_pushes = bt1_plan.iter().filter(|step| step.is_push()).count();
    assert_eq!(
        bt1_pushes, 4,
        "Blackthorn Gym 2F hole (2, 5) takes 4 pushes"
    );

    let (bt3_puzzle, bt3_state, bt3_goal) = blackthorn_gym_2f_boulder_puzzle(
        BLACKTHORN_GYM_2F_STAIRS_EAST,
        BLACKTHORN_GYM_2F_SOUTH_BOULDERS,
        BLACKTHORN_GYM_2F_REQUIRED_HOLES[1],
    );
    let bt3_plan = solve_boulders(bt_2f, &bt3_puzzle, &bt3_state, &bt3_goal, &caps)
        .expect("Blackthorn Gym 2F boulder 3 solution");
    let bt3_pushes = bt3_plan.iter().filter(|step| step.is_push()).count();
    assert_eq!(
        bt3_pushes, 14,
        "Blackthorn Gym 2F hole (8, 7) takes 14 pushes"
    );

    println!(
        "IcePath1F: waterfall={} inputs ({} tiles), b1f_stairs={} inputs ({} tiles)",
        wf_inputs.len(),
        wf_tiles,
        b1f_inputs.len(),
        b1f_tiles
    );
    println!(
        "IcePathB1F: boulder2_pushes={b2_pushes} (total_inputs={}), hole3_inputs={}",
        b2_plan.len(),
        hole3_walk.len()
    );
    println!(
        "CianwoodGym: pushes={cw_pushes} (total_inputs={})",
        cw_plan.len()
    );
    println!(
        "BlackthornGym2F: boulder1_pushes={bt1_pushes} (inputs={}), boulder3_pushes={bt3_pushes} (inputs={})",
        bt1_plan.len(),
        bt3_plan.len()
    );
}

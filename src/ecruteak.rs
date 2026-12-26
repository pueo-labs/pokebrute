//! Live Crystal 1.1 Episode 3: Route 36 Sudowoodo (`C3`) -> Burned Tower
//! legendary beasts (`C4`) -> Ecruteak Dance Theater HM03 Surf (`C5`) ->
//! Ecruteak Gym invisible floor & Morty Fog Badge (`C6`).
//!
//! Wires `WorldGraph::follow_route` (#161), `care::run_fixed_encounter` and
//! `crystal_care::sudowoodo_encounter` (#164), `goldenrod::clear_with_prompts`
//! and `decide_crystal_prompt` (#162), `StoryFacts` / `CRYSTAL_CAMPAIGN`
//! (#160, #166), and `BattlePlan` (#149, #163). Writes nothing to memory.

use crate::{
    Result,
    campaign::{MilestoneStatus, evaluate_campaign},
    care::{EncounterGoal, EncounterReport, run_fixed_encounter},
    errand::{SCENE_BUDGET, describe, leg, press},
    game::{
        Game, crystal_campaign::CRYSTAL_CAMPAIGN, crystal_care::sudowoodo_encounter,
        crystal_facts::JOHTO_BADGE_FOG,
    },
    goldenrod::clear_with_prompts,
    observation::{BattleKind, Observation, Scene},
    protocol::Segment,
    rod::{at, heal, hurt, key, lead_level, training_pair},
    routine::{A, BattlePlan, Driver, LEFT, RIGHT, Returns, UP, fight_with_plan},
    search::SearchDriver,
    walk::{self, Goal, MapKey},
    world::{Capabilities, MapKey as WorldMapKey, TileKind, WorldGraph},
};
use serde::{Deserialize, Serialize};

const BATTLE_BUDGET: u64 = 80_000;
const PROMPT_BUDGET: u64 = 60_000;
const TRAIN_LEG_BUDGET: u64 = 40_000;
const IDLE_TRAINING: u64 = 200_000;
const MAX_TRAIN_BATTLES: u32 = 80;

/// Settings controlling Episode 3 progression from Route 36 through Morty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcruteakSettings {
    /// Target lead level before challenging Morty (`docs/roads.md`: Lv 30).
    pub target_level: u8,
    /// Heal at Ecruteak Pokecenter when lead HP drops below this share.
    pub heal_below_percent: u8,
    /// Maximum Morty gym attempts before giving up.
    pub max_gym_tries: u8,
    /// Maximum Sudowoodo fixed-encounter attempts from the kept checkpoint.
    pub sudowoodo_max_attempts: u32,
    /// Battle plan used for Sudowoodo, Burned Tower, Kimono Girls, and Morty.
    pub battle_plan: BattlePlan,
}

impl Default for EcruteakSettings {
    fn default() -> Self {
        Self {
            target_level: 30,
            heal_below_percent: 50,
            max_gym_tries: 5,
            sudowoodo_max_attempts: 3,
            battle_plan: BattlePlan {
                use_cures: true,
                use_heals: true,
                learn_better_moves: true,
                ..BattlePlan::SMOKESCREEN
            },
        }
    }
}

/// Summary of a live Episode 3 run (`C3..C6`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode3Report {
    pub final_map: Option<String>,
    pub lead_level: Option<u8>,
    pub cleared_sudowoodo: bool,
    pub released_beasts: bool,
    pub got_hm03_surf: bool,
    pub fog_badge: bool,
    pub c3_status: MilestoneStatus,
    pub c4_status: MilestoneStatus,
    pub c5_status: MilestoneStatus,
    pub c6_status: MilestoneStatus,
    pub sudowoodo_report: Option<EncounterReport>,
    pub sudowoodo_prompt_rules: Vec<String>,
    pub surf_prompt_rules: Vec<String>,
    pub kimono_girls_talked: u8,
    pub train_battles: u32,
    pub morty_attempts: u8,
    pub morty_checkpoint_id: String,
    pub pit_tiles_avoided: usize,
}

struct Maps {
    route_36: WorldMapKey,
    route_37: WorldMapKey,
    ecruteak: WorldMapKey,
    center: WorldMapKey,
    burned_1f: WorldMapKey,
    burned_b1f: WorldMapKey,
    dance_theater: WorldMapKey,
    gym: WorldMapKey,
}

impl Maps {
    fn new() -> Result<Self> {
        let mk = |name: &str| {
            key(name)
                .and_then(|k| WorldMapKey::from_walk_key(k).ok_or_else(|| "ungrouped map".into()))
        };
        Ok(Self {
            route_36: mk("ROUTE_36")?,
            route_37: mk("ROUTE_37")?,
            ecruteak: mk("ECRUTEAK_CITY")?,
            center: mk("ECRUTEAK_POKECENTER_1F")?,
            burned_1f: mk("BURNED_TOWER_1F")?,
            burned_b1f: mk("BURNED_TOWER_B1F")?,
            dance_theater: mk("DANCE_THEATER")?,
            gym: mk("ECRUTEAK_GYM")?,
        })
    }
}

/// Whether `StoryFacts` records `cleared_sudowoodo`, when read.
pub fn has_cleared_sudowoodo(observation: &Observation) -> Option<bool> {
    observation
        .story_facts
        .as_ref()
        .and_then(|facts| facts.flag("cleared_sudowoodo"))
}

/// Whether `StoryFacts` records `released_beasts`, when read.
pub fn has_released_beasts(observation: &Observation) -> Option<bool> {
    observation
        .story_facts
        .as_ref()
        .and_then(|facts| facts.flag("released_beasts"))
}

/// Whether `StoryFacts` records `got_hm03_surf`, when read.
pub fn has_hm03_surf(observation: &Observation) -> Option<bool> {
    observation
        .story_facts
        .as_ref()
        .and_then(|facts| facts.flag("got_hm03_surf"))
}

/// Whether the player holds Johto badge bit 3 (Fog Badge), when read.
pub fn has_fog_badge(observation: &Observation) -> Option<bool> {
    observation
        .story_facts
        .as_ref()
        .and_then(|facts| facts.johto_badges)
        .or_else(|| observation.player.as_ref().map(|p| p.badges))
        .map(|badges| badges & JOHTO_BADGE_FOG != 0)
}

/// Evaluate `C3..C6` against `CRYSTAL_CAMPAIGN`.
pub fn evaluate_episode3(
    observation: &Observation,
) -> Option<(
    MilestoneStatus,
    MilestoneStatus,
    MilestoneStatus,
    MilestoneStatus,
)> {
    let facts = observation.story_facts.as_ref()?;
    let eval = evaluate_campaign(CRYSTAL_CAMPAIGN, facts);
    Some((
        eval.statuses["C3"],
        eval.statuses["C4"],
        eval.statuses["C5"],
        eval.statuses["C6"],
    ))
}

/// Read every active invisible-floor pit warp `(x, y)` inside `ECRUTEAK_GYM`
/// directly from the validated Crystal 1.1 `WorldGraph` (warps returning to
/// warp 3 `(4, 14)` whose ROM collision is actually `TileKind::Pit` (`0x60`)).
/// Filtering by `TileKind::Pit` skips Crystal's solid-floor leftover `warp 8`
/// at `(6, 7)` (`coll = 0x00`), which lies on the real safe path to Morty.
pub fn ecruteak_gym_pit_tiles(graph: &WorldGraph) -> Result<Vec<(u8, u8)>> {
    let gym = key("ECRUTEAK_GYM")
        .and_then(|k| WorldMapKey::from_walk_key(k).ok_or_else(|| "ungrouped map".into()))?;
    let node = graph
        .map(gym)
        .ok_or("ECRUTEAK_GYM missing from WorldGraph")?;
    Ok(node
        .warps
        .iter()
        .filter(|warp| {
            warp.dest_map == gym
                && warp.dest_warp_id == 3
                && warp.warp_id != 3
                && (node.collisions.is_empty()
                    || node.tile_at(warp.x, warp.y) == Some(TileKind::Pit))
        })
        .map(|warp| (warp.x, warp.y))
        .collect())
}

fn worn_below(observation: &Observation, percent: u8) -> bool {
    crate::rod::lead(observation)
        .is_none_or(|lead| u32::from(lead.hp) * 100 < u32::from(lead.max_hp) * u32::from(percent))
}

fn shows_shiny_wild(observation: &Observation) -> bool {
    observation
        .battle
        .as_ref()
        .is_some_and(|b| b.kind == BattleKind::Wild && b.opponent.shiny == Some(true))
}

fn talk_adjacent_with_prompts(
    driver: &mut impl Driver,
    map: MapKey,
    candidates: &[((u8, u8), u8)],
    avoid: &[(u8, u8)],
    milestone: &str,
    battle_plan: BattlePlan,
) -> Result<(Observation, Vec<String>)> {
    let mut last_err = None;
    for &(tile, toward) in candidates {
        let standing = match leg(driver, map, Goal::Tile(tile.0, tile.1), avoid) {
            Ok(obs) => obs,
            Err(err) => {
                last_err = Some(err);
                continue;
            }
        };
        if walk::map_key(&standing) != Some(map) {
            return clear_with_prompts(driver, milestone, battle_plan, PROMPT_BUDGET);
        }
        if at(&standing) != Some((i32::from(tile.0), i32::from(tile.1))) {
            continue;
        }
        walk::tap(driver, toward)?;
        driver.run(&press(A))?;
        return clear_with_prompts(driver, milestone, battle_plan, PROMPT_BUDGET);
    }
    Err(last_err.unwrap_or_else(|| format!("Could not reach NPC on {map:?}").into()))
}

/// Clear Route 36 Sudowoodo (`C3`) using `care::run_fixed_encounter` so a
/// `before-sudowoodo` checkpoint is always kept before watering it via
/// `decide_crystal_prompt` (`c3_sudowoodo_water`).
pub fn clear_sudowoodo<D: SearchDriver>(
    driver: &mut D,
    graph: &WorldGraph,
    settings: &EcruteakSettings,
) -> Result<(Observation, Option<EncounterReport>, Vec<String>)> {
    let maps = Maps::new()?;
    let obs = graph.follow_route(driver, maps.route_36, &Capabilities::none(), &[], 24)?;
    if has_cleared_sudowoodo(&obs) == Some(true) {
        return Ok((obs, None, Vec::new()));
    }
    let gate_avoid = [(18u8, 8u8), (18u8, 9u8), (47u8, 13u8), (48u8, 13u8)];
    // Stand directly south of Sudowoodo (35, 9) before keeping the checkpoint.
    let approach = leg(
        driver,
        maps.route_36.to_walk_key(),
        Goal::Tile(35, 10),
        &gate_avoid,
    )?;
    if has_cleared_sudowoodo(&approach) == Some(true) {
        return Ok((approach, None, Vec::new()));
    }
    let spec = sudowoodo_encounter(EncounterGoal::Defeat, settings.sudowoodo_max_attempts);
    let mut rules_seen = Vec::new();
    let mut last_obs = approach;
    let report = run_fixed_encounter(
        driver,
        &spec,
        |drv, _| {
            let standing = leg(
                drv,
                maps.route_36.to_walk_key(),
                Goal::Tile(35, 10),
                &gate_avoid,
            )?;
            if walk::map_key(&standing) != Some(maps.route_36.to_walk_key()) {
                return Err(
                    format!("Left Route 36 before Sudowoodo: {}", describe(&standing)).into(),
                );
            }
            walk::tap(drv, UP)?;
            drv.run(&press(A))?;
            let (after, rules) =
                clear_with_prompts(drv, "C3", settings.battle_plan, PROMPT_BUDGET)?;
            for rule in rules {
                if !rules_seen.contains(&rule) {
                    rules_seen.push(rule);
                }
            }
            last_obs = after.clone();
            Ok(after)
        },
        has_cleared_sudowoodo,
    )?;
    if has_cleared_sudowoodo(&last_obs) != Some(true) {
        last_obs = driver.run(&[Segment {
            keys: 0,
            frames: 16,
        }])?;
    }
    Ok((last_obs, Some(report), rules_seen))
}

/// Capabilities blocking the five one-way drop-in ceiling landings (and
/// boulder-blocked side hole) on `BURNED_TOWER_B1F` so `WorldGraph` always
/// exits via the staircase ladder at `(7, 15)` (`warp 6`, `0x72`).
fn episode3_capabilities(graph: &WorldGraph) -> Result<Capabilities> {
    let mut caps = Capabilities::none();
    let b1f = key("BURNED_TOWER_B1F")
        .and_then(|k| WorldMapKey::from_walk_key(k).ok_or_else(|| "ungrouped map".into()))?;
    if let Some(node) = graph.map(b1f) {
        for warp in &node.warps {
            if warp.warp_id != 6 {
                caps.blocked_warps.insert((b1f, (warp.x, warp.y)));
            }
        }
    }
    Ok(caps)
}

/// Reach Ecruteak City, defeat the Burned Tower 1F rival, drop into B1F, and
/// trigger the legendary beasts cutscene at `(10, 6)` (`C4`).
pub fn release_beasts(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    settings: &EcruteakSettings,
) -> Result<Observation> {
    let maps = Maps::new()?;
    let caps = episode3_capabilities(graph)?;
    let obs = graph.follow_route(driver, maps.center, &caps, &[], 24)?;
    if has_released_beasts(&obs) == Some(true) {
        return Ok(obs);
    }
    heal(driver, maps.center.to_walk_key())?;

    let mut last = graph.follow_route(driver, maps.burned_1f, &caps, &[], 24)?;
    for _ in 0..4 {
        if has_released_beasts(&last) == Some(true) {
            return Ok(last);
        }
        if hurt(&last) {
            graph.follow_route(driver, maps.center, &caps, &[], 24)?;
            heal(driver, maps.center.to_walk_key())?;
        }
        last = graph.follow_route(driver, maps.burned_1f, &caps, &[], 24)?;
        if walk::map_key(&last) == Some(maps.burned_1f.to_walk_key()) {
            // Avoid every hole warp except (10, 9), which drops straight beside
            // the rival trigger (11, 9) and onto B1F (10, 9) north of the beasts.
            let mut hole_avoid = Vec::new();
            if let Some(node) = graph.map(maps.burned_1f) {
                for warp in &node.warps {
                    if (warp.x, warp.y) != (10, 9) {
                        hole_avoid.push((warp.x, warp.y));
                    }
                }
            }
            let at_rival = leg(
                driver,
                maps.burned_1f.to_walk_key(),
                Goal::Tile(11, 9),
                &hole_avoid,
            )?;
            last = if at_rival.scene == Scene::Overworld {
                at_rival
            } else {
                clear_with_prompts(driver, "C4", settings.battle_plan, PROMPT_BUDGET)?.0
            };
            if walk::map_key(&last) == Some(maps.burned_1f.to_walk_key()) {
                last = leg(
                    driver,
                    maps.burned_1f.to_walk_key(),
                    Goal::Tile(10, 9),
                    &hole_avoid,
                )?;
                if last.scene != Scene::Overworld {
                    last = clear_with_prompts(driver, "C4", settings.battle_plan, PROMPT_BUDGET)?.0;
                }
            }
        }
        if walk::map_key(&last) == Some(maps.burned_b1f.to_walk_key()) {
            // Avoid only the exit ladders; the other B1F warp entries are
            // drop-in landing spots from 1F holes (plain floor tiles).
            let b1f_avoid = [(7u8, 15u8), (17u8, 7u8)];
            let step = leg(
                driver,
                maps.burned_b1f.to_walk_key(),
                Goal::Tile(10, 6),
                &b1f_avoid,
            )?;
            last = if step.scene == Scene::Overworld {
                step
            } else {
                clear_with_prompts(driver, "C4", settings.battle_plan, PROMPT_BUDGET)?.0
            };
            if last.scene != Scene::Overworld {
                clear_with_prompts(driver, "C4", settings.battle_plan, PROMPT_BUDGET)?;
            }
            last = driver.run(&[Segment {
                keys: 0,
                frames: 16,
            }])?;
            if has_released_beasts(&last) == Some(true) {
                // Eusine stands on the single-tile chokepoint at (10, 12); talk
                // to him from (10, 11) so he leaves and opens ladder (7, 15).
                let eusine = leg(
                    driver,
                    maps.burned_b1f.to_walk_key(),
                    Goal::Tile(10, 11),
                    &b1f_avoid,
                )?;
                if walk::map_key(&eusine) == Some(maps.burned_b1f.to_walk_key())
                    && at(&eusine) == Some((10, 11))
                {
                    let _ = talk_adjacent_with_prompts(
                        driver,
                        maps.burned_b1f.to_walk_key(),
                        &[((10, 11), crate::routine::DOWN)],
                        &b1f_avoid,
                        "C4",
                        settings.battle_plan,
                    );
                }
                return graph.follow_route(driver, maps.ecruteak, &caps, &[], 24);
            }
        }
    }
    Err(format!(
        "Did not release legendary beasts in Burned Tower: {}",
        describe(&last)
    )
    .into())
}

/// Defeat all five Kimono Girls in `DANCE_THEATER` and talk to the gentleman
/// at `(7, 10)` via `decide_crystal_prompt` (`c5_dance_theater_surf`) to earn
/// HM03 Surf (`C5`).
pub fn fetch_hm03_surf(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    settings: &EcruteakSettings,
) -> Result<(Observation, Vec<String>, u8)> {
    let maps = Maps::new()?;
    let caps = episode3_capabilities(graph)?;
    let mut rules_seen = Vec::new();
    let mut talked = 0u8;
    let obs = graph.follow_route(driver, maps.center, &caps, &[], 24)?;
    if has_hm03_surf(&obs) == Some(true) {
        return Ok((obs, rules_seen, talked));
    }
    heal(driver, maps.center.to_walk_key())?;

    let exit_avoid = [(5u8, 13u8), (6u8, 13u8)];
    // Kimono Girls positions in DANCE_THEATER (ROM verified):
    // obj 1 (0, 2), obj 2 (2, 1), obj 3 (6, 2), obj 4 (9, 1), obj 5 (11, 2).
    let girls: [&[((u8, u8), u8)]; 5] = [
        &[((1, 2), LEFT), ((0, 3), UP)],
        &[((2, 2), UP), ((3, 1), LEFT), ((1, 1), RIGHT)],
        &[((6, 3), UP), ((5, 2), RIGHT), ((7, 2), LEFT)],
        &[((9, 2), UP), ((8, 1), RIGHT), ((10, 1), LEFT)],
        &[((10, 2), RIGHT), ((11, 3), UP)],
    ];

    let mut last =
        graph.follow_route(driver, maps.dance_theater, &Capabilities::none(), &[], 24)?;
    for candidates in girls {
        if has_hm03_surf(&last) == Some(true) {
            return Ok((last, rules_seen, talked));
        }
        if worn_below(&last, settings.heal_below_percent) {
            graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 24)?;
            heal(driver, maps.center.to_walk_key())?;
            last =
                graph.follow_route(driver, maps.dance_theater, &Capabilities::none(), &[], 24)?;
        }
        if walk::map_key(&last) != Some(maps.dance_theater.to_walk_key()) {
            graph.follow_route(driver, maps.dance_theater, &Capabilities::none(), &[], 24)?;
        }
        let (after, rules) = talk_adjacent_with_prompts(
            driver,
            maps.dance_theater.to_walk_key(),
            candidates,
            &exit_avoid,
            "C5",
            settings.battle_plan,
        )?;
        talked = talked.saturating_add(1);
        for rule in rules {
            if !rules_seen.contains(&rule) {
                rules_seen.push(rule);
            }
        }
        last = after;
    }

    // Talk to the gentleman at (7, 10) for HM03 Surf (`c5_dance_theater_surf`).
    if hurt(&last) {
        graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 24)?;
        heal(driver, maps.center.to_walk_key())?;
    }
    last = graph.follow_route(driver, maps.dance_theater, &Capabilities::none(), &[], 24)?;
    if walk::map_key(&last) == Some(maps.dance_theater.to_walk_key()) {
        let (after, rules) = talk_adjacent_with_prompts(
            driver,
            maps.dance_theater.to_walk_key(),
            &[((7, 11), UP), ((6, 10), RIGHT), ((8, 10), LEFT)],
            &exit_avoid,
            "C5",
            settings.battle_plan,
        )?;
        for rule in rules {
            if !rules_seen.contains(&rule) {
                rules_seen.push(rule);
            }
        }
        last = after;
    }
    Ok((last, rules_seen, talked))
}

fn train_on_route_37(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    maps: &Maps,
    settings: &EcruteakSettings,
) -> Result<(Observation, u32)> {
    let mut battles = 0u32;
    let mut last_level_frame = driver.frames();
    let mut obs = graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 24)?;
    let mut best_level = lead_level(&obs).unwrap_or(0);

    while best_level < settings.target_level
        && battles < MAX_TRAIN_BATTLES
        && driver.frames().saturating_sub(last_level_frame) < IDLE_TRAINING
    {
        if hurt(&obs) {
            graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 24)?;
            heal(driver, maps.center.to_walk_key())?;
        }
        obs = graph.follow_route(driver, maps.route_37, &Capabilities::none(), &[], 24)?;
        if walk::map_key(&obs) != Some(maps.route_37.to_walk_key()) {
            continue;
        }
        let Some((tile_a, tile_b)) = training_pair(&obs) else {
            return Err("No walkable grass found on Route 37".into());
        };
        let mut on_a = true;
        while lead_level(&obs).unwrap_or(0) < settings.target_level
            && !worn_below(&obs, settings.heal_below_percent)
            && battles < MAX_TRAIN_BATTLES
            && driver.frames().saturating_sub(last_level_frame) < IDLE_TRAINING
        {
            let target = if on_a { tile_a } else { tile_b };
            on_a = !on_a;
            obs = walk::walk(
                driver,
                maps.route_37.to_walk_key(),
                Goal::Tile(target.0, target.1),
                &[],
                TRAIN_LEG_BUDGET,
            )?;
            if obs.scene == Scene::Battle {
                battles += 1;
                if shows_shiny_wild(&obs) {
                    return Err("A shiny wild Pokemon appeared while training on Route 37".into());
                }
                let (after, _) =
                    fight_with_plan(driver, BATTLE_BUDGET, Returns::NEVER, settings.battle_plan)?;
                obs = after;
                let now_lv = lead_level(&obs).unwrap_or(0);
                if now_lv > best_level {
                    best_level = now_lv;
                    last_level_frame = driver.frames();
                }
            } else if obs.scene != Scene::Overworld {
                obs = clear_with_prompts(driver, "C6", settings.battle_plan, SCENE_BUDGET)?.0;
                let now_lv = lead_level(&obs).unwrap_or(0);
                if now_lv > best_level {
                    best_level = now_lv;
                    last_level_frame = driver.frames();
                }
            }
            if walk::map_key(&obs) != Some(maps.route_37.to_walk_key()) {
                break;
            }
        }
    }
    graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 24)?;
    let healed = heal(driver, maps.center.to_walk_key())?;
    Ok((healed, battles))
}

/// Reusable Morty-door checkpoint helper for paired arenas (#163): heals at
/// `ECRUTEAK_POKECENTER_1F`, navigates `ECRUTEAK_GYM`'s invisible floor using
/// ROM-derived pit warps from `WorldGraph`, stands at `(5, 2)` facing `UP` at
/// Morty `(5, 1)`, and saves checkpoint `"before-morty"`.
pub fn reach_morty_checkpoint<D: SearchDriver>(
    driver: &mut D,
    graph: &WorldGraph,
    settings: &EcruteakSettings,
) -> Result<(Observation, String, usize)> {
    let maps = Maps::new()?;
    let pit_tiles = ecruteak_gym_pit_tiles(graph)?;
    let mut gym_avoid = pit_tiles.clone();
    gym_avoid.push((4, 17));
    gym_avoid.push((5, 17));

    graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 24)?;
    let mut obs = heal(driver, maps.center.to_walk_key())?;
    if lead_level(&obs).unwrap_or(0) < settings.target_level {
        obs = train_on_route_37(driver, graph, &maps, settings)?.0;
    }
    if hurt(&obs) {
        graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 24)?;
        heal(driver, maps.center.to_walk_key())?;
    }
    obs = graph.follow_route(driver, maps.gym, &Capabilities::none(), &[], 24)?;
    if walk::map_key(&obs) != Some(maps.gym.to_walk_key()) {
        return Err(format!("Could not enter ECRUTEAK_GYM: {}", describe(&obs)).into());
    }
    let standing = leg(driver, maps.gym.to_walk_key(), Goal::Tile(5, 2), &gym_avoid)?;
    if walk::map_key(&standing) != Some(maps.gym.to_walk_key()) || at(&standing) != Some((5, 2)) {
        return Err(format!(
            "Could not reach Morty tile (5, 2) in ECRUTEAK_GYM: {}",
            describe(&standing)
        )
        .into());
    }
    let facing = walk::tap(driver, UP)?;
    let cp = driver.checkpoint("before-morty")?;
    Ok((facing, cp, pit_tiles.len()))
}

/// Complete Ecruteak Gym (`C6`): capture the reusable `"before-morty"`
/// checkpoint, defeat Morty, and verify Johto badge bit 3 (Fog Badge).
pub fn earn_fog_badge<D: SearchDriver>(
    driver: &mut D,
    graph: &WorldGraph,
    settings: &EcruteakSettings,
) -> Result<(Observation, u8, String, usize)> {
    let maps = Maps::new()?;
    let (mut obs, cp, pit_count) = reach_morty_checkpoint(driver, graph, settings)?;
    let mut attempts = 0u8;
    while has_fog_badge(&obs) != Some(true) {
        if attempts >= settings.max_gym_tries {
            return Err(format!(
                "Did not win Fog Badge within {} tries: {}",
                settings.max_gym_tries,
                describe(&obs)
            )
            .into());
        }
        attempts += 1;
        if walk::map_key(&obs) != Some(maps.gym.to_walk_key()) || at(&obs) != Some((5, 2)) {
            let (ready, _, _) = reach_morty_checkpoint(driver, graph, settings)?;
            let _ = ready;
        }
        driver.run(&press(A))?;
        clear_with_prompts(driver, "C6", settings.battle_plan, PROMPT_BUDGET)?;
        obs = driver.run(&[Segment {
            keys: 0,
            frames: 16,
        }])?;
    }
    Ok((obs, attempts, cp, pit_count))
}

/// Run Episode 3 (`C3` Sudowoodo -> `C4` Burned Tower beasts -> `C5` Dance
/// Theater HM03 Surf -> `C6` Morty Fog Badge) starting after Goldenrod `C1`+`C2`.
pub fn run_episode3<D: SearchDriver>(
    driver: &mut D,
    graph: &WorldGraph,
    settings: &EcruteakSettings,
) -> Result<(Observation, Episode3Report)> {
    let first = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    if first.game_id != Game::Crystal.id() {
        return Err("Episode 3 Ecruteak play is English Crystal 1.1 only".into());
    }
    let maps = Maps::new()?;
    let known = [
        maps.route_36,
        maps.route_37,
        maps.ecruteak,
        maps.center,
        maps.burned_1f,
        maps.burned_b1f,
        maps.dance_theater,
        maps.gym,
    ];
    let (obs, _) = clear_with_prompts(driver, "C3", settings.battle_plan, SCENE_BUDGET)?;
    let here = walk::map_key(&obs).and_then(WorldMapKey::from_walk_key);
    if !here.is_some_and(|m| known.contains(&m)) {
        // Goldenrod Flower Shop / Goldenrod City are valid starting points too.
        let goldenrod_ok = obs
            .location
            .as_ref()
            .and_then(|l| l.map.as_deref())
            .is_some_and(|name| {
                matches!(
                    name,
                    "GOLDENROD_FLOWER_SHOP"
                        | "GOLDENROD_CITY"
                        | "GOLDENROD_POKECENTER_1F"
                        | "GOLDENROD_GYM"
                        | "ROUTE_35"
                        | "ROUTE_35_GOLDENROD_GATE"
                        | "ROUTE_35_NATIONAL_PARK_GATE"
                        | "NATIONAL_PARK"
                        | "ROUTE_36_NATIONAL_PARK_GATE"
                )
            });
        if !goldenrod_ok {
            return Err(format!(
                "Episode 3 starts after Goldenrod C1+C2, got: {}",
                describe(&obs)
            )
            .into());
        }
    }

    // C3: Route 36 Sudowoodo.
    let (_after_c3, sudowoodo_report, sudowoodo_prompt_rules) =
        clear_sudowoodo(driver, graph, settings)?;

    // C4: Burned Tower rival + legendary beasts.
    let _after_c4 = release_beasts(driver, graph, settings)?;

    // C5: Dance Theater Kimono Girls + HM03 Surf.
    let (after_c5, surf_prompt_rules, kimono_girls_talked) =
        fetch_hm03_surf(driver, graph, settings)?;

    // C6: Optional training + Ecruteak Gym invisible floor + Morty Fog Badge.
    let train_battles = if lead_level(&after_c5).unwrap_or(0) < settings.target_level {
        train_on_route_37(driver, graph, &maps, settings)?.1
    } else {
        0
    };
    let (final_obs, morty_attempts, morty_checkpoint_id, pit_tiles_avoided) =
        earn_fog_badge(driver, graph, settings)?;
    let obs = final_obs;

    let (c3_status, c4_status, c5_status, c6_status) = evaluate_episode3(&obs).unwrap_or((
        MilestoneStatus::Unknown,
        MilestoneStatus::Unknown,
        MilestoneStatus::Unknown,
        MilestoneStatus::Unknown,
    ));
    let report = Episode3Report {
        final_map: obs.location.as_ref().and_then(|l| l.map.clone()),
        lead_level: lead_level(&obs),
        cleared_sudowoodo: has_cleared_sudowoodo(&obs) == Some(true),
        released_beasts: has_released_beasts(&obs) == Some(true),
        got_hm03_surf: has_hm03_surf(&obs) == Some(true),
        fog_badge: has_fog_badge(&obs) == Some(true),
        c3_status,
        c4_status,
        c5_status,
        c6_status,
        sudowoodo_report,
        sudowoodo_prompt_rules,
        surf_prompt_rules,
        kimono_girls_talked,
        train_battles,
        morty_attempts,
        morty_checkpoint_id,
        pit_tiles_avoided,
    };
    Ok((obs, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::crystal_facts::{CRYSTAL_FLAGS, JOHTO_BADGE_PLAIN},
        story::StoryFacts,
        testkit::{mon, overworld},
        world::{MapNode, WarpEvent},
    };
    use std::collections::BTreeMap;

    #[test]
    fn episode3_helpers_evaluate_c3_through_c6_from_story_facts() {
        let mut obs = overworld(vec![mon(156, [0x22, 0x22], 70)], 1);
        let mut flags = BTreeMap::new();
        for spec in CRYSTAL_FLAGS {
            let set = matches!(
                spec.name,
                "got_squirtbottle" | "cleared_sudowoodo" | "released_beasts" | "got_hm03_surf"
            );
            flags.insert(spec.name.to_owned(), set);
        }
        obs.story_facts = Some(StoryFacts {
            flags,
            johto_badges: Some(JOHTO_BADGE_PLAIN | JOHTO_BADGE_FOG),
            kanto_badges: Some(0),
            pokegear_flags: Some(0),
            indigo_fly_unlocked: Some(false),
            weekday: None,
        });
        assert_eq!(has_cleared_sudowoodo(&obs), Some(true));
        assert_eq!(has_released_beasts(&obs), Some(true));
        assert_eq!(has_hm03_surf(&obs), Some(true));
        assert_eq!(has_fog_badge(&obs), Some(true));
        assert_eq!(
            evaluate_episode3(&obs),
            Some((
                MilestoneStatus::Done,
                MilestoneStatus::Done,
                MilestoneStatus::Done,
                MilestoneStatus::Done,
            ))
        );
    }

    #[test]
    fn ecruteak_gym_pit_tiles_reads_only_pit_warps_returning_to_warp_3() {
        let gym = WorldMapKey::new(4, 7);
        let city = WorldMapKey::new(4, 9);
        let node = MapNode {
            key: gym,
            name: Some("ECRUTEAK_GYM".to_owned()),
            width_blocks: 5,
            height_blocks: 9,
            border_block: 0,
            tileset: 0,
            environment: 0,
            landmark: 0,
            connections: vec![],
            collisions: {
                let mut grid = vec![0x00u8; 10 * 18];
                grid[4 * 10 + 2] = 0x60; // active pit at (2, 4)
                grid[4 * 10 + 3] = 0x60; // active pit at (3, 4)
                grid
            },
            warps: vec![
                WarpEvent {
                    warp_id: 1,
                    x: 4,
                    y: 17,
                    dest_map: city,
                    dest_warp_id: 10,
                    dest_xy: None,
                    dynamic: false,
                },
                WarpEvent {
                    warp_id: 3,
                    x: 4,
                    y: 14,
                    dest_map: gym,
                    dest_warp_id: 4,
                    dest_xy: None,
                    dynamic: false,
                },
                WarpEvent {
                    warp_id: 4,
                    x: 2,
                    y: 4,
                    dest_map: gym,
                    dest_warp_id: 3,
                    dest_xy: None,
                    dynamic: false,
                },
                WarpEvent {
                    warp_id: 5,
                    x: 3,
                    y: 4,
                    dest_map: gym,
                    dest_warp_id: 3,
                    dest_xy: None,
                    dynamic: false,
                },
                WarpEvent {
                    warp_id: 8,
                    x: 6,
                    y: 7,
                    dest_map: gym,
                    dest_warp_id: 3,
                    dest_xy: None,
                    dynamic: false,
                },
            ],
        };
        let graph = WorldGraph::from_nodes(vec![node]).unwrap();
        assert_eq!(
            ecruteak_gym_pit_tiles(&graph).unwrap(),
            vec![(2, 4), (3, 4)]
        );
    }
}

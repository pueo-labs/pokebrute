//! Live Crystal 1.1 Episode 2: Day Care -> Goldenrod City -> Whitney
//! (Plain Badge, `C1`) -> Route 36 Floria & Flower Shop (Squirtbottle, `C2`).
//!
//! Wires `WorldGraph::follow_route` (#161), `care::shop_at_mart` and
//! `care::check_gym_readiness` (#164), `crystal_prompts::decide_crystal_prompt`
//! (#162), `StoryFacts` / `CRYSTAL_CAMPAIGN` (#160, #166), and `BattlePlan`
//! (#149, #163). Writes nothing to memory.

use crate::{
    Result,
    campaign::{MilestoneStatus, evaluate_campaign},
    care::{
        ItemOrder, PocketKind, ReadinessReport, ShoppingTarget, check_gym_readiness, shop_at_mart,
    },
    errand::{SCENE_BUDGET, describe, leg, press},
    game::{
        Game,
        crystal_campaign::CRYSTAL_CAMPAIGN,
        crystal_care::{
            ITEM_POTION, ITEM_SUPER_POTION, PRICE_POTION, PRICE_SUPER_POTION, whitney_readiness,
        },
        crystal_facts::JOHTO_BADGE_PLAIN,
        crystal_prompts::decide_crystal_prompt,
    },
    observation::{BattleKind, Observation, Scene},
    prompt::{PromptAnswer, PromptContext, PromptDecision},
    protocol::Segment,
    rod::{at, heal, hurt, key, lead_level, training_pair},
    routine::{A, B, BattlePlan, DOWN, Driver, LEFT, RIGHT, Returns, START, UP, fight_with_plan},
    walk::{self, Goal, MapKey},
    world::{Capabilities, MapKey as WorldMapKey, WorldGraph},
};
use serde::{Deserialize, Serialize};

/// Frames allowed for a Goldenrod training session with no level gained.
const IDLE_TRAINING: u64 = 200_000;
/// Maximum training battles per visit before checking readiness again.
const MAX_TRAIN_BATTLES: u32 = 80;
/// Maximum overworld steps for a single Route 34 / Route 35 grass walk.
const TRAIN_LEG_BUDGET: u64 = 40_000;
/// Frames allowed for one battle.
const BATTLE_BUDGET: u64 = 80_000;
/// Frames allowed to clear a dialogue/reward scene.
const PROMPT_BUDGET: u64 = 60_000;

/// Settings controlling Episode 2 progression in Goldenrod City.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoldenrodSettings {
    /// Target lead level before challenging Whitney (`docs/roads.md`: Lv 26).
    pub target_level: u8,
    /// Heal at Goldenrod Pokecenter when lead HP drops below this share.
    pub heal_below_percent: u8,
    /// Maximum Whitney gym attempts before giving up (each blackout costs half money).
    pub max_gym_tries: u8,
    /// Minimum money preserved while buying Super Potions at Dept. Store 2F.
    pub money_floor: u32,
    /// Target Super Potion stock bought at Goldenrod Dept. Store 2F.
    pub target_super_potions: u8,
    /// Battle plan used for training and Whitney.
    pub battle_plan: BattlePlan,
}

impl Default for GoldenrodSettings {
    fn default() -> Self {
        Self {
            target_level: 26,
            heal_below_percent: 50,
            max_gym_tries: 5,
            money_floor: 500,
            target_super_potions: 3,
            battle_plan: BattlePlan {
                use_cures: true,
                use_heals: true,
                learn_better_moves: true,
                ..BattlePlan::SMOKESCREEN
            },
        }
    }
}

/// Summary of a live Episode 2 run in Goldenrod City.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode2Report {
    pub final_map: Option<String>,
    pub lead_level: Option<u8>,
    pub plain_badge: bool,
    pub got_squirtbottle: bool,
    pub c1_status: MilestoneStatus,
    pub c2_status: MilestoneStatus,
    pub whitney_prompt_rule: Option<String>,
    pub floria_prompt_rule: Option<String>,
    pub flower_shop_prompt_rule: Option<String>,
    pub shop_spent: u32,
    pub train_battles: u32,
    pub gym_attempts: u8,
    pub readiness_before_gym: ReadinessReport,
}

struct Maps {
    day_care: WorldMapKey,
    route_34: WorldMapKey,
    goldenrod: WorldMapKey,
    center: WorldMapKey,
    dept_2f: WorldMapKey,
    gym: WorldMapKey,
    flower_shop: WorldMapKey,
    route_36: WorldMapKey,
}

impl Maps {
    fn new() -> Result<Self> {
        let mk = |name: &str| {
            key(name)
                .and_then(|k| WorldMapKey::from_walk_key(k).ok_or_else(|| "ungrouped map".into()))
        };
        Ok(Self {
            day_care: mk("DAY_CARE")?,
            route_34: mk("ROUTE_34")?,
            goldenrod: mk("GOLDENROD_CITY")?,
            center: mk("GOLDENROD_POKECENTER_1F")?,
            dept_2f: mk("GOLDENROD_DEPT_STORE_2F")?,
            gym: mk("GOLDENROD_GYM")?,
            flower_shop: mk("GOLDENROD_FLOWER_SHOP")?,
            route_36: mk("ROUTE_36")?,
        })
    }
}

/// Whether the player holds Johto badge bit 2 (Plain Badge), when read.
pub fn has_plain_badge(observation: &Observation) -> Option<bool> {
    observation
        .story_facts
        .as_ref()
        .and_then(|facts| facts.johto_badges)
        .or_else(|| observation.player.as_ref().map(|p| p.badges))
        .map(|badges| badges & JOHTO_BADGE_PLAIN != 0)
}

/// Whether `StoryFacts` records `got_squirtbottle`, when read.
pub fn has_squirtbottle(observation: &Observation) -> Option<bool> {
    observation
        .story_facts
        .as_ref()
        .and_then(|facts| facts.flag("got_squirtbottle"))
}

/// Evaluate `C1` (Plain Badge) and `C2` (Squirtbottle) against `CRYSTAL_CAMPAIGN`.
pub fn evaluate_episode2(observation: &Observation) -> Option<(MilestoneStatus, MilestoneStatus)> {
    let facts = observation.story_facts.as_ref()?;
    let eval = evaluate_campaign(CRYSTAL_CAMPAIGN, facts);
    Some((eval.statuses["C1"], eval.statuses["C2"]))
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

fn naming_screen(observation: &Observation) -> bool {
    observation.screen_text.as_ref().is_some_and(|rows| {
        rows.iter().any(|r| r.contains("END")) && rows.iter().any(|r| r.contains("DEL"))
    })
}

/// Advance dialogue and battles using `battle_plan`, consulting
/// `decide_crystal_prompt` for `milestone` on every screen.
///
/// Only presses `A` to continue/confirm when `decide_crystal_prompt` returns
/// an authorized `ContinueTalk` or `Yes` rule (or to start a trainer's
/// `"wants to battle!"` line). Unknown prompts always fail closed by advancing
/// with `B`, which declines unmapped `YES/NO` questions.
pub fn clear_with_prompts(
    driver: &mut impl Driver,
    milestone: &str,
    battle_plan: BattlePlan,
    budget: u64,
) -> Result<(Observation, Vec<String>)> {
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut matched_rules = Vec::new();
    let mut quiet = 0u8;

    loop {
        if observation.scene == Scene::Overworld && observation.location.is_some() {
            quiet += 1;
            if quiet >= 2 {
                return Ok((observation, matched_rules));
            }
            observation = driver.run(&[Segment {
                keys: 0,
                frames: 12,
            }])?;
            continue;
        }
        quiet = 0;
        if driver.frames() >= limit {
            return Err(format!(
                "Goldenrod scene ({milestone}) ran out of frames: {}",
                describe(&observation)
            )
            .into());
        }
        if observation.scene == Scene::Battle {
            if shows_shiny_wild(&observation) {
                return Err(format!(
                    "A shiny wild Pokemon appeared; stopped without pressing a button: {}",
                    describe(&observation)
                )
                .into());
            }
            if observation
                .battle
                .as_ref()
                .is_some_and(|b| b.opponent.shiny.is_none())
                && observation
                    .screen_text
                    .as_ref()
                    .is_some_and(|rows| rows.iter().any(|r| r.contains("wants to battle!")))
            {
                observation = driver.run(&press(A))?;
                continue;
            }
            let left = limit.saturating_sub(driver.frames()).min(BATTLE_BUDGET);
            observation = fight_with_plan(driver, left, Returns::NEVER, battle_plan)?.0;
            continue;
        }
        if observation.scene == Scene::OutsideMap
            || observation.scene == Scene::Unknown
            || observation.location.is_none()
        {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        }
        if naming_screen(&observation) {
            observation = driver.run(&[press(START), press(A)].concat())?;
            continue;
        }

        let decision = observation.screen_text.as_deref().map(|screen| {
            decide_crystal_prompt(&PromptContext {
                milestone,
                map: observation.location.as_ref().and_then(|l| l.map.as_deref()),
                step: None,
                screen_text: screen,
                story: observation.story_facts.as_ref(),
            })
        });
        let press_key = match decision {
            Some(PromptDecision::Answer {
                rule_id,
                answer: PromptAnswer::ContinueTalk,
                ..
            }) => {
                if !matched_rules.contains(&rule_id) {
                    matched_rules.push(rule_id);
                }
                A
            }
            Some(PromptDecision::Answer {
                rule_id,
                answer: PromptAnswer::Yes,
                ..
            }) => {
                if !matched_rules.contains(&rule_id) {
                    matched_rules.push(rule_id);
                }
                if observation
                    .menu
                    .as_ref()
                    .is_some_and(|m| m.cursor_line.contains("▶YES"))
                {
                    A
                } else {
                    B
                }
            }
            _ => B,
        };
        observation = driver.run(&press(press_key))?;
    }
}

fn talk_with_prompts(
    driver: &mut impl Driver,
    map: MapKey,
    tile: (u8, u8),
    toward: u8,
    milestone: &str,
    battle_plan: BattlePlan,
) -> Result<(Observation, Vec<String>)> {
    let standing = leg(driver, map, Goal::Tile(tile.0, tile.1), &[])?;
    if walk::map_key(&standing) != Some(map) {
        return clear_with_prompts(driver, milestone, battle_plan, PROMPT_BUDGET);
    }
    if at(&standing) != Some((i32::from(tile.0), i32::from(tile.1))) {
        return Err(format!("Did not reach {tile:?} on {map:?}: {}", describe(&standing)).into());
    }
    walk::tap(driver, toward)?;
    driver.run(&press(A))?;
    clear_with_prompts(driver, milestone, battle_plan, PROMPT_BUDGET)
}

fn buy_dept_store_potions(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    maps: &Maps,
    settings: &GoldenrodSettings,
) -> Result<(Observation, u32)> {
    let obs = graph.follow_route(driver, maps.dept_2f, &Capabilities::none(), &[], 16)?;
    let have_super = obs
        .pockets
        .as_ref()
        .and_then(|p| p.items.as_deref())
        .map_or(0u8, |list| {
            list.iter()
                .filter(|item| item.item == ITEM_SUPER_POTION)
                .fold(0u8, |acc, item| acc.saturating_add(item.count))
        });
    if have_super >= settings.target_super_potions {
        return Ok((obs, 0));
    }
    let standing = leg(driver, maps.dept_2f.to_walk_key(), Goal::Tile(11, 5), &[])?;
    if walk::map_key(&standing) != Some(maps.dept_2f.to_walk_key()) {
        return Ok((standing, 0));
    }
    walk::tap(driver, RIGHT)?;
    let mut clerk = driver.run(&[
        Segment {
            keys: u16::from(A),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 24,
        },
    ])?;
    for _ in 0..20 {
        if clerk.menu.is_some() {
            break;
        }
        clerk = driver.run(&press(A))?;
    }
    if clerk.menu.is_none() {
        let (cleared, _) = clear_with_prompts(driver, "C1", settings.battle_plan, SCENE_BUDGET)?;
        return Ok((cleared, 0));
    }
    let target = ShoppingTarget {
        money_floor: settings.money_floor,
        orders: vec![
            ItemOrder {
                item: ITEM_SUPER_POTION,
                name: "SUPER POTION",
                target_count: settings.target_super_potions,
                unit_price: PRICE_SUPER_POTION,
                pocket: PocketKind::Items,
            },
            ItemOrder {
                item: ITEM_POTION,
                name: "POTION",
                target_count: 2,
                unit_price: PRICE_POTION,
                pocket: PocketKind::Items,
            },
        ],
    };
    let (after, plan) = shop_at_mart(driver, &clerk, &target, 120_000)?;
    Ok((after, plan.spent))
}

fn train_on_route_34(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    maps: &Maps,
    settings: &GoldenrodSettings,
) -> Result<(Observation, u32)> {
    let mut battles = 0u32;
    let mut last_level_frame = driver.frames();
    let mut obs = graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 16)?;
    let mut best_level = lead_level(&obs).unwrap_or(0);

    loop {
        if best_level >= settings.target_level {
            return Ok((obs, battles));
        }
        if battles >= MAX_TRAIN_BATTLES
            || driver.frames().saturating_sub(last_level_frame) >= IDLE_TRAINING
        {
            return Ok((obs, battles));
        }
        if hurt(&obs) {
            graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 16)?;
            heal(driver, maps.center.to_walk_key())?;
        }
        obs = graph.follow_route(driver, maps.route_34, &Capabilities::none(), &[], 16)?;
        if walk::map_key(&obs) != Some(maps.route_34.to_walk_key()) {
            continue;
        }
        let Some((tile_a, tile_b)) = training_pair(&obs) else {
            return Err("No walkable grass found on Route 34".into());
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
                maps.route_34.to_walk_key(),
                Goal::Tile(target.0, target.1),
                &[],
                TRAIN_LEG_BUDGET,
            )?;
            if obs.scene == Scene::Battle {
                battles += 1;
                if shows_shiny_wild(&obs) {
                    return Err("A shiny wild Pokemon appeared while training on Route 34".into());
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
                let (after, _) =
                    clear_with_prompts(driver, "C1", settings.battle_plan, SCENE_BUDGET)?;
                obs = after;
                let now_lv = lead_level(&obs).unwrap_or(0);
                if now_lv > best_level {
                    best_level = now_lv;
                    last_level_frame = driver.frames();
                }
            }
            if walk::map_key(&obs) != Some(maps.route_34.to_walk_key()) {
                break;
            }
        }
        if lead_level(&obs).unwrap_or(0) >= settings.target_level {
            graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 16)?;
            return Ok((heal(driver, maps.center.to_walk_key())?, battles));
        }
    }
}

/// Play from Day Care (or Goldenrod / Route 34) to beat Whitney and earn the
/// Plain Badge (`C1`), using `decide_crystal_prompt` on Whitney's crying
/// second-talk scene.
pub fn reach_plain_badge(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    settings: &GoldenrodSettings,
) -> Result<(Observation, Episode2Report)> {
    let maps = Maps::new()?;
    let first = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    if first.game_id != Game::Crystal.id() {
        return Err("Episode 2 Goldenrod play is English Crystal 1.1 only".into());
    }
    let known = [
        maps.day_care,
        maps.route_34,
        maps.goldenrod,
        maps.center,
        maps.dept_2f,
        maps.gym,
        maps.flower_shop,
        maps.route_36,
    ];
    let (obs, _) = clear_with_prompts(driver, "C1", settings.battle_plan, SCENE_BUDGET)?;
    let here = walk::map_key(&obs).and_then(WorldMapKey::from_walk_key);
    if !here.is_some_and(|m| known.contains(&m)) {
        return Err(format!(
            "Episode 2 starts from Day Care or Goldenrod, got: {}",
            describe(&obs)
        )
        .into());
    }

    // 1. Heal at Goldenrod Pokecenter via WorldGraph.
    graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 16)?;
    let mut obs = heal(driver, maps.center.to_walk_key())?;

    // 2. Buy Super Potions at Goldenrod Dept. Store 2F if affordable.
    let mut shop_spent = 0u32;
    if settings.target_super_potions > 0 {
        match buy_dept_store_potions(driver, graph, &maps, settings) {
            Ok((after, spent)) => {
                obs = after;
                shop_spent = spent;
            }
            Err(_) => {
                // Keep going if Dept. Store stock or layout does not match;
                // readiness_before_gym reports the exact potion count honestly.
                obs = clear_with_prompts(driver, "C1", settings.battle_plan, SCENE_BUDGET)?.0;
            }
        }
    }

    // 3. Train on Route 34 grass if below target_level.
    let mut train_battles = 0u32;
    if lead_level(&obs).unwrap_or(0) < settings.target_level {
        let (after, battles) = train_on_route_34(driver, graph, &maps, settings)?;
        obs = after;
        train_battles = battles;
    }

    // 4. Record honest readiness against Whitney requirements before entering the gym.
    let items_slice = obs.pockets.as_ref().and_then(|p| p.items.as_deref());
    let readiness_before_gym = check_gym_readiness(&obs, items_slice, &whitney_readiness());

    // 5. Enter Goldenrod Gym, defeat Whitney, trigger her crying scene on
    //    (8, 5), and talk a second time to earn the Plain Badge (`C1`).
    let mut gym_attempts = 0u8;
    let mut whitney_prompt_rule = None;
    while has_plain_badge(&obs) != Some(true) {
        if gym_attempts >= settings.max_gym_tries {
            return Err(format!(
                "Did not win Plain Badge within {} tries: {}",
                settings.max_gym_tries,
                describe(&obs)
            )
            .into());
        }
        gym_attempts += 1;
        if hurt(&obs) {
            graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 16)?;
            heal(driver, maps.center.to_walk_key())?;
        }
        obs = graph.follow_route(driver, maps.gym, &Capabilities::none(), &[], 16)?;
        if walk::map_key(&obs) != Some(maps.gym.to_walk_key()) {
            continue;
        }
        // First talk/battle with Whitney at (8, 3) from (8, 4) facing UP.
        let (after, rules) = talk_with_prompts(
            driver,
            maps.gym.to_walk_key(),
            (8, 4),
            UP,
            "C1",
            settings.battle_plan,
        )?;
        obs = after;
        if let Some(rule) = rules.into_iter().next() {
            whitney_prompt_rule = Some(rule);
        }
        if has_plain_badge(&obs) == Some(true) {
            break;
        }
        if walk::map_key(&obs) != Some(maps.gym.to_walk_key()) {
            // Blackout or warp back to Pokecenter: loop heals and retries.
            continue;
        }
        // Trigger Lass Bridget's crying coord event on (8, 5).
        let step_down = leg(driver, maps.gym.to_walk_key(), Goal::Tile(8, 5), &[])?;
        obs = if step_down.scene == Scene::Overworld {
            step_down
        } else {
            clear_with_prompts(driver, "C1", settings.battle_plan, PROMPT_BUDGET)?.0
        };
        if walk::map_key(&obs) != Some(maps.gym.to_walk_key()) {
            continue;
        }
        // Second talk with Whitney to receive the Plain Badge (`c1_whitney_second_talk`).
        let (after_second, rules_second) = talk_with_prompts(
            driver,
            maps.gym.to_walk_key(),
            (8, 4),
            UP,
            "C1",
            settings.battle_plan,
        )?;
        obs = after_second;
        if let Some(rule) = rules_second.into_iter().next() {
            whitney_prompt_rule = Some(rule);
        }
    }

    let (c1_status, c2_status) =
        evaluate_episode2(&obs).unwrap_or((MilestoneStatus::Unknown, MilestoneStatus::Unknown));
    let report = Episode2Report {
        final_map: obs.location.as_ref().and_then(|l| l.map.clone()),
        lead_level: lead_level(&obs),
        plain_badge: has_plain_badge(&obs) == Some(true),
        got_squirtbottle: has_squirtbottle(&obs) == Some(true),
        c1_status,
        c2_status,
        whitney_prompt_rule,
        floria_prompt_rule: None,
        flower_shop_prompt_rule: None,
        shop_spent,
        train_battles,
        gym_attempts,
        readiness_before_gym,
    };
    Ok((obs, report))
}

fn find_npc(area: &[String], keep: impl Fn(i32, i32) -> bool) -> Option<(i32, i32)> {
    for (row_idx, row) in area.iter().enumerate() {
        for (col_idx, &cell) in row.as_bytes().iter().enumerate() {
            if cell != b'o' {
                continue;
            }
            let x = col_idx as i32 - crate::observation::AREA_BORDER;
            let y = row_idx as i32 - crate::observation::AREA_BORDER;
            if keep(x, y) {
                return Some((x, y));
            }
        }
    }
    None
}

fn npc_adjacent(
    obs: &Observation,
    (nx, ny): (i32, i32),
    avoid: &[(u8, u8)],
) -> Vec<((u8, u8), u8)> {
    let Some(area) = obs.area.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (dx, dy, toward) in [(-1, 0, RIGHT), (1, 0, LEFT), (0, -1, DOWN), (0, 1, UP)] {
        let (tx, ty) = (nx + dx, ny + dy);
        if !(0..=255).contains(&tx) || !(0..=255).contains(&ty) {
            continue;
        }
        let tile = (tx as u8, ty as u8);
        if avoid.contains(&tile) {
            continue;
        }
        let cell = area
            .get((ty + crate::observation::AREA_BORDER) as usize)
            .and_then(|row| {
                row.as_bytes()
                    .get((tx + crate::observation::AREA_BORDER) as usize)
            })
            .copied()
            .unwrap_or(b'#');
        if cell == b'.' {
            out.push((tile, toward));
        }
    }
    out
}

fn talk_to_wandering_npc(
    driver: &mut impl Driver,
    map: MapKey,
    keep: impl Fn(i32, i32) -> bool,
    avoid: &[(u8, u8)],
    milestone: &str,
    battle_plan: BattlePlan,
) -> Result<(Observation, Vec<String>)> {
    let mut obs = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut matched = Vec::new();
    for _ in 0..5 {
        let Some(npc) = obs.area.as_deref().and_then(|area| find_npc(area, &keep)) else {
            return Ok((obs, matched));
        };
        let candidates = npc_adjacent(&obs, npc, avoid);
        let Some((tile, toward)) = candidates.first().copied() else {
            obs = driver.run(&[Segment {
                keys: 0,
                frames: 24,
            }])?;
            continue;
        };
        let standing = leg(driver, map, Goal::Tile(tile.0, tile.1), avoid)?;
        if walk::map_key(&standing) != Some(map) {
            let (cleared, rules) =
                clear_with_prompts(driver, milestone, battle_plan, PROMPT_BUDGET)?;
            matched.extend(rules);
            return Ok((cleared, matched));
        }
        if at(&standing) != Some((i32::from(tile.0), i32::from(tile.1))) {
            obs = standing;
            continue;
        }
        // Only press A if the NPC is still on the tile right in front of us.
        let (dx, dy) = match toward {
            UP => (0, -1),
            DOWN => (0, 1),
            LEFT => (-1, 0),
            _ => (1, 0),
        };
        let still_there = standing.area.as_deref().is_some_and(|area| {
            find_npc(area, |x, y| {
                (x, y) == (i32::from(tile.0) + dx, i32::from(tile.1) + dy)
            })
            .is_some()
        });
        if !still_there {
            obs = standing;
            continue;
        }
        walk::tap(driver, toward)?;
        let talked = driver.run(&press(A))?;
        let opened_scene = talked.scene != Scene::Overworld;
        let (after, rules) = clear_with_prompts(driver, milestone, battle_plan, PROMPT_BUDGET)?;
        matched.extend(rules);
        if opened_scene || !matched.is_empty() {
            return Ok((after, matched));
        }
        obs = after;
    }
    Ok((obs, matched))
}

/// After earning the Plain Badge (`C1`), talk to Floria on Route 36 and visit
/// the Goldenrod Flower Shop to collect the Squirtbottle (`C2`).
pub fn fetch_squirtbottle(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    settings: &GoldenrodSettings,
    mut report: Episode2Report,
) -> Result<(Observation, Episode2Report)> {
    let maps = Maps::new()?;
    graph.follow_route(driver, maps.center, &Capabilities::none(), &[], 16)?;
    heal(driver, maps.center.to_walk_key())?;

    // 1. Visit Floria beside Sudowoodo on Route 36 (33, 12) first so Crystal
    //    sets `0x00b9` and shows Floria inside Goldenrod Flower Shop.
    let obs = graph.follow_route(driver, maps.route_36, &Capabilities::none(), &[], 20)?;
    if walk::map_key(&obs) == Some(maps.route_36.to_walk_key()) {
        for (tile, toward) in [((33, 13), UP), ((32, 12), RIGHT), ((34, 12), LEFT)] {
            if let Ok((_after, rules)) = talk_with_prompts(
                driver,
                maps.route_36.to_walk_key(),
                tile,
                toward,
                "C2",
                settings.battle_plan,
            ) {
                if let Some(rule) = rules.into_iter().next() {
                    report.floria_prompt_rule = Some(rule);
                }
                break;
            }
        }
    }

    // 2. Inside Goldenrod Flower Shop, locate wandering Floria (obj 2, not the
    //    owner at (2, 4)) to set `0x00ba`, then talk to the owner at (2, 4) to
    //    receive the Squirtbottle (`0x005c`, `got_squirtbottle`).
    let obs = graph.follow_route(driver, maps.flower_shop, &Capabilities::none(), &[], 20)?;
    if walk::map_key(&obs) == Some(maps.flower_shop.to_walk_key()) {
        let exit_mat = [(2u8, 7u8), (3u8, 7u8)];
        if let Ok((_after, rules)) = talk_to_wandering_npc(
            driver,
            maps.flower_shop.to_walk_key(),
            |x, y| (x, y) != (2, 4),
            &exit_mat,
            "C2",
            settings.battle_plan,
        ) && let Some(rule) = rules.into_iter().next()
        {
            report.flower_shop_prompt_rule = Some(rule);
        }
        for (tile, toward) in [((2, 5), UP), ((3, 4), LEFT)] {
            if let Ok((after, rules)) = talk_with_prompts(
                driver,
                maps.flower_shop.to_walk_key(),
                tile,
                toward,
                "C2",
                settings.battle_plan,
            ) {
                if let Some(rule) = rules.into_iter().next() {
                    report.flower_shop_prompt_rule = Some(rule);
                }
                if has_squirtbottle(&after) == Some(true) {
                    break;
                }
            }
        }
    }

    // Keep clean overworld settlement before checking final flags.
    let obs = driver.run(&[Segment {
        keys: 0,
        frames: 16,
    }])?;
    let (c1_status, c2_status) =
        evaluate_episode2(&obs).unwrap_or((MilestoneStatus::Unknown, MilestoneStatus::Unknown));
    report.final_map = obs.location.as_ref().and_then(|l| l.map.clone());
    report.lead_level = lead_level(&obs);
    report.plain_badge = has_plain_badge(&obs) == Some(true);
    report.got_squirtbottle = has_squirtbottle(&obs) == Some(true);
    report.c1_status = c1_status;
    report.c2_status = c2_status;
    Ok((obs, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::crystal_facts::CRYSTAL_FLAGS,
        story::StoryFacts,
        testkit::{mon, overworld},
    };
    use std::collections::BTreeMap;

    #[test]
    fn episode2_helpers_evaluate_c1_and_c2_from_story_facts() {
        let mut obs = overworld(vec![mon(156, [0x22, 0x22], 60)], 1);
        let mut flags = BTreeMap::new();
        for spec in CRYSTAL_FLAGS {
            flags.insert(spec.name.to_owned(), spec.name == "got_squirtbottle");
        }
        obs.story_facts = Some(StoryFacts {
            flags,
            johto_badges: Some(JOHTO_BADGE_PLAIN),
            kanto_badges: Some(0),
            pokegear_flags: Some(0),
            indigo_fly_unlocked: Some(false),
            weekday: None,
        });
        assert_eq!(has_plain_badge(&obs), Some(true));
        assert_eq!(has_squirtbottle(&obs), Some(true));
        assert_eq!(
            evaluate_episode2(&obs),
            Some((MilestoneStatus::Done, MilestoneStatus::Done))
        );

        let defaults = GoldenrodSettings::default();
        assert_eq!(defaults.target_level, 26);
        assert!(defaults.battle_plan.use_cures);
        assert!(defaults.battle_plan.use_heals);
    }

    #[test]
    fn episode2_treats_unread_facts_as_none() {
        let obs = overworld(vec![mon(156, [0x22, 0x22], 60)], 1);
        assert_eq!(has_squirtbottle(&obs), None);
        assert_eq!(evaluate_episode2(&obs), None);
    }

    #[test]
    fn find_npc_and_adjacent_track_wandering_tiles_safely() {
        let b = crate::observation::AREA_BORDER as usize;
        let dim = 8 + 2 * b;
        let mut grid = vec![vec![b'.'; dim]; dim];
        grid[b + 4][b + 2] = b'o'; // stationary owner at (2, 4)
        grid[b + 6][b + 4] = b'o'; // wandering Floria at (4, 6)
        let mut obs = overworld(vec![mon(156, [0x22, 0x22], 60)], 1);
        obs.area = Some(
            grid.into_iter()
                .map(|row| String::from_utf8(row).unwrap())
                .collect(),
        );
        let floria = find_npc(obs.area.as_deref().unwrap(), |x, y| (x, y) != (2, 4));
        assert_eq!(floria, Some((4, 6)));
        let adj = npc_adjacent(&obs, floria.unwrap(), &[(2, 7), (3, 7)]);
        assert!(adj.contains(&((3, 6), RIGHT)));
        assert!(adj.contains(&((5, 6), LEFT)));
        assert!(adj.contains(&((4, 5), DOWN)));
        assert!(adj.contains(&((4, 7), UP)));
    }
}

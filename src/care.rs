//! Game-neutral shopping, gym-readiness checklist, party care, and
//! checkpoint-safe fixed-encounter contracts (#164).
//!
//! Specific games (such as `game::crystal_care` for Crystal 1.1, and future
//! Gen 3 adapters) supply factual item IDs, prices, gym requirements, and
//! encounter descriptors. Unread inputs always yield `None` or
//! `CheckStatus::Unknown`, never `0` or `Ready`.

use crate::{
    Result,
    observation::{ItemCount, Observation, Pokemon, Scene},
    protocol::Segment,
    routine::{A, B, DOWN, Driver, UP},
    search::SearchDriver,
};
use serde::{Deserialize, Serialize};

/// Bag pocket an order belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PocketKind {
    Items,
    Balls,
}

/// Desired stock level for one purchasable item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ItemOrder {
    pub item: u8,
    pub name: &'static str,
    pub target_count: u8,
    pub unit_price: u32,
    pub pocket: PocketKind,
}

/// Full shopping goal with a hard floor under remaining money.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShoppingTarget {
    pub money_floor: u32,
    pub orders: Vec<ItemOrder>,
}

/// One planned purchase clamped by the money floor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedBuy {
    pub item: u8,
    pub name: String,
    pub current: u8,
    pub buy: u8,
    pub unit_price: u32,
    pub total_cost: u32,
}

/// Result of planning purchases against current money and inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopPlan {
    pub buys: Vec<PlannedBuy>,
    pub spent: u32,
    pub money_after: u32,
    /// `(item_id, unbought_deficit)` entries stopped by `money_floor`.
    pub shortfall: Vec<(u8, u8)>,
}

fn stack_count(stacks: &[ItemCount], item: u8) -> u8 {
    stacks
        .iter()
        .filter(|stack| stack.item == item)
        .fold(0u8, |total, stack| total.saturating_add(stack.count))
}

/// Plan purchases to hit `target.orders` without dropping below
/// `target.money_floor`.
///
/// Returns `None` if `money` is unread or if any required pocket is unread.
pub fn plan_purchase(
    money: Option<u32>,
    current_items: Option<&[ItemCount]>,
    current_balls: Option<&[ItemCount]>,
    target: &ShoppingTarget,
) -> Option<ShopPlan> {
    let money = money?;
    let mut remaining = money.saturating_sub(target.money_floor);
    let mut spent = 0u32;
    let mut buys = Vec::new();
    let mut shortfall = Vec::new();

    for order in &target.orders {
        let pocket = match order.pocket {
            PocketKind::Items => current_items?,
            PocketKind::Balls => current_balls?,
        };
        let current = stack_count(pocket, order.item);
        let deficit = order.target_count.saturating_sub(current);
        if deficit == 0 {
            continue;
        }
        let affordable = remaining
            .checked_div(order.unit_price)
            .map_or(deficit, |units| units.min(u32::from(deficit)) as u8);
        if affordable < deficit {
            shortfall.push((order.item, deficit - affordable));
        }
        if affordable > 0 {
            let total_cost = order.unit_price.saturating_mul(u32::from(affordable));
            remaining = remaining.saturating_sub(total_cost);
            spent = spent.saturating_add(total_cost);
            buys.push(PlannedBuy {
                item: order.item,
                name: order.name.to_owned(),
                current,
                buy: affordable,
                unit_price: order.unit_price,
                total_cost,
            });
        }
    }

    Some(ShopPlan {
        buys,
        spent,
        money_after: money.saturating_sub(spent),
        shortfall,
    })
}

fn press(keys: u8) -> [Segment; 2] {
    [
        Segment {
            keys: u16::from(keys),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 16,
        },
    ]
}

fn normalize_label(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        let mapped = match ch {
            'é' | 'É' => 'E',
            other => other.to_ascii_uppercase(),
        };
        if mapped.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if out.is_empty() && !mapped.is_ascii_alphanumeric() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(mapped);
    }
    out
}

fn menu_item_matches(cursor: &str, wanted_norm: &str) -> bool {
    // Crystal renders right-hand confirmation menus (like YES/NO) on the same
    // tile-map row as the item list behind them, e.g. "ANTIDOTE     ▶YES".
    let active = cursor.rsplit_once('▶').map_or(cursor, |(_, after)| after);
    let normalized = normalize_label(active);
    let matches_prefix = |candidate: &str| {
        normalized
            .strip_prefix(candidate)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '$', '¥', '₽']))
    };
    if matches_prefix(wanted_norm) {
        return true;
    }
    // Crystal's mart font uses an extra 'é' tile that `observe::screen_rows`
    // maps to space, rendering "POKé BALL" as "POK  BALL".
    wanted_norm == "POKE BALL" && matches_prefix("POK BALL")
}

fn parse_mart_quantity(text: &str) -> Option<u8> {
    for (idx, _) in text.match_indices('×') {
        let after = text[idx + '×'.len_utf8()..].trim_start();
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(qty) = digits.parse::<u8>()
            && qty > 0
        {
            return Some(qty);
        }
    }
    None
}

/// Drive a mart menu to buy `planned.buy` units of `planned.name`.
///
/// Only selects `BUY`, never `SELL`. Refuses immediately when money is unread
/// or would fall below `money_floor`, or if the item row does not appear
/// within 20 menu rows. On the quantity picker, uses `UP` (`+1`) and `DOWN`
/// (`-1`) closed-loop against the displayed `×NN` count (never `RIGHT`, which
/// jumps by `+10` in Crystal).
pub fn buy_at_mart(
    driver: &mut impl Driver,
    planned: &PlannedBuy,
    money_floor: u32,
    budget: u64,
) -> Result<Observation> {
    if planned.buy == 0 {
        return driver.run(&[Segment { keys: 0, frames: 2 }]);
    }
    let wanted = normalize_label(&planned.name);
    if wanted.is_empty() {
        return Err("Refusing mart purchase with empty item name".into());
    }
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let money = observation
        .player
        .as_ref()
        .map(|player| player.money)
        .ok_or("Player money is unread; refusing mart purchase")?;
    if money < money_floor.saturating_add(planned.total_cost) {
        return Err(format!(
            "Refusing to buy {} x{}: money {money} would drop below floor {money_floor}",
            planned.name, planned.buy
        )
        .into());
    }

    let mut rows_seen = 0u8;
    let mut chosen_item = false;
    let mut qty_confirmed = false;
    let mut confirmed = false;
    let mut restarted_from_top = false;

    loop {
        if driver.frames() >= limit {
            return Err(format!(
                "Mart purchase of {} x{} ran out of frames (chosen={chosen_item}, confirmed={confirmed}, rows={rows_seen}, menu={:?}, text={:?})",
                planned.name,
                planned.buy,
                observation.menu.as_ref().map(|m| &m.cursor_line),
                observation
                    .screen_text
                    .as_deref()
                    .map(|rows| rows
                        .iter()
                        .map(|r| r.trim())
                        .filter(|r| !r.is_empty())
                        .collect::<Vec<_>>()),
            )
            .into());
        }
        let cursor = observation
            .menu
            .as_ref()
            .map(|menu| menu.cursor_line.as_str())
            .unwrap_or("");
        let text = observation
            .screen_text
            .as_deref()
            .unwrap_or(&[])
            .join(" ")
            .to_uppercase();

        if !chosen_item {
            if observation.menu.is_none() {
                // Wait through transition frames rather than scrolling blind.
                observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
                continue;
            }
            if menu_item_matches(cursor, "BUY") {
                observation = driver.run(&press(A))?;
                continue;
            }
            if menu_item_matches(cursor, &wanted) {
                chosen_item = true;
                observation = driver.run(&press(A))?;
                continue;
            }
            if menu_item_matches(cursor, "CANCEL") {
                if !restarted_from_top {
                    // A prior purchase can leave the cursor below the next item.
                    // Exit back to BUY/SELL/QUIT and re-enter BUY to start at row 0.
                    restarted_from_top = true;
                    rows_seen = 0;
                    observation = driver.run(&press(B))?;
                    continue;
                }
                return Err(format!("Mart does not list {}", planned.name).into());
            }
            rows_seen += 1;
            if rows_seen > 20 {
                return Err(format!("Could not find {} in mart list", planned.name).into());
            }
            observation = driver.run(&press(DOWN))?;
            continue;
        }

        if confirmed
            && (observation.menu.is_none()
                || observation
                    .player
                    .as_ref()
                    .is_some_and(|player| player.money < money))
        {
            return Ok(observation);
        }
        if !confirmed && text.contains("PLEASE COME AGAIN") {
            return Err(format!(
                "Mart closed before completing purchase of {} x{}",
                planned.name, planned.buy
            )
            .into());
        }
        if menu_item_matches(cursor, "YES") && !confirmed {
            // Confirm only when the purchase would keep the money floor.
            let now_money = observation
                .player
                .as_ref()
                .map(|player| player.money)
                .ok_or("Player money became unread before confirming purchase")?;
            if now_money < money_floor.saturating_add(planned.total_cost) {
                let _ = driver.run(&press(B));
                return Err("Money dropped below floor before confirming purchase".into());
            }
            confirmed = true;
            observation = driver.run(&press(A))?;
            continue;
        }
        if menu_item_matches(cursor, "NO") && !confirmed {
            observation = driver.run(&press(UP))?;
            continue;
        }
        if !qty_confirmed && (text.contains('×') || text.contains("HOW MANY")) {
            let Some(current) = parse_mart_quantity(&text) else {
                // Wait for a readable count rather than stepping blind.
                observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
                continue;
            };
            if current < planned.buy {
                observation = driver.run(&press(UP))?;
            } else if current > planned.buy {
                observation = driver.run(&press(DOWN))?;
            } else {
                qty_confirmed = true;
                observation = driver.run(&press(A))?;
            }
            continue;
        }
        // Wait through Crystal transition screens (for example a stale item
        // row while "Certainly. How many?" draws) rather than pressing B out
        // of the shop.
        observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
    }
}

/// Plan and execute a multi-item shopping trip once the clerk menu is open,
/// clearing post-purchase dialogue between items and exiting back to the
/// overworld once every affordable order finishes.
///
/// Fails closed if money or either required bag pocket (`items`, `balls`) is
/// unread. Returns the settled overworld observation and the executed plan.
pub fn shop_at_mart(
    driver: &mut impl Driver,
    current: &Observation,
    target: &ShoppingTarget,
    budget: u64,
) -> Result<(Observation, ShopPlan)> {
    let money = current.player.as_ref().map(|player| player.money);
    let items = current.pockets.as_ref().and_then(|p| p.items.as_deref());
    let balls = current.pockets.as_ref().and_then(|p| p.balls.as_deref());
    let plan = plan_purchase(money, items, balls, target)
        .ok_or("Player money or bag pockets are unread; refusing mart shopping plan")?;
    let limit = driver.frames().saturating_add(budget);
    let mut obs = driver.run(&[Segment { keys: 0, frames: 2 }])?;

    for planned in &plan.buys {
        let left = limit.saturating_sub(driver.frames());
        obs = buy_at_mart(driver, planned, target.money_floor, left)?;
        // Advance post-purchase text until the mart menu or overworld returns.
        while obs.menu.is_none() && obs.scene != Scene::Overworld {
            if driver.frames() >= limit {
                return Err(
                    format!("Mart did not return to menu after buying {}", planned.name).into(),
                );
            }
            obs = driver.run(&press(B))?;
        }
    }

    while obs.scene != Scene::Overworld {
        if driver.frames() >= limit {
            return Err("Mart menu did not close back to overworld".into());
        }
        obs = driver.run(&press(B))?;
    }
    obs = driver.run(&[Segment {
        keys: 0,
        frames: 20,
    }])?;
    Ok((obs, plan))
}

/// Readiness status for one "before the gym" checklist row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ready,
    NeedsWork,
    Unknown,
}

/// One row of the "before the gym" checklist shown before challenging a leader.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckItem {
    pub label: String,
    pub status: CheckStatus,
    pub have: Option<u32>,
    pub want: u32,
    pub detail: String,
}

/// Requirements for a "before the gym" readiness checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GymRequirement {
    pub gym: &'static str,
    pub min_level: u8,
    pub potion_items: Vec<u8>,
    pub min_potions: u8,
    pub poke_ball_item: u8,
    pub min_poke_balls: u8,
}

/// Structured "before the gym" readiness report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessReport {
    pub gym: String,
    pub items: Vec<CheckItem>,
    pub ready: bool,
}

/// Evaluate level, team health, potions, and Poke Balls for a gym challenge.
///
/// Any unread input produces `CheckStatus::Unknown`, which keeps `ready` false.
pub fn check_gym_readiness(
    observation: &Observation,
    current_items: Option<&[ItemCount]>,
    requirement: &GymRequirement,
) -> ReadinessReport {
    let mut items = Vec::with_capacity(4);

    // 1. Lead level.
    let level_item = match observation.party.as_deref() {
        Some([lead, ..]) if lead.egg => CheckItem {
            label: "level".into(),
            status: CheckStatus::NeedsWork,
            have: None,
            want: u32::from(requirement.min_level),
            detail: "Move a healthy Pokemon ahead of the Egg in slot 0".into(),
        },
        Some([lead, ..]) => {
            let have = u32::from(lead.level);
            let want = u32::from(requirement.min_level);
            let ready = have >= want;
            CheckItem {
                label: "level".into(),
                status: if ready {
                    CheckStatus::Ready
                } else {
                    CheckStatus::NeedsWork
                },
                have: Some(have),
                want,
                detail: if ready {
                    format!("Lead Lv {have} meets Lv {want}")
                } else {
                    format!("Train lead from Lv {have} to Lv {want}")
                },
            }
        }
        Some([]) | None => CheckItem {
            label: "level".into(),
            status: CheckStatus::Unknown,
            have: None,
            want: u32::from(requirement.min_level),
            detail: "Party not yet read".into(),
        },
    };
    items.push(level_item);

    // 2. Team health (full HP non-egg lead, zero fainted non-egg members).
    let health_item = match observation.party.as_deref() {
        Some(party) if !party.is_empty() => {
            let faints = party
                .iter()
                .filter(|member| !member.egg && member.hp == 0)
                .count();
            let lead = &party[0];
            let full = !lead.egg && lead.max_hp > 0 && lead.hp == lead.max_hp && faints == 0;
            CheckItem {
                label: "health".into(),
                status: if full {
                    CheckStatus::Ready
                } else {
                    CheckStatus::NeedsWork
                },
                have: if lead.egg {
                    None
                } else {
                    Some(u32::from(lead.hp))
                },
                want: if lead.egg { 1 } else { u32::from(lead.max_hp) },
                detail: if lead.egg {
                    "Slot 0 is an Egg; reorder party first".into()
                } else if full {
                    format!("Lead {}/{} HP, no faints", lead.hp, lead.max_hp)
                } else {
                    format!(
                        "Heal team (lead {}/{} HP, {faints} fainted)",
                        lead.hp, lead.max_hp
                    )
                },
            }
        }
        Some(_) | None => CheckItem {
            label: "health".into(),
            status: CheckStatus::Unknown,
            have: None,
            want: 1,
            detail: "Party health not yet read".into(),
        },
    };
    items.push(health_item);

    // 3. Potions (matching any item id in `requirement.potion_items`).
    let potions_item = match current_items {
        Some(list) => {
            let total: u32 = requirement
                .potion_items
                .iter()
                .map(|&item| u32::from(stack_count(list, item)))
                .sum();
            let want = u32::from(requirement.min_potions);
            let ready = total >= want;
            CheckItem {
                label: "potions".into(),
                status: if ready {
                    CheckStatus::Ready
                } else {
                    CheckStatus::NeedsWork
                },
                have: Some(total),
                want,
                detail: if ready {
                    format!("{total} healing items ready")
                } else {
                    format!("Buy {} more healing items", want - total)
                },
            }
        }
        None => CheckItem {
            label: "potions".into(),
            status: CheckStatus::Unknown,
            have: None,
            want: u32::from(requirement.min_potions),
            detail: "Items pocket not yet read".into(),
        },
    };
    items.push(potions_item);

    // 4. Poke Balls.
    let balls_item = match observation.bag.as_ref() {
        Some(bag) => {
            let have = u32::from(bag.balls_of(requirement.poke_ball_item));
            let want = u32::from(requirement.min_poke_balls);
            let ready = have >= want;
            CheckItem {
                label: "poke_balls".into(),
                status: if ready {
                    CheckStatus::Ready
                } else {
                    CheckStatus::NeedsWork
                },
                have: Some(have),
                want,
                detail: if ready {
                    format!("{have} Poke Balls ready")
                } else {
                    format!("Buy {} more Poke Balls", want - have)
                },
            }
        }
        None => CheckItem {
            label: "poke_balls".into(),
            status: CheckStatus::Unknown,
            have: None,
            want: u32::from(requirement.min_poke_balls),
            detail: "Balls pocket not yet read".into(),
        },
    };
    items.push(balls_item);

    let ready = items.iter().all(|item| item.status == CheckStatus::Ready);
    ReadinessReport {
        gym: requirement.gym.to_owned(),
        items,
        ready,
    }
}

/// Validated party swap request (0-indexed slots).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapPlan {
    pub from_slot: usize,
    pub to_slot: usize,
}

/// Plan swapping `from_slot` and `to_slot`, refusing out-of-range slots,
/// no-op swaps, or putting an Egg or fainted member into the lead slot (0).
pub fn validate_party_swap(
    party: &[Pokemon],
    from_slot: usize,
    to_slot: usize,
) -> Result<SwapPlan> {
    if from_slot >= party.len() || to_slot >= party.len() {
        return Err(format!(
            "Party swap ({from_slot}, {to_slot}) out of range for party len {}",
            party.len()
        )
        .into());
    }
    if from_slot == to_slot {
        return Err("Party swap slots must differ".into());
    }
    if to_slot == 0 && (party[from_slot].egg || party[from_slot].hp == 0) {
        return Err("Refusing to move an Egg or fainted Pokemon to slot 0".into());
    }
    if from_slot == 0 && (party[to_slot].egg || party[to_slot].hp == 0) {
        return Err("Refusing to leave an Egg or fainted Pokemon in slot 0".into());
    }
    Ok(SwapPlan { from_slot, to_slot })
}

/// Find the first healthy non-egg party member of `target_species` to move to
/// slot 0. Returns `None` when absent, already leading, or unable to fight.
pub fn plan_party_lead(party: &[Pokemon], target_species: u8) -> Option<SwapPlan> {
    if party.is_empty() || party[0].species_index == target_species {
        return None;
    }
    let slot = party.iter().position(|member| {
        member.species_index == target_species && !member.egg && member.hp > 0
    })?;
    validate_party_swap(party, slot, 0).ok()
}

/// Check preconditions for teaching `move_id` from a TM/HM pocket entry to
/// `party[slot]`.
///
/// Refuses Eggs, unknown TM/HM stock (`None`), zero stock, duplicate moves,
/// and species not in `allowed_species`.
pub fn check_teach_tm_hm(
    party: &[Pokemon],
    slot: usize,
    move_id: u8,
    tm_hm_count: Option<u8>,
    allowed_species: &[u8],
    protected_hm_moves: &[u8],
    replace_move_slot: Option<usize>,
) -> Result<()> {
    let member = party
        .get(slot)
        .ok_or_else(|| format!("Party slot {slot} out of range"))?;
    if member.egg {
        return Err("Cannot teach a TM/HM to an Egg".into());
    }
    let count = tm_hm_count.ok_or("TM/HM pocket unread; cannot verify move item")?;
    if count == 0 {
        return Err(format!("No TM/HM copy available for move {move_id}").into());
    }
    if member.moves.ids.contains(&move_id) {
        return Err(format!("Party slot {slot} already knows move {move_id}").into());
    }
    if !allowed_species.contains(&member.species_index) {
        return Err(format!(
            "Species {} cannot learn move {move_id}",
            member.species_index
        )
        .into());
    }
    let has_open_slot = member.moves.ids.contains(&0);
    if !has_open_slot {
        let replace = replace_move_slot
            .ok_or("Move list is full and no replacement move slot was selected")?;
        if replace >= 4 {
            return Err(format!("Replacement move slot {replace} out of range").into());
        }
        let existing = member.moves.ids[replace];
        if protected_hm_moves.contains(&existing) {
            return Err(format!("Refusing to overwrite protected HM move {existing}").into());
        }
    }
    Ok(())
}

/// Verify that a fresh observation confirms `target_species` (and optional
/// `expected_level`) was caught into the party relative to `before_party`.
pub fn verify_caught_species(
    before_party: &[Pokemon],
    after: &Observation,
    species_index: u8,
    expected_level: Option<u8>,
) -> Option<bool> {
    if after.scene != Scene::Overworld {
        return None;
    }
    let party = after.party.as_ref()?;
    if party.len() <= before_party.len() {
        return Some(false);
    }
    let new_members = &party[before_party.len()..];
    Some(new_members.iter().any(|member| {
        !member.egg
            && member.species_index == species_index
            && expected_level.is_none_or(|lvl| member.level == lvl)
    }))
}

/// Desired outcome for a fixed encounter (such as Sudowoodo or Red Gyarados).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterGoal {
    Catch,
    Defeat,
}

/// Descriptor for a one-shot fixed encounter run from a kept checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixedEncounterSpec {
    pub id: String,
    pub species_index: u8,
    pub expected_level: Option<u8>,
    pub goal: EncounterGoal,
    pub max_attempts: u32,
    /// Optional move ids expected on the caught member once trained later.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desired_field_moves: Vec<u8>,
}

/// Outcome of `run_fixed_encounter`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterOutcome {
    Caught,
    Defeated,
    Exhausted { attempts: u32, last_reason: String },
}

/// Verified report for a checkpoint-safe fixed encounter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncounterReport {
    pub encounter_id: String,
    pub outcome: EncounterOutcome,
    pub attempts: u32,
    pub checkpoint_id: String,
    pub restored_count: u32,
    pub frames: u64,
}

/// Run a fixed encounter from a kept checkpoint so losing or knocking out a
/// catch target is never final.
///
/// Before attempt 1, captures `before-<id>` checkpoint and records the
/// starting party. After every failed or unverified attempt, restores that
/// checkpoint cleanly before retrying.
pub fn run_fixed_encounter<D: SearchDriver>(
    driver: &mut D,
    spec: &FixedEncounterSpec,
    mut attempt: impl FnMut(&mut D, u32) -> Result<Observation>,
    check_defeated: impl Fn(&Observation) -> Option<bool>,
) -> Result<EncounterReport> {
    if spec.max_attempts == 0 {
        return Err("Fixed encounter max_attempts must be at least 1".into());
    }
    let start_obs = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let before_party = start_obs
        .party
        .clone()
        .ok_or("Party not yet read before fixed encounter")?;
    if spec.goal == EncounterGoal::Catch && before_party.len() >= 6 {
        return Err("Party is full (6/6); cannot keep fixed encounter catch".into());
    }
    let start_frames = driver.frames();
    let checkpoint_id = driver.checkpoint(&format!("before-{}", spec.id))?;
    let mut restored_count = 0u32;
    let mut last_reason = String::from("no attempt succeeded");

    for index in 1..=spec.max_attempts {
        if !driver.alive() {
            return Err("Worker died during fixed encounter".into());
        }
        let after = attempt(driver, index)?;
        let done = match spec.goal {
            EncounterGoal::Catch => verify_caught_species(
                &before_party,
                &after,
                spec.species_index,
                spec.expected_level,
            ),
            EncounterGoal::Defeat => check_defeated(&after),
        };
        if done == Some(true) {
            return Ok(EncounterReport {
                encounter_id: spec.id.clone(),
                outcome: match spec.goal {
                    EncounterGoal::Catch => EncounterOutcome::Caught,
                    EncounterGoal::Defeat => EncounterOutcome::Defeated,
                },
                attempts: index,
                checkpoint_id,
                restored_count,
                frames: driver.frames().saturating_sub(start_frames),
            });
        }
        last_reason = match done {
            Some(false) => "target condition not met on fresh observation".into(),
            None => "post-attempt state unreadable".into(),
            Some(true) => unreachable!(),
        };
        // Restore the kept checkpoint so losing the encounter is never final.
        driver.restore(&checkpoint_id)?;
        restored_count += 1;
    }

    Ok(EncounterReport {
        encounter_id: spec.id.clone(),
        outcome: EncounterOutcome::Exhausted {
            attempts: spec.max_attempts,
            last_reason,
        },
        attempts: spec.max_attempts,
        checkpoint_id,
        restored_count,
        frames: driver.frames().saturating_sub(start_frames),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::{Dvs, Game},
        testkit::{Script, mon, overworld},
    };
    use std::collections::BTreeMap;

    #[test]
    fn plan_purchase_enforces_money_floor_and_unread_inputs() {
        let target = ShoppingTarget {
            money_floor: 500,
            orders: vec![
                ItemOrder {
                    item: 0x12,
                    name: "POTION",
                    target_count: 3,
                    unit_price: 300,
                    pocket: PocketKind::Items,
                },
                ItemOrder {
                    item: 0x05,
                    name: "POKE BALL",
                    target_count: 5,
                    unit_price: 200,
                    pocket: PocketKind::Balls,
                },
            ],
        };

        // Unread money or unread pocket returns None.
        assert_eq!(plan_purchase(None, Some(&[]), Some(&[]), &target), None);
        assert_eq!(plan_purchase(Some(2000), None, Some(&[]), &target), None);
        assert_eq!(plan_purchase(Some(2000), Some(&[]), None, &target), None);

        // Have 1 Potion and 2 Balls; need 2 Potions (600) + 3 Balls (600) = 1200.
        // With 1500 and floor 500, spendable = 1000 -> buys 2 Potions + 2 Balls, 1 Ball shortfall.
        let plan = plan_purchase(
            Some(1500),
            Some(&[ItemCount {
                item: 0x12,
                count: 1,
            }]),
            Some(&[ItemCount {
                item: 0x05,
                count: 2,
            }]),
            &target,
        )
        .unwrap();
        assert_eq!(plan.spent, 1000);
        assert_eq!(plan.money_after, 500);
        assert_eq!(plan.buys.len(), 2);
        assert_eq!(plan.buys[0].buy, 2);
        assert_eq!(plan.buys[1].buy, 2);
        assert_eq!(plan.shortfall, vec![(0x05, 1)]);
    }

    #[test]
    fn buy_at_mart_selects_buy_never_sell_and_respects_floor() {
        let mut base = overworld(vec![mon(155, [0x11, 0x11], 20)], 0);
        // Unread money refuses with zero presses.
        let buy = PlannedBuy {
            item: 0x12,
            name: "POTION".into(),
            current: 0,
            buy: 2,
            unit_price: 300,
            total_cost: 600,
        };
        let mut unread = Script::new([base.clone()], base.clone());
        assert!(buy_at_mart(&mut unread, &buy, 500, 10_000).is_err());
        assert!(unread.presses.is_empty());

        base.player = Some(crate::observation::Player {
            name: "Test".into(),
            trainer_id: 1,
            money: 1200,
            badges: 0,
        });
        let menu = |rows: &[&str], line: &str| {
            let mut obs = base.clone();
            obs.scene = Scene::TextOrMenu;
            obs.screen_text = Some(rows.iter().map(|row| (*row).to_owned()).collect());
            obs.menu = Some(crate::observation::Menu {
                cursor_line: line.into(),
                current_item: 0,
                max_item: 2,
            });
            obs
        };
        let done = {
            let mut obs = base.clone();
            obs.player.as_mut().unwrap().money = 600;
            obs
        };
        let mut script = Script::new(
            [
                menu(&["▶BUY", " SELL"], "▶BUY"),
                base.clone(),
                menu(
                    &["▶SUPER POTION  ¥700", " POTION       ¥300"],
                    "▶SUPER POTION  ¥700",
                ),
                menu(
                    &[" SUPER POTION  ¥700", "▶POTION       ¥300"],
                    "▶POTION       ¥300",
                ),
                base.clone(),
                menu(&["HOW MANY?", "× 1"], "× 1"),
                menu(&["HOW MANY?", "× 2"], "× 2"),
                menu(&["▶YES", " NO"], "▶YES"),
            ],
            done.clone(),
        );
        let end = buy_at_mart(&mut script, &buy, 500, 10_000).unwrap();
        assert_eq!(end.player.unwrap().money, 600);
        assert_eq!(script.presses, vec![A, DOWN, A, UP, A, A]);

        // Floor refusal presses nothing.
        let mut poor = Script::new([base.clone()], base);
        let err = buy_at_mart(&mut poor, &buy, 700, 10_000).unwrap_err();
        assert!(err.to_string().contains("below floor"));
        assert!(poor.presses.is_empty());
    }

    #[test]
    fn buy_at_mart_matches_crystal_poke_ball_and_steps_quantity_closed_loop() {
        assert!(menu_item_matches("▶POKé BALL ¥200", "POKE BALL"));
        assert!(menu_item_matches("▶POKÉ  BALL   ¥200", "POKE BALL"));
        assert!(!menu_item_matches("▶SUPER POTION ¥700", "POTION"));
        assert!(!menu_item_matches("▶GREAT BALL ¥600", "POKE BALL"));
        assert_eq!(parse_mart_quantity("HOW MANY? × 1"), Some(1));
        assert_eq!(parse_mart_quantity("×03"), Some(3));
        assert_eq!(parse_mart_quantity("HOW MANY?"), None);

        let mut base = overworld(vec![mon(155, [0x11, 0x11], 20)], 0);
        base.player = Some(crate::observation::Player {
            name: "Test".into(),
            trainer_id: 1,
            money: 1000,
            badges: 0,
        });
        let menu = |rows: &[&str], line: &str| {
            let mut obs = base.clone();
            obs.scene = Scene::TextOrMenu;
            obs.screen_text = Some(rows.iter().map(|row| (*row).to_owned()).collect());
            obs.menu = Some(crate::observation::Menu {
                cursor_line: line.into(),
                current_item: 0,
                max_item: 2,
            });
            obs
        };
        let done = {
            let mut obs = base.clone();
            obs.player.as_mut().unwrap().money = 600;
            obs
        };
        let buy = PlannedBuy {
            item: 0x05,
            name: "POKE BALL".into(),
            current: 0,
            buy: 2,
            unit_price: 200,
            total_cost: 400,
        };
        // Includes Crystal's accented "POKé BALL", a stale item-menu frame
        // after selection (must wait, never press B), an unreadable quantity
        // frame, a dropped UP frame (× 1 repeated), and an overshoot
        // (× 3 -> DOWN -> × 2).
        let mut script = Script::new(
            [
                menu(&["▶POKé BALL ¥200", " CANCEL"], "▶POKé BALL ¥200"),
                menu(&["▶POKé BALL ¥200", " CANCEL"], "▶POKé BALL ¥200"),
                menu(&["HOW MANY?"], "HOW MANY?"),
                menu(&["HOW MANY?", "× 1"], "× 1"),
                menu(&["HOW MANY?", "× 1"], "× 1"),
                menu(&["HOW MANY?", "× 3"], "× 3"),
                menu(&["HOW MANY?", "× 2"], "× 2"),
                menu(&["HOW MANY?", "× 2"], "× 2"),
                menu(
                    &["ANTIDOTE     ▶YES", "PARLYZ HEAL   NO"],
                    "ANTIDOTE     ▶YES",
                ),
            ],
            done.clone(),
        );
        let end = buy_at_mart(&mut script, &buy, 500, 10_000).unwrap();
        assert_eq!(end.player.unwrap().money, 600);
        assert_eq!(script.presses, vec![A, UP, UP, DOWN, A, A]);

        // Rewind through CANCEL -> B -> BUY when cursor starts below the target
        // item, and match Crystal's space-decoded "POK  BALL" mart row.
        let mut rewind = Script::new(
            [
                menu(&["▶POTION ¥300", " CANCEL"], "▶POTION ¥300"),
                menu(&["▶CANCEL"], "▶CANCEL"),
                menu(&["▶BUY", " SELL", " QUIT"], "▶BUY"),
                menu(&["▶POK  BALL ¥200", " CANCEL"], "▶POK  BALL ¥200"),
                menu(&["HOW MANY?", "× 1"], "× 1"),
                menu(&["▶YES", " NO"], "▶YES"),
            ],
            done.clone(),
        );
        let one_ball = PlannedBuy {
            item: 0x05,
            name: "POKE BALL".into(),
            current: 0,
            buy: 1,
            unit_price: 200,
            total_cost: 200,
        };
        let end = buy_at_mart(&mut rewind, &one_ball, 500, 10_000).unwrap();
        assert_eq!(end.player.unwrap().money, 600);
        assert_eq!(rewind.presses, vec![DOWN, B, A, A, A, A]);
    }

    #[test]
    fn gym_readiness_flags_unknown_and_needs_work_honestly() {
        let mut lead = mon(155, [0x22, 0x22], 30);
        lead.level = 14;
        lead.max_hp = 35;
        let mut obs = overworld(vec![lead], 3);
        obs.bag.as_mut().unwrap().balls = vec![ItemCount {
            item: 0x05,
            count: 3,
        }];
        let req = GymRequirement {
            gym: "Falkner",
            min_level: 14,
            potion_items: vec![0x12, 0x11],
            min_potions: 2,
            poke_ball_item: 0x05,
            min_poke_balls: 5,
        };

        let report = check_gym_readiness(&obs, None, &req);
        assert!(!report.ready);
        assert_eq!(report.items[0].status, CheckStatus::Ready); // level
        assert_eq!(report.items[1].status, CheckStatus::NeedsWork); // health
        assert_eq!(report.items[2].status, CheckStatus::Unknown); // potions unread
        assert_eq!(report.items[3].status, CheckStatus::NeedsWork); // 3 < 5 balls

        obs.party.as_mut().unwrap()[0].hp = 35;
        obs.bag.as_mut().unwrap().balls = vec![ItemCount {
            item: 0x05,
            count: 5,
        }];
        let ready = check_gym_readiness(
            &obs,
            Some(&[ItemCount {
                item: 0x12,
                count: 2,
            }]),
            &req,
        );
        assert!(ready.ready);

        let mut egg = mon(175, [0x00, 0x00], 0);
        egg.egg = true;
        let egg_obs = overworld(vec![egg], 5);
        let egg_report = check_gym_readiness(
            &egg_obs,
            Some(&[ItemCount {
                item: 0x12,
                count: 2,
            }]),
            &req,
        );
        assert!(!egg_report.ready);
        assert_eq!(egg_report.items[0].status, CheckStatus::NeedsWork);
        assert_eq!(egg_report.items[1].status, CheckStatus::NeedsWork);
    }

    #[test]
    fn party_swap_and_teach_tm_hm_validate_safely() {
        let mut lead = mon(155, [0x11, 0x11], 20);
        lead.moves.ids = [33, 43, 52, 15]; // Cut is slot 3
        let mut gyarados = mon(130, [0xaa, 0xaa], 40);
        gyarados.moves.ids = [37, 44, 0, 0];
        let mut egg = mon(175, [0x00, 0x00], 0);
        egg.egg = true;

        let party = vec![lead, gyarados, egg];
        assert_eq!(
            plan_party_lead(&party, 130),
            Some(SwapPlan {
                from_slot: 1,
                to_slot: 0
            })
        );
        assert!(validate_party_swap(&party, 2, 0).is_err());
        assert!(validate_party_swap(&party, 0, 0).is_err());

        assert!(check_teach_tm_hm(&party, 1, 57, Some(1), &[130], &[15], None).is_ok());
        assert!(check_teach_tm_hm(&party, 1, 57, None, &[130], &[15], None).is_err());
        assert!(check_teach_tm_hm(&party, 2, 57, Some(1), &[175], &[15], None).is_err());
        assert!(check_teach_tm_hm(&party, 1, 57, Some(1), &[155], &[15], None).is_err());
        // Full move list refuses overwriting protected HM Cut (15).
        assert!(check_teach_tm_hm(&party, 0, 57, Some(1), &[155], &[15], Some(3)).is_err());
    }

    struct FakeSearch {
        obs: Observation,
        frames: u64,
        saved: BTreeMap<String, (Observation, u64)>,
        restores: u32,
        next_cp: u32,
    }

    impl Driver for FakeSearch {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
            Ok(self.obs.clone())
        }
        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for FakeSearch {
        fn game(&self) -> Game {
            Game::Crystal
        }
        fn checkpoint(&mut self, label: &str) -> Result<String> {
            self.next_cp += 1;
            let id = format!("{label}-{}", self.next_cp);
            self.saved
                .insert(id.clone(), (self.obs.clone(), self.frames));
            Ok(id)
        }
        fn restore(&mut self, checkpoint: &str) -> Result<()> {
            let (obs, frames) = self.saved.get(checkpoint).cloned().ok_or("missing cp")?;
            self.obs = obs;
            self.frames = frames;
            self.restores += 1;
            Ok(())
        }
        fn mark(&mut self) -> Result<()> {
            Ok(())
        }
        fn rewind(&mut self) -> Result<()> {
            Ok(())
        }
        fn idle(&mut self, frames: u64) -> Result<()> {
            self.frames += frames;
            Ok(())
        }
        fn play(&mut self, segments: &[Segment]) -> Result<()> {
            self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
            Ok(())
        }
        fn alive(&mut self) -> bool {
            true
        }
        fn memory(&self) -> &[u8] {
            &[]
        }
    }

    #[test]
    fn fixed_encounter_restores_checkpoint_until_caught_or_exhausted() {
        let base = overworld(vec![mon(155, [0x11, 0x11], 40)], 5);
        let mut drv = FakeSearch {
            obs: base.clone(),
            frames: 100,
            saved: BTreeMap::new(),
            restores: 0,
            next_cp: 0,
        };
        let spec = FixedEncounterSpec {
            id: "red-gyarados".into(),
            species_index: 130,
            expected_level: Some(30),
            goal: EncounterGoal::Catch,
            max_attempts: 5,
            desired_field_moves: vec![57, 70, 250, 127],
        };
        let report = run_fixed_encounter(
            &mut drv,
            &spec,
            |driver, attempt| {
                driver.idle(50)?;
                if attempt < 3 {
                    // Failed attempt (e.g. accidentally knocked out).
                    return Ok(driver.obs.clone());
                }
                let mut shiny = mon(130, [0xaa, 0xaa], 60);
                shiny.level = 30;
                shiny.dvs = Dvs::from_packed([0xaa, 0xaa]);
                let mut caught = driver.obs.clone();
                caught.party.as_mut().unwrap().push(shiny);
                Ok(caught)
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(report.outcome, EncounterOutcome::Caught);
        assert_eq!(report.attempts, 3);
        assert_eq!(report.restored_count, 2);
        assert_eq!(drv.restores, 2);

        // Exhaustion still restores the kept checkpoint cleanly.
        let exhausted = run_fixed_encounter(
            &mut drv,
            &FixedEncounterSpec {
                max_attempts: 2,
                ..spec
            },
            |driver, _| Ok(driver.obs.clone()),
            |_| Some(false),
        )
        .unwrap();
        assert!(matches!(
            exhausted.outcome,
            EncounterOutcome::Exhausted { attempts: 2, .. }
        ));
        assert_eq!(exhausted.restored_count, 2);
    }
}

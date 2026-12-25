//! Factual English Crystal 1.1 item prices, gym readiness targets, HM move
//! IDs, and fixed encounters for `care` (#164).
//!
//! Only factual numbers are stored here; no upstream code or text is copied.

use crate::{
    care::{
        EncounterGoal, FixedEncounterSpec, GymRequirement, ItemOrder, PocketKind, ShoppingTarget,
    },
    game::gen2_shiny,
    observation::Pokemon,
};

// Gen 2 Crystal item IDs (verified against `src/errand.rs` and factual tables).
pub const ITEM_POKE_BALL: u8 = 0x05;
pub const ITEM_AWAKENING: u8 = 0x0c;
pub const ITEM_HYPER_POTION: u8 = 0x10;
pub const ITEM_SUPER_POTION: u8 = 0x11;
pub const ITEM_POTION: u8 = 0x12;
pub const ITEM_FULL_HEAL: u8 = 0x26;
pub const ITEM_REVIVE: u8 = 0x27;

// Crystal 1.1 Pokemart unit prices.
pub const PRICE_POKE_BALL: u32 = 200;
pub const PRICE_AWAKENING: u32 = 250;
pub const PRICE_POTION: u32 = 300;
pub const PRICE_FULL_HEAL: u32 = 600;
pub const PRICE_SUPER_POTION: u32 = 700;
pub const PRICE_HYPER_POTION: u32 = 1_200;
pub const PRICE_REVIVE: u32 = 1_500;

// Crystal 1.1 HM move IDs (verified against `src/game/battle_tables.rs`).
pub const MOVE_CUT: u8 = 15;
pub const MOVE_FLY: u8 = 19;
pub const MOVE_HEADBUTT: u8 = 29;
pub const MOVE_SURF: u8 = 57;
pub const MOVE_STRENGTH: u8 = 70;
pub const MOVE_WATERFALL: u8 = 127;
pub const MOVE_FLASH: u8 = 148;
pub const MOVE_WHIRLPOOL: u8 = 250;

pub const PROTECTED_HM_MOVES: &[u8] = &[
    MOVE_CUT,
    MOVE_FLY,
    MOVE_SURF,
    MOVE_STRENGTH,
    MOVE_FLASH,
    MOVE_WHIRLPOOL,
    MOVE_WATERFALL,
];

// Crystal 1.1 species indices (`tables::CRYSTAL_SPECIES`).
pub const SPECIES_GYARADOS: u8 = 130;
pub const SPECIES_SUDOWOODO: u8 = 185;

pub const HEALING_POTIONS: &[u8] = &[ITEM_POTION, ITEM_SUPER_POTION, ITEM_HYPER_POTION];

/// Early shopping target before Falkner (Violet Gym).
pub fn falkner_shopping_target(money_floor: u32) -> ShoppingTarget {
    ShoppingTarget {
        money_floor,
        orders: vec![
            ItemOrder {
                item: ITEM_POTION,
                name: "POTION",
                target_count: 3,
                unit_price: PRICE_POTION,
                pocket: PocketKind::Items,
            },
            ItemOrder {
                item: ITEM_POKE_BALL,
                name: "POKE BALL",
                target_count: 5,
                unit_price: PRICE_POKE_BALL,
                pocket: PocketKind::Balls,
            },
        ],
    }
}

/// Early shopping target before Bugsy (Azalea Gym).
pub fn bugsy_shopping_target(money_floor: u32) -> ShoppingTarget {
    ShoppingTarget {
        money_floor,
        orders: vec![
            ItemOrder {
                item: ITEM_POTION,
                name: "POTION",
                target_count: 5,
                unit_price: PRICE_POTION,
                pocket: PocketKind::Items,
            },
            ItemOrder {
                item: ITEM_POKE_BALL,
                name: "POKE BALL",
                target_count: 5,
                unit_price: PRICE_POKE_BALL,
                pocket: PocketKind::Balls,
            },
        ],
    }
}

/// Mid/late-game shopping target using `docs/roads.md` medicine guidance.
pub fn gym_shopping_target(
    super_potions: u8,
    hyper_potions: u8,
    full_heals: u8,
    revives: u8,
    money_floor: u32,
) -> ShoppingTarget {
    let mut orders = Vec::new();
    if super_potions > 0 {
        orders.push(ItemOrder {
            item: ITEM_SUPER_POTION,
            name: "SUPER POTION",
            target_count: super_potions,
            unit_price: PRICE_SUPER_POTION,
            pocket: PocketKind::Items,
        });
    }
    if hyper_potions > 0 {
        orders.push(ItemOrder {
            item: ITEM_HYPER_POTION,
            name: "HYPER POTION",
            target_count: hyper_potions,
            unit_price: PRICE_HYPER_POTION,
            pocket: PocketKind::Items,
        });
    }
    if full_heals > 0 {
        orders.push(ItemOrder {
            item: ITEM_FULL_HEAL,
            name: "FULL HEAL",
            target_count: full_heals,
            unit_price: PRICE_FULL_HEAL,
            pocket: PocketKind::Items,
        });
    }
    if revives > 0 {
        orders.push(ItemOrder {
            item: ITEM_REVIVE,
            name: "REVIVE",
            target_count: revives,
            unit_price: PRICE_REVIVE,
            pocket: PocketKind::Items,
        });
    }
    ShoppingTarget {
        money_floor,
        orders,
    }
}

/// "Before the gym" readiness checklist for Falkner (Episode 1).
pub fn falkner_readiness() -> GymRequirement {
    GymRequirement {
        gym: "Falkner",
        min_level: 14,
        potion_items: HEALING_POTIONS.to_vec(),
        min_potions: 3,
        poke_ball_item: ITEM_POKE_BALL,
        min_poke_balls: 5,
    }
}

/// "Before the gym" readiness checklist for Bugsy (Episode 1).
pub fn bugsy_readiness() -> GymRequirement {
    GymRequirement {
        gym: "Bugsy",
        min_level: 20,
        potion_items: HEALING_POTIONS.to_vec(),
        min_potions: 5,
        poke_ball_item: ITEM_POKE_BALL,
        min_poke_balls: 5,
    }
}

/// "Before the gym" readiness checklist for Whitney (`docs/roads.md` target Lv 26).
pub fn whitney_readiness() -> GymRequirement {
    GymRequirement {
        gym: "Whitney",
        min_level: 26,
        potion_items: vec![ITEM_SUPER_POTION, ITEM_HYPER_POTION],
        min_potions: 5,
        poke_ball_item: ITEM_POKE_BALL,
        min_poke_balls: 5,
    }
}

/// Fixed encounter specification for Route 36 Sudowoodo (Lv 20).
pub fn sudowoodo_encounter(goal: EncounterGoal, max_attempts: u32) -> FixedEncounterSpec {
    FixedEncounterSpec {
        id: "sudowoodo".into(),
        species_index: SPECIES_SUDOWOODO,
        expected_level: Some(20),
        goal,
        max_attempts,
        desired_field_moves: vec![MOVE_STRENGTH],
    }
}

/// Fixed encounter specification for Lake of Rage Red Gyarados (Lv 30, shiny).
pub fn red_gyarados_encounter(goal: EncounterGoal, max_attempts: u32) -> FixedEncounterSpec {
    FixedEncounterSpec {
        id: "red-gyarados".into(),
        species_index: SPECIES_GYARADOS,
        expected_level: Some(30),
        goal,
        max_attempts,
        desired_field_moves: vec![MOVE_SURF, MOVE_STRENGTH, MOVE_WHIRLPOOL, MOVE_WATERFALL],
    }
}

/// Whether `member` is a shiny Gyarados matching Lake of Rage's fixed encounter.
pub fn is_shiny_gyarados(member: &Pokemon) -> bool {
    !member.egg && member.species_index == SPECIES_GYARADOS && gen2_shiny(&member.dvs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        care::{check_gym_readiness, plan_purchase},
        game::Dvs,
        observation::ItemCount,
        testkit::{mon, overworld},
    };

    #[test]
    fn episode_1_shopping_and_readiness_match_crystal_prices_and_targets() {
        let target = falkner_shopping_target(400);
        let plan = plan_purchase(
            Some(2000),
            Some(&[ItemCount {
                item: ITEM_POTION,
                count: 1,
            }]),
            Some(&[ItemCount {
                item: ITEM_POKE_BALL,
                count: 2,
            }]),
            &target,
        )
        .unwrap();
        // Need 2 Potions (600) + 3 Poke Balls (600) = 1200; leaves 800 (>= 400 floor).
        assert_eq!(plan.spent, 1200);
        assert_eq!(plan.money_after, 800);
        assert!(plan.shortfall.is_empty());

        let mut lead = mon(155, [0x11, 0x11], 45);
        lead.level = 20;
        lead.max_hp = 45;
        let mut obs = overworld(vec![lead], 5);
        obs.bag.as_mut().unwrap().balls = vec![ItemCount {
            item: ITEM_POKE_BALL,
            count: 5,
        }];
        let report = check_gym_readiness(
            &obs,
            Some(&[ItemCount {
                item: ITEM_POTION,
                count: 5,
            }]),
            &bugsy_readiness(),
        );
        assert!(report.ready);
        assert_eq!(bugsy_shopping_target(0).orders[0].unit_price, 300);
        assert_eq!(whitney_readiness().min_level, 26);
        assert_eq!(gym_shopping_target(5, 10, 5, 3, 0).orders.len(), 4);
    }

    #[test]
    fn fixed_encounters_and_hm_constants_match_crystal_facts() {
        let gyarados = red_gyarados_encounter(EncounterGoal::Catch, 50);
        assert_eq!(gyarados.species_index, 130);
        assert_eq!(gyarados.expected_level, Some(30));
        assert_eq!(gyarados.desired_field_moves, vec![57, 70, 250, 127]);

        let sudo = sudowoodo_encounter(EncounterGoal::Catch, 10);
        assert_eq!(sudo.species_index, 185);
        assert_eq!(sudo.expected_level, Some(20));

        let mut shiny = mon(SPECIES_GYARADOS, [0xaa, 0xaa], 60);
        shiny.dvs = Dvs::from_packed([0xaa, 0xaa]);
        assert!(is_shiny_gyarados(&shiny));
        let plain = mon(SPECIES_GYARADOS, [0x11, 0x11], 60);
        assert!(!is_shiny_gyarados(&plain));
    }
}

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

// Gen 2 Crystal item IDs (verified against `ItemNames` in Crystal 1.1 ROM).
pub const ITEM_POKE_BALL: u8 = 0x05;
pub const ITEM_ANTIDOTE: u8 = 0x09;
pub const ITEM_BURN_HEAL: u8 = 0x0a;
pub const ITEM_ICE_HEAL: u8 = 0x0b;
pub const ITEM_AWAKENING: u8 = 0x0c;
pub const ITEM_PARLYZ_HEAL: u8 = 0x0d;
pub const ITEM_FULL_RESTORE: u8 = 0x0e;
pub const ITEM_MAX_POTION: u8 = 0x0f;
pub const ITEM_HYPER_POTION: u8 = 0x10;
pub const ITEM_SUPER_POTION: u8 = 0x11;
pub const ITEM_POTION: u8 = 0x12;
pub const ITEM_FULL_HEAL: u8 = 0x26;
pub const ITEM_REVIVE: u8 = 0x27;
pub const ITEM_FRESH_WATER: u8 = 0x2e;
pub const ITEM_SODA_POP: u8 = 0x2f;
pub const ITEM_LEMONADE: u8 = 0x30;
pub const ITEM_MOOMOO_MILK: u8 = 0x48;
pub const ITEM_PSNCUREBERRY: u8 = 0x4a;
pub const ITEM_PRZCUREBERRY: u8 = 0x4e;
pub const ITEM_BURNT_BERRY: u8 = 0x4f;
pub const ITEM_ICE_BERRY: u8 = 0x50;
pub const ITEM_MINT_BERRY: u8 = 0x54;
pub const ITEM_MIRACLEBERRY: u8 = 0x6d;
pub const ITEM_BERRY_JUICE: u8 = 0x8b;
pub const ITEM_BERRY: u8 = 0xad;
pub const ITEM_GOLD_BERRY: u8 = 0xae;

/// Which non-volatile status conditions a battle cure item clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CureEffect {
    Sleep,
    Poison,
    Burn,
    Freeze,
    Paralysis,
    Any,
}

impl CureEffect {
    pub const fn cures(self, status: crate::story::StatusCondition) -> bool {
        use crate::story::StatusCondition;
        matches!(
            (self, status),
            (
                Self::Any,
                StatusCondition::Asleep { .. }
                    | StatusCondition::Poisoned
                    | StatusCondition::Burned
                    | StatusCondition::Frozen
                    | StatusCondition::Paralyzed
            ) | (Self::Sleep, StatusCondition::Asleep { .. })
                | (Self::Poison, StatusCondition::Poisoned)
                | (Self::Burn, StatusCondition::Burned)
                | (Self::Freeze, StatusCondition::Frozen)
                | (Self::Paralysis, StatusCondition::Paralyzed)
        )
    }
}

/// Factual entry for a status-curing item usable in battle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BattleCureItem {
    pub item: u8,
    pub name: &'static str,
    pub effect: CureEffect,
}

/// Factual entry for an HP-restoring item usable in battle.
/// `amount: None` means full HP restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BattleHealItem {
    pub item: u8,
    pub name: &'static str,
    pub amount: Option<u16>,
    pub cures_status: bool,
}

/// Crystal 1.1 status-curing items ordered from most specific to broadest so
/// Full Heals and Full Restores are conserved when a targeted cure works.
pub const CRYSTAL_CURE_ITEMS: &[BattleCureItem] = &[
    BattleCureItem {
        item: ITEM_MINT_BERRY,
        name: "MINT BERRY",
        effect: CureEffect::Sleep,
    },
    BattleCureItem {
        item: ITEM_PSNCUREBERRY,
        name: "PSNCUREBERRY",
        effect: CureEffect::Poison,
    },
    BattleCureItem {
        item: ITEM_BURNT_BERRY,
        name: "BURNT BERRY",
        effect: CureEffect::Freeze,
    },
    BattleCureItem {
        item: ITEM_ICE_BERRY,
        name: "ICE BERRY",
        effect: CureEffect::Burn,
    },
    BattleCureItem {
        item: ITEM_PRZCUREBERRY,
        name: "PRZCUREBERRY",
        effect: CureEffect::Paralysis,
    },
    BattleCureItem {
        item: ITEM_AWAKENING,
        name: "AWAKENING",
        effect: CureEffect::Sleep,
    },
    BattleCureItem {
        item: ITEM_ANTIDOTE,
        name: "ANTIDOTE",
        effect: CureEffect::Poison,
    },
    BattleCureItem {
        item: ITEM_BURN_HEAL,
        name: "BURN HEAL",
        effect: CureEffect::Burn,
    },
    BattleCureItem {
        item: ITEM_ICE_HEAL,
        name: "ICE HEAL",
        effect: CureEffect::Freeze,
    },
    BattleCureItem {
        item: ITEM_PARLYZ_HEAL,
        name: "PARLYZ HEAL",
        effect: CureEffect::Paralysis,
    },
    BattleCureItem {
        item: ITEM_MIRACLEBERRY,
        name: "MIRACLEBERRY",
        effect: CureEffect::Any,
    },
    BattleCureItem {
        item: ITEM_FULL_HEAL,
        name: "FULL HEAL",
        effect: CureEffect::Any,
    },
    BattleCureItem {
        item: ITEM_FULL_RESTORE,
        name: "FULL RESTORE",
        effect: CureEffect::Any,
    },
];

/// Crystal 1.1 HP-restoring items ordered from smallest to largest heal so
/// strong potions and Full Restores are conserved when a smaller item suffices.
pub const CRYSTAL_HEAL_ITEMS: &[BattleHealItem] = &[
    BattleHealItem {
        item: ITEM_BERRY,
        name: "BERRY",
        amount: Some(10),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_POTION,
        name: "POTION",
        amount: Some(20),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_BERRY_JUICE,
        name: "BERRY JUICE",
        amount: Some(20),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_GOLD_BERRY,
        name: "GOLD BERRY",
        amount: Some(30),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_SUPER_POTION,
        name: "SUPER POTION",
        amount: Some(50),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_FRESH_WATER,
        name: "FRESH WATER",
        amount: Some(50),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_SODA_POP,
        name: "SODA POP",
        amount: Some(60),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_LEMONADE,
        name: "LEMONADE",
        amount: Some(80),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_MOOMOO_MILK,
        name: "MOOMOO MILK",
        amount: Some(100),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_HYPER_POTION,
        name: "HYPER POTION",
        amount: Some(200),
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_MAX_POTION,
        name: "MAX POTION",
        amount: None,
        cures_status: false,
    },
    BattleHealItem {
        item: ITEM_FULL_RESTORE,
        name: "FULL RESTORE",
        amount: None,
        cures_status: true,
    },
];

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

    #[test]
    fn battle_cure_and_heal_tables_have_unique_ids_and_ordered_potency() {
        use crate::story::StatusCondition;
        let mut cure_ids = std::collections::BTreeSet::new();
        for entry in CRYSTAL_CURE_ITEMS {
            assert!(cure_ids.insert(entry.item), "duplicate cure {}", entry.name);
        }
        assert!(
            CRYSTAL_CURE_ITEMS[0]
                .effect
                .cures(StatusCondition::Asleep { turns: 2 })
        );
        assert!(
            !CRYSTAL_CURE_ITEMS[0]
                .effect
                .cures(StatusCondition::Poisoned)
        );
        assert!(
            CRYSTAL_CURE_ITEMS
                .last()
                .unwrap()
                .effect
                .cures(StatusCondition::Paralyzed)
        );
        assert!(
            !CRYSTAL_CURE_ITEMS
                .last()
                .unwrap()
                .effect
                .cures(StatusCondition::Healthy)
        );
        // Crystal 1.1 ROM verified: Burnt Berry cures freeze, Ice Berry cures burn.
        let burnt = CRYSTAL_CURE_ITEMS
            .iter()
            .find(|entry| entry.item == ITEM_BURNT_BERRY)
            .unwrap();
        assert!(burnt.effect.cures(StatusCondition::Frozen));
        assert!(!burnt.effect.cures(StatusCondition::Burned));
        let ice = CRYSTAL_CURE_ITEMS
            .iter()
            .find(|entry| entry.item == ITEM_ICE_BERRY)
            .unwrap();
        assert!(ice.effect.cures(StatusCondition::Burned));
        assert!(!ice.effect.cures(StatusCondition::Frozen));
        let mut heal_ids = std::collections::BTreeSet::new();
        let mut prev = 0u16;
        for entry in CRYSTAL_HEAL_ITEMS {
            assert!(heal_ids.insert(entry.item), "duplicate heal {}", entry.name);
            let amount = entry.amount.unwrap_or(u16::MAX);
            assert!(amount >= prev, "heal table out of order at {}", entry.name);
            prev = amount;
        }
    }
}

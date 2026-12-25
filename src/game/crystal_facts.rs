//! Factual Crystal 1.1 WRAM table for story event flags, badges, Pokegear,
//! Indigo fly unlock, weekday, and all four bag pockets (#160).
//!
//! Addresses and flag indices are factual references verified against the
//! project's pinned Crystal 1.1 layout (`docs/roads.md` and
//! `observe_crystal.rs`). No upstream source code or dialogue is copied here.

use super::observe::Snapshot;
use crate::{
    Result,
    observation::{ItemCount, Story},
    story::{FlagGroup, FlagSpec, Pockets, StoryFacts, Weekday, read_flag_table},
};

pub const EVENT_FLAGS_BASE: u16 = 0xda72;
pub const JOHTO_BADGES_ADDR: u16 = 0xd857;
pub const KANTO_BADGES_ADDR: u16 = 0xd858;
pub const TMS_HMS_ADDR: u16 = 0xd859;
pub const NUM_TMS: usize = 50;
pub const NUM_HMS: usize = 7;
pub const NUM_TMS_HMS: usize = NUM_TMS + NUM_HMS;
pub const NUM_ITEMS_ADDR: u16 = 0xd892;
pub const ITEMS_ADDR: u16 = 0xd893;
pub const MAX_ITEMS: usize = 20;
pub const NUM_KEY_ITEMS_ADDR: u16 = 0xd8bc;
pub const KEY_ITEMS_ADDR: u16 = 0xd8bd;
pub const MAX_KEY_ITEMS: usize = 25;
pub const NUM_BALLS_ADDR: u16 = 0xd8d7;
pub const BALLS_ADDR: u16 = 0xd8d8;
pub const MAX_BALLS: usize = 12;
pub const POKEGEAR_FLAGS_ADDR: u16 = 0xd957;
pub const CUR_DAY_ADDR: u16 = 0xd4cb;
pub const VISITED_SPAWNS_ADDR: u16 = 0xdca5;
/// `SPAWN_INDIGO` is index 13 -> byte `0xdca5 + 13 / 8` (0xdca6), bit 5.
pub const SPAWN_INDIGO_INDEX: u16 = 13;

// Johto badge bits in `wJohtoBadges` (0xd857).
pub const JOHTO_BADGE_ZEPHYR: u8 = 1 << 0;
pub const JOHTO_BADGE_HIVE: u8 = 1 << 1;
pub const JOHTO_BADGE_PLAIN: u8 = 1 << 2;
pub const JOHTO_BADGE_FOG: u8 = 1 << 3;
pub const JOHTO_BADGE_MINERAL: u8 = 1 << 4;
pub const JOHTO_BADGE_STORM: u8 = 1 << 5;
pub const JOHTO_BADGE_GLACIER: u8 = 1 << 6;
pub const JOHTO_BADGE_RISING: u8 = 1 << 7;

// Kanto badge bits in `wKantoBadges` (0xd858).
pub const KANTO_BADGE_BOULDER: u8 = 1 << 0;
pub const KANTO_BADGE_CASCADE: u8 = 1 << 1;
pub const KANTO_BADGE_THUNDER: u8 = 1 << 2;
pub const KANTO_BADGE_RAINBOW: u8 = 1 << 3;
pub const KANTO_BADGE_SOUL: u8 = 1 << 4;
pub const KANTO_BADGE_MARSH: u8 = 1 << 5;
pub const KANTO_BADGE_VOLCANO: u8 = 1 << 6;
pub const KANTO_BADGE_EARTH: u8 = 1 << 7;

// Pokegear bits in `wPokegearFlags` (0xd957).
pub const POKEGEAR_MAP_CARD: u8 = 1 << 0;
pub const POKEGEAR_RADIO_CARD: u8 = 1 << 1;
pub const POKEGEAR_PHONE_CARD: u8 = 1 << 2;
pub const POKEGEAR_EXPN_CARD: u8 = 1 << 3;

const fn ev(name: &'static str, id: u16, group: FlagGroup) -> FlagSpec {
    FlagSpec::new(name, id, EVENT_FLAGS_BASE + id / 8, (id % 8) as u8, group)
}

/// Named English Crystal 1.1 event flags covering Episode 1, Johto through
/// Hall of Fame, and Kanto through Red (`docs/roads.md`).
pub const CRYSTAL_FLAGS: &[FlagSpec] = &[
    // Field moves and early story / existing `Story` fields.
    ev("got_hm01_cut", 0x10, FlagGroup::FieldMove),
    ev("got_hm02_fly", 17, FlagGroup::FieldMove),
    ev("got_hm03_surf", 18, FlagGroup::FieldMove),
    ev("got_hm04_strength", 19, FlagGroup::FieldMove),
    ev("got_hm06_whirlpool", 21, FlagGroup::FieldMove),
    ev("gave_mystery_egg", 0x1f, FlagGroup::MainStory),
    ev("gave_secretpotion_to_jasmine", 32, FlagGroup::MainStory),
    ev("cleared_radio_tower", 33, FlagGroup::RocketAndRadio),
    ev("cleared_rocket_hideout", 34, FlagGroup::RocketAndRadio),
    ev("got_secretpotion", 35, FlagGroup::MainStory),
    ev("got_ss_ticket", 36, FlagGroup::Kanto),
    ev("used_card_key", 37, FlagGroup::RocketAndRadio),
    ev("herded_farfetchd", 0x29, FlagGroup::MainStory),
    ev("cleared_sudowoodo", 42, FlagGroup::MainStory),
    ev("cleared_slowpoke_well", 0x2b, FlagGroup::MainStory),
    ev("got_togepi_egg", 0x2d, FlagGroup::MainStory),
    ev("first_trip_ss_aqua", 49, FlagGroup::Kanto),
    ev("lost_girl_found", 50, FlagGroup::Kanto),
    ev("jasmine_asked_for_medicine", 55, FlagGroup::MainStory),
    ev("entered_hall_of_fame", 68, FlagGroup::EliteFour),
    ev("radio_tower_takeover", 73, FlagGroup::RocketAndRadio),
    ev("got_card_key", 74, FlagGroup::RocketAndRadio),
    ev("got_tm08_rock_smash", 75, FlagGroup::Optional),
    ev("got_bicycle", 91, FlagGroup::Optional),
    ev("got_squirtbottle", 92, FlagGroup::MainStory),
    ev("got_tm02_headbutt", 0x5f, FlagGroup::Optional),
    ev("lance_agreed_to_help", 96, FlagGroup::RocketAndRadio),
    ev("released_beasts", 123, FlagGroup::MainStory),
    // Kanto power plant chain.
    ev("returned_machine_part", 201, FlagGroup::Kanto),
    ev("power_plant_manager", 202, FlagGroup::Kanto),
    ev("restored_power_to_kanto", 205, FlagGroup::Kanto),
    ev("found_machine_part", 251, FlagGroup::Kanto),
    // Rocket Hideout passwords and doors.
    ev("rocket_murkrow_password", 767, FlagGroup::RocketAndRadio),
    ev("rocket_b2f_door_open", 768, FlagGroup::RocketAndRadio),
    ev("rocket_password_1", 769, FlagGroup::RocketAndRadio),
    ev("rocket_password_2", 770, FlagGroup::RocketAndRadio),
    ev("rocket_b3f_office_open", 771, FlagGroup::RocketAndRadio),
    // Johto late game and Elite Four.
    ev("beat_clair", 1220, FlagGroup::Boss),
    ev("beat_elite_4_will", 1464, FlagGroup::EliteFour),
    ev("beat_elite_4_koga", 1465, FlagGroup::EliteFour),
    ev("beat_elite_4_bruno", 1466, FlagGroup::EliteFour),
    ev("beat_elite_4_karen", 1467, FlagGroup::EliteFour),
    ev("beat_champion_lance", 1468, FlagGroup::EliteFour),
    ev("got_hm07_waterfall", 1672, FlagGroup::FieldMove),
    ev("kurt_left_for_well", 0x6fa, FlagGroup::MainStory),
    ev("crossed_ice_path", 1802, FlagGroup::MainStory),
    // Post-game Kanto and Red.
    ev("mt_silver_open", 1871, FlagGroup::Kanto),
    ev("snorlax_gone", 1872, FlagGroup::Kanto),
    ev("beat_red", 1890, FlagGroup::Boss),
];

/// Read named Crystal story facts, both badge bytes, Pokegear flags, Indigo
/// fly unlock, and weekday from a single WRAM snapshot.
pub fn read_story_facts_snapshot(memory: &Snapshot) -> StoryFacts {
    let flags = read_flag_table(CRYSTAL_FLAGS, |addr| Some(memory.byte(addr)));
    let indigo_addr = VISITED_SPAWNS_ADDR + SPAWN_INDIGO_INDEX / 8;
    let indigo_bit = (SPAWN_INDIGO_INDEX % 8) as u8;
    StoryFacts {
        flags,
        johto_badges: Some(memory.byte(JOHTO_BADGES_ADDR)),
        kanto_badges: Some(memory.byte(KANTO_BADGES_ADDR)),
        pokegear_flags: Some(memory.byte(POKEGEAR_FLAGS_ADDR)),
        indigo_fly_unlocked: Some((memory.byte(indigo_addr) & (1 << indigo_bit)) != 0),
        weekday: Weekday::from_crystal_byte(memory.byte(CUR_DAY_ADDR)),
    }
}

/// Read all story facts across two consecutive frames, keeping only values
/// that agreed across both frames. Any disagreeing or invalid field is `None`.
pub fn read_story_facts(previous: &Snapshot, current: &Snapshot) -> StoryFacts {
    let prev = read_story_facts_snapshot(previous);
    let curr = read_story_facts_snapshot(current);
    let mut flags = std::collections::BTreeMap::new();
    for (name, value) in curr.flags {
        if prev.flags.get(&name) == Some(&value) {
            flags.insert(name, value);
        }
    }
    fn agree<T: PartialEq>(a: Option<T>, b: Option<T>) -> Option<T> {
        if a == b { a } else { None }
    }
    StoryFacts {
        flags,
        johto_badges: agree(prev.johto_badges, curr.johto_badges),
        kanto_badges: agree(prev.kanto_badges, curr.kanto_badges),
        pokegear_flags: agree(prev.pokegear_flags, curr.pokegear_flags),
        indigo_fly_unlocked: agree(prev.indigo_fly_unlocked, curr.indigo_fly_unlocked),
        weekday: agree(prev.weekday, curr.weekday),
    }
}

/// Verify that every field in the legacy 7-flag `Story` agrees with the
/// expanded `StoryFacts` table (when present in `facts`).
pub fn verify_story_agreement(story: &Story, facts: &StoryFacts) -> Result<()> {
    let pairs = [
        ("gave_mystery_egg", story.gave_mystery_egg),
        ("got_togepi_egg", story.got_togepi_egg),
        ("kurt_left_for_well", story.kurt_left_for_well),
        ("cleared_slowpoke_well", story.cleared_slowpoke_well),
        ("herded_farfetchd", story.herded_farfetchd),
        ("got_hm01_cut", story.got_hm_cut),
        ("got_tm02_headbutt", story.got_tm_headbutt),
    ];
    for (name, expected) in pairs {
        if let Some(actual) = facts.flag(name)
            && actual != expected
        {
            return Err(format!(
                "Story flag {name} disagrees: Story={expected}, StoryFacts={actual}"
            )
            .into());
        }
    }
    Ok(())
}

fn read_pair_pocket(
    memory: &Snapshot,
    count_addr: u16,
    entries_addr: u16,
    max_entries: usize,
    label: &str,
) -> Result<Vec<ItemCount>> {
    let count = usize::from(memory.byte(count_addr));
    if count > max_entries {
        return Err(format!("{label} pocket count {count} exceeds {max_entries}").into());
    }
    let slice = memory.slice(entries_addr, max_entries * 2 + 1);
    if slice[count * 2] != 0xff {
        return Err(format!("{label} pocket missing terminator at count {count}").into());
    }
    let mut items = Vec::with_capacity(count);
    for pair in slice[..count * 2].as_chunks::<2>().0 {
        if pair[0] == 0 || pair[0] == 0xff || pair[1] == 0 || pair[1] > 99 {
            return Err(format!("{label} pocket contains invalid entry").into());
        }
        items.push(ItemCount {
            item: pair[0],
            count: pair[1],
        });
    }
    Ok(items)
}

fn read_key_items_pocket(memory: &Snapshot) -> Result<Vec<u8>> {
    let count = usize::from(memory.byte(NUM_KEY_ITEMS_ADDR));
    if count > MAX_KEY_ITEMS {
        return Err(format!("key items pocket count {count} exceeds {MAX_KEY_ITEMS}").into());
    }
    let slice = memory.slice(KEY_ITEMS_ADDR, MAX_KEY_ITEMS + 1);
    if slice[count] != 0xff || slice[..count].iter().any(|&item| item == 0 || item == 0xff) {
        return Err("key items pocket terminator or entry invalid".into());
    }
    Ok(slice[..count].to_vec())
}

fn read_tm_hm_pocket(memory: &Snapshot) -> Result<Vec<ItemCount>> {
    let bytes = memory.slice(TMS_HMS_ADDR, NUM_TMS_HMS);
    let mut owned = Vec::new();
    for (index, &count) in bytes.iter().enumerate() {
        let max_count = if index < NUM_TMS { 99 } else { 1 };
        if count > max_count {
            return Err(
                format!("TM/HM slot {} count {count} exceeds {max_count}", index + 1).into(),
            );
        }
        if count > 0 {
            owned.push(ItemCount {
                item: (index + 1) as u8,
                count,
            });
        }
    }
    Ok(owned)
}

fn stable_pocket<T: PartialEq>(a: Result<T>, b: Result<T>) -> Option<T> {
    match (a, b) {
        (Ok(first), Ok(second)) if first == second => Some(second),
        _ => None,
    }
}

/// Read all four Crystal pockets independently across two consecutive frames.
/// A torn or invalid pocket reports `None` without hiding the other three.
pub fn read_pockets(previous: &Snapshot, current: &Snapshot) -> Pockets {
    Pockets {
        items: stable_pocket(
            read_pair_pocket(previous, NUM_ITEMS_ADDR, ITEMS_ADDR, MAX_ITEMS, "items"),
            read_pair_pocket(current, NUM_ITEMS_ADDR, ITEMS_ADDR, MAX_ITEMS, "items"),
        ),
        key_items: stable_pocket(
            read_key_items_pocket(previous),
            read_key_items_pocket(current),
        ),
        balls: stable_pocket(
            read_pair_pocket(previous, NUM_BALLS_ADDR, BALLS_ADDR, MAX_BALLS, "balls"),
            read_pair_pocket(current, NUM_BALLS_ADDR, BALLS_ADDR, MAX_BALLS, "balls"),
        ),
        tm_hms: stable_pocket(read_tm_hm_pocket(previous), read_tm_hm_pocket(current)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::observe::{SNAPSHOT_BYTES, WRAM_START};
    use std::collections::BTreeSet;

    fn snapshot(edit: impl Fn(&mut dyn FnMut(u16, &[u8]))) -> Snapshot {
        let mut bytes = vec![0u8; SNAPSHOT_BYTES];
        let mut set = |addr: u16, values: &[u8]| {
            let offset = usize::from(addr - WRAM_START);
            bytes[offset..offset + values.len()].copy_from_slice(values);
        };
        set(ITEMS_ADDR, &[0xff]);
        set(KEY_ITEMS_ADDR, &[0xff]);
        set(BALLS_ADDR, &[0xff]);
        edit(&mut set);
        Snapshot::new(bytes).unwrap()
    }

    #[test]
    fn flag_table_has_unique_names_and_valid_addresses() {
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for spec in CRYSTAL_FLAGS {
            assert!(names.insert(spec.name), "duplicate name {}", spec.name);
            assert!(ids.insert(spec.id), "duplicate id {}", spec.id);
            assert!(spec.bit < 8);
            assert_eq!(spec.address, EVENT_FLAGS_BASE + spec.id / 8);
            assert_eq!(spec.bit, (spec.id % 8) as u8);
        }
        // Spot-check key addresses against docs/roads.md.
        let find = |name: &str| CRYSTAL_FLAGS.iter().find(|spec| spec.name == name).unwrap();
        assert_eq!(
            (find("got_hm01_cut").address, find("got_hm01_cut").bit),
            (0xda74, 0)
        );
        assert_eq!(
            (find("got_hm02_fly").address, find("got_hm02_fly").bit),
            (0xda74, 1)
        );
        assert_eq!(
            (find("got_hm03_surf").address, find("got_hm03_surf").bit),
            (0xda74, 2)
        );
        assert_eq!(
            (
                find("got_hm04_strength").address,
                find("got_hm04_strength").bit
            ),
            (0xda74, 3)
        );
        assert_eq!(
            (
                find("got_hm06_whirlpool").address,
                find("got_hm06_whirlpool").bit
            ),
            (0xda74, 5)
        );
        assert_eq!(
            (
                find("got_squirtbottle").address,
                find("got_squirtbottle").bit
            ),
            (0xda7d, 4)
        );
        assert_eq!(
            (
                find("cleared_sudowoodo").address,
                find("cleared_sudowoodo").bit
            ),
            (0xda77, 2)
        );
        assert_eq!(
            (find("released_beasts").address, find("released_beasts").bit),
            (0xda81, 3)
        );
        assert_eq!(
            (
                find("entered_hall_of_fame").address,
                find("entered_hall_of_fame").bit
            ),
            (0xda7a, 4)
        );
        assert_eq!(
            (
                find("got_hm07_waterfall").address,
                find("got_hm07_waterfall").bit
            ),
            (0xdb43, 0)
        );
        assert_eq!(
            (find("beat_red").address, find("beat_red").bit),
            (0xdb5e, 2)
        );
        assert_eq!(
            (
                find("kurt_left_for_well").address,
                find("kurt_left_for_well").bit
            ),
            (0xdb51, 2)
        );
    }

    #[test]
    fn reads_all_four_pockets_badges_weekday_and_disagreeing_frames() {
        let a = snapshot(|set| {
            set(JOHTO_BADGES_ADDR, &[JOHTO_BADGE_ZEPHYR | JOHTO_BADGE_HIVE]);
            set(KANTO_BADGES_ADDR, &[KANTO_BADGE_BOULDER]);
            set(
                POKEGEAR_FLAGS_ADDR,
                &[POKEGEAR_RADIO_CARD | POKEGEAR_EXPN_CARD],
            );
            set(VISITED_SPAWNS_ADDR + 1, &[1 << 5]);
            set(CUR_DAY_ADDR, &[2]); // Tuesday
            set(NUM_ITEMS_ADDR, &[2]);
            set(ITEMS_ADDR, &[0x14, 3, 0x0d, 1, 0xff]);
            set(NUM_KEY_ITEMS_ADDR, &[1]);
            set(KEY_ITEMS_ADDR, &[0x45, 0xff]);
            set(NUM_BALLS_ADDR, &[1]);
            set(BALLS_ADDR, &[0x04, 5, 0xff]);
            set(TMS_HMS_ADDR + 1, &[2]); // TM02 x2
            set(TMS_HMS_ADDR + 50, &[1]); // HM01 x1
            // Set `entered_hall_of_fame` (0xda7a bit 4) and `got_hm01_cut` (0xda74 bit 0).
            set(0xda7a, &[1 << 4]);
            set(0xda74, &[1 << 0]);
        });
        let facts = read_story_facts(&a, &a);
        assert_eq!(facts.johto_badges, Some(0x03));
        assert_eq!(facts.kanto_badges, Some(0x01));
        assert_eq!(facts.total_badges(), Some(3));
        assert_eq!(facts.indigo_fly_unlocked, Some(true));
        assert_eq!(facts.weekday, Some(Weekday::Tuesday));
        assert_eq!(facts.flag("entered_hall_of_fame"), Some(true));
        assert_eq!(facts.flag("got_hm01_cut"), Some(true));
        assert_eq!(facts.flag("beat_red"), Some(false));

        let pockets = read_pockets(&a, &a);
        assert_eq!(pockets.item_count(0x14), Some(3));
        assert_eq!(pockets.has_key_item(0x45), Some(true));
        assert_eq!(pockets.ball_count(0x04), Some(5));
        assert_eq!(pockets.tm_hm_count(2), Some(2));
        assert_eq!(pockets.tm_hm_count(51), Some(1));
        assert_eq!(pockets.tm_hm_count(1), Some(0));

        // Torn HM count (2 > 1) invalidates only tm_hms, not the other pockets.
        let bad_tm = snapshot(|set| {
            set(NUM_ITEMS_ADDR, &[1]);
            set(ITEMS_ADDR, &[0x14, 1, 0xff]);
            set(TMS_HMS_ADDR + 50, &[2]);
            set(CUR_DAY_ADDR, &[9]);
        });
        let partial = read_pockets(&bad_tm, &bad_tm);
        assert_eq!(partial.item_count(0x14), Some(1));
        assert_eq!(partial.tm_hms, None);
        assert_eq!(read_story_facts(&bad_tm, &bad_tm).weekday, None);

        // Disagreement between consecutive frames marks only that field unread.
        let changed = snapshot(|set| {
            set(JOHTO_BADGES_ADDR, &[JOHTO_BADGE_ZEPHYR]);
            set(KANTO_BADGES_ADDR, &[KANTO_BADGE_BOULDER]);
        });
        let split = read_story_facts(&a, &changed);
        assert_eq!(split.johto_badges, None);
        assert_eq!(split.kanto_badges, Some(0x01));
    }

    #[test]
    fn verify_story_agreement_matches_legacy_story() {
        let a = snapshot(|set| {
            set(0xda74, &[1 << 0]); // got_hm01_cut
            set(0xda75, &[1 << 7]); // gave_mystery_egg
            set(0xda77, &[(1 << 1) | (1 << 3) | (1 << 5)]);
            set(0xda7d, &[1 << 7]); // got_tm02_headbutt
            set(0xdb51, &[1 << 2]); // kurt_left_for_well
        });
        let facts = read_story_facts(&a, &a);
        let story = Story {
            gave_mystery_egg: true,
            got_togepi_egg: true,
            kurt_left_for_well: true,
            cleared_slowpoke_well: true,
            herded_farfetchd: true,
            got_hm_cut: true,
            got_tm_headbutt: true,
            farfetchd_position: 0,
        };
        assert!(verify_story_agreement(&story, &facts).is_ok());

        let mut bad = story;
        bad.got_hm_cut = false;
        assert!(verify_story_agreement(&bad, &facts).is_err());
    }
}

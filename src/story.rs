//! Game-neutral story fact, badge, weekday, pocket, and status contracts.
//!
//! Specific game adapters (such as `game::crystal_facts` for Crystal 1.1, and
//! future Gen 3 adapters) supply factual address-and-bit tables. Every unread
//! or unvalidated field is `None` ("not yet"), never `false` or `0`.

use crate::observation::ItemCount;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Logical category of a story event flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagGroup {
    MainStory,
    FieldMove,
    Boss,
    RocketAndRadio,
    EliteFour,
    Kanto,
    Optional,
}

/// Factual address and bit descriptor for one boolean event flag.
///
/// For Game Boy games `address` is a WRAM address (for example `0xda74`). For
/// Gen 3 adapters it may be an offset relative to a save block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagSpec {
    pub name: &'static str,
    pub id: u16,
    pub address: u16,
    pub bit: u8,
    pub group: FlagGroup,
}

impl FlagSpec {
    pub const fn new(name: &'static str, id: u16, address: u16, bit: u8, group: FlagGroup) -> Self {
        Self {
            name,
            id,
            address,
            bit,
            group,
        }
    }
}

/// Day of the week reported by games with a real-time clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Sunday,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
}

impl Weekday {
    /// Decode Crystal's `wCurDay` value (`0 = Sunday` through `6 = Saturday`).
    /// Any other byte is unread (`None`), never wrapped.
    pub const fn from_crystal_byte(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Sunday),
            1 => Some(Self::Monday),
            2 => Some(Self::Tuesday),
            3 => Some(Self::Wednesday),
            4 => Some(Self::Thursday),
            5 => Some(Self::Friday),
            6 => Some(Self::Saturday),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sunday => "Sunday",
            Self::Monday => "Monday",
            Self::Tuesday => "Tuesday",
            Self::Wednesday => "Wednesday",
            Self::Thursday => "Thursday",
            Self::Friday => "Friday",
            Self::Saturday => "Saturday",
        }
    }
}

/// Decoded non-volatile status condition for a party or battle Pokemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusCondition {
    Healthy,
    Asleep { turns: u8 },
    Poisoned,
    Burned,
    Frozen,
    Paralyzed,
    Other(u8),
}

/// Decode a Gen 2 status byte (bits 0..=2 sleep turns, bit 3 poison, bit 4
/// burn, bit 5 freeze, bit 6 paralysis).
pub const fn decode_gen2_status(byte: u8) -> StatusCondition {
    if byte == 0 {
        return StatusCondition::Healthy;
    }
    let sleep = byte & 0x07;
    if byte & !0x07 == 0 {
        return StatusCondition::Asleep { turns: sleep };
    }
    match byte {
        0x08 => StatusCondition::Poisoned,
        0x10 => StatusCondition::Burned,
        0x20 => StatusCondition::Frozen,
        0x40 => StatusCondition::Paralyzed,
        other => StatusCondition::Other(other),
    }
}

/// Full bag pockets where each pocket is independently `Option`.
///
/// `None` means the pocket was not read or failed structural/stability checks.
/// `Some(vec![])` means the pocket was read and verified empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pockets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<ItemCount>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_items: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balls: Option<Vec<ItemCount>>,
    /// Owned TMs (`item` 1..=50) and HMs (`item` 51..=57) with positive counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tm_hms: Option<Vec<ItemCount>>,
}

impl Pockets {
    pub fn item_count(&self, item: u8) -> Option<u8> {
        let list = self.items.as_ref()?;
        Some(
            list.iter()
                .filter(|stack| stack.item == item)
                .fold(0u8, |total, stack| total.saturating_add(stack.count)),
        )
    }

    pub fn has_key_item(&self, item: u8) -> Option<bool> {
        Some(self.key_items.as_ref()?.contains(&item))
    }

    pub fn ball_count(&self, item: u8) -> Option<u8> {
        let list = self.balls.as_ref()?;
        Some(
            list.iter()
                .filter(|stack| stack.item == item)
                .fold(0u8, |total, stack| total.saturating_add(stack.count)),
        )
    }

    /// Count of a TM (`slot` 1..=50) or HM (`slot` 51..=57). Returns `None`
    /// when the TM/HM pocket is unread.
    pub fn tm_hm_count(&self, slot: u8) -> Option<u8> {
        let list = self.tm_hms.as_ref()?;
        Some(
            list.iter()
                .filter(|stack| stack.item == slot)
                .fold(0u8, |total, stack| total.saturating_add(stack.count)),
        )
    }
}

/// Named story facts, region badge bytes, and clock weekday for one snapshot.
///
/// Any flag name absent from `flags` is unread (`None`), never `false`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryFacts {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub flags: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub johto_badges: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kanto_badges: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pokegear_flags: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indigo_fly_unlocked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekday: Option<Weekday>,
}

impl StoryFacts {
    /// Read one named flag. Absence means unread (`None`), never `false`.
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.flags.get(name).copied()
    }

    /// Returns `Some(true)` only if every named flag is read and set,
    /// `Some(false)` if every named flag is read and at least one is clear,
    /// and `None` if any named flag is unread.
    pub fn all_known(&self, names: &[&str]) -> Option<bool> {
        let mut all_true = true;
        for name in names {
            let value = self.flag(name)?;
            all_true &= value;
        }
        Some(all_true)
    }

    /// Total obtained badges across both regions when both badge bytes are known.
    pub fn total_badges(&self) -> Option<u32> {
        Some(self.johto_badges?.count_ones() + self.kanto_badges?.count_ones())
    }
}

/// Read every flag in `specs` using a caller-supplied byte reader.
///
/// Any spec whose `bit >= 8` is skipped so malformed descriptors never panic.
pub fn read_flag_table(
    specs: &[FlagSpec],
    mut read_byte: impl FnMut(u16) -> Option<u8>,
) -> BTreeMap<String, bool> {
    let mut flags = BTreeMap::new();
    for spec in specs {
        if spec.bit >= 8 {
            continue;
        }
        if let Some(byte) = read_byte(spec.address) {
            flags.insert(spec.name.to_owned(), (byte & (1 << spec.bit)) != 0);
        }
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_facts_and_pockets_return_none_never_false_or_zero() {
        let facts = StoryFacts::default();
        assert_eq!(facts.flag("got_hm01_cut"), None);
        assert_eq!(facts.all_known(&["got_hm01_cut"]), None);
        assert_eq!(facts.total_badges(), None);
        assert_eq!(facts.weekday, None);

        let pockets = Pockets::default();
        assert_eq!(pockets.item_count(0x14), None);
        assert_eq!(pockets.has_key_item(0x45), None);
        assert_eq!(pockets.ball_count(0x04), None);
        assert_eq!(pockets.tm_hm_count(1), None);

        let empty_read = Pockets {
            items: Some(Vec::new()),
            key_items: Some(Vec::new()),
            balls: Some(Vec::new()),
            tm_hms: Some(Vec::new()),
        };
        assert_eq!(empty_read.item_count(0x14), Some(0));
        assert_eq!(empty_read.has_key_item(0x45), Some(false));
        assert_eq!(empty_read.ball_count(0x04), Some(0));
        assert_eq!(empty_read.tm_hm_count(1), Some(0));
    }

    #[test]
    fn weekday_and_status_decode_strictly() {
        assert_eq!(Weekday::from_crystal_byte(0), Some(Weekday::Sunday));
        assert_eq!(Weekday::from_crystal_byte(6), Some(Weekday::Saturday));
        assert_eq!(Weekday::from_crystal_byte(7), None);
        assert_eq!(Weekday::from_crystal_byte(255), None);

        assert_eq!(decode_gen2_status(0), StatusCondition::Healthy);
        assert_eq!(decode_gen2_status(3), StatusCondition::Asleep { turns: 3 });
        assert_eq!(decode_gen2_status(0x08), StatusCondition::Poisoned);
        assert_eq!(decode_gen2_status(0x10), StatusCondition::Burned);
        assert_eq!(decode_gen2_status(0x20), StatusCondition::Frozen);
        assert_eq!(decode_gen2_status(0x40), StatusCondition::Paralyzed);
        assert_eq!(decode_gen2_status(0x88), StatusCondition::Other(0x88));
    }

    #[test]
    fn read_flag_table_handles_missing_bytes_and_bad_bits() {
        let specs = [
            FlagSpec::new("a", 1, 0x10, 0, FlagGroup::MainStory),
            FlagSpec::new("b", 2, 0x10, 7, FlagGroup::MainStory),
            FlagSpec::new("missing", 3, 0x20, 0, FlagGroup::Optional),
            FlagSpec::new("bad_bit", 4, 0x10, 8, FlagGroup::Optional),
        ];
        let map = read_flag_table(&specs, |addr| (addr == 0x10).then_some(0x80));
        assert_eq!(map.get("a"), Some(&false));
        assert_eq!(map.get("b"), Some(&true));
        assert_eq!(map.get("missing"), None);
        assert_eq!(map.get("bad_bit"), None);
    }
}

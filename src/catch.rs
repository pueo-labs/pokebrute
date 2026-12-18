//! Throwing Poke Balls in a Yellow wild battle.
//!
//! This is the co-player's catch policy: open ITEM, choose a Poke Ball, and
//! repeat until the Pokemon is caught, the balls run out, or the battle
//! ends. It never chooses FIGHT or RUN. The bag and the party are read
//! before every A, and an unread bag is not a reason to throw.

use crate::{
    Result,
    observation::{BattleKind, Observation, Scene},
    protocol::Segment,
    routine::{A, B, DOWN, Driver, LEFT},
};

/// How a catch attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The party has one more Pokemon, with the wild one's species and DVs.
    Caught,
    /// The battle ended and the party did not gain that Pokemon.
    Gone,
    /// No Poke Ball is left. The battle is still open.
    NoBalls,
    /// The party has six. A catch would go to a box.
    PartyFull,
    /// The bag, the party, or the item list was not read.
    Unreadable,
    /// The lead has no HP left. The battle is still open.
    Fainted,
}

/// One button in the catch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Press(u8),
    /// A on ITEM or on a ball row. The bag and party are checked first.
    Confirm,
    /// DOWN in the item list: the next row.
    NextRow,
}

/// Ball names Yellow's bag can list. The accented letter is not read, so
/// the plainest ball is matched by its first three letters.
fn is_ball(row: &str) -> bool {
    let name = row.split('×').next().unwrap_or(row).trim();
    let Some(kind) = name.strip_suffix("BALL") else {
        return false;
    };
    let kind = kind.trim_end();
    ["MASTER", "ULTRA", "GREAT"].contains(&kind)
        || (kind.starts_with("POK") && kind.chars().count() <= 4)
}

/// Decide the next button from the cursor row. Yellow's battle menu is
/// FIGHT and the party entry above ITEM and RUN. A cursor on any other row
/// is the item list.
pub fn next_move(cursor_line: Option<&str>) -> Move {
    let Some(marked) = cursor_line.and_then(|line| line.split('▶').nth(1)) else {
        return Move::Press(B);
    };
    let on_top_row = cursor_line.is_some_and(|line| line.contains("FIGHT"));
    if marked.starts_with("ITEM") {
        Move::Confirm
    } else if marked.starts_with("FIGHT") {
        Move::Press(DOWN)
    } else if marked.starts_with("RUN") || on_top_row {
        Move::Press(LEFT)
    } else if ["YES", "NO"]
        .iter()
        .any(|entry| marked.trim_end() == *entry)
    {
        // The nickname question. B answers NO.
        Move::Press(B)
    } else if is_ball(marked) {
        Move::Confirm
    } else if marked.starts_with("CANCEL") {
        Move::Press(B)
    } else {
        Move::NextRow
    }
}

/// Rows to pass in the item list before it is called unreadable. The bag
/// holds twenty stacks.
const ROW_LIMIT: u8 = 24;
const AFTER_BATTLE_LIMIT: u32 = 400;

fn press(keys: u8) -> [Segment; 2] {
    [
        Segment { keys, frames: 4 },
        Segment {
            keys: 0,
            frames: 12,
        },
    ]
}

fn balls(observation: &Observation) -> Option<u32> {
    observation
        .bag
        .as_ref()
        .map(|bag| bag.balls.iter().map(|stack| u32::from(stack.count)).sum())
}

/// Throw balls at the wild Pokemon in the open battle. Fails only when the
/// frame budget ends.
pub fn throw(driver: &mut impl Driver, budget: u64) -> Result<(Observation, End)> {
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut wanted = None;
    let mut before = None;
    let mut rows = 0u8;
    let mut after = 0u32;
    loop {
        if driver.frames() >= limit {
            return Err(format!("The catch did not end within {budget} frames").into());
        }
        if observation.scene == Scene::Unknown {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        }
        if observation.scene != Scene::Battle {
            if observation.scene == Scene::Overworld
                && let (Some(party), Some((species, dvs)), Some(count)) =
                    (observation.party.as_ref(), wanted, before)
            {
                let caught = party.len() == count + 1
                    && party
                        .last()
                        .is_some_and(|last| last.species_index == species && last.dvs == dvs);
                return Ok((observation, if caught { End::Caught } else { End::Gone }));
            }
            after += 1;
            if after >= AFTER_BATTLE_LIMIT {
                return Ok((observation, End::Unreadable));
            }
            // The Pokedex page and the nickname question follow a catch.
            observation = if observation.scene == Scene::Overworld {
                driver.run(&[Segment { keys: 0, frames: 8 }])?
            } else {
                driver.run(&press(B))?
            };
            continue;
        }
        let Some(battle) = observation.battle.as_ref() else {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        };
        if battle.kind != BattleKind::Wild {
            return Ok((observation, End::Unreadable));
        }
        if battle.player.hp == 0 {
            return Ok((observation, End::Fainted));
        }
        if wanted.is_none() {
            wanted = Some((battle.opponent.species_index, battle.opponent.dvs));
            before = observation.party.as_ref().map(Vec::len);
        }
        let cursor = observation
            .menu
            .as_ref()
            .map(|menu| menu.cursor_line.as_str());
        let keys = match next_move(cursor) {
            Move::Press(keys) => {
                if keys != B {
                    rows = 0;
                }
                keys
            }
            Move::Confirm => {
                match balls(&observation) {
                    Some(0) => return Ok((observation, End::NoBalls)),
                    Some(_) => {}
                    None => return Ok((observation, End::Unreadable)),
                }
                match observation.party.as_ref().map(Vec::len) {
                    Some(count) if count >= 6 => return Ok((observation, End::PartyFull)),
                    Some(_) => {}
                    None => return Ok((observation, End::Unreadable)),
                }
                A
            }
            Move::NextRow => {
                rows += 1;
                if rows > ROW_LIMIT {
                    return Ok((observation, End::Unreadable));
                }
                DOWN
            }
        };
        observation = driver.run(&press(keys))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Script, battle, mon, overworld};

    const MENU: [&str; 2] = ["▶FIGHT PKMN", " ITEM  RUN"];
    const ON_ITEM: [&str; 2] = ["FIGHT PKMN", "▶ITEM  RUN"];

    #[test]
    fn a_catch_uses_a_ball_and_counts_only_a_new_party_member() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let before = overworld(vec![lead.clone()], 2);
        let mut after = overworld(vec![lead.clone(), wild.clone()], 0);
        after.scene = Scene::Overworld;
        let mut script = Script::new(
            [
                battle(&before, wild.clone(), &MENU),
                battle(&before, wild.clone(), &ON_ITEM),
                battle(&before, wild.clone(), &["▶POTION", " POK  BALL"]),
                battle(&before, wild.clone(), &[" POTION", "▶POK  BALL"]),
                // The first ball fails and the menu comes back.
                battle(
                    &overworld(vec![lead.clone()], 1),
                    wild.clone(),
                    &["Darn! The POKéMON", "broke free!"],
                ),
                battle(&overworld(vec![lead.clone()], 1), wild.clone(), &ON_ITEM),
                battle(
                    &overworld(vec![lead.clone()], 1),
                    wild.clone(),
                    &[" POTION", "▶POK  BALL"],
                ),
                battle(
                    &overworld(vec![lead.clone()], 0),
                    wild.clone(),
                    &["All right!", "PIDGEY was caught!"],
                ),
            ],
            after,
        );
        let (_, end) = throw(&mut script, 10_000).unwrap();
        assert_eq!(end, End::Caught);
        // DOWN to ITEM, A, DOWN past the Potion, A on the ball, B on the
        // text, A on ITEM, A on the ball, B on the text. No FIGHT, no RUN.
        assert_eq!(script.presses, vec![DOWN, A, DOWN, A, B, A, A, B]);
    }

    #[test]
    fn a_catch_stops_before_a_button_without_a_ball_a_slot_or_a_read_bag() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let cases = [
            (overworld(vec![lead.clone()], 0), End::NoBalls),
            (overworld(vec![lead.clone(); 6], 5), End::PartyFull),
            (
                {
                    let mut unread = overworld(vec![lead.clone()], 5);
                    unread.bag = None;
                    unread
                },
                End::Unreadable,
            ),
        ];
        for (base, expected) in cases {
            let open = battle(&base, wild.clone(), &ON_ITEM);
            let mut script = Script::new([open.clone()], open);
            let (left, end) = throw(&mut script, 10_000).unwrap();
            assert_eq!(end, expected);
            assert!(script.presses.is_empty(), "{expected:?}");
            // The battle is still open for the player.
            assert_eq!(left.scene, Scene::Battle);
        }
    }

    #[test]
    fn a_fainted_lead_or_a_battle_that_just_ends_is_not_a_catch() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead.clone()], 3);
        let mut down = battle(&base, wild.clone(), &MENU);
        down.battle.as_mut().unwrap().player.hp = 0;
        let mut script = Script::new([down.clone()], down);
        assert_eq!(throw(&mut script, 10_000).unwrap().1, End::Fainted);
        assert!(script.presses.is_empty());

        // The battle ends and the party is unchanged.
        let mut script = Script::new([battle(&base, wild.clone(), &MENU)], base.clone());
        assert_eq!(throw(&mut script, 10_000).unwrap().1, End::Gone);

        // A list with no ball row is given up on, not walked forever.
        let stuck = battle(&base, wild, &["▶POTION"]);
        let mut script = Script::new([stuck.clone()], stuck);
        assert_eq!(throw(&mut script, 100_000).unwrap().1, End::Unreadable);
        assert!(script.presses.iter().all(|key| *key == DOWN));
    }

    #[test]
    fn the_catch_only_ever_heads_for_item_and_a_ball() {
        let go = |line: &str| next_move(Some(line));
        assert_eq!(go("▶FIGHT PKMN"), Move::Press(DOWN));
        assert_eq!(go("FIGHT▶PKMN"), Move::Press(LEFT));
        assert_eq!(go("ITEM ▶RUN"), Move::Press(LEFT));
        assert_eq!(go("▶ITEM  RUN"), Move::Confirm);
        assert_eq!(go("▶POK  BALL ×5"), Move::Confirm);
        assert_eq!(go("▶GREAT BALL"), Move::Confirm);
        assert_eq!(go("▶POTION"), Move::NextRow);
        assert_eq!(go("▶SAFARI BALL"), Move::NextRow);
        assert_eq!(go("▶CANCEL"), Move::Press(B));
        assert_eq!(go("▶YES"), Move::Press(B));
        assert_eq!(next_move(None), Move::Press(B));
        assert_eq!(go("Gotcha!"), Move::Press(B));
    }
}

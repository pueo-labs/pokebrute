//! Throwing Poke Balls in a Yellow wild battle.
//!
//! This is the co-player's catch policy: open ITEM, choose a Poke Ball, and
//! repeat until the Pokemon is caught, the Poke Balls run out, or the battle
//! ends. It never chooses FIGHT or RUN, and it never throws a Great, Ultra,
//! Master, or Safari Ball. The bag and the party are read before every
//! button on a menu, and an unread bag is not a reason to throw.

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
    /// A on ITEM.
    OpenItems,
    /// A on the Poke Ball row.
    Throw,
    /// DOWN in the item list: the next row.
    NextRow,
}

/// The Poke Ball row. The accented letter is not read, so the name is
/// matched by its first three letters. No other ball is thrown.
fn is_poke_ball(row: &str) -> bool {
    let name = row.split('×').next().unwrap_or(row).trim();
    let Some(kind) = name.strip_suffix("BALL") else {
        return false;
    };
    let kind = kind.trim_end();
    kind.starts_with("POK") && kind.chars().count() <= 4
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
        Move::OpenItems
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
    } else if is_poke_ball(marked) {
        Move::Throw
    } else if marked.starts_with("CANCEL") {
        Move::Press(B)
    } else {
        Move::NextRow
    }
}

/// Rows to pass in the item list before it is called unreadable. The bag
/// holds twenty stacks.
const ROW_LIMIT: u8 = 24;
/// Times ITEM is opened without a throw before the list is called
/// unreadable.
const OPEN_LIMIT: u8 = 3;
const AFTER_BATTLE_LIMIT: u32 = 400;

fn press(keys: u8) -> [Segment; 2] {
    [
        Segment {
            keys: u16::from(keys),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 12,
        },
    ]
}

/// Why the next menu button must not be pressed, if anything says so.
fn refusal(observation: &Observation) -> Option<End> {
    match crate::journey::poke_balls(observation) {
        Some(0) => return Some(End::NoBalls),
        Some(_) => {}
        None => return Some(End::Unreadable),
    }
    match observation.party.as_ref().map(Vec::len) {
        Some(count) if count >= 6 => Some(End::PartyFull),
        Some(_) => None,
        None => Some(End::Unreadable),
    }
}

/// Throw balls at the wild Pokemon in the open battle. Fails only when the
/// frame budget ends.
pub fn throw(driver: &mut impl Driver, budget: u64) -> Result<(Observation, End)> {
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut wanted = None;
    let mut before = None;
    let mut rows = 0u8;
    let mut opens = 0u8;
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
            if observation.scene == Scene::Overworld && before.is_none() {
                // No ball was thrown, so nothing was caught.
                return Ok((observation, End::Gone));
            }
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
        }
        let cursor = observation
            .menu
            .as_ref()
            .map(|menu| menu.cursor_line.as_str());
        let next = next_move(cursor);
        // B only advances text or backs out. Every other button is a menu
        // choice, and the bag and the party are read before each one. The
        // check is not made on text, where a ball may still be in the air.
        if next != Move::Press(B)
            && let Some(end) = refusal(&observation)
        {
            return Ok((observation, end));
        }
        let keys = match next {
            Move::Press(keys) => {
                if keys != B {
                    rows = 0;
                }
                keys
            }
            Move::OpenItems => {
                opens += 1;
                if opens > OPEN_LIMIT {
                    return Ok((observation, End::Unreadable));
                }
                A
            }
            Move::Throw => {
                opens = 0;
                // The party as it is before this ball.
                before = observation.party.as_ref().map(Vec::len);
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
            // From the first menu, from ITEM, and from the ball row.
            for menu in [&MENU[..], &ON_ITEM[..], &[" POTION", "▶POK  BALL"][..]] {
                let open = battle(&base, wild.clone(), menu);
                let mut script = Script::new([open.clone()], open);
                let (left, end) = throw(&mut script, 10_000).unwrap();
                assert_eq!(end, expected);
                assert!(script.presses.is_empty(), "{expected:?} on {menu:?}");
                // The battle is still open for the player.
                assert_eq!(left.scene, Scene::Battle);
            }
        }
    }

    #[test]
    fn only_a_poke_ball_is_thrown() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        // A Master Ball and no Poke Ball: nothing is pressed.
        let mut base = overworld(vec![lead.clone()], 0);
        base.bag.as_mut().unwrap().balls =
            vec![crate::observation::ItemCount { item: 1, count: 1 }];
        let open = battle(&base, wild.clone(), &MENU);
        let mut script = Script::new([open.clone()], open);
        assert_eq!(throw(&mut script, 10_000).unwrap().1, End::NoBalls);
        assert!(script.presses.is_empty());

        // A Master Ball above the Poke Ball is passed with DOWN.
        let mut base = overworld(vec![lead], 2);
        base.bag
            .as_mut()
            .unwrap()
            .balls
            .insert(0, crate::observation::ItemCount { item: 1, count: 1 });
        let mut script = Script::new(
            [
                battle(&base, wild.clone(), &ON_ITEM),
                battle(&base, wild.clone(), &["▶MASTER BALL", " POK  BALL"]),
                battle(&base, wild.clone(), &[" MASTER BALL", "▶POK  BALL"]),
            ],
            base.clone(),
        );
        assert_eq!(throw(&mut script, 10_000).unwrap().1, End::Gone);
        assert_eq!(script.presses[..3], [A, DOWN, A]);
    }

    #[test]
    fn a_list_that_keeps_closing_is_given_up_on() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead], 2);
        let mut frames = Vec::new();
        for _ in 0..8 {
            frames.push(battle(&base, wild.clone(), &ON_ITEM));
            frames.push(battle(&base, wild.clone(), &["▶CANCEL"]));
        }
        let last = battle(&base, wild, &ON_ITEM);
        let mut script = Script::new(frames, last);
        let (left, end) = throw(&mut script, 100_000).unwrap();
        assert_eq!(end, End::Unreadable);
        assert_eq!(left.scene, Scene::Battle);
        assert_eq!(
            script.presses.iter().filter(|key| **key == A).count(),
            usize::from(OPEN_LIMIT)
        );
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
        assert_eq!(go("▶ITEM  RUN"), Move::OpenItems);
        assert_eq!(go("▶POK  BALL ×5"), Move::Throw);
        assert_eq!(go("▶GREAT BALL"), Move::NextRow);
        assert_eq!(go("▶MASTER BALL"), Move::NextRow);
        assert_eq!(go("▶POTION"), Move::NextRow);
        assert_eq!(go("▶SAFARI BALL"), Move::NextRow);
        assert_eq!(go("▶CANCEL"), Move::Press(B));
        assert_eq!(go("▶YES"), Move::Press(B));
        assert_eq!(next_move(None), Move::Press(B));
        assert_eq!(go("Gotcha!"), Move::Press(B));
    }
}

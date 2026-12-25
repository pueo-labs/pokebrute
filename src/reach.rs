//! The parts of the `reach` command that need no worker process: what a run
//! starts from, which road it plays, and what is kept and reported at the end.

use crate::{
    Result,
    game::methods::map_key,
    observation::{AREA_HEADBUTT_TREE, AREA_WATER, Observation, Pokemon},
    road::{Kept, Losses, Memory, Run, Settings, Trip, Went},
    rod,
    routine::{Driver, Traced},
    search::{CrystalStarter, SearchDriver},
    tree,
};
use serde_json::{Value, json};
use std::path::Path;

/// What a run starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    /// The save memory the console was switched on with. For a run that goes
    /// on from a checkpoint that is the first save of the run, not today's.
    pub start: Vec<u8>,
    pub settings: Settings,
    pub memory: Memory,
    /// The checkpoint to go to before anything is played.
    pub from: Option<Kept>,
}

impl Opening {
    /// `earlier` is the checkpoint to go on from, `current` reads the save of
    /// the session, and `settings` puts what the player asked for over the
    /// settings the run already had.
    pub fn choose(
        earlier: Option<Kept>,
        current: impl FnOnce() -> Result<Vec<u8>>,
        settings: impl FnOnce(Settings) -> Result<Settings>,
    ) -> Result<Self> {
        Ok(match earlier {
            Some(kept) => Self {
                start: kept.way.start.clone(),
                settings: settings(kept.notes.settings)?,
                memory: kept.notes.memory.clone(),
                from: Some(kept),
            },
            None => Self {
                start: current()?,
                settings: settings(Settings::default())?,
                memory: Memory::default(),
                from: None,
            },
        })
    }

    /// Go to the checkpoint, if there is one, and play to the stop `until`.
    /// Returns what the road remembers there. Does not save, hunt, or seal a
    /// result.
    pub fn play<D: SearchDriver>(
        &self,
        run: &mut Run<'_, D>,
        starter: CrystalStarter,
        until: &str,
        trace: bool,
    ) -> Result<(Observation, Memory)> {
        if let Some(kept) = &self.from {
            run.go_to(kept)?;
        }
        if trace {
            self.road(&mut Traced::new(run), starter, until)
        } else {
            self.road(run, starter, until)
        }
    }

    fn road<D: Driver>(
        &self,
        driver: &mut D,
        starter: CrystalStarter,
        until: &str,
    ) -> Result<(Observation, Memory)> {
        let mut trip = Trip::resume(self.settings, self.memory.clone());
        let on = &mut trip;
        let went = match until {
            "day-care" => crate::egg::reach_day_care_with(driver, starter, on),
            "headbutt" => crate::tree::reach_ilex_forest_with_headbutt_with(driver, starter, on),
            "old-rod" => crate::rod::reach_route_32_with_rod_with(driver, starter, on),
            "poke-balls" => crate::errand::reach_route_29_with_poke_balls_with(driver, starter, on),
            "grass" => crate::search::reach_route_29_with(driver, starter, on),
            _ => Err(format!("No road leads to {until}").into()),
        }?;
        // Without a callback nothing asks for a stop.
        let (Went::Arrived(standing) | Went::Stopped(standing)) = went;
        Ok((standing, trip.memory))
    }

    /// Keep the run in its session and give the whole report: what happened
    /// on it, and what was read as the player stood at the stop and after the
    /// save. The game is saved by now, so a recording that cannot be kept is
    /// reported and does not fail the command.
    pub fn close<D: SearchDriver>(
        &self,
        run: &mut Run<'_, D>,
        memory: &Memory,
        until: &str,
        session: &Path,
        standing: &Observation,
        saved: &Observation,
    ) -> Value {
        let blank = run.game().blank_save();
        let kept = run
            .keep(
                &format!("reach {until}"),
                &self.start,
                self.settings,
                memory,
            )
            .and_then(|kept| Ok((kept.save(session)?, kept)));
        let recording = match kept {
            Ok((directory, kept)) => json!({
                "directory": directory,
                "checkpoint": kept.notes.checkpoint,
                "frames": kept.notes.frames,
                "from_blank_cartridge": kept.way.start == blank,
                // Written down as it was played. Only a replay from power-on
                // shows that it leads here again, and none was made.
                "replayed": false,
            }),
            Err(error) => json!({ "error": error.to_string() }),
        };
        let location = saved.location.as_ref();
        json!({
            "settings": self.settings,
            "losses": run.losses().map(counted),
            "recording": recording,
            "game_id": saved.game_id,
            "map": location.map(|location| &location.map),
            "map_group": location.map(|location| location.map_group),
            "map_id": location.map(|location| location.map_id),
            "x": location.map(|location| location.x),
            "y": location.map(|location| location.y),
            "grass_visible": grass(standing),
            "water_ahead": standing.ahead() == Some(AREA_WATER),
            "tree_ahead": standing.ahead() == Some(AREA_HEADBUTT_TREE),
            "faces_day_care_man": crate::egg::faces_the_man(saved),
            "knows_headbutt": tree::knows(saved, tree::HEADBUTT),
            "registered_item": saved.registered_item,
            "old_rod": rod::has_rod(saved),
            "badges": saved.player.as_ref().map(|player| player.badges),
            "saved": true,
            "poke_balls": crate::errand::poke_balls(saved),
            "party": saved.party.iter().flatten().map(member).collect::<Vec<_>>(),
        })
    }
}

/// The map a stop is on.
fn stop_map(until: &str) -> &'static str {
    match until {
        "day-care" => "DAY_CARE",
        "headbutt" => "ILEX_FOREST",
        "old-rod" => "ROUTE_32",
        _ => "ROUTE_29",
    }
}

/// Fails unless the player is on the map of the stop.
pub fn on_stop_map(until: &str, observation: &Observation) -> Result<()> {
    let map = stop_map(until);
    let location = observation
        .location
        .as_ref()
        .ok_or("No position was read")?;
    let here = location.map_group.map(|group| (group, location.map_id));
    if location.map.as_deref() == Some(map) || (here.is_some() && here == map_key(map)) {
        return Ok(());
    }
    Err(format!("Not on {map} but on {:?}", location.map).into())
}

/// Fails unless the player stands where the stop `until` is meant to end.
pub fn arrived(until: &str, standing: &Observation) -> Result<()> {
    let there = match until {
        "day-care" => crate::egg::faces_the_man(standing),
        "headbutt" => {
            standing.ahead() == Some(AREA_HEADBUTT_TREE)
                && tree::knows(standing, tree::HEADBUTT) == Some(true)
        }
        "old-rod" => {
            standing.ahead() == Some(AREA_WATER) && standing.registered_item == Some(rod::OLD_ROD)
        }
        _ => grass(standing),
    };
    if there && on_stop_map(until, standing).is_ok() {
        return Ok(());
    }
    Err(format!(
        "Stopped before the {until} stop on {} at {:?}",
        stop_map(until),
        standing.location.as_ref().map(|location| {
            (
                location.map.clone(),
                location.map_group,
                location.map_id,
                location.x,
                location.y,
            )
        })
    )
    .into())
}

fn grass(observation: &Observation) -> bool {
    observation
        .map_view
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|row| row.contains(',')))
}

fn member(member: &Pokemon) -> Value {
    json!({
        "species_index": member.species_index,
        "level": member.level,
        "attack": member.dvs.attack,
        "defense": member.dvs.defense,
        "speed": member.dvs.speed,
        "special": member.dvs.special,
    })
}

fn counted(losses: &Losses) -> Value {
    json!({
        "faints": losses.faints,
        "lost_battles": losses.lost_battles,
        "blackouts": losses.blackouts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::blank_save,
        observation::{AREA_BORDER, Facing},
        proof::Inputs,
        protocol::Segment,
        road::tests::{Worker, lost_battle, standing},
        testkit::{Scratch, Script},
    };

    const STEP: [Segment; 1] = [Segment { keys: 1, frames: 4 }];

    /// A memory that is not the one a new run has.
    fn past_the_rod() -> Memory {
        serde_json::from_value(json!({
            "stage": "headbutt",
            "errand_hops": 9,
            "rod": {"hops": 7, "healed": true, "aide_asked": true, "losses": 1, "lost_at": 15},
            "tree": {"hops": 3, "healed": false, "blackouts": 1, "train_to": 18, "checked_in": true},
        }))
        .unwrap()
    }

    const ASKED: Settings = Settings {
        gym_level: 16,
        heal_below_percent: 70,
    };

    #[test]
    fn a_run_that_goes_on_keeps_its_first_save_its_settings_and_its_memory() {
        let first = vec![7; 32];
        let mut worker = Worker::new(&[]);
        let mut run = Run::new(&mut worker);
        run.run(&STEP).unwrap();
        let kept = run.keep("x", &first, ASKED, &past_the_rod()).unwrap();
        let opening = Opening::choose(Some(kept.clone()), || panic!("today's save"), Ok).unwrap();
        assert_eq!(opening.start, first);
        assert_eq!(opening.settings, ASKED);
        assert_eq!(opening.memory, past_the_rod());
        // What is asked for goes over what the run had.
        let higher = |settings| {
            Ok(Settings {
                gym_level: 20,
                ..settings
            })
        };
        let opening =
            Opening::choose(Some(kept.clone()), || panic!("today's save"), higher).unwrap();
        let settings = opening.settings;
        assert_eq!((settings.gym_level, settings.heal_below_percent), (20, 70));
        // A new run starts from the session's save and knows nothing.
        let opening = Opening::choose(None, || Ok(vec![1, 2]), Ok).unwrap();
        assert_eq!(opening.start, [1, 2]);
        assert_eq!(opening.settings, Settings::default());
        assert_eq!(opening.memory, Memory::default());
        assert!(Opening::choose(None, || Err("locked".into()), Ok).is_err());
        assert!(Opening::choose(None, || Ok(vec![]), |_| Err("level".into())).is_err());
    }

    #[test]
    fn the_road_is_played_with_the_settings_and_the_memory_of_the_run() {
        let starter = CrystalStarter::Totodile;
        // The memory: a stop behind this run is refused before any frame.
        let opening = Opening {
            start: Vec::new(),
            settings: Settings::default(),
            memory: past_the_rod(),
            from: None,
        };
        for stop in ["grass", "poke-balls", "old-rod"] {
            let mut driver = Script::new([], standing("ROUTE_32", 11, 60, 20, 100));
            let error = opening.road(&mut driver, starter, stop).unwrap_err();
            let past = format!("already past the {stop} stop");
            assert!(error.to_string().contains(&past), "{error}");
            assert_eq!(driver.frames, 0);
        }
        let mut driver = Script::new([], standing("DAY_CARE", 2, 4, 20, 100));
        let beyond = Opening {
            memory: serde_json::from_value(json!({
                "stage": "day_care",
                "errand_hops": 0,
                "rod": {"hops": 0, "healed": true, "aide_asked": true, "losses": 0, "lost_at": 0},
                "tree": {"hops": 0, "healed": true, "blackouts": 0, "train_to": 0, "checked_in": true},
            }))
            .unwrap(),
            ..opening.clone()
        };
        let error = beyond.road(&mut driver, starter, "headbutt").unwrap_err();
        assert!(
            error.to_string().contains("already past the headbutt stop"),
            "{error}"
        );
        assert_eq!(driver.frames, 0);
        // The settings: a level 3 lead on Route 31 trains for level 14, which
        // needs grass, and walks on to the gate when level 3 is enough.
        let play = |gym_level| {
            let opening = Opening {
                settings: Settings {
                    gym_level,
                    ..Settings::default()
                },
                memory: serde_json::from_value(json!({
                    "stage": "rod",
                    "errand_hops": 0,
                    "rod": {"hops": 0, "healed": true, "aide_asked": false, "losses": 0, "lost_at": 0},
                    "tree": {"hops": 0, "healed": false, "blackouts": 0, "train_to": 0, "checked_in": false},
                }))
                .unwrap(),
                ..opening.clone()
            };
            let mut driver = Script::new([], standing("ROUTE_31", 5, 6, 20, 100));
            let error = opening.road(&mut driver, starter, "old-rod").unwrap_err();
            error.to_string().contains("No grass to train in")
        };
        assert!(play(14));
        assert!(!play(3));
        let mut driver = Script::new([], standing("ROUTE_31", 5, 6, 20, 100));
        assert!(opening.road(&mut driver, starter, "league").is_err());
    }

    #[test]
    fn the_report_has_the_losses_and_says_where_the_recording_starts() {
        let there = standing("ILEX_FOREST", 16, 15, 20, 100);
        for (start, blank) in [(blank_save(), true), (vec![1; blank_save().len()], false)] {
            let scratch = Scratch::new("reach");
            let opening = Opening {
                start: start.clone(),
                settings: ASKED,
                memory: Memory::default(),
                from: None,
            };
            let mut worker = Worker::new(&lost_battle());
            let mut run = Run::new(&mut worker);
            for _ in 0..3 {
                run.run(&STEP).unwrap();
            }
            let report = opening.close(
                &mut run,
                &past_the_rod(),
                "headbutt",
                &scratch.0,
                &there,
                &there,
            );
            assert_eq!(
                report["losses"],
                json!({"faints": 1, "lost_battles": 1, "blackouts": 1})
            );
            assert_eq!(
                report["settings"],
                json!({"gym_level": 16, "heal_below_percent": 70})
            );
            let recording = &report["recording"];
            assert_eq!(recording["from_blank_cartridge"], blank);
            assert_eq!(recording["frames"], 12);
            assert_eq!(recording["replayed"], false);
            // What the report names can be gone on from.
            let kept = Kept::load(&scratch.0, recording["checkpoint"].as_str().unwrap()).unwrap();
            assert_eq!(kept.way.start, start);
            assert_eq!(kept.way.inputs, Inputs::decode("1:12").unwrap());
            assert_eq!(kept.notes.memory, past_the_rod());
            assert_eq!(kept.notes.settings, ASKED);
            // A session that cannot be written to is said, not failed on, and
            // a run whose losses are not known says so.
            let gone = scratch.0.join("file");
            std::fs::write(&gone, "x").unwrap();
            let report =
                opening.close(&mut run, &past_the_rod(), "headbutt", &gone, &there, &there);
            assert!(report["recording"]["error"].is_string());
            assert_eq!(report["losses"]["faints"], 1);
            run.play(&STEP).unwrap();
            let report = opening.close(
                &mut run,
                &past_the_rod(),
                "headbutt",
                &scratch.0,
                &there,
                &there,
            );
            assert!(report["losses"].is_null());
            assert!(report["recording"]["error"].is_string());
        }
    }

    #[test]
    fn a_run_that_goes_on_goes_to_its_checkpoint_first() {
        let mut worker = Worker::new(&lost_battle());
        let mut run = Run::new(&mut worker);
        for _ in 0..3 {
            run.run(&STEP).unwrap();
        }
        let kept = run.keep("x", &[], ASKED, &past_the_rod()).unwrap();
        let opening = Opening::choose(Some(kept.clone()), || panic!("today's save"), Ok).unwrap();
        for trace in [false, true] {
            // Another worker knows the losses only if it went there. The
            // stop lies behind the run, so nothing is played.
            let mut other = Worker::new(&[]);
            let mut run = Run::new(&mut other);
            let refused = opening.play(&mut run, CrystalStarter::Totodile, "grass", trace);
            assert!(refused.is_err());
            assert_eq!(run.losses(), Some(&kept.notes.losses));
            let on = run.keep("y", &[], ASKED, &past_the_rod()).unwrap();
            assert_eq!(on.way.inputs, kept.way.inputs);
        }
    }

    #[test]
    fn the_report_has_the_facts_of_the_stop() {
        let scratch = Scratch::new("facts");
        let opening = Opening::choose(None, || Ok(blank_save()), Ok).unwrap();
        let mut worker = Worker::new(&[]);
        let mut run = Run::new(&mut worker);
        // At the water, before the save.
        let mut there = standing("ROUTE_32", 11, 60, 20, 100);
        there.registered_item = Some(rod::OLD_ROD);
        there.map_view = Some(vec!["..,".into()]);
        there.facing = Some(Facing::Right);
        let mut area = vec!["#".repeat(140); 80];
        area[60 + AREA_BORDER as usize].replace_range(
            12 + AREA_BORDER as usize..=12 + AREA_BORDER as usize,
            char::from(AREA_WATER).encode_utf8(&mut [0; 4]),
        );
        there.area = Some(area);
        arrived("old-rod", &there).unwrap();
        assert!(arrived("headbutt", &there).is_err());
        assert!(arrived("grass", &there).is_err());
        // After it: other values, so that each fact shows where it is from.
        let mut saved = there.clone();
        saved.area = None;
        saved.map_view = None;
        saved.location.as_mut().unwrap().x = 12;
        saved.player.as_mut().unwrap().badges = 1;
        saved.bag.as_mut().unwrap().key_items = vec![rod::OLD_ROD];
        on_stop_map("old-rod", &saved).unwrap();
        let memory = Memory::default();
        let report = opening.close(&mut run, &memory, "old-rod", &scratch.0, &there, &saved);
        let (group, number) = map_key("ROUTE_32").unwrap();
        let party = &saved.party.as_ref().unwrap()[0];
        for (name, value) in [
            ("game_id", json!("crystal-en-1.1")),
            ("map", json!("ROUTE_32")),
            ("map_group", json!(group)),
            ("map_id", json!(number)),
            ("x", json!(12)),
            ("y", json!(60)),
            ("grass_visible", json!(true)),
            ("water_ahead", json!(true)),
            ("tree_ahead", json!(false)),
            ("faces_day_care_man", json!(false)),
            ("knows_headbutt", json!(false)),
            ("registered_item", json!(rod::OLD_ROD)),
            ("old_rod", json!(true)),
            ("badges", json!(1)),
            ("saved", json!(true)),
            ("poke_balls", json!(0)),
            (
                "party",
                json!([{
                    "species_index": party.species_index,
                    "level": party.level,
                    "attack": party.dvs.attack,
                    "defense": party.dvs.defense,
                    "speed": party.dvs.speed,
                    "special": party.dvs.special,
                }]),
            ),
        ] {
            assert_eq!(report.get(name), Some(&value), "{name}");
        }
        // Another map, and no place at all, are not the stop.
        saved.location.as_mut().unwrap().map = None;
        on_stop_map("old-rod", &saved).unwrap();
        assert!(on_stop_map("day-care", &saved).is_err());
        saved.location = None;
        assert!(on_stop_map("old-rod", &saved).is_err());
    }
}

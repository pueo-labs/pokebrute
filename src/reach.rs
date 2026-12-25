//! The parts of the `reach` command that need no worker process: what a run
//! starts from, which road it plays, and what is kept and reported at the end.

use crate::{
    Result,
    observation::Observation,
    road::{Kept, Losses, Memory, Run, Settings, Trip, Went},
    routine::Driver,
    search::{CrystalStarter, SearchDriver},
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
}

impl Opening {
    /// `earlier` is the checkpoint to go on from, `current` reads the save of
    /// the session, and `settings` puts what the player asked for over the
    /// settings the run already had.
    pub fn choose(
        earlier: Option<&Kept>,
        current: impl FnOnce() -> Result<Vec<u8>>,
        settings: impl FnOnce(Settings) -> Result<Settings>,
    ) -> Result<Self> {
        Ok(match earlier {
            Some(kept) => Self {
                start: kept.way.start.clone(),
                settings: settings(kept.notes.settings)?,
                memory: kept.notes.memory.clone(),
            },
            None => Self {
                start: current()?,
                settings: settings(Settings::default())?,
                memory: Memory::default(),
            },
        })
    }

    /// Play to the stop `until`. Returns what the road remembers there. Does
    /// not save, hunt, or seal a result.
    pub fn play<D: Driver>(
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

    /// Keep the run in its session and say what happened on it: the
    /// `settings`, `losses`, and `recording` of the report. The game is saved
    /// by now, so a recording that cannot be kept is reported and does not
    /// fail the command.
    pub fn close<D: SearchDriver>(
        &self,
        run: &mut Run<'_, D>,
        memory: &Memory,
        until: &str,
        session: &Path,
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
        json!({
            "settings": self.settings,
            "losses": run.losses().map(counted),
            "recording": recording,
        })
    }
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
        let opening = Opening::choose(Some(&kept), || panic!("today's save"), Ok).unwrap();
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
        let opening = Opening::choose(Some(&kept), || panic!("today's save"), higher).unwrap();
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
        };
        for stop in ["grass", "poke-balls", "old-rod"] {
            let mut driver = Script::new([], standing("ROUTE_32", 11, 60, 20, 100));
            let error = opening.play(&mut driver, starter, stop).unwrap_err();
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
        let error = beyond.play(&mut driver, starter, "headbutt").unwrap_err();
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
            let error = opening.play(&mut driver, starter, "old-rod").unwrap_err();
            error.to_string().contains("No grass to train in")
        };
        assert!(play(14));
        assert!(!play(3));
        let mut driver = Script::new([], standing("ROUTE_31", 5, 6, 20, 100));
        assert!(opening.play(&mut driver, starter, "league").is_err());
    }

    #[test]
    fn the_report_has_the_losses_and_says_where_the_recording_starts() {
        for (start, blank) in [(blank_save(), true), (vec![1; blank_save().len()], false)] {
            let scratch = Scratch::new("reach");
            let opening = Opening {
                start: start.clone(),
                settings: ASKED,
                memory: Memory::default(),
            };
            let mut worker = Worker::new(&lost_battle());
            let mut run = Run::new(&mut worker);
            for _ in 0..3 {
                run.run(&STEP).unwrap();
            }
            let report = opening.close(&mut run, &past_the_rod(), "headbutt", &scratch.0);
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
            let report = opening.close(&mut run, &past_the_rod(), "headbutt", &gone);
            assert!(report["recording"]["error"].is_string());
            assert_eq!(report["losses"]["faints"], 1);
            run.play(&STEP).unwrap();
            let report = opening.close(&mut run, &past_the_rod(), "headbutt", &scratch.0);
            assert!(report["losses"].is_null());
            assert!(report["recording"]["error"].is_string());
        }
    }
}

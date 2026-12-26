//! Pilot real Crystal 1.1 harness for building and scoring a common-horizon
//! `DecisionTable` (#168).
//!
//! Captures real Episode 1 decisions from blank-cartridge runs (never edited
//! saves), keeps fixed playout waits strictly outside any playable recording,
//! runs every offered legal `skill::Skill` option followed by the scripted
//! continuation toward a shared downstream milestone (`hive_badge`) within one
//! shared frame budget (`HORIZON_FRAMES`), writes a validated table JSON to a
//! temp directory, and asserts deterministic repeated scoring.
//!
//! Note: this pilot runs a small sample (3 runs x 12 waits) rather than the
//! full 300-decision / 100-playout target in #168.

use pokebrute::{
    client::Client,
    eval::{
        DECISION_TABLE_SCHEMA, DecisionRecord, DecisionTable, HorizonTrial, OptionOutcome, Split,
        evaluate_random, evaluate_scripted, read_table, write_table,
    },
    game::Game,
    observation::Observation,
    road::{Kept, Next, Run, Settings, Trip, Went},
    routine::{Driver, WorkerDriver},
    search::CrystalStarter,
    session,
    skill::{self, SkillContext},
    tree,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const PILOT_WAITS: [u64; 12] = [0, 17, 34, 51, 68, 85, 102, 119, 136, 153, 170, 187];
const STARTERS: [CrystalStarter; 3] = [
    CrystalStarter::Chikorita,
    CrystalStarter::Cyndaquil,
    CrystalStarter::Totodile,
];
const HIVE_BADGE: u8 = 0x02;
const TARGET_MILESTONE: &str = "hive_badge";
const HORIZON_FRAMES: u64 = 60_000;

fn has_hive_badge(obs: &Observation) -> bool {
    obs.player
        .as_ref()
        .is_some_and(|p| p.badges & HIVE_BADGE != 0)
}

fn blackouts_seen(run: &Run<'_, WorkerDriver<'_>>) -> u32 {
    run.losses().map_or(0, |l| l.blackouts)
}

fn continue_to_hive(
    run: &mut Run<'_, WorkerDriver<'_>>,
    memory: pokebrute::road::Memory,
    start_frames: u64,
    start_blackouts: u32,
) -> (bool, u32) {
    let mut reached = false;
    let mut trip = Trip::resume(Settings::default(), memory).on_hop(
        |r: &mut Run<'_, WorkerDriver<'_>>, hop| {
            if has_hive_badge(hop.observation) {
                reached = true;
                return Ok(Next::Stop);
            }
            let elapsed = r.frames().saturating_sub(start_frames);
            if elapsed >= HORIZON_FRAMES || blackouts_seen(r) > start_blackouts {
                return Ok(Next::Stop);
            }
            Ok(Next::GoOn)
        },
    );
    let _ = tree::learn_headbutt_with(run, &mut trip);
    drop(trip);
    let elapsed = run.frames().saturating_sub(start_frames);
    let blackouts = blackouts_seen(run).saturating_sub(start_blackouts);
    if let Ok(obs) = run.run(&[pokebrute::protocol::Segment { keys: 0, frames: 1 }])
        && has_hive_badge(&obs)
    {
        reached = true;
    }
    let clean = reached && blackouts == 0 && elapsed <= HORIZON_FRAMES;
    (clean, blackouts)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-decision-table-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn crystal_rom() -> PathBuf {
    std::env::var_os("POKEBRUTE_CRYSTAL_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc")
        })
}

fn native_backend() -> PathBuf {
    std::env::var_os("POKEBRUTE_BACKEND")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let directory = if cfg!(windows) {
                "build/native/Release"
            } else {
                "build/native"
            };
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(directory)
                .join(format!(
                    "{}pokebrute_runtime{}",
                    std::env::consts::DLL_PREFIX,
                    std::env::consts::DLL_SUFFIX
                ))
        })
}

fn worker(session: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session, &native_backend()).unwrap()
}

fn starter_label(starter: CrystalStarter) -> &'static str {
    match starter {
        CrystalStarter::Chikorita => "chikorita",
        CrystalStarter::Cyndaquil => "cyndaquil",
        CrystalStarter::Totodile => "totodile",
    }
}

fn capture_decision(
    root: &Path,
    starter: CrystalStarter,
    index: usize,
) -> Option<(PathBuf, Kept, skill::SkillMenu, usize, String)> {
    let work = root.join(format!("cap-{}-{index}", starter_label(starter)));
    fs::create_dir(&work).unwrap();
    let blank = session::prepare(&crystal_rom(), None, &work).unwrap();
    let start = fs::read(blank.join("working.sav")).unwrap();
    let mut client = worker(&blank);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    assert_eq!(driver.game, Game::Crystal);
    let mut run = Run::new(&mut driver);
    let mut captured: Option<(skill::SkillMenu, usize, String)> = None;
    let mut trip = Trip::default().on_hop(|_: &mut Run<'_, WorkerDriver<'_>>, hop| {
        let obs = hop.observation;
        let in_azalea = obs.location.as_ref().and_then(|l| l.map.as_deref()) == Some("AZALEA_TOWN");
        if in_azalea && obs.story.is_some_and(|s| s.cleared_slowpoke_well) {
            let ctx = SkillContext::from_memory(hop.memory.clone(), obs);
            let menu = skill::inspect_skills(obs, &ctx, Some(skill::Milestone::TmHeadbutt));
            if let Some(choice) =
                skill::choose_skill(skill::Milestone::TmHeadbutt, obs, hop.memory, &menu.offered)
                && let Some(pos) = menu.offered.iter().position(|o| o.skill == choice.skill)
            {
                let summary = format!(
                    "Azalea Town badges={} frame={}",
                    obs.player.as_ref().map_or(0, |p| p.badges),
                    obs.frame
                );
                captured = Some((menu, pos, summary));
                return Ok(Next::Stop);
            }
        }
        Ok(Next::GoOn)
    });
    let went = tree::reach_ilex_forest_with_headbutt_with(&mut run, starter, &mut trip);
    let (settings, memory) = (trip.settings, trip.memory.clone());
    drop(trip);
    match (went, captured) {
        (Ok(Went::Stopped(_)), Some((menu, script_pos, summary))) => {
            let kept = run.keep("decision", &start, settings, &memory).unwrap();
            Some((blank, kept, menu, script_pos, summary))
        }
        _ => None,
    }
}

#[test]
#[ignore = "Requires the private Crystal 1.1 ROM and built native bridge"]
fn pilot_decision_table_scores_deterministically() {
    let scratch = Scratch::new("pilot");
    let mut decisions = Vec::new();
    for (idx, &starter) in STARTERS.iter().enumerate() {
        let Some((session_dir, kept, menu, script_pos, summary)) =
            capture_decision(&scratch.0, starter, idx)
        else {
            println!("pilot skip: {starter:?} did not capture an Azalea decision");
            continue;
        };
        let mut outcomes = Vec::new();
        for (opt_idx, offered) in menu.offered.iter().enumerate() {
            let next = AtomicUsize::new(0);
            let playouts: Vec<HorizonTrial> = thread::scope(|scope| {
                let handles: Vec<_> = (0..4)
                    .map(|_| {
                        scope.spawn(|| {
                            let mut mine = Vec::new();
                            loop {
                                let wi = next.fetch_add(1, Ordering::Relaxed);
                                if wi >= PILOT_WAITS.len() {
                                    return mine;
                                }
                                let wait = PILOT_WAITS[wi];
                                let work = scratch.0.join(format!("play-{idx}-{opt_idx}-{wait}"));
                                fs::create_dir(&work).unwrap();
                                let (branch, copy) =
                                    session::branch(&session_dir, &kept.notes.checkpoint, &work)
                                        .unwrap();
                                let mut client = worker(&branch);
                                let mut driver = WorkerDriver::start(&mut client).unwrap();
                                driver.restore(&copy).unwrap();
                                if wait > 0 {
                                    driver.idle(wait).unwrap();
                                }
                                let mut run = Run::new(&mut driver);
                                let obs = run
                                    .run(&[pokebrute::protocol::Segment { keys: 0, frames: 2 }])
                                    .unwrap();
                                let start_frames = run.frames();
                                let start_blackouts = blackouts_seen(&run);
                                let (option_clean, reached_milestone_clean, blackouts) =
                                    if matches!(offered.skill, skill::Skill::StoryTo { .. }) {
                                        let (clean, b) = continue_to_hive(
                                            &mut run,
                                            kept.notes.memory.clone(),
                                            start_frames,
                                            start_blackouts,
                                        );
                                        (clean, clean, b)
                                    } else {
                                        let mut ctx = SkillContext::from_memory(
                                            kept.notes.memory.clone(),
                                            &obs,
                                        );
                                        let report = skill::run_skill_in_run(
                                            &mut run,
                                            &offered.skill,
                                            &offered.targets,
                                            HORIZON_FRAMES,
                                            &mut ctx,
                                        );
                                        let opt_blackouts = blackouts_seen(&run)
                                            .saturating_sub(start_blackouts)
                                            .max(
                                                report
                                                    .losses_observed
                                                    .as_ref()
                                                    .map_or(0, |l| l.blackouts),
                                            );
                                        let option_clean =
                                            matches!(report.outcome, skill::SkillOutcome::Done)
                                                && opt_blackouts == 0;
                                        let after = run
                                            .run(&[pokebrute::protocol::Segment {
                                                keys: 0,
                                                frames: 1,
                                            }])
                                            .unwrap();
                                        let elapsed = run.frames().saturating_sub(start_frames);
                                        if has_hive_badge(&after) {
                                            (
                                                option_clean,
                                                opt_blackouts == 0 && elapsed <= HORIZON_FRAMES,
                                                opt_blackouts,
                                            )
                                        } else if opt_blackouts > 0 || elapsed >= HORIZON_FRAMES {
                                            (option_clean, false, opt_blackouts)
                                        } else {
                                            let (clean, cont_blackouts) = continue_to_hive(
                                                &mut run,
                                                kept.notes.memory.clone(),
                                                start_frames,
                                                start_blackouts,
                                            );
                                            (option_clean, clean, opt_blackouts.max(cont_blackouts))
                                        }
                                    };
                                let total_frames = run.frames().saturating_sub(start_frames);
                                mine.push(HorizonTrial {
                                    option_clean,
                                    reached_milestone_clean,
                                    blackouts,
                                    total_frames,
                                });
                                let _ = fs::remove_dir_all(&work);
                            }
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .flat_map(|h| h.join().unwrap())
                    .collect()
            });
            let outcome = OptionOutcome::from_horizon(
                opt_idx,
                offered.skill.clone(),
                TARGET_MILESTONE.into(),
                HORIZON_FRAMES,
                &playouts,
            )
            .unwrap();
            let h = outcome.horizon.as_ref().unwrap();
            println!(
                "  decision={} opt={opt_idx} ({}) script={} hive_clean={}/{} opt_clean={}/{} losses={} mean_frames={} score_bps={}",
                starter_label(starter),
                offered.skill.name(),
                opt_idx == script_pos,
                h.milestone_clean_wins,
                outcome.trials,
                h.option_clean_wins,
                outcome.trials,
                outcome.losses,
                outcome.mean_frames,
                outcome.score_bps,
            );
            outcomes.push(outcome);
        }
        let split = if idx == 0 { Split::Open } else { Split::Sealed };
        decisions.push(
            DecisionRecord::from_menu(
                format!("azalea-{}-{idx}", starter_label(starter)),
                format!("pilot-run-{idx}"),
                starter_label(starter).into(),
                kept.notes.frames,
                summary,
                split,
                &menu,
                script_pos,
                outcomes,
            )
            .unwrap(),
        );
    }
    let table = DecisionTable {
        schema_version: DECISION_TABLE_SCHEMA,
        game_id: Game::Crystal.id().into(),
        description: "Pilot Crystal 1.1 common-horizon (hive_badge) decision table (3 starters x 12 fixed waits)"
            .into(),
        fixed_waits: PILOT_WAITS.to_vec(),
        decisions,
    };
    let path = scratch.0.join("pilot-decisions.json");
    write_table(&path, &table).unwrap();
    let loaded = read_table(&path).unwrap();
    assert_eq!(
        loaded.require_common_horizon().unwrap(),
        (TARGET_MILESTONE, HORIZON_FRAMES)
    );
    let o1 = evaluate_scripted(&loaded, Split::Open).unwrap();
    let or1 = evaluate_random(&loaded, Split::Open, 1).unwrap();
    let s1 = evaluate_scripted(&loaded, Split::Sealed).unwrap();
    let s2 = evaluate_scripted(&loaded, Split::Sealed).unwrap();
    assert_eq!(s1, s2);
    let rand = evaluate_random(&loaded, Split::Sealed, 1).unwrap();
    println!(
        "pilot open={} open_script_regret={:.2} open_random_regret={:.2}",
        o1.decisions, o1.mean_regret_points, or1.mean_regret_points
    );
    println!(
        "pilot decisions={} sealed={} script_regret={:.2} random_regret={:.2} inert={}",
        loaded.decisions.len(),
        s1.decisions,
        s1.mean_regret_points,
        rand.mean_regret_points,
        s1.inert_decisions
    );
}

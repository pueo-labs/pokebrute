//! Pilot real Crystal 1.1 harness for building and scoring a `DecisionTable` (#168).
//!
//! Captures real Episode 1 decisions from blank-cartridge runs (never edited
//! saves), keeps fixed playout waits strictly outside any playable recording,
//! evaluates every offered legal `skill::Skill` option, writes a validated
//! table JSON to a temp directory, and asserts deterministic repeated scoring.
//!
//! Note: this pilot runs a small sample (3 runs x 12 waits) rather than the
//! full 300-decision / 100-playout target in #168.

use pokebrute::{
    client::Client,
    eval::{
        DECISION_TABLE_SCHEMA, DecisionRecord, DecisionTable, OptionOutcome, Split,
        evaluate_random, evaluate_scripted, read_table, write_table,
    },
    game::Game,
    road::{Kept, Next, Run, Trip, Went},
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
            let playouts: Vec<(bool, u32, u64)> = thread::scope(|scope| {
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
                                let mut ctx =
                                    SkillContext::from_memory(kept.notes.memory.clone(), &obs);
                                let report = skill::run_skill_in_run(
                                    &mut run,
                                    &offered.skill,
                                    &offered.targets,
                                    120_000,
                                    &mut ctx,
                                );
                                let clean = matches!(report.outcome, skill::SkillOutcome::Done)
                                    && report
                                        .losses_observed
                                        .as_ref()
                                        .is_none_or(|l| l.blackouts == 0);
                                let losses =
                                    report.losses_observed.as_ref().map_or(0, |l| l.blackouts);
                                mine.push((clean, losses, report.frames_spent));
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
            let wins = playouts.iter().filter(|(clean, _, _)| *clean).count() as u32;
            let total_losses: u32 = playouts.iter().map(|(_, l, _)| *l).sum();
            let total_frames: u64 = playouts.iter().map(|(_, _, f)| *f).sum();
            let mean_frames = total_frames / PILOT_WAITS.len() as u64;
            println!(
                "  decision={} opt={opt_idx} ({}) script={} wins={wins}/{} losses={total_losses} mean_frames={mean_frames}",
                starter_label(starter),
                offered.skill.name(),
                opt_idx == script_pos,
                PILOT_WAITS.len()
            );
            outcomes.push(
                OptionOutcome::from_clean_win_rate(
                    opt_idx,
                    offered.skill.clone(),
                    PILOT_WAITS.len() as u32,
                    wins,
                    total_losses,
                    mean_frames,
                )
                .unwrap(),
            );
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
        description: "Pilot Crystal 1.1 Episode 1 decision table (3 starters x 12 fixed waits)"
            .into(),
        fixed_waits: PILOT_WAITS.to_vec(),
        decisions,
    };
    let path = scratch.0.join("pilot-decisions.json");
    write_table(&path, &table).unwrap();
    let loaded = read_table(&path).unwrap();
    let s1 = evaluate_scripted(&loaded, Split::Sealed).unwrap();
    let s2 = evaluate_scripted(&loaded, Split::Sealed).unwrap();
    assert_eq!(s1, s2);
    let rand = evaluate_random(&loaded, Split::Sealed, 1).unwrap();
    println!(
        "pilot decisions={} sealed={} script_regret={:.2} random_regret={:.2} inert={}",
        loaded.decisions.len(),
        s1.decisions,
        s1.mean_regret_points,
        rand.mean_regret_points,
        s1.inert_decisions
    );
}

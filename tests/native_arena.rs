//! Paired battle arena on a real Crystal 1.1 checkpoint reached from a blank
//! cartridge (never an edited save). Fixed waits are chosen before any battle
//! runs, and every policy plays the exact same waits from the exact same
//! checkpoint.
//!
//! Needs the private Crystal 1.1 ROM (at `.local/fixtures/crystal/crystal.gbc`
//! or `POKEBRUTE_CRYSTAL_ROM`) and the built native bridge (`POKEBRUTE_BACKEND`
//! or `build/native`).

use pokebrute::{
    client::Client,
    game::Game,
    observation::{Observation, Scene},
    protocol::Segment,
    road::{Kept, Next, Run, Trip, Went},
    routine::{A, BattleOutcome, BattlePlan, Driver, LEFT, Returns, WorkerDriver, fight_with_plan},
    search::CrystalStarter,
    session, tree,
    walk::{self, Goal},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const COPIES: usize = 36;
const BATTLE_BUDGET: u64 = 30_000;
const WALK_BUDGET: u64 = 60_000;
/// Fixed before running any policy: 36 distinct frame waits with prime stride.
const WAIT_STRIDE: u64 = 19;
const HIVE_BADGE: u8 = 2;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-arena-{name}-{}",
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

fn blank_cartridge(root: &Path) -> PathBuf {
    session::prepare(&crystal_rom(), None, root).unwrap()
}

fn press(keys: u8, hold: u16, wait: u16) -> Vec<Segment> {
    vec![
        Segment { keys, frames: hold },
        Segment {
            keys: 0,
            frames: wait,
        },
    ]
}

fn azalea_town_key() -> (Option<u8>, u8) {
    // Verified against `src/game/tables.rs` (`CRYSTAL_MAPS`).
    (Some(8), 7)
}

fn map_is(obs: &Observation, name: &str) -> bool {
    obs.location.as_ref().and_then(|loc| loc.map.as_deref()) == Some(name)
}

fn lead_hurt(obs: &Observation) -> bool {
    obs.party
        .as_ref()
        .and_then(|party| party.iter().find(|mon| !mon.egg))
        .is_none_or(|mon| mon.hp < mon.max_hp)
}

fn fixed_waits() -> [u64; COPIES] {
    let mut waits = [0u64; COPIES];
    for (index, slot) in waits.iter_mut().enumerate() {
        *slot = (index as u64) * WAIT_STRIDE;
    }
    waits
}

/// Counts exact player move executions from PP decreases on the active mon.
struct MoveCounter<'a, D: Driver> {
    inner: &'a mut D,
    prev_player: Option<(u8, [u8; 4], [u8; 4])>,
    tackle: u32,
    ember: u32,
    smokescreen: u32,
    other_moves: u32,
    croconaw_smokescreen: u32,
    saw_croconaw: Option<String>,
    saw_lead: Option<String>,
}

impl<'a, D: Driver> MoveCounter<'a, D> {
    fn new(inner: &'a mut D) -> Self {
        Self {
            inner,
            prev_player: None,
            tackle: 0,
            ember: 0,
            smokescreen: 0,
            other_moves: 0,
            croconaw_smokescreen: 0,
            saw_croconaw: None,
            saw_lead: None,
        }
    }
}

impl<D: Driver> Driver for MoveCounter<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> pokebrute::Result<Observation> {
        let obs = self.inner.run(segments)?;
        if let Some(battle) = &obs.battle {
            if self.saw_lead.is_none() {
                self.saw_lead = Some(format!(
                    "{:?} Lv{} HP {}/{} Atk {} Def {} Spd {} SpA {} SpD {:?} moves {:?} pp {:?}",
                    battle.player.species,
                    battle.player.level,
                    battle.player.hp,
                    battle.player.max_hp,
                    battle.player.stats.attack,
                    battle.player.stats.defense,
                    battle.player.stats.speed,
                    battle.player.stats.special,
                    battle.player.stats.special_defense,
                    battle.player.moves.ids,
                    battle.player.moves.pp
                ));
            }
            if battle.opponent.species_index == 159 && self.saw_croconaw.is_none() {
                self.saw_croconaw = Some(format!(
                    "Croconaw Lv{} HP {}/{} Atk {} Def {} Spd {} SpA {} SpD {:?}",
                    battle.opponent.level,
                    battle.opponent.hp,
                    battle.opponent.max_hp,
                    battle.opponent.stats.attack,
                    battle.opponent.stats.defense,
                    battle.opponent.stats.speed,
                    battle.opponent.stats.special,
                    battle.opponent.stats.special_defense
                ));
            }
            let cur = (
                battle.player.species_index,
                battle.player.moves.ids,
                battle.player.moves.pp,
            );
            if let Some((prev_sp, prev_ids, prev_pp)) = self.prev_player
                && prev_sp == cur.0
                && prev_ids == cur.1
            {
                for slot in 0..4 {
                    if cur.2[slot] < prev_pp[slot] {
                        let used = u32::from(prev_pp[slot] - cur.2[slot]);
                        match cur.1[slot] {
                            33 => self.tackle += used,
                            52 => self.ember += used,
                            108 => {
                                self.smokescreen += used;
                                if battle.opponent.species_index == 159 {
                                    self.croconaw_smokescreen += used;
                                }
                            }
                            _ => self.other_moves += used,
                        }
                    }
                }
            }
            self.prev_player = Some(cur);
        }
        Ok(obs)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }
}

#[derive(Debug, Clone)]
struct Trial {
    wait: u64,
    won: bool,
    outcome: BattleOutcome,
    frames: u64,
    tackle: u32,
    ember: u32,
    smokescreen: u32,
    croconaw_smokescreen: u32,
    other_moves: u32,
    lead_note: Option<String>,
    foe_note: Option<String>,
}

fn capture_before_azalea_rival(root: &Path) -> (PathBuf, Kept) {
    let blank = blank_cartridge(root);
    let start = fs::read(blank.join("working.sav")).unwrap();
    let mut client = worker(&blank);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    assert_eq!(driver.game, Game::Crystal);
    let mut run = Run::new(&mut driver);
    let mut trip = Trip::default().on_hop(|_: &mut Run<'_, WorkerDriver<'_>>, hop| {
        let obs = hop.observation;
        let ready = map_is(obs, "AZALEA_TOWN")
            && obs.story.is_some_and(|s| s.cleared_slowpoke_well)
            && obs
                .player
                .as_ref()
                .is_some_and(|p| p.badges & HIVE_BADGE != 0)
            && !lead_hurt(obs);
        Ok(if ready { Next::Stop } else { Next::GoOn })
    });
    let went =
        tree::reach_ilex_forest_with_headbutt_with(&mut run, CrystalStarter::Cyndaquil, &mut trip);
    assert!(
        matches!(went, Ok(Went::Stopped(_))),
        "did not stop before Azalea rival: {went:?}"
    );
    let (settings, memory) = (trip.settings, trip.memory.clone());
    drop(trip);
    let kept = run
        .keep("before-azalea-rival", &start, settings, &memory)
        .unwrap();
    (blank, kept)
}

fn trigger_azalea_rival(driver: &mut WorkerDriver<'_>, wait: u64) {
    if wait > 0 {
        driver.idle(wait).unwrap();
    }
    let mut obs = walk::walk(
        driver,
        azalea_town_key(),
        Goal::Tile(3, 10),
        &[],
        WALK_BUDGET,
    )
    .unwrap();
    let limit = driver.frames() + 8_000;
    while obs.scene != Scene::Battle {
        assert!(
            driver.frames() < limit,
            "rival battle did not trigger (scene {:?}, loc {:?})",
            obs.scene,
            obs.location
        );
        obs = if obs.scene == Scene::Overworld {
            driver.run(&press(LEFT, 12, 8)).unwrap()
        } else {
            driver.run(&press(A, 4, 12)).unwrap()
        };
    }
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge"]
fn azalea_rival_paired_arena() {
    let scratch = Scratch::new("rival");
    let (session_dir, kept) = capture_before_azalea_rival(&scratch.0);
    let waits = fixed_waits();
    let policies = [
        ("legacy_type_only", BattlePlan::LEGACY),
        ("expected_damage", BattlePlan::DAMAGE_ONLY),
        ("expected_damage_smokescreen_2", BattlePlan::SMOKESCREEN),
    ];
    println!(
        "=== Arena: Azalea Rival (Cyndaquil) ({COPIES} fixed waits per policy, stride {WAIT_STRIDE}) ==="
    );
    let mut results: Vec<(&str, Vec<Trial>)> = Vec::new();
    for (name, plan) in policies {
        let next = AtomicUsize::new(0);
        let mut trials: Vec<Trial> = thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let mut mine = Vec::new();
                        loop {
                            let idx = next.fetch_add(1, Ordering::Relaxed);
                            if idx >= COPIES {
                                return mine;
                            }
                            let wait = waits[idx];
                            let work = scratch.0.join(format!("{name}-{idx}"));
                            fs::create_dir(&work).unwrap();
                            let (branch, copy) =
                                session::branch(&session_dir, &kept.notes.checkpoint, &work)
                                    .unwrap();
                            let mut client = worker(&branch);
                            let mut driver = WorkerDriver::start(&mut client).unwrap();
                            driver.restore(&copy).unwrap();
                            trigger_azalea_rival(&mut driver, wait);
                            let start_frames = driver.frames();
                            let mut counter = MoveCounter::new(&mut driver);
                            let (_, outcome) =
                                fight_with_plan(&mut counter, BATTLE_BUDGET, Returns::NEVER, plan)
                                    .unwrap();
                            let frames = counter.frames() - start_frames;
                            mine.push(Trial {
                                wait,
                                won: outcome == BattleOutcome::Won,
                                outcome,
                                frames,
                                tackle: counter.tackle,
                                ember: counter.ember,
                                smokescreen: counter.smokescreen,
                                croconaw_smokescreen: counter.croconaw_smokescreen,
                                other_moves: counter.other_moves,
                                lead_note: counter.saw_lead,
                                foe_note: counter.saw_croconaw,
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
        trials.sort_by_key(|t| t.wait);
        let wins = trials.iter().filter(|t| t.won).count();
        let total_frames: u64 = trials.iter().map(|t| t.frames).sum();
        let tackle: u32 = trials.iter().map(|t| t.tackle).sum();
        let ember: u32 = trials.iter().map(|t| t.ember).sum();
        let smokescreen: u32 = trials.iter().map(|t| t.smokescreen).sum();
        let max_croconaw_smokescreen: u32 = trials
            .iter()
            .map(|t| t.croconaw_smokescreen)
            .max()
            .unwrap_or(0);
        let other_moves: u32 = trials.iter().map(|t| t.other_moves).sum();
        let lead = trials
            .iter()
            .find_map(|t| t.lead_note.as_deref())
            .unwrap_or("none");
        let foe = trials
            .iter()
            .find_map(|t| t.foe_note.as_deref())
            .unwrap_or("none");
        let non_decided = trials
            .iter()
            .filter(|t| !matches!(t.outcome, BattleOutcome::Won | BattleOutcome::Lost))
            .count();
        println!(
            "policy={name} wins={wins}/{COPIES} ({:.1}%) other={non_decided} avg_frames={} tackle={tackle} ember={ember} smokescreen={smokescreen} max_croconaw_smokescreen={max_croconaw_smokescreen} other_moves={other_moves}",
            wins as f64 * 100.0 / COPIES as f64,
            total_frames / COPIES as u64,
        );
        println!("  sample lead: {lead}");
        println!("  sample foe:  {foe}");
        assert_eq!(trials.len(), COPIES);
        assert!(
            trials.iter().any(|t| t.foe_note.is_some()),
            "policy {name} never observed Croconaw"
        );
        assert!(
            max_croconaw_smokescreen <= 2,
            "policy {name} exceeded max 2 Smokescreens on Croconaw: {max_croconaw_smokescreen}"
        );
        results.push((name, trials));
    }
    let print_pair = |base_name: &str, base: &[Trial], name: &str, other: &[Trial]| {
        let mut both_win = 0usize;
        let mut both_lose = 0usize;
        let mut base_only = 0usize;
        let mut other_only = 0usize;
        for (a, b) in base.iter().zip(other.iter()) {
            assert_eq!(a.wait, b.wait);
            match (a.won, b.won) {
                (true, true) => both_win += 1,
                (false, false) => both_lose += 1,
                (true, false) => base_only += 1,
                (false, true) => other_only += 1,
            }
        }
        println!(
            "  paired {name} vs {base_name}: both_win={both_win} other_only={other_only} base_only={base_only} both_lose={both_lose}"
        );
    };
    print_pair(results[0].0, &results[0].1, results[1].0, &results[1].1);
    print_pair(results[0].0, &results[0].1, results[2].0, &results[2].1);
    print_pair(results[1].0, &results[1].1, results[2].0, &results[2].1);
}

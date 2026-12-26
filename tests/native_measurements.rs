//! Real-ROM measurements for #143 (Bugsy 96-copy divergence) and #144
//! (256 x 256 arrival and wait split for Crystal starter variety).
//!
//! Requires `.local/fixtures/crystal/crystal.gbc` (or `POKEBRUTE_CRYSTAL_ROM`)
//! and the built native bridge (`POKEBRUTE_BACKEND` or `build/native`).

use pokebrute::{
    client::Client,
    game::{Dvs, gen2_shiny},
    observation::{Observation, Scene},
    protocol::Segment,
    road::{Memory, Next, Run, Settings, Trip, Went},
    routine::{B, Driver, WorkerDriver, continue_saved_game},
    search::{self, CrystalStarter, SearchDriver},
    session, tree,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::Instant,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-measure-{name}-{}",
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

fn crystal_rom() -> PathBuf {
    std::env::var_os("POKEBRUTE_CRYSTAL_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc")
        })
}

fn blank_cartridge(root: &Path) -> PathBuf {
    session::prepare(&crystal_rom(), None, root).unwrap()
}

fn worker(session: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session, &native_backend()).unwrap()
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct HpEvent {
    side: u8, // 0 = player, 1 = opponent
    species: u8,
    hp: u16,
    max_hp: u16,
}

struct StoryRecorder<'a, D> {
    inner: &'a mut D,
    story: Vec<HpEvent>,
}

impl<D: Driver> Driver for StoryRecorder<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> pokebrute::Result<Observation> {
        let obs = self.inner.run(segments)?;
        if obs.scene == Scene::Battle
            && let Some(battle) = obs.battle.as_ref()
        {
            for (side, mon) in [(0u8, &battle.player), (1u8, &battle.opponent)] {
                let ev = HpEvent {
                    side,
                    species: mon.species_index,
                    hp: mon.hp,
                    max_hp: mon.max_hp,
                };
                if self.story.last() != Some(&ev) {
                    self.story.push(ev);
                }
            }
        }
        Ok(obs)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }

    fn sampled(&self) -> &[u8] {
        self.inner.sampled()
    }

    fn flee_below_percent(&self) -> u8 {
        self.inner.flee_below_percent()
    }
}

#[derive(Debug, Clone)]
struct BugsyCopy {
    wait: u32,
    story: Vec<HpEvent>,
    frames_len: u64,
    won: bool,
    hp_left: u16,
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn bugsy_96_copies_divergence() {
    const COPIES: u32 = 96;
    const WORKERS: usize = 4;
    const HIVE_BADGE: u8 = 0x02;
    let starter = CrystalStarter::Cyndaquil;
    let started = Instant::now();
    let scratch = Scratch::new("bugsy");
    let root_session = blank_cartridge(&scratch.0);

    // Reach Azalea Gym door from a blank cartridge with default road settings.
    let (base_cp, base_memory, lead_level, lead_hp, base_frame) = {
        let mut client = worker(&root_session);
        let mut driver = WorkerDriver::start(&mut client).unwrap();
        let mut run = Run::new(&mut driver);
        let mut found = None;
        let mut trip =
            Trip::new(Settings::default()).on_hop(|_: &mut Run<'_, WorkerDriver<'_>>, hop| {
                let map = hop
                    .observation
                    .location
                    .as_ref()
                    .and_then(|l| l.map.as_deref());
                let has_hive = hop
                    .observation
                    .player
                    .as_ref()
                    .is_some_and(|p| p.badges & HIVE_BADGE != 0);
                if map == Some("AZALEA_GYM") && !has_hive {
                    found = Some((
                        hop.memory.clone(),
                        hop.observation
                            .party
                            .as_ref()
                            .and_then(|p| p.first())
                            .map(|m| (m.level, m.hp)),
                    ));
                    Ok(Next::Stop)
                } else {
                    Ok(Next::GoOn)
                }
            });
        let went =
            tree::reach_ilex_forest_with_headbutt_with(&mut run, starter, &mut trip).unwrap();
        assert!(
            matches!(went, Went::Stopped(_)),
            "expected stop at AZALEA_GYM"
        );
        drop(trip);
        let (mem, lead) = found.expect("stopped inside AZALEA_GYM without metadata");
        let (lvl, hp) = lead.expect("lead read inside AZALEA_GYM");
        let frames = run.frames();
        let cp = run.checkpoint("bugsy door").unwrap();
        (cp, mem, lvl, hp, frames)
    };
    println!(
        "bugsy base checkpoint ready: starter={starter:?} lead_level={lead_level} lead_hp={lead_hp} frame={base_frame} elapsed={:.1}s",
        started.elapsed().as_secs_f64()
    );

    let next_wait = AtomicU32::new(0);
    let results: Mutex<Vec<BugsyCopy>> = Mutex::new(Vec::new());
    let branches_root = scratch.0.join("branches");
    fs::create_dir(&branches_root).unwrap();

    thread::scope(|scope| {
        for worker_idx in 0..WORKERS {
            let root_session = &root_session;
            let base_cp = &base_cp;
            let base_memory: &Memory = &base_memory;
            let branches_root = &branches_root;
            let next_wait = &next_wait;
            let results = &results;
            scope.spawn(move || {
                let worker_dir = branches_root.join(format!("w{worker_idx}"));
                fs::create_dir(&worker_dir).unwrap();
                let (branch_dir, copy_cp) =
                    session::branch(root_session, base_cp, &worker_dir).unwrap();
                let mut client = worker(&branch_dir);
                let mut driver = WorkerDriver::start(&mut client).unwrap();
                loop {
                    let wait = next_wait.fetch_add(1, Ordering::Relaxed);
                    if wait >= COPIES {
                        break;
                    }
                    driver.restore(&copy_cp).unwrap();
                    driver.idle(u64::from(wait)).unwrap();
                    let start = driver.frames();
                    let mut recorder = StoryRecorder {
                        inner: &mut driver,
                        story: Vec::new(),
                    };
                    let mut trip = Trip::resume(Settings::default(), base_memory.clone())
                        .on_hop(|_: &mut StoryRecorder<'_, WorkerDriver<'_>>, _| Ok(Next::Stop));
                    let went = tree::learn_headbutt_with(&mut recorder, &mut trip).unwrap();
                    let end = recorder.frames();
                    let obs = match went {
                        Went::Arrived(o) | Went::Stopped(o) => o,
                    };
                    let won = obs
                        .player
                        .as_ref()
                        .is_some_and(|p| p.badges & HIVE_BADGE != 0);
                    let hp_left = obs
                        .party
                        .as_ref()
                        .and_then(|p| p.first())
                        .map_or(0, |m| m.hp);
                    results.lock().unwrap().push(BugsyCopy {
                        wait,
                        story: recorder.story,
                        frames_len: end.saturating_sub(start),
                        won,
                        hp_left,
                    });
                }
            });
        }
    });

    let mut copies = results.into_inner().unwrap();
    copies.sort_by_key(|c| c.wait);
    assert_eq!(copies.len(), COPIES as usize);

    let stories: BTreeSet<&[HpEvent]> = copies.iter().map(|c| c.story.as_slice()).collect();
    let lengths: BTreeSet<u64> = copies.iter().map(|c| c.frames_len).collect();
    let both: BTreeSet<(&[HpEvent], u64)> = copies
        .iter()
        .map(|c| (c.story.as_slice(), c.frames_len))
        .collect();
    let wins = copies.iter().filter(|c| c.won).count();
    let losses = copies.len() - wins;
    let mut hp_wins: Vec<u16> = copies.iter().filter(|c| c.won).map(|c| c.hp_left).collect();
    hp_wins.sort_unstable();
    let mut lens: Vec<u64> = copies.iter().map(|c| c.frames_len).collect();
    lens.sort_unstable();

    let (hp_min, hp_med, hp_max) = if hp_wins.is_empty() {
        (0, 0, 0)
    } else {
        (
            hp_wins[0],
            hp_wins[hp_wins.len() / 2],
            hp_wins[hp_wins.len() - 1],
        )
    };
    let len_min_s = lens[0] as f64 / 59.7275;
    let len_med_s = lens[lens.len() / 2] as f64 / 59.7275;
    let len_max_s = lens[lens.len() - 1] as f64 / 59.7275;

    println!(
        "BUGSY_143 starter={starter:?} lead_level={lead_level} lead_hp={lead_hp} copies={COPIES} workers={WORKERS} wall_s={:.1}",
        started.elapsed().as_secs_f64()
    );
    println!(
        "distinct_story_and_length={} distinct_story_only={} distinct_length_only={}",
        both.len(),
        stories.len(),
        lengths.len()
    );
    println!(
        "wins={wins} losses={losses} win_hp_left_min_med_max={hp_min}/{hp_med}/{hp_max} game_s_min_med_max={len_min_s:.1}/{len_med_s:.1}/{len_max_s:.1}"
    );
}

fn text_schedule(mut frame: u32, count: u32) -> Vec<Segment> {
    let end = frame + count;
    let mut segments = Vec::new();
    while frame < end {
        let into = frame % 16;
        let (keys, left) = if into < 4 {
            (B, 4 - into)
        } else {
            (0, 16 - into)
        };
        let frames = left.min(end - frame);
        segments.push(Segment {
            keys: u16::from(keys),
            frames: u16::try_from(frames).unwrap_or(16),
        });
        frame += frames;
    }
    segments
}

fn receive_dvs(driver: &mut impl Driver, seen: &mut Option<u32>) -> Dvs {
    const LIMIT: u32 = 6000;
    let mut played = 0u32;
    let mut next = seen.unwrap_or(2);
    while played < LIMIT {
        let obs = driver.run(&text_schedule(played, next)).unwrap();
        played += next;
        if let Some(first) = obs.party.as_ref().and_then(|p| p.first())
            && obs.party.as_ref().is_some_and(|p| p.len() == 1)
        {
            *seen = Some(played);
            return first.dvs;
        }
        next = 2;
    }
    panic!("starter was not obtained within {LIMIT} frames");
}

fn pack_dvs(dvs: Dvs) -> u16 {
    (u16::from(dvs.attack) << 12)
        | (u16::from(dvs.defense) << 8)
        | (u16::from(dvs.speed) << 4)
        | u16::from(dvs.special)
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn crystal_starter_256x256_arrival_wait_split() {
    const ARRIVALS: u32 = 256;
    const WAITS: u32 = 256;
    const WORKERS: usize = 6;
    let started = Instant::now();
    let scratch = Scratch::new("256x256");
    let root_session = blank_cartridge(&scratch.0);

    let bedroom_cp = {
        let mut client = worker(&root_session);
        let mut driver = WorkerDriver::start(&mut client).unwrap();
        let obs = continue_saved_game(&mut driver, 8000).unwrap();
        assert_eq!(
            obs.location.as_ref().and_then(|l| l.map.as_deref()),
            Some("PLAYERS_HOUSE_2F")
        );
        driver.checkpoint("bedroom").unwrap()
    };

    let next_arrival = AtomicU32::new(0);
    let done_arrivals = AtomicU32::new(0);
    let counts_all: Mutex<BTreeMap<u16, u32>> = Mutex::new(BTreeMap::new());
    let counts_64: Mutex<BTreeMap<u16, u32>> = Mutex::new(BTreeMap::new());
    let shinies = AtomicU32::new(0);
    let perfects = AtomicU32::new(0);
    let branches_root = scratch.0.join("branches");
    fs::create_dir(&branches_root).unwrap();

    thread::scope(|scope| {
        for worker_idx in 0..WORKERS {
            let root_session = &root_session;
            let bedroom_cp = &bedroom_cp;
            let branches_root = &branches_root;
            let next_arrival = &next_arrival;
            let done_arrivals = &done_arrivals;
            let counts_all = &counts_all;
            let counts_64 = &counts_64;
            let shinies = &shinies;
            let perfects = &perfects;
            scope.spawn(move || {
                let worker_dir = branches_root.join(format!("w{worker_idx}"));
                fs::create_dir(&worker_dir).unwrap();
                let (branch_dir, copy_cp) =
                    session::branch(root_session, bedroom_cp, &worker_dir).unwrap();
                let mut client = worker(&branch_dir);
                let mut driver = WorkerDriver::start(&mut client).unwrap();

                loop {
                    let arrival = next_arrival.fetch_add(1, Ordering::Relaxed);
                    if arrival >= ARRIVALS {
                        break;
                    }
                    let mut attempt = 0u32;
                    let arrival_dvs = loop {
                        attempt += 1;
                        let run_one = (|| -> pokebrute::Result<Vec<Dvs>> {
                            driver.restore(&copy_cp)?;
                            driver.idle(u64::from(arrival))?;
                            search::route_to_crystal_starter(
                                &mut driver,
                                CrystalStarter::Cyndaquil,
                            )?;
                            search::approach_roll(&mut driver)?;
                            driver.mark()?;

                            let mut seen = None;
                            let mut out = Vec::with_capacity(WAITS as usize);
                            for wait in 0..WAITS {
                                driver.rewind()?;
                                driver.idle(u64::from(wait))?;
                                out.push(receive_dvs(&mut driver, &mut seen));
                            }
                            Ok(out)
                        })();
                        match run_one {
                            Ok(out) => break out,
                            Err(err) if attempt < 3 && !driver.client.alive() => {
                                eprintln!(
                                    "arrival {arrival} worker died (attempt {attempt}), respawning: {err}"
                                );
                                drop(driver);
                                drop(client);
                                client = worker(&branch_dir);
                                driver = WorkerDriver::start(&mut client).unwrap();
                            }
                            Err(err) => panic!("arrival {arrival} failed: {err}"),
                        }
                    };

                    let mut local_all: BTreeMap<u16, u32> = BTreeMap::new();
                    let mut local_64: BTreeMap<u16, u32> = BTreeMap::new();
                    let mut local_shiny = 0u32;
                    let mut local_perfect = 0u32;
                    for (wait, dvs) in arrival_dvs.into_iter().enumerate() {
                        let packed = pack_dvs(dvs);
                        *local_all.entry(packed).or_insert(0) += 1;
                        if arrival < 64 && (wait as u32) < 64 {
                            *local_64.entry(packed).or_insert(0) += 1;
                        }
                        if gen2_shiny(&dvs) {
                            local_shiny += 1;
                            if dvs.attack == 15 {
                                local_perfect += 1;
                            }
                        }
                    }
                    let mut guard = counts_all.lock().unwrap();
                    for (k, v) in local_all {
                        *guard.entry(k).or_insert(0) += v;
                    }
                    drop(guard);
                    let mut guard = counts_64.lock().unwrap();
                    for (k, v) in local_64 {
                        *guard.entry(k).or_insert(0) += v;
                    }
                    drop(guard);
                    shinies.fetch_add(local_shiny, Ordering::Relaxed);
                    perfects.fetch_add(local_perfect, Ordering::Relaxed);
                    let done = done_arrivals.fetch_add(1, Ordering::Relaxed) + 1;
                    if done.is_multiple_of(32) || done == ARRIVALS {
                        println!(
                            "wait_split progress: {done}/{ARRIVALS} arrivals ({:.1}s)",
                            started.elapsed().as_secs_f64()
                        );
                    }
                }
            });
        }
    });

    let all = counts_all.into_inner().unwrap();
    let sub64 = counts_64.into_inner().unwrap();
    let total_all: u64 = all.values().map(|&v| u64::from(v)).sum();
    let total_64: u64 = sub64.values().map(|&v| u64::from(v)).sum();
    assert_eq!(total_all, u64::from(ARRIVALS * WAITS));
    assert_eq!(total_64, 4096);

    let pairs = |map: &BTreeMap<u16, u32>| -> u64 {
        map.values()
            .map(|&c| {
                let c = u64::from(c);
                c * (c - 1) / 2
            })
            .sum()
    };
    let expected = |n: f64| 65536.0 * (1.0 - (1.0 - 1.0 / 65536.0_f64).powf(n));
    let expected_pairs = |n: f64| n * (n - 1.0) / (2.0 * 65536.0);

    let max_wait = (ARRIVALS - 1) + (WAITS - 1);
    println!(
        "WAIT_SPLIT_144_64x64 total={total_64} distinct={} expected={:.1} equal_pairs={} expected_pairs={:.1} max_wait_frames=126 max_wait_s={:.2}",
        sub64.len(),
        expected(4096.0),
        pairs(&sub64),
        expected_pairs(4096.0),
        126.0 / 59.7275
    );
    println!(
        "WAIT_SPLIT_144_256x256 total={total_all} distinct={} expected={:.1} equal_pairs={} expected_pairs={:.1} shinies={} perfect_shinies={} max_wait_frames={max_wait} max_wait_s={:.2} wall_s={:.1} workers={WORKERS}",
        all.len(),
        expected(65536.0),
        pairs(&all),
        expected_pairs(65536.0),
        shinies.load(Ordering::Relaxed),
        perfects.load(Ordering::Relaxed),
        f64::from(max_wait) / 59.7275,
        started.elapsed().as_secs_f64()
    );
    assert!(sub64.len() >= 3770, "64x64 subset missed bar of 3770");
}

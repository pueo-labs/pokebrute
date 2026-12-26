//! Real Crystal 1.1 verification of Episode 2: Day Care -> Goldenrod City ->
//! Whitney Plain Badge (`C1`) -> Floria & Flower Shop Squirtbottle (`C2`)
//! (#161, #162, #164, #166).
//!
//! Starts from a blank Crystal 1.1 cartridge. Uses `POKEBRUTE_CRYSTAL_ROM` and
//! `POKEBRUTE_BACKEND` if set, falling back to `.local/fixtures/crystal/` and
//! `build/native/`. Never modifies any fixture file.

use pokebrute::{
    campaign::{MilestoneStatus, evaluate_campaign},
    client::Client,
    egg,
    game::crystal_campaign::CRYSTAL_CAMPAIGN,
    goldenrod::{
        GoldenrodSettings, fetch_squirtbottle, has_plain_badge, has_squirtbottle, reach_plain_badge,
    },
    routine::WorkerDriver,
    search::CrystalStarter,
    session,
    world::WorldGraph,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-episode2-{name}-{}",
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

fn fixture(env_name: &str, relative: &str) -> PathBuf {
    std::env::var_os(env_name)
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(relative))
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

#[test]
#[ignore = "Requires the private Crystal 1.1 ROM fixture and built native bridge"]
fn wins_whitney_plain_badge_and_collects_squirtbottle() {
    let scratch = Scratch::new("goldenrod");
    let rom_path = fixture(
        "POKEBRUTE_CRYSTAL_ROM",
        ".local/fixtures/crystal/crystal.gbc",
    );
    let rom = fs::read(&rom_path).expect("read Crystal 1.1 ROM");
    let graph = WorldGraph::from_crystal_rom(&rom).expect("parse Crystal 1.1 WorldGraph");

    let session = session::prepare(&rom_path, None, &scratch.0).expect("prepare blank cartridge");
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client = Client::spawn_headless(executable, &session, &native_backend()).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    // 1. Reach Day Care on Route 34 from a blank Crystal 1.1 cartridge.
    let day_care = egg::reach_day_care(&mut driver, CrystalStarter::Cyndaquil)
        .expect("reach Day Care on Route 34");
    println!(
        "arrived_day_care: map={:?} lead_lv={:?}",
        day_care.location.as_ref().and_then(|l| l.map.as_deref()),
        day_care
            .party
            .as_ref()
            .and_then(|p| p.first())
            .map(|m| m.level),
    );

    // 2. Navigate north into Goldenrod City via WorldGraph, heal, shop Super
    //    Potions, train on Route 34 if needed, and beat Whitney for Plain Badge (C1).
    let settings = GoldenrodSettings::default();
    let (after_c1, c1_report) =
        reach_plain_badge(&mut driver, &graph, &settings).expect("earn Plain Badge from Whitney");
    assert_eq!(has_plain_badge(&after_c1), Some(true));
    assert_eq!(
        c1_report.whitney_prompt_rule.as_deref(),
        Some("c1_whitney_second_talk")
    );
    let facts_c1 = after_c1.story_facts.as_ref().expect("story_facts after C1");
    let eval_c1 = evaluate_campaign(CRYSTAL_CAMPAIGN, facts_c1);
    assert_eq!(eval_c1.statuses["C1"], MilestoneStatus::Done);
    println!("after_c1={c1_report:?}");

    // 3. Visit Route 36 Floria and Goldenrod Flower Shop for Squirtbottle (C2).
    let (after_c2, c2_report) = fetch_squirtbottle(&mut driver, &graph, &settings, c1_report)
        .expect("collect Squirtbottle from Goldenrod Flower Shop");
    assert_eq!(has_squirtbottle(&after_c2), Some(true));
    assert_eq!(
        c2_report.floria_prompt_rule.as_deref(),
        Some("c2_floria_route_36")
    );
    assert_eq!(
        c2_report.flower_shop_prompt_rule.as_deref(),
        Some("c2_flower_shop_squirtbottle")
    );
    let facts_c2 = after_c2.story_facts.as_ref().expect("story_facts after C2");
    let eval_c2 = evaluate_campaign(CRYSTAL_CAMPAIGN, facts_c2);
    assert_eq!(eval_c2.statuses["C1"], MilestoneStatus::Done);
    assert_eq!(eval_c2.statuses["C2"], MilestoneStatus::Done);
    println!(
        "after_c2={c2_report:?} eval_c1={:?} eval_c2={:?}",
        eval_c2.statuses["C1"], eval_c2.statuses["C2"]
    );
}

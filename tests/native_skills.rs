//! Crystal Episode 1 roads exercised through the typed skill layer.
//!
//! Requires `.local/fixtures/crystal/crystal.gbc` (or `POKEBRUTE_CRYSTAL_ROM`)
//! and the built native bridge (`POKEBRUTE_BACKEND` or `build/native`).

use pokebrute::{
    client::Client,
    road::{Run, Settings},
    routine::WorkerDriver,
    search::CrystalStarter,
    session,
    skill::{
        Milestone, SkillContext, SkillOutcome, Target, evaluate_preconditions, inspect_skills,
        run_road_with_skills,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-skills-{name}-{}",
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

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn crystal_poke_balls_and_old_rod_pass_through_typed_skills() {
    let scratch = Scratch::new("roads");
    let session = blank_cartridge(&scratch.0);
    let mut client = worker(&session);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let mut run = Run::new(&mut driver);

    // Run Poke Balls milestone through the typed skill layer with default road settings.
    let (poke_report, poke_memory) = run_road_with_skills(
        &mut run,
        Milestone::PokeBalls,
        CrystalStarter::Cyndaquil,
        Settings::default(),
        &[],
        1_200_000,
    );
    assert_eq!(
        poke_report.outcome,
        SkillOutcome::Done,
        "poke-balls failed: {poke_report:#?}"
    );
    assert!(
        poke_report
            .verification
            .as_ref()
            .is_some_and(|v| v.verified)
    );
    assert!(poke_report.frames_spent > 0);

    // Inspect legal options at the Poke Balls stop and confirm every offered
    // skill passes the exact same precondition check execution uses.
    let obs = pokebrute::routine::Driver::run(
        &mut run,
        &[pokebrute::protocol::Segment { keys: 0, frames: 2 }],
    )
    .unwrap();
    let mut ctx = SkillContext::with_settings(Settings::default(), CrystalStarter::Cyndaquil);
    ctx.memory = poke_memory.clone();
    ctx.losses = run.losses().cloned();
    ctx.search_driver_available = true;
    let menu = inspect_skills(&obs, &ctx, Some(Milestone::OldRodReady));
    assert!(menu.offered.len() >= 2, "{:#?}", menu.offered);
    assert_eq!(menu.offered.iter().filter(|o| o.is_default).count(), 1);
    for opt in &menu.offered {
        let checks = evaluate_preconditions(&opt.skill, &opt.targets, &obs, &ctx);
        assert!(
            checks.iter().all(|c| c.passed),
            "offered {:?} failed preconditions: {checks:#?}",
            opt.skill
        );
    }

    // Continue through to the Old Rod ready stop via the typed skill layer.
    let (rod_report, _rod_memory) = run_road_with_skills(
        &mut run,
        Milestone::OldRodReady,
        CrystalStarter::Cyndaquil,
        Settings::default(),
        &[Target::Milestone(Milestone::ZephyrBadge)],
        2_400_000,
    );
    assert_eq!(
        rod_report.outcome,
        SkillOutcome::Done,
        "old-rod failed: {rod_report:#?}"
    );
    assert!(rod_report.verification.as_ref().is_some_and(|v| v.verified));
    println!(
        "poke_balls: {:?} in {} frames; old_rod_ready: {:?} in {} frames; losses: {:?}",
        poke_report.outcome,
        poke_report.frames_spent,
        rod_report.outcome,
        rod_report.frames_spent,
        rod_report.losses_observed
    );
}

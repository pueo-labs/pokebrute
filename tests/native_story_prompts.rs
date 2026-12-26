//! Real Crystal 1.1 verification of story facts, badges, weekday, all four
//! bag pockets, and fail-closed prompt handling (#160, #162).
//!
//! Uses `POKEBRUTE_CRYSTAL_ROM`, `POKEBRUTE_CRYSTAL_SAVE`, and
//! `POKEBRUTE_BACKEND` if set, falling back to `.local/fixtures/crystal/` and
//! `build/native/`. Never modifies any fixture file.

use pokebrute::{
    client::Client,
    game::{
        crystal_facts::{CRYSTAL_FLAGS, verify_story_agreement},
        crystal_prompts::decide_crystal_prompt,
    },
    prompt::{PromptContext, PromptDecision},
    protocol::Segment,
    routine::{A, DOWN, Driver, LEFT, RIGHT, START, WorkerDriver},
    session,
    story::{StatusCondition, decode_gen2_status},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-story-{name}-{}",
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

fn press(
    driver: &mut WorkerDriver<'_>,
    keys: u8,
    hold: u16,
    wait: u16,
) -> pokebrute::observation::Observation {
    driver
        .run(&[
            Segment {
                keys: u16::from(keys),
                frames: hold,
            },
            Segment {
                keys: 0,
                frames: wait,
            },
        ])
        .unwrap()
}

#[test]
#[ignore = "Requires the private Crystal 1.1 ROM/save fixtures and built native bridge"]
fn reads_twenty_consistent_pocket_and_story_observations_and_fails_closed_on_unknown_prompts() {
    let scratch = Scratch::new("pockets");
    let rom = fixture(
        "POKEBRUTE_CRYSTAL_ROM",
        ".local/fixtures/crystal/crystal.gbc",
    );
    let save = fixture(
        "POKEBRUTE_CRYSTAL_SAVE",
        ".local/fixtures/crystal/progress.sav",
    );
    let session = session::prepare(&rom, Some(&save), &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client = Client::spawn_headless(executable, &session, &native_backend()).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    // Boot into the saved game (wait until the overworld scene is active).
    for _ in 0..32 {
        let obs = press(&mut driver, A, 6, 40);
        if obs.scene == pokebrute::observation::Scene::Overworld && obs.location.is_some() {
            break;
        }
    }
    let settled = driver
        .run(&[Segment {
            keys: 0,
            frames: 20,
        }])
        .unwrap();
    assert_eq!(
        settled.scene,
        pokebrute::observation::Scene::Overworld,
        "expected saved game overworld, got {:?} text={:?}",
        settled.scene,
        settled.screen_text
    );

    // Open the start menu and select PACK by its visible cursor line.
    let mut menu_obs = press(&mut driver, START, 6, 30);
    let mut opened_pack = false;
    for _ in 0..8 {
        if menu_obs
            .menu
            .as_ref()
            .is_some_and(|menu| menu.cursor_line.contains("PACK"))
        {
            menu_obs = press(&mut driver, A, 6, 40);
            opened_pack = true;
            break;
        }
        menu_obs = press(&mut driver, DOWN, 4, 18);
    }
    assert!(
        opened_pack,
        "could not open PACK from start menu: {:?} {:?}",
        menu_obs.menu, menu_obs.screen_text
    );
    let mut readings = 0usize;
    let mut story_checks = 0usize;
    let mut handover_checks = 0usize;
    let mut pockets_seen = 0usize;

    let steps = [
        (0, 0, 20),
        (RIGHT, 4, 24),
        (0, 0, 20),
        (RIGHT, 4, 24),
        (0, 0, 20),
        (RIGHT, 4, 24),
        (0, 0, 20),
        (RIGHT, 4, 24),
        (0, 0, 20),
        (RIGHT, 4, 24),
        (0, 0, 20),
        (LEFT, 4, 24),
        (0, 0, 20),
        (LEFT, 4, 24),
        (0, 0, 20),
        (LEFT, 4, 24),
        (0, 0, 20),
        (LEFT, 4, 24),
        (0, 0, 20),
        (LEFT, 4, 24),
    ];

    for (key, hold, wait) in steps {
        let obs = if key == 0 {
            driver
                .run(&[Segment {
                    keys: 0,
                    frames: wait,
                }])
                .unwrap()
        } else {
            press(&mut driver, key, hold, wait)
        };
        let facts = obs.story_facts.as_ref().expect("story_facts present");
        let pockets = obs.pockets.as_ref().expect("pockets present");
        let story = obs.story.as_ref().expect("story present");

        // Zero disagreement between legacy 7-flag Story and expanded StoryFacts.
        verify_story_agreement(story, facts).expect("story agreement");
        assert_eq!(facts.flags.len(), CRYSTAL_FLAGS.len());
        story_checks += 1;

        assert!(facts.johto_badges.is_some());
        assert!(facts.kanto_badges.is_some());
        assert!(facts.weekday.is_some());
        if let Some(player) = &obs.player {
            assert_eq!(facts.johto_badges, Some(player.badges));
        }

        // All four pockets must validate cleanly and agree with legacy `Bag`.
        let items = pockets.items.as_ref().expect("items pocket");
        let key_items = pockets.key_items.as_ref().expect("key_items pocket");
        let balls = pockets.balls.as_ref().expect("balls pocket");
        let tm_hms = pockets.tm_hms.as_ref().expect("tm_hms pocket");
        if let Some(bag) = &obs.bag {
            assert_eq!(balls, &bag.balls);
            assert_eq!(key_items, &bag.key_items);
        }
        let screen = obs.screen_text.as_ref().expect("screen_text present");
        let joined = screen.join(" ");
        assert!(
            joined.contains("CANCEL") || joined.contains("POCKET"),
            "reading {readings}: expected Pack screen on display, got {screen:?}"
        );
        if readings < 8 {
            println!(
                "  reading {readings}: items={} key={} balls={} tm_hm={} screen_head={:?}",
                items.len(),
                key_items.len(),
                balls.len(),
                tm_hms.len(),
                screen
                    .iter()
                    .filter(|line| !line.trim().is_empty())
                    .take(3)
                    .collect::<Vec<_>>()
            );
        }
        pockets_seen += 1;

        // Party status decoding must succeed on every party member.
        if let Some(party) = &obs.party {
            for mon in party {
                let status = decode_gen2_status(mon.status);
                assert!(matches!(
                    status,
                    StatusCondition::Healthy
                        | StatusCondition::Asleep { .. }
                        | StatusCondition::Poisoned
                        | StatusCondition::Burned
                        | StatusCondition::Frozen
                        | StatusCondition::Paralyzed
                ));
            }
        }

        // Unknown / unmapped real screens must always hand over (never blindly press A).
        if let Some(screen) = &obs.screen_text {
            let decision = decide_crystal_prompt(&PromptContext {
                milestone: "C1",
                map: obs.location.as_ref().and_then(|loc| loc.map.as_deref()),
                step: None,
                screen_text: screen,
                story: Some(facts),
            });
            assert!(
                matches!(decision, PromptDecision::HandOver { .. }),
                "expected HandOver on real screen {screen:?}, got {decision:?}"
            );
            handover_checks += 1;
        }
        readings += 1;
    }

    assert_eq!(readings, 20);
    assert_eq!(pockets_seen, 20);
    assert_eq!(story_checks, 20);
    assert_eq!(handover_checks, 20);

    let facts = settled.story_facts.as_ref().unwrap();
    println!(
        "Crystal 1.1 story/pocket check: readings={readings}, flags={}, johto={:?}, kanto={:?}, weekday={:?}, handovers={handover_checks}",
        facts.flags.len(),
        facts.johto_badges,
        facts.kanto_badges,
        facts.weekday
    );
}

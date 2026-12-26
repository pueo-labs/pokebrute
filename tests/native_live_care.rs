//! Real Crystal 1.1 verification of `WorldGraph` live navigation, Poke Mart
//! shopping (`buy_at_mart` / `shop_at_mart`), non-empty 20/20 `read_pockets`,
//! `check_gym_readiness` transitioning from `NeedsWork` to `Ready`, and
//! fail-closed `decide_crystal_prompt` on live clerk screens (#160, #161,
//! #162, #164).
//!
//! Starts from a blank Crystal 1.1 cartridge. Uses `POKEBRUTE_CRYSTAL_ROM` and
//! `POKEBRUTE_BACKEND` if set, falling back to `.local/fixtures/crystal/` and
//! `build/native/`. Never modifies any fixture file.

use pokebrute::{
    care::{
        CheckStatus, GymRequirement, ItemOrder, PocketKind, ShoppingTarget, check_gym_readiness,
        shop_at_mart,
    },
    client::Client,
    errand,
    game::{
        crystal_care::{
            HEALING_POTIONS, ITEM_POKE_BALL, ITEM_POTION, PRICE_POKE_BALL, PRICE_POTION,
            falkner_readiness,
        },
        crystal_facts::{CRYSTAL_FLAGS, verify_story_agreement},
        crystal_prompts::decide_crystal_prompt,
        methods,
    },
    observation::{ItemCount, Scene},
    prompt::{HandOverReason, PromptContext, PromptDecision},
    protocol::Segment,
    routine::{A, Driver, LEFT, UP, WorkerDriver},
    search::CrystalStarter,
    session, walk,
    world::{Capabilities, MapKey, WorldGraph, WorldStep},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-live-care-{name}-{}",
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

fn map_key(name: &str) -> MapKey {
    MapKey::from(methods::map_key(name).expect("Crystal map name"))
}

fn qty(list: &[ItemCount], item: u8) -> u8 {
    list.iter()
        .filter(|entry| entry.item == item)
        .fold(0u8, |sum, entry| sum.saturating_add(entry.count))
}

#[test]
#[ignore = "Requires the private Crystal 1.1 ROM fixture and built native bridge"]
fn reaches_cherrygrove_mart_via_world_graph_shops_and_verifies_nonempty_pockets() {
    let scratch = Scratch::new("mart");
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

    // 1. Play from a blank cartridge through Elm's errand so Cherrygrove Mart
    //    sells Poke Balls and the bag starts with 5 Poke Balls (and 1 Potion).
    let route_29 = errand::reach_route_29_with_poke_balls(&mut driver, CrystalStarter::Cyndaquil)
        .expect("reach Route 29 with Poke Balls");
    let start_loc = route_29.location.as_ref().expect("Route 29 location");
    let start_map = MapKey::from_walk_key(walk::map_key(&route_29).expect("Route 29 map key"))
        .expect("grouped map key");
    let cherrygrove_city = map_key("CHERRYGROVE_CITY");
    let cherrygrove_mart = map_key("CHERRYGROVE_MART");
    let cherrygrove_center = map_key("CHERRYGROVE_POKECENTER_1F");

    let route = graph
        .plan_route_from_tile(
            start_map,
            (start_loc.x, start_loc.y),
            cherrygrove_mart,
            &Capabilities::none(),
        )
        .expect("WorldGraph route from Route 29 to Cherrygrove Mart");
    assert!(
        route.iter().any(|step| matches!(
            step,
            WorldStep::CrossEdge { to, .. } if *to == cherrygrove_city
        )),
        "expected route through CHERRYGROVE_CITY, got {route:?}"
    );
    assert!(
        route.iter().any(|step| matches!(
            step,
            WorldStep::UseWarp { from, tile: (23, 3), to, landing: Some((3, 7)) }
                if *from == cherrygrove_city && *to == cherrygrove_mart
        )),
        "expected ROM-derived Cherrygrove Mart door (23, 3), got {route:?}"
    );
    println!("planned_route={route:?}");

    let mut obs = graph
        .follow_route(
            &mut driver,
            cherrygrove_mart,
            &Capabilities::none(),
            &[],
            12,
        )
        .expect("follow WorldGraph route into Cherrygrove Mart");
    assert_eq!(walk::map_key(&obs), Some(cherrygrove_mart.to_walk_key()));

    // Heal via WorldGraph if the rival battle in Cherrygrove damaged the lead.
    let hurt = obs
        .party
        .as_ref()
        .and_then(|party| party.first())
        .is_some_and(|lead| lead.hp < lead.max_hp);
    if hurt {
        graph
            .follow_route(
                &mut driver,
                cherrygrove_center,
                &Capabilities::none(),
                &[],
                12,
            )
            .expect("WorldGraph route to Cherrygrove Pokemon Center");
        let healed = walk::walk(
            &mut driver,
            cherrygrove_center.to_walk_key(),
            walk::Goal::Tile(3, 3),
            &[],
            60_000,
        )
        .expect("walk to nurse");
        assert_eq!(
            healed.location.as_ref().map(|loc| (loc.x, loc.y)),
            Some((3, 3))
        );
        walk::tap(&mut driver, UP).unwrap();
        driver
            .run(&[
                Segment {
                    keys: u16::from(A),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 16,
                },
            ])
            .unwrap();
        let mut center_obs = driver
            .run(&[Segment {
                keys: 0,
                frames: 12,
            }])
            .unwrap();
        for _ in 0..80 {
            if center_obs.scene == Scene::Overworld
                && center_obs
                    .party
                    .as_ref()
                    .and_then(|p| p.first())
                    .is_some_and(|lead| lead.hp == lead.max_hp)
            {
                break;
            }
            let key = if center_obs
                .menu
                .as_ref()
                .is_some_and(|menu| menu.cursor_line.contains("YES"))
            {
                A
            } else {
                pokebrute::routine::B
            };
            center_obs = driver
                .run(&[
                    Segment {
                        keys: u16::from(key),
                        frames: 4,
                    },
                    Segment {
                        keys: 0,
                        frames: 20,
                    },
                ])
                .unwrap();
        }
        obs = graph
            .follow_route(
                &mut driver,
                cherrygrove_mart,
                &Capabilities::none(),
                &[],
                12,
            )
            .expect("WorldGraph route back to Cherrygrove Mart");
        assert_eq!(walk::map_key(&obs), Some(cherrygrove_mart.to_walk_key()));
    }

    let before_money = obs.player.as_ref().expect("player money before").money;
    let before_lead = obs
        .party
        .as_ref()
        .and_then(|p| p.first())
        .expect("lead before")
        .clone();
    let before_pockets = obs.pockets.as_ref().expect("pockets before");
    let before_items = before_pockets.items.as_deref().expect("items before");
    let before_balls = before_pockets.balls.as_deref().expect("balls before");
    let before_potions = qty(before_items, ITEM_POTION);
    let before_poke_balls = qty(before_balls, ITEM_POKE_BALL);

    let falkner_before = check_gym_readiness(&obs, Some(before_items), &falkner_readiness());
    let mart_req = GymRequirement {
        gym: "Cherrygrove check",
        min_level: before_lead.level,
        potion_items: HEALING_POTIONS.to_vec(),
        min_potions: 3,
        poke_ball_item: ITEM_POKE_BALL,
        min_poke_balls: 6,
    };
    let report_before = check_gym_readiness(&obs, Some(before_items), &mart_req);
    println!(
        "before: money={before_money} lead_lv={} hp={}/{} potions={before_potions} balls={before_poke_balls} falkner_ready={} mart_check_ready={}",
        before_lead.level,
        before_lead.hp,
        before_lead.max_hp,
        falkner_before.ready,
        report_before.ready
    );
    assert!(!report_before.ready);
    assert_eq!(report_before.items[2].status, CheckStatus::NeedsWork);
    assert_eq!(report_before.items[3].status, CheckStatus::NeedsWork);

    // 2. Talk to the Cherrygrove Mart clerk behind the counter at (1, 3) from
    //    (3, 3) facing LEFT.
    let at_counter = walk::walk(
        &mut driver,
        cherrygrove_mart.to_walk_key(),
        walk::Goal::Tile(3, 3),
        &[],
        60_000,
    )
    .expect("walk to Cherrygrove Mart counter");
    assert_eq!(
        at_counter.location.as_ref().map(|loc| (loc.x, loc.y)),
        Some((3, 3))
    );
    walk::tap(&mut driver, LEFT).unwrap();
    let mut clerk_obs = driver
        .run(&[
            Segment {
                keys: u16::from(A),
                frames: 4,
            },
            Segment {
                keys: 0,
                frames: 24,
            },
        ])
        .unwrap();
    for _ in 0..20 {
        if clerk_obs.menu.is_some() {
            break;
        }
        clerk_obs = driver
            .run(&[
                Segment {
                    keys: u16::from(A),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 20,
                },
            ])
            .unwrap();
    }
    assert!(
        clerk_obs.menu.is_some(),
        "expected Cherrygrove Mart clerk menu, got scene={:?} text={:?}",
        clerk_obs.scene,
        clerk_obs.screen_text
    );

    // 3. Fail-closed prompt check on the real clerk menu screen (#162).
    let clerk_screen = clerk_obs.screen_text.as_deref().expect("clerk screen text");
    let prompt_decision = decide_crystal_prompt(&PromptContext {
        milestone: "C1",
        map: clerk_obs.location.as_ref().and_then(|l| l.map.as_deref()),
        step: None,
        screen_text: clerk_screen,
        story: clerk_obs.story_facts.as_ref(),
    });
    assert_eq!(
        prompt_decision,
        PromptDecision::HandOver {
            reason: HandOverReason::UnmappedPrompt,
        },
        "expected UnmappedPrompt HandOver on clerk screen {clerk_screen:?}"
    );
    println!("prompt_handover={prompt_decision:?}");

    // 4. Top up to 3 Potions and 6 Poke Balls while keeping >= 1000 money.
    //    (A blank Crystal playthrough starts with 1 Potion and 5 Poke Balls
    //    after Elm's errand, so this buys 2 Potions + 1 Poke Ball = 800.)
    let money_floor = 1_000u32;
    let target = ShoppingTarget {
        money_floor,
        orders: vec![
            ItemOrder {
                item: ITEM_POTION,
                name: "POTION",
                target_count: 3,
                unit_price: PRICE_POTION,
                pocket: PocketKind::Items,
            },
            ItemOrder {
                item: ITEM_POKE_BALL,
                name: "POKE BALL",
                target_count: 6,
                unit_price: PRICE_POKE_BALL,
                pocket: PocketKind::Balls,
            },
        ],
    };
    let (after_shop, plan) = shop_at_mart(&mut driver, &clerk_obs, &target, 120_000)
        .expect("live Cherrygrove Mart purchase");
    assert!(!plan.buys.is_empty());
    assert!(plan.shortfall.is_empty(), "unexpected shortfall: {plan:?}");
    let after_money = after_shop
        .player
        .as_ref()
        .expect("player money after")
        .money;
    assert_eq!(before_money - after_money, plan.spent);
    assert!(after_money >= money_floor);
    println!(
        "shop_plan={plan:?} money_before={before_money} money_after={after_money} floor={money_floor}"
    );

    // 5. Verify non-empty items and balls pockets 20 of 20 live readings (#160).
    let expected_potions = before_potions + 3u8.saturating_sub(before_potions);
    let expected_balls = before_poke_balls + 6u8.saturating_sub(before_poke_balls);
    let mut verified_readings = 0usize;
    for idx in 0..20 {
        let obs = driver
            .run(&[Segment {
                keys: 0,
                frames: 10 + (idx % 3) as u16,
            }])
            .unwrap();
        let pockets = obs.pockets.as_ref().expect("pockets present");
        let items = pockets.items.as_deref().expect("items decoded");
        let balls = pockets.balls.as_deref().expect("balls decoded");
        let key_items = pockets.key_items.as_deref().expect("key_items decoded");
        let _tm_hms = pockets.tm_hms.as_deref().expect("tm_hms decoded");
        assert!(!items.is_empty(), "reading {idx}: items pocket was empty");
        assert!(!balls.is_empty(), "reading {idx}: balls pocket was empty");
        assert_eq!(qty(items, ITEM_POTION), expected_potions);
        assert_eq!(qty(balls, ITEM_POKE_BALL), expected_balls);
        if let Some(bag) = &obs.bag {
            assert_eq!(balls, bag.balls.as_slice());
            assert_eq!(key_items, bag.key_items.as_slice());
        }
        let facts = obs.story_facts.as_ref().expect("story_facts present");
        let story = obs.story.as_ref().expect("story present");
        verify_story_agreement(story, facts).expect("story agreement");
        assert_eq!(facts.flags.len(), CRYSTAL_FLAGS.len());
        verified_readings += 1;
    }
    assert_eq!(verified_readings, 20);

    // 6. Verify gym readiness transitions from NeedsWork -> Ready (#164).
    let after_items = after_shop
        .pockets
        .as_ref()
        .and_then(|p| p.items.as_deref())
        .expect("after items");
    let report_after = check_gym_readiness(&after_shop, Some(after_items), &mart_req);
    let falkner_after = check_gym_readiness(&after_shop, Some(after_items), &falkner_readiness());
    println!(
        "after: readings={verified_readings}/20 items={expected_potions}xPotion balls={expected_balls}xPokeBall mart_check_ready={} falkner_ready={}",
        report_after.ready, falkner_after.ready
    );
    assert!(
        report_after.ready,
        "expected Ready after shopping, got {report_after:?}"
    );
}

//! Real-ROM live overworld + wild-battle verification for English LeafGreen 1.0 (#172, #173).

use pokebrute::{
    client::Client,
    game::{
        Game,
        leafgreen_live::{decode_leafgreen_snapshot, read_leafgreen_live},
        leafgreen_play::{
            VirtualMap, active_npc_tiles, boot_to_overworld, map_connections,
            play_overworld_and_one_wild_battle,
        },
    },
    routine::WorkerDriver,
    session,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pokebrute-native-leafgreen-play-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rom_path() -> PathBuf {
    std::env::var_os("POKEBRUTE_LEAFGREEN_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/leafgreen/leafgreen.gba")
        })
}

fn save_path() -> PathBuf {
    std::env::var_os("POKEBRUTE_LEAFGREEN_SAVE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/leafgreen/progress.sav")
        })
}

fn backend_path() -> PathBuf {
    std::env::var_os("POKEBRUTE_BACKEND")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let dir = if cfg!(windows) {
                "build/native/Release"
            } else {
                "build/native"
            };
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(dir)
                .join(format!(
                    "{}pokebrute_runtime{}",
                    std::env::consts::DLL_PREFIX,
                    std::env::consts::DLL_SUFFIX
                ))
        })
}

#[test]
#[ignore = "Requires the private LeafGreen 1.0 ROM/save fixtures and built ABI-7 native bridge"]
fn leafgreen_walks_grass_and_completes_one_wild_battle_live() {
    let rom_bytes = fs::read(rom_path()).unwrap();
    assert_eq!(Game::identify(&rom_bytes).unwrap(), Game::LeafGreen);

    let scratch = Scratch::new();
    let sess = session::prepare(&rom_path(), Some(&save_path()), &scratch.0).unwrap();
    let program = env!("CARGO_BIN_EXE_pokebrute");
    let mut client = Client::spawn_headless(Path::new(program), &sess, &backend_path()).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    let start = boot_to_overworld(&mut driver, 80).unwrap();
    let prev = driver.memory().to_vec();
    let vmap = VirtualMap::read(&prev).expect("valid virtual map");
    let place = start.place.expect("start place");
    let npcs = active_npc_tiles(&prev);
    let mut grass_count = 0usize;
    let mut sample_grass = None;
    for y in (place.y - 12).max(0)..(place.y + 12) {
        for x in (place.x - 12).max(0)..(place.x + 12) {
            if vmap.is_tall_grass(&rom_bytes, x, y) {
                grass_count += 1;
                if sample_grass.is_none() {
                    sample_grass = Some((x, y));
                }
            }
        }
    }
    let conns = map_connections(&prev, &rom_bytes);
    println!(
        "start_place={place:?} vmap=({}, {}) size={:?} conns={conns:?} npcs={npcs:?} cell={:?} behavior={:?} grass_nearby={grass_count} sample_grass={sample_grass:?} lead={:?}",
        vmap.xsize,
        vmap.ysize,
        vmap.map_size(),
        vmap.cell(place.x, place.y),
        vmap.behavior(&rom_bytes, place.x, place.y),
        start.party.as_ref().and_then(|p| p.first()).map(|m| (
            m.member.species_index,
            m.member.level,
            m.member.hp,
            m.member.max_hp,
            m.moves,
            m.pp,
        )),
    );
    let report = play_overworld_and_one_wild_battle(&mut driver, &rom_bytes, 200, 12_000).unwrap();
    println!("report={report:?}");

    let end_prev = driver.memory().to_vec();
    let end_snap = decode_leafgreen_snapshot(&end_prev).unwrap();
    let end_vmap = VirtualMap::read(&end_prev);
    let mut end_grass = 0usize;
    let mut end_sample = None;
    if let Some(vm) = end_vmap.as_ref() {
        let (w, h) = vm.map_size();
        for y in 0..h {
            for x in 0..w {
                if vm.is_tall_grass(&rom_bytes, x, y) {
                    end_grass += 1;
                    if end_sample.is_none() {
                        end_sample = Some((x, y));
                    }
                }
            }
        }
    }
    println!(
        "end_snap battle={:?} end_grass={end_grass} end_sample={end_sample:?} in_overworld={} control={} party={:?} end_conns={:?}",
        end_snap.battle.as_ref().map(|b| (
            b.battle_type_flags,
            b.outcome,
            b.control,
            b.action_cursor,
            b.move_cursor,
            b.player.species,
            b.player.hp,
            b.player.max_hp,
            b.opponent.species,
            b.opponent.level,
            b.opponent.hp,
            b.opponent.max_hp,
        )),
        end_snap.in_overworld,
        end_snap.control,
        end_snap.party.as_ref().map(|p| p
            .iter()
            .map(|m| (
                m.member.species_index,
                m.member.level,
                m.member.hp,
                m.member.max_hp
            ))
            .collect::<Vec<_>>()),
        map_connections(&end_prev, &rom_bytes),
    );
    assert!(read_leafgreen_live(&end_prev, &end_prev).is_some());
    assert!(end_snap.place.is_some());

    drop(driver);
    client.stop().unwrap();

    assert!(report.overworld_snapshots >= 10);
    assert!(report.frames_run >= 200);
    assert!(report.unique_sb1_ptrs >= 1);
    assert!(report.unique_sb2_ptrs >= 1);
    assert!(report.unique_keys >= 1);
    assert!(report.battle_entered, "did not enter a real battle");
    assert!(
        report.battle_moves_chosen >= 1,
        "did not choose a move in battle"
    );
    assert!(
        report.returned_to_overworld,
        "did not return cleanly to overworld"
    );
    assert!(
        report.is_wild_battle,
        "expected a wild battle, got battle_type_flags={:?}",
        report.battle_type_flags
    );
    assert!(
        report.grass_steps >= 1,
        "expected at least one step inside tall grass"
    );
}

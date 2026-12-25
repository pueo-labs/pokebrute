//! Real-ROM verification of the tear-safe LeafGreen 1.0 live reader (#172).
//!
//! Run locally with:
//! `cargo test --locked --test native_leafgreen_live -- --ignored --nocapture`

use pokebrute::{
    client::Client,
    game::leafgreen_live::{decode_leafgreen_snapshot, read_leafgreen_live},
    protocol::Segment,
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
            "pokebrute-native-leafgreen-live-{}",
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

fn rom() -> PathBuf {
    std::env::var_os("POKEBRUTE_LEAFGREEN_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/leafgreen/leafgreen.gba")
        })
}

fn save() -> PathBuf {
    std::env::var_os("POKEBRUTE_LEAFGREEN_SAVE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/leafgreen/progress.sav")
        })
}

fn backend() -> PathBuf {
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
#[ignore = "Requires the private LeafGreen 1.0 ROM/save fixtures and built native bridge"]
fn reads_live_leafgreen_save_blocks_across_frames() {
    let scratch = Scratch::new();
    let sess = session::prepare(&rom(), Some(&save()), &scratch.0).unwrap();
    let program = env!("CARGO_BIN_EXE_pokebrute");
    let mut client = Client::spawn_headless(Path::new(program), &sess, &backend()).unwrap();

    let mut driver = WorkerDriver::start(&mut client).unwrap();

    // Advance past boot/title into the loaded overworld.
    for _ in 0..40 {
        driver
            .play(&[
                Segment { keys: 1, frames: 4 },
                Segment {
                    keys: 0,
                    frames: 24,
                },
            ])
            .unwrap();
        if let Some(snap) = decode_leafgreen_snapshot(driver.memory())
            && snap.in_overworld
            && snap.place.is_some()
        {
            break;
        }
    }
    let mut previous = driver.memory().to_vec();
    let mut settled_reads = 0usize;
    let mut last_place = None;
    let mut last_money = None;
    for _ in 0..20 {
        driver.play(&[Segment { keys: 0, frames: 4 }]).unwrap();
        let current = driver.memory().to_vec();
        if let Some(live) = read_leafgreen_live(&previous, &current)
            && live.place.is_some()
            && live.money.is_some()
        {
            settled_reads += 1;
            last_place = live.place;
            last_money = live.money;
        }
        previous = current;
    }
    let single = decode_leafgreen_snapshot(&previous).expect("valid LeafGreen snapshot");
    // Verify tearing guard against a real snapshot whose SaveBlock1 pointer shifted.
    let mut shifted = previous.clone();
    let sb1_ptr_offset = 0x4_0000 + 0x5008;
    let moved = single.save_block_1.unwrap_or(0).wrapping_add(4);
    shifted[sb1_ptr_offset..sb1_ptr_offset + 4].copy_from_slice(&moved.to_le_bytes());
    let torn = read_leafgreen_live(&previous, &shifted).expect("two valid-length snapshots");
    assert_eq!(torn.save_block_1, None);
    assert_eq!(torn.money, None);
    assert_eq!(torn.bag, None);

    drop(driver);
    client.stop().unwrap();

    println!(
        "settled_reads={settled_reads}/20 sb1={:?} sb2={:?} storage={:?} key={:?} place={:?} cell={:?} money={:?} coins={:?} badges={:?} party_len={:?} lead={:?} bag_counts={:?}",
        single.save_block_1.map(|p| format!("{p:#x}")),
        single.save_block_2.map(|p| format!("{p:#x}")),
        single.storage.map(|p| format!("{p:#x}")),
        single.encryption_key.map(|k| format!("{k:#x}")),
        last_place,
        single.current_cell,
        last_money,
        single.coins,
        single.badges,
        single.party.as_ref().map(Vec::len),
        single.party.as_ref().and_then(|p| p.first()).map(|m| (
            m.member.species_index,
            m.member.level,
            m.member.hp,
            m.member.max_hp,
            m.moves,
            m.pp,
            m.attack,
            m.defense,
            m.speed,
            m.sp_attack,
            m.sp_defense,
        )),
        single.bag.as_ref().map(|b| (
            b.items.len(),
            b.key_items.len(),
            b.balls.len(),
            b.tm_hms.len(),
            b.berries.len(),
        )),
    );
    assert!(single.save_block_1.is_some(), "SaveBlock1 pointer unread");
    assert!(single.save_block_2.is_some(), "SaveBlock2 pointer unread");
    assert!(single.encryption_key.is_some(), "encryption key unread");
    assert!(settled_reads > 0, "no settled two-decode reads");
}

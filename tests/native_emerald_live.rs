//! Real-ROM verification of the tear-safe Emerald 1.0 live reader (#174).
//!
//! Run locally with:
//! `cargo test --locked --test native_emerald_live -- --ignored --nocapture`

use pokebrute::{
    client::Client,
    game::emerald_live::{decode_emerald_snapshot, read_emerald_live},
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
            "pokebrute-native-emerald-live-{}",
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
    std::env::var_os("POKEBRUTE_EMERALD_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/emerald/emerald.gba")
        })
}

fn save() -> PathBuf {
    std::env::var_os("POKEBRUTE_EMERALD_SAVE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/emerald/progress.sav")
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
#[ignore = "Requires the private Emerald 1.0 ROM/save fixtures and built native bridge"]
fn reads_live_emerald_save_blocks_across_frames() {
    let scratch = Scratch::new();
    let sess = session::prepare(&rom(), Some(&save()), &scratch.0).unwrap();
    let program = env!("CARGO_BIN_EXE_pokebrute");
    let mut client = Client::spawn_headless(Path::new(program), &sess, &backend()).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    for step in 0..60 {
        let key = if step < 25 { 1 } else { 2 };
        driver
            .play(&[
                Segment {
                    keys: key,
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 24,
                },
            ])
            .unwrap();
        if let Some(snap) = decode_emerald_snapshot(driver.memory())
            && snap.save_block_1.is_some()
            && snap.place.is_some()
            && snap.control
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
        if let Some(live) = read_emerald_live(&previous, &current)
            && live.place.is_some()
            && live.money.is_some()
        {
            settled_reads += 1;
            last_place = live.place;
            last_money = live.money;
        }
        previous = current;
    }
    let single = decode_emerald_snapshot(&previous).expect("valid Emerald snapshot");
    // Verify tearing guard on a real snapshot with shifted SaveBlock1 pointer.
    let mut shifted = previous.clone();
    let sb1_ptr_offset = 0x4_0000 + 0x5d8c;
    let moved = single.save_block_1.unwrap_or(0).wrapping_add(4);
    shifted[sb1_ptr_offset..sb1_ptr_offset + 4].copy_from_slice(&moved.to_le_bytes());
    let torn = read_emerald_live(&previous, &shifted).expect("two valid-length snapshots");
    assert_eq!(torn.save_block_1, None);
    assert_eq!(torn.money, None);
    assert_eq!(torn.bag, None);

    drop(driver);
    client.stop().unwrap();

    println!(
        "settled_reads={settled_reads}/20 cb2={:#x} in_overworld={} control={} sb1={:?} sb2={:?} storage={:?} key={:?} place={:?} cell={:?} money={:?} badges={:?} party_len={:?} bag_counts={:?}",
        single.callback2,
        single.in_overworld,
        single.control,
        single.save_block_1.map(|p| format!("{p:#x}")),
        single.save_block_2.map(|p| format!("{p:#x}")),
        single.storage.map(|p| format!("{p:#x}")),
        single.encryption_key.map(|k| format!("{k:#x}")),
        last_place,
        single.current_cell,
        last_money,
        single.badges,
        single.party.as_ref().map(Vec::len),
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
    assert!(single.in_overworld, "did not detect Emerald overworld cb2");
    assert!(settled_reads > 0, "no settled two-decode reads");
    // Emerald progress.sav carries balls/tm_hms encrypted with a mismatched key
    // (decoding > 999), so fail-closed bag validation must report None rather
    // than accepting bogus item counts.
    assert_eq!(single.bag, None);
    let obs = single.to_observation(0);
    assert_eq!(obs.scene, pokebrute::observation::Scene::Overworld);
    assert_eq!(obs.bag, None);
    assert!(obs.unknown.contains_key("bag"));
}

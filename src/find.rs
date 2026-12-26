//! What a find is tied to: the engine that played it and the point it was
//! played from.

use crate::runtime::{self, Runtime};
use pokebrute::{
    Result,
    game::{self, Game},
    ledger,
    proof::{self, Check, Found, Machine, Place, Proof, Saved, Taken, Values},
    replay::ReplayMachine,
    session::{
        checkpoint::{self, Receipt},
        evidence,
    },
};
use std::path::{Path, PathBuf};

const MAX_BRIDGE: usize = 64 * 1024 * 1024;

/// The native bridge a run plays on.
pub struct Bridge {
    pub engine: String,
    pub abi: u32,
    pub sha256: String,
}

impl Bridge {
    pub fn read(path: &Path) -> Result<Self> {
        let info = runtime::describe(path)?;
        Ok(Self {
            engine: info.engine,
            abi: info.abi,
            sha256: game::sha256(&game::read_bounded(path, MAX_BRIDGE, "native bridge")?),
        })
    }

    /// The ledger key for `method` from a starting point: its SRAM and, for
    /// anything but power-on, its engine state.
    pub fn key(
        &self,
        game: game::Game,
        start_sha256: String,
        state_sha256: Option<String>,
        method: String,
    ) -> ledger::Key {
        ledger::Key {
            schema_version: ledger::SCHEMA_VERSION,
            schedule_version: ledger::SCHEDULE_VERSION,
            rom_sha256: game.rom_sha256().into(),
            engine: self.engine.clone(),
            bridge_abi: self.abi,
            bridge_sha256: self.sha256.clone(),
            start_sha256,
            state_sha256,
            method,
        }
    }
}

/// The receipt of a checkpoint a worker has just written or restored, which
/// is when its contents are checked against it.
pub fn receipt(session: &Path, id: &str) -> Result<Receipt> {
    let receipt: Receipt = serde_json::from_slice(&game::read_bounded(
        &session.join("checkpoints").join(id).join("receipt.json"),
        16384,
        "checkpoint receipt",
    )?)?;
    if receipt.id != id || !(1..=checkpoint::SCHEMA_VERSION).contains(&receipt.schema_version) {
        return Err("Checkpoint receipt does not name its checkpoint".into());
    }
    Ok(receipt)
}

/// What a find's proof says besides the inputs.
pub struct Evidence<'a> {
    pub session: &'a Path,
    pub bridge: &'a Bridge,
    pub game: Game,
    pub model: u8,
    pub method: String,
    /// The save the console was switched on with, if it is known.
    pub start: Option<&'a [u8]>,
    pub place: Place,
    pub species_index: u8,
    pub values: Values,
}

impl Evidence<'_> {
    /// Write the proof of a find at `found`. `saved` is the last frame and
    /// the hash of the save there, for a find that was saved in the game.
    pub fn publish(
        self,
        found: Option<&Taken>,
        saved: Option<(Option<&Taken>, String)>,
    ) -> Result<PathBuf> {
        const UNKNOWN: &str = "the inputs from power-on are not known";
        let start = self.start.ok_or(UNKNOWN)?;
        let found = found.ok_or(UNKNOWN)?;
        let mut inputs = found.log.whole(None).ok_or(UNKNOWN)?;
        let (schema_version, dvs, starter) = match self.values {
            Values::Dvs(dvs) => (proof::SCHEMA_VERSION, Some(dvs), None),
            Values::Starter(starter) => (proof::GEN3_SCHEMA_VERSION, None, Some(starter)),
        };
        let found = Found {
            frame: inputs.frames(),
            place: self.place,
            species_index: self.species_index,
            dvs,
            starter,
            memory_sha256: found.memory_sha256.clone(),
        };
        let saved = match saved {
            None => None,
            Some((end, sram_sha256)) => {
                let end = end.ok_or(UNKNOWN)?;
                inputs = end.log.whole(None).ok_or(UNKNOWN)?;
                Some(Saved {
                    memory_sha256: end.memory_sha256.clone(),
                    sram_sha256,
                })
            }
        };
        let proof = Proof {
            schema_version,
            game_id: self.game.id().into(),
            rom_sha256: self.game.rom_sha256().into(),
            engine: self.bridge.engine.clone(),
            bridge_abi: self.bridge.abi,
            bridge_sha256: self.bridge.sha256.clone(),
            model: self.model,
            clock_epoch_ms: proof::CLOCK_EPOCH_MS,
            start_sha256: game::sha256(start),
            method: self.method,
            inputs: inputs.encode(),
            frames: inputs.frames(),
            found,
            saved,
            shows: proof::SHOWS.into(),
            does_not_show: proof::DOES_NOT_SHOW.into(),
        };
        proof.schedule()?;
        evidence::save_proof(self.session, &proof, start)
    }
}

/// Name a new proof in a command's output, or why there is none. A find
/// without a proof is still a find.
pub fn describe(
    output: &mut serde_json::Value,
    proven: std::result::Result<PathBuf, impl ToString>,
) {
    match proven {
        Ok(path) => {
            output["proof"] = serde_json::json!({
                "directory": path.display().to_string(),
                "verify": format!(
                    "pokebrute verify {} --rom ROM",
                    crate::shell_word(&path.to_string_lossy())
                ),
                "note": "Not played again yet; the verify command does that. start.sav can hold the player's name, so look before sharing it.",
            });
        }
        Err(error) => {
            output["proof_error"] =
                serde_json::json!(format!("No proof was written: {}", error.to_string()));
        }
    }
}

impl Machine for Runtime {
    fn run(&mut self, keys: &[u8]) -> Result<()> {
        let wide: Vec<u16> = keys.iter().map(|&key| u16::from(key)).collect();
        Runtime::run(self, &wide, false).map(|_| ())
    }

    fn memory(&mut self) -> Result<Vec<u8>> {
        self.read_memory()
    }

    fn sram(&mut self) -> Result<Vec<u8>> {
        self.save()
    }

    fn model(&mut self) -> Result<u8> {
        Ok(checkpoint::state_header(self.platform(), &self.save_state()?)?.1)
    }
}

impl ReplayMachine for Runtime {
    fn run_frames(&mut self, keys: &[u8], video: bool) -> Result<Option<Vec<u8>>> {
        let wide: Vec<u16> = keys.iter().map(|&key| u16::from(key)).collect();
        Runtime::run(self, &wide, video)
    }

    fn configure_audio(&mut self, rate: u32) -> Result<()> {
        Runtime::configure_audio(self, rate)
    }

    fn read_audio(&mut self, max_frames: usize) -> Vec<i16> {
        Runtime::read_audio(self, max_frames)
    }

    fn read_memory(&mut self) -> Result<Vec<u8>> {
        Runtime::read_memory(self)
    }

    fn read_sram(&mut self) -> Result<Vec<u8>> {
        self.save()
    }

    fn save_state(&mut self) -> Result<Vec<u8>> {
        Runtime::save_state(self)
    }

    fn load_state(&mut self, state: &[u8], save: &[u8]) -> Result<()> {
        Runtime::load_state(self, state, save)
    }

    fn model(&mut self) -> Result<u8> {
        Ok(checkpoint::state_header(self.platform(), &self.save_state()?)?.1)
    }
}

/// Replay a proof with video enabled and compare its hashes against `verify`.
/// Returns the checks, total frames played, and measured frames per second.
#[cfg(test)]
pub fn replay_check_video(
    directory: &Path,
    rom: &Path,
    backend: &Path,
    batch_frames: usize,
) -> Result<(Vec<Check>, u64, f64)> {
    use pokebrute::replay::ReplaySession;
    let (proof, start) = evidence::load_proof(directory)?;
    let rom = game::read_bounded(rom, game::MAX_ROM_SIZE, "ROM")?;
    let mut checks = vec![
        Check::new("ROM", &proof.rom_sha256, game::sha256(&rom)),
        Check::new("starting save", &proof.start_sha256, game::sha256(&start)),
    ];
    if checks.iter().any(|check| !check.ok) {
        return Ok((checks, proof.frames, 0.0));
    }
    let game = Game::identify(&rom)?;
    checks.push(Check::new("game", &proof.game_id, game.id()));
    let inputs = proof.schedule()?;
    let bridge = Bridge::read(backend)?;
    let same = [
        Check::new("engine", &proof.engine, &bridge.engine),
        Check::new("bridge ABI", proof.bridge_abi, bridge.abi),
        Check::new("clock", proof.clock_epoch_ms, proof::CLOCK_EPOCH_MS),
    ];
    if same.iter().any(|check| !check.ok) {
        return Ok((same.to_vec(), proof.frames, 0.0));
    }
    let machine = Runtime::open(backend, game.platform(), &rom, &start, false)?;
    let markers = pokebrute::replay::markers_for_proof(&proof);
    let mut session = ReplaySession::new(machine, &inputs, markers)?;
    let started = std::time::Instant::now();
    let replayed = session.replay_proof_with_video(proof.found.frame, batch_frames)?;
    let elapsed = started.elapsed().as_secs_f64().max(1e-9);
    let fps = proof.frames as f64 / elapsed;
    checks.extend(proof::compare(&proof, game, &rom, &start, &replayed)?);
    Ok((checks, proof.frames, fps))
}

/// Play the proof in `directory` again and print what matched. Returns the
/// exit code: 0 verified, 1 failed, 3 when this engine is not the proof's.
pub fn verify(directory: &Path, rom: &Path, backend: &Path) -> Result<i32> {
    let (proof, start) = evidence::load_proof(directory)?;
    let rom = game::read_bounded(rom, game::MAX_ROM_SIZE, "ROM")?;
    let mut checks = vec![
        Check::new("ROM", &proof.rom_sha256, game::sha256(&rom)),
        Check::new("starting save", &proof.start_sha256, game::sha256(&start)),
    ];
    let failed = |checks: &[Check]| checks.iter().any(|check| !check.ok);
    if failed(&checks) {
        return print(&proof, "failed", &checks, None);
    }
    let game = Game::identify(&rom)?;
    checks.push(Check::new("game", &proof.game_id, game.id()));
    let inputs = proof.schedule()?;
    let bridge = Bridge::read(backend)?;
    // Another engine may play the same inputs differently, which would say
    // nothing about the proof.
    let same = [
        Check::new("engine", &proof.engine, &bridge.engine),
        Check::new("bridge ABI", proof.bridge_abi, bridge.abi),
        Check::new("clock", proof.clock_epoch_ms, proof::CLOCK_EPOCH_MS),
    ];
    if failed(&same) {
        return print(&proof, "cannot be checked with this engine", &same, None);
    }
    let note = (proof.bridge_sha256 != bridge.sha256).then_some(
        "The bridge file is another build of the same engine version, so a failure may be the build's and not the proof's.",
    );
    eprintln!("Playing {} frames from power-on.", proof.frames);
    let mut machine = Runtime::open(backend, game.platform(), &rom, &start, true)?;
    let replayed = proof::replay(&mut machine, &inputs, proof.found.frame)?;
    checks.extend(proof::compare(&proof, game, &rom, &start, &replayed)?);
    let result = if failed(&checks) {
        "failed"
    } else {
        "verified"
    };
    print(&proof, result, &checks, note)
}

fn print(proof: &Proof, result: &str, checks: &[Check], note: Option<&str>) -> Result<i32> {
    let mut output = serde_json::json!({
        "result": result,
        "game": proof.game_id,
        "method": proof.method,
        "method_checked": false,
        "species_index": proof.found.species_index,
        "frames": proof.frames,
        "saved": proof.saved.is_some(),
        "checks": checks,
        "does_not_show": proof::DOES_NOT_SHOW,
    });
    match proof.found.starter {
        Some(starter) => output["starter"] = serde_json::json!(starter),
        None => output["dvs"] = serde_json::json!(proof.found.dvs),
    }
    if result == "verified" {
        output["shows"] = serde_json::json!(proof::SHOWS);
    }
    if let Some(note) = note {
        output["note"] = serde_json::json!(note);
    }
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(match result {
        "verified" => 0,
        "failed" => 1,
        _ => 3,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pokebrute::{probe, proof::Inputs};

    #[test]
    fn the_printed_verify_command_quotes_the_proof() {
        let mut output = serde_json::json!({});
        let proof = PathBuf::from("a b;touch x/proof-1");
        super::describe(&mut output, Ok::<_, String>(proof.clone()));
        let word = crate::shell_word(proof.to_str().unwrap());
        assert_ne!(word, proof.to_str().unwrap());
        let wanted = format!("pokebrute verify {word} --rom ROM");
        assert_eq!(output["proof"]["verify"], wanted);
    }

    /// The generated ROM on the real engine: it writes the buttons of every
    /// frame to memory, so a changed input shows. It is not one of the games,
    /// so species and saves are tested elsewhere.
    #[test]
    fn a_replay_on_the_engine_is_exact_and_shows_one_changed_button() {
        let Ok(backend) = crate::backend(&Default::default()) else {
            eprintln!("skipping test because native bridge is not built");
            return;
        };
        let play = |inputs: &str, found| {
            let inputs = Inputs::decode(inputs).unwrap();
            let start = game::blank_save();
            let mut machine = Runtime::open(
                &backend,
                game::Platform::GameBoy,
                probe::rom(),
                &start,
                true,
            )
            .unwrap();
            proof::replay(&mut machine, &inputs, found).unwrap()
        };
        // Past one request's frames, so a run is split.
        let once = play("0:7300 1:4 0:16 2:3", 7323);
        assert_eq!(once, play("0:7300 1:4 0:16 2:3", 7323));
        assert_ne!(once, play("0:7300 1:4 0:16 1:3", 7323));
        assert_ne!(once, play("0:7300 1:4 0:17 2:3", 7323));
        // A Runtime is a console that has just been switched on.
        let info = Bridge::read(&backend).unwrap();
        assert!(!info.engine.is_empty() && info.sha256.len() == 64);
    }

    #[test]
    fn replay_with_video_on_matches_verify_and_jumps_markers() {
        let Ok(backend) = crate::backend(&Default::default()) else {
            eprintln!("skipping test because native bridge is not built");
            return;
        };
        let inputs = Inputs::decode("0:7300 1:4 0:16 2:3").unwrap();
        let found = 7323;
        let start = game::blank_save();
        let mut headless = Runtime::open(
            &backend,
            game::Platform::GameBoy,
            probe::rom(),
            &start,
            true,
        )
        .unwrap();
        let expected = proof::replay(&mut headless, &inputs, found).unwrap();

        let video = Runtime::open(
            &backend,
            game::Platform::GameBoy,
            probe::rom(),
            &start,
            false,
        )
        .unwrap();
        let markers = vec![
            pokebrute::replay::Marker {
                label: "Middle".into(),
                frame: 3000,
            },
            pokebrute::replay::Marker {
                label: "End".into(),
                frame: found,
            },
        ];
        let mut session = pokebrute::replay::ReplaySession::new(video, &inputs, markers).unwrap();
        let actual = session.replay_proof_with_video(found, 60).unwrap();
        assert_eq!(actual.found_memory(), expected.found_memory());
        assert_eq!(actual.end_memory(), expected.end_memory());
        assert_eq!(actual.sram(), expected.sram());
        assert_eq!(actual.model(), expected.model());

        session.jump_to(3000).unwrap();
        session.jump_to(0).unwrap();
        session.jump_to(found).unwrap();
        assert_eq!(
            session.machine_mut().read_memory().unwrap(),
            expected.end_memory()
        );
        assert_eq!(session.machine_mut().read_sram().unwrap(), expected.sram());
    }

    #[test]
    #[ignore = "Requires the private Crystal ROM and built native bridge; run in --release for #152"]
    fn crystal_proof_replays_with_video_on_at_1000_fps_matching_verify() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let rom = root.join(".local/fixtures/crystal/crystal.gbc");
        let backend = crate::backend(&Default::default()).unwrap();

        let scratch = std::env::temp_dir().join(format!(
            "pokebrute-replay-bench-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&scratch).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(scratch.clone());

        let proof_dir = match std::env::var_os("POKEBRUTE_PROOF") {
            Some(path) => PathBuf::from(path),
            None => {
                let exe = root.join("target/release/pokebrute");
                let session = pokebrute::session::prepare(&rom, None, &scratch).unwrap();
                let output = std::process::Command::new(&exe)
                    .args([
                        "starter-search",
                        "--session",
                        session.to_str().unwrap(),
                        "--target",
                        "best",
                        "--save",
                        "best",
                        "--attempts",
                        "2",
                        "--backend",
                        backend.to_str().unwrap(),
                    ])
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "starter-search failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                PathBuf::from(report["proof"]["directory"].as_str().unwrap())
            }
        };

        assert_eq!(verify(&proof_dir, &rom, &backend).unwrap(), 0);
        for batch in [1usize, 8, 60] {
            let (checks, frames, fps) =
                replay_check_video(&proof_dir, &rom, &backend, batch).unwrap();
            let failed: Vec<_> = checks.iter().filter(|c| !c.ok).collect();
            assert!(failed.is_empty(), "batch={batch} failed checks: {failed:?}");
            println!("Crystal video-on replay (batch={batch}): {frames} frames at {fps:.1} fps");
            if batch == 60 {
                assert!(
                    fps >= 1000.0,
                    "Crystal video-on replay fps {fps:.1} below 1000 fps target"
                );
            }
        }
    }
}

//! What a find is tied to: the engine that played it and the point it was
//! played from.

use crate::runtime::{self, Runtime};
use pokebrute::{
    Result,
    game::{self, Game},
    ledger,
    proof::{self, Check, Found, Machine, Place, Proof, Saved, Taken, Values},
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
        Runtime::run(self, keys, false).map(|_| ())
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

    /// The generated ROM on the real engine: it writes the buttons of every
    /// frame to memory, so a changed input shows. It is not one of the games,
    /// so species and saves are tested elsewhere.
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
}

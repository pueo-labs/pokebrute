//! Published once and never rewritten: how a checkpoint was reached from
//! power-on, and the proofs made from that.

use super::store::{publish, unique_name};
use crate::{
    Result, game,
    proof::{self, Inputs, Proof},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const ROUTE_SCHEMA: u32 = 1;
/// The save a proof or a route starts from.
pub const START: &str = "start.sav";
pub const PROOF: &str = "proof.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    schema_version: u32,
    checkpoint: String,
    start_sha256: String,
    inputs: String,
}

/// The save the console was switched on with, and every input since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    pub start: Vec<u8>,
    pub inputs: Inputs,
}

pub(super) fn checkpoint_name(id: &str) -> Result<&str> {
    let valid = id.len() <= 80
        && id
            .strip_prefix("checkpoint-")
            .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
    if valid {
        Ok(id)
    } else {
        Err("Invalid checkpoint identifier".into())
    }
}

/// Keep how `checkpoint` was reached, in `routes/`, so that a find made from
/// it in a later run can still be proven from power-on.
pub fn save_route(session: &Path, checkpoint: &str, way: &Way) -> Result<PathBuf> {
    let route = Route {
        schema_version: ROUTE_SCHEMA,
        checkpoint: checkpoint_name(checkpoint)?.into(),
        start_sha256: game::sha256(&way.start),
        inputs: way.inputs.encode(),
    };
    publish(
        &session.join("routes"),
        checkpoint,
        &[
            (START, &way.start),
            ("route.json", &serde_json::to_vec_pretty(&route)?),
        ],
    )
}

/// How `checkpoint` was reached. A wrong route cannot make a false proof: its
/// replay would not match.
pub fn load_route(session: &Path, checkpoint: &str) -> Result<Way> {
    let directory = session.join("routes").join(checkpoint_name(checkpoint)?);
    let route: Route = serde_json::from_slice(&game::read_bounded(
        &directory.join("route.json"),
        proof::MAX_BYTES,
        "checkpoint route",
    )?)?;
    let start = game::read_bounded(&directory.join(START), game::MAX_SAVE_SIZE, "starting save")?;
    if route.schema_version != ROUTE_SCHEMA
        || route.checkpoint != checkpoint
        || route.start_sha256 != game::sha256(&start)
    {
        return Err("The checkpoint's route does not match its receipt".into());
    }
    Ok(Way {
        start,
        inputs: Inputs::decode(&route.inputs)?,
    })
}

/// Publish a proof with its starting save under `proofs/`.
pub fn save_proof(session: &Path, proof: &Proof, start: &[u8]) -> Result<PathBuf> {
    publish(
        &session.join("proofs"),
        &format!("proof-{}", unique_name()?),
        &[(START, start), (PROOF, &serde_json::to_vec_pretty(proof)?)],
    )
}

/// Read a proof directory and check the starting save against it.
pub fn load_proof(directory: &Path) -> Result<(Proof, Vec<u8>)> {
    let bytes = game::read_bounded(&directory.join(PROOF), proof::MAX_BYTES, "proof")?;
    let proof = Proof::read(&bytes)?;
    let start = game::read_bounded(&directory.join(START), game::MAX_SAVE_SIZE, "starting save")?;
    let bytes = game::Game::from_id(&proof.game_id).map_or(game::SAVE_SIZE, game::Game::save_bytes);
    if start.len() != bytes {
        return Err("The proof's start.sav has the wrong size".into());
    }
    Ok((proof, start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Scratch;
    use std::fs;

    #[test]
    fn a_route_is_read_back_only_as_it_was_written() {
        let scratch = Scratch::new("evidence");
        let way = Way {
            start: game::blank_save(),
            inputs: Inputs::decode("0:12 1:4").unwrap(),
        };
        let id = "checkpoint-12-3-4";
        let path = save_route(&scratch.0, id, &way).unwrap();
        assert_eq!(load_route(&scratch.0, id).unwrap(), way);
        // Another checkpoint's folder and another save are not its route.
        fs::rename(&path, scratch.0.join("routes/checkpoint-12-3-5")).unwrap();
        assert!(load_route(&scratch.0, id).is_err());
        assert!(load_route(&scratch.0, "checkpoint-12-3-5").is_err());
        let path = save_route(&scratch.0, id, &way).unwrap();
        fs::write(path.join(START), vec![0; game::SAVE_SIZE]).unwrap();
        assert!(load_route(&scratch.0, id).is_err());
        for name in [
            "",
            "checkpoint-",
            "checkpoint-../1",
            "../checkpoint-1",
            "checkpoint-1/2",
        ] {
            assert!(load_route(&scratch.0, name).is_err(), "{name}");
        }
        for name in ["", "checkpoint-../1", "checkpoint-1/2"] {
            assert!(save_route(&scratch.0, name, &way).is_err(), "{name}");
        }
    }
}

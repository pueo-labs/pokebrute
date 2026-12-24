//! Versioned receipts for preserved starter candidates.

use crate::{
    Result,
    game::{self, Dvs, Game},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub const SCHEMA_VERSION: u32 = 1;

/// Preserved starter candidate metadata recorded in the parent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarterResultReceipt {
    pub schema_version: u32,
    pub session_id: String,
    pub parent_session: String,
    pub candidate_checkpoint: String,
    pub branch_session: Option<String>,
    pub game_id: String,
    pub engine: String,
    pub goal: String,
    pub delay: u32,
    pub dvs: Dvs,
    pub shiny: bool,
    pub attempts: u64,
    pub readable_attempts: u64,
    pub save_revision: u64,
    pub kept: bool,
}

#[derive(Debug, Clone)]
pub struct StarterCandidateParams<'a> {
    pub session_id: &'a str,
    pub parent_session: &'a str,
    pub candidate_checkpoint: &'a str,
    pub branch_session: Option<String>,
    pub game: Game,
    pub engine: &'a str,
    pub goal: &'a str,
    pub delay: u32,
    pub dvs: Dvs,
    pub attempts: u64,
    pub readable_attempts: u64,
    pub save_revision: u64,
}

impl StarterResultReceipt {
    pub fn from_params(params: StarterCandidateParams<'_>) -> Self {
        let shiny = params.game == Game::Crystal && game::gen2_shiny(&params.dvs);
        Self {
            schema_version: SCHEMA_VERSION,
            session_id: params.session_id.to_owned(),
            parent_session: params.parent_session.to_owned(),
            candidate_checkpoint: params.candidate_checkpoint.to_owned(),
            branch_session: params.branch_session,
            game_id: params.game.id().to_owned(),
            engine: params.engine.to_owned(),
            goal: params.goal.to_owned(),
            delay: params.delay,
            dvs: params.dvs,
            shiny,
            attempts: params.attempts,
            readable_attempts: params.readable_attempts,
            save_revision: params.save_revision,
            kept: false,
        }
    }

    /// The checkpoint in this session that the attempt is replayed from. The
    /// search copy's manifest names it; it is trusted only when the copy was
    /// branched from the session at `session`.
    pub fn base_checkpoint(&self, session: &Path) -> Result<String> {
        let copy = self
            .branch_session
            .as_deref()
            .ok_or("this result has no search copy to replay from")?;
        let read = |directory: &Path| -> Result<super::Manifest> {
            Ok(serde_json::from_slice(&game::read_bounded(
                &directory.join("session.json"),
                16384,
                "session manifest",
            )?)?)
        };
        let own = read(session)?;
        match read(Path::new(copy))?.parent {
            Some(parent) if parent.session_id == own.session_id => Ok(parent.checkpoint),
            _ => Err("the search copy was not branched from this session".into()),
        }
    }
}

pub fn save(directory: &Path, receipt: &StarterResultReceipt) -> Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let target = directory.join("starter-result.json");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let temp = directory.join(format!(
        ".pending-starter-result-{}-{nanos}",
        std::process::id()
    ));
    let bytes = serde_json::to_vec_pretty(receipt)?;
    // Created new, so a link planted at the name is never followed.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&temp, &target)?;
    // Without this a power cut can undo the rename on some filesystems.
    super::store::sync_directory(directory)?;
    Ok(target)
}

pub fn load(directory: &Path) -> Result<Option<StarterResultReceipt>> {
    let path = directory.join("starter-result.json");
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = match crate::game::read_bounded(&path, 1 << 20, "starter result") {
        Ok(b) => b,
        Err(e) => return Err(format!("Cannot read starter result {}: {e}", path.display()).into()),
    };
    let receipt: StarterResultReceipt = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(e) => {
            return Err(format!("Corrupt starter result {}: {e}", path.display()).into());
        }
    };
    if receipt.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "Unsupported starter result schema {} (supported: {SCHEMA_VERSION})",
            receipt.schema_version
        )
        .into());
    }
    Ok(Some(receipt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_result_receipt_round_trips() {
        let dir =
            std::env::temp_dir().join(format!("pokebrute-receipt-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let dvs = Dvs {
            attack: 15,
            defense: 15,
            speed: 15,
            special: 15,
            hp: 15,
        };
        let receipt = StarterResultReceipt::from_params(StarterCandidateParams {
            session_id: "child-session",
            parent_session: "parent-session",
            candidate_checkpoint: "chk-123",
            branch_session: Some("child-session".into()),
            game: Game::Yellow,
            engine: "mGBA-test",
            goal: "Best stats",
            delay: 42,
            dvs,
            attempts: 100,
            readable_attempts: 95,
            save_revision: 1,
        });

        save(&dir, &receipt).unwrap();
        let loaded = load(&dir).unwrap().unwrap();
        assert_eq!(loaded, receipt);

        let _ = fs::remove_dir_all(&dir);
    }
}

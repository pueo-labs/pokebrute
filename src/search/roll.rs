//! What differs between the games a starter is searched in: what is read of
//! it, what can be asked for, and how one attempt is played. The search
//! itself, its workers, stops, report, and ledger are the same for all.

use super::{SearchDriver, Target};
use crate::{
    Result,
    game::{Dvs, Game, gen2_shiny},
    ledger::Run,
    proof::Values,
};
use serde::{Deserialize, Serialize, Serializer, de::DeserializeOwned, ser::SerializeStruct};
use std::fmt::Debug;

/// The numbers a game rolls for a starter.
pub trait Roll:
    Copy + Ord + Debug + Serialize + DeserializeOwned + Into<Values> + Send + Sync + 'static
{
    /// The name these numbers have in reports.
    const FIELD: &'static str;
    /// Delays spent in one new game before the search starts another, whose
    /// trainer has other ids. `u32::MAX` when every delay is in one game.
    const GAME_DELAYS: u32;
    type Target: Copy + Debug + PartialEq + Serialize + DeserializeOwned + Send + Sync;
    /// What the player chose before the search, such as which starter.
    type Choice: Copy + Send + Sync;
    /// What a worker learns from its first attempts about how long one takes.
    type Plan;
    type Rank: Ord;

    fn met(&self, target: &Self::Target) -> bool;
    /// Higher is better; whether the target is met comes first.
    fn rank(&self, target: Option<Self::Target>) -> Self::Rank;
    fn is_shiny(&self) -> bool;
    /// The strongest shiny the game's rules allow.
    fn is_strongest_shiny(&self) -> bool;
    /// For a line of text, such as `15/10/10/10`.
    fn describe(&self) -> String;
    /// The trainer's ids, when they are part of what was rolled.
    fn trainer(&self) -> Option<u32> {
        None
    }

    /// From a Game Boy encounter's DVs, in a ledger that holds those.
    fn from_dvs(_dvs: Dvs) -> Option<Self> {
        None
    }
    /// Outcomes that may share a ledger line.
    fn same_line(_a: Option<&Self>, _b: Option<&Self>) -> bool {
        true
    }
    /// The ledger line of outcomes at consecutive delays; None: not read.
    fn write_run(outcomes: &[(u32, Option<Self>)]) -> Run;
    /// Read such a line. None when it makes no sense.
    fn read_run(run: &Run) -> Option<Vec<Option<Self>>>;

    fn plan(driver: &mut impl SearchDriver, base: &str) -> Result<Self::Plan>;
    /// Go to the point in new game number `game` where its delays begin, and
    /// return the trainer's ids there when they differ between games.
    fn enter(
        driver: &mut impl SearchDriver,
        choice: Self::Choice,
        base: &str,
        game: u32,
    ) -> Result<Option<u32>>;
    /// Play from there until the starter is in the party, and read it.
    fn attempt(
        driver: &mut impl SearchDriver,
        choice: Self::Choice,
        plan: &mut Self::Plan,
    ) -> Result<Self>;

    /// Finish the scene and save inside the game.
    fn save(&self, driver: &mut impl SearchDriver) -> Result<()>;
    /// The species number of this starter in a save that holds it first.
    fn saved_in(&self, game: Game, save: &[u8]) -> Result<Option<u8>>;
    /// Whether a save is also checked by switching a console on with it.
    const COLD_BOOTS: bool = false;
    /// On a console just switched on with the save: continue, and read this
    /// starter again.
    fn continued(&self, _driver: &mut impl SearchDriver) -> Result<()> {
        Ok(())
    }
}

impl Roll for Dvs {
    const FIELD: &'static str = "dvs";
    const GAME_DELAYS: u32 = u32::MAX;
    type Target = Target;
    type Choice = ();
    type Plan = super::DialoguePlan;
    type Rank = (bool, bool, (u32, u8));

    fn met(&self, target: &Target) -> bool {
        target.met(self)
    }

    fn rank(&self, target: Option<Target>) -> Self::Rank {
        Target::rank(target, self)
    }

    fn is_shiny(&self) -> bool {
        gen2_shiny(self)
    }

    fn is_strongest_shiny(&self) -> bool {
        gen2_shiny(self) && self.attack == 15
    }

    fn describe(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.attack, self.defense, self.speed, self.special
        )
    }

    fn from_dvs(dvs: Dvs) -> Option<Self> {
        Some(dvs)
    }

    fn write_run(outcomes: &[(u32, Option<Self>)]) -> Run {
        Run::of_dvs(outcomes.iter().map(|(_, dvs)| *dvs))
    }

    fn read_run(run: &Run) -> Option<Vec<Option<Self>>> {
        run.dvs()
    }

    fn plan(driver: &mut impl SearchDriver, base: &str) -> Result<Self::Plan> {
        super::DialoguePlan::learn(driver, base)
    }

    fn enter(
        driver: &mut impl SearchDriver,
        (): (),
        base: &str,
        _game: u32,
    ) -> Result<Option<u32>> {
        driver.restore(base)?;
        Ok(None)
    }

    fn attempt(driver: &mut impl SearchDriver, (): (), plan: &mut Self::Plan) -> Result<Self> {
        plan.play(driver)
    }

    fn save(&self, driver: &mut impl SearchDriver) -> Result<()> {
        super::save_in_game(driver).map(|_| ())
    }

    fn saved_in(&self, game: Game, save: &[u8]) -> Result<Option<u8>> {
        let save = game.inspect_save(save)?;
        let first = save.party.first().filter(|member| member.dvs == *self);
        Ok(first.map(|member| member.species_index))
    }
}

/// One attempt of a search.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(bound = "")]
pub struct Attempt<V: Roll = Dvs> {
    pub index: u32,
    /// Idle frames after the base checkpoint before the first press. Where a
    /// search plays several new games, `Roll::GAME_DELAYS` says how the
    /// number names the game and the frames.
    pub delay: u32,
    /// What was rolled: DVs, or a Gen 3 starter's numbers. None when the
    /// attempt ended without a stable, valid starter record.
    #[serde(alias = "starter")]
    pub dvs: Option<V>,
    pub failure: Option<String>,
}

impl<V: Roll> Serialize for Attempt<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut form = serializer.serialize_struct("Attempt", 4)?;
        form.serialize_field("index", &self.index)?;
        form.serialize_field("delay", &self.delay)?;
        form.serialize_field(V::FIELD, &self.dvs)?;
        form.serialize_field("failure", &self.failure)?;
        form.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(bound = "")]
pub struct Candidate<V: Roll = Dvs> {
    pub attempt: u32,
    pub delay: u32,
    #[serde(alias = "starter")]
    pub dvs: V,
    /// Checkpoint just after the starter joined, preserved before the next
    /// attempt.
    pub checkpoint: String,
    /// Branch session holding the checkpoint; None for the searched session.
    pub session: Option<String>,
    /// The inputs that led here, for a proof. Not part of the report.
    #[serde(skip)]
    pub replay: Option<crate::proof::Taken>,
}

impl<V: Roll> Serialize for Candidate<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut form = serializer.serialize_struct("Candidate", 5)?;
        form.serialize_field("attempt", &self.attempt)?;
        form.serialize_field("delay", &self.delay)?;
        form.serialize_field(V::FIELD, &self.dvs)?;
        form.serialize_field("checkpoint", &self.checkpoint)?;
        form.serialize_field("session", &self.session)?;
        form.end()
    }
}

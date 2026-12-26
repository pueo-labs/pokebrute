//! What the Crystal roads share: their settings, what they remember, the
//! stop after each hop, the count of losses, and what is kept with a
//! checkpoint so that a run can go on from it.
//!
//! A road (`errand`, `rod`, `tree`, `egg`) is a chain of hops. After each one
//! the player stands on the map with the controls, and the callback of the
//! `Trip` may look, make a checkpoint, and say stop. `Run` drives a worker,
//! counts every loss it reads, and records every input since power-on.

use crate::{
    Result,
    game::{Dvs, sha256},
    observation::{Observation, Scene},
    proof::{Recorder, Taken},
    protocol::Segment,
    rod,
    routine::{Driver, WorkerDriver},
    search::SearchDriver,
    session::{
        durable,
        evidence::{self, Way},
        write_new,
    },
    tree,
    walk::{MapKey, map_key},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// What a player may set for a road. The defaults are the road as it was
/// first played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The lead challenges Falkner at this level.
    pub gym_level: u8,
    /// Below this share of its HP after a battle, the lead goes back to heal.
    pub heal_below_percent: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // Cyndaquil has Ember from 12.
            gym_level: 14,
            heal_below_percent: 50,
        }
    }
}

impl Settings {
    pub fn check(self) -> Result<Self> {
        if !(1..=MAX_GYM_LEVEL).contains(&self.gym_level) {
            return Err(format!("The gym level must be from 1 to {MAX_GYM_LEVEL}").into());
        }
        if self.heal_below_percent > 100 {
            return Err("The healing limit must be from 0 to 100 percent".into());
        }
        Ok(self)
    }

    /// The lead runs from a wild Pokemon below this share of its HP. Never
    /// above the healing limit: between the two it would run from every
    /// battle and never go back to heal.
    pub(crate) fn flee_below_percent(self) -> u8 {
        crate::errand::FLEE_BELOW_PERCENT.min(self.heal_below_percent)
    }
}

/// The highest level the lead may be asked to train to for Falkner. This is a
/// choice about time, not a limit of the road: runs to level 33, 35, and 40
/// also reached the Old Rod. Route 31 has only weak wild Pokemon, so a run to
/// level 30 already took 1.3 million frames.
pub const MAX_GYM_LEVEL: u8 = 30;

/// A driver on a road with settings: it knows when the lead runs.
pub(crate) struct Careful<'a, D> {
    inner: &'a mut D,
    flee_below_percent: u8,
}

impl<'a, D: Driver> Careful<'a, D> {
    pub(crate) fn new(inner: &'a mut D, settings: &Settings) -> Self {
        Self {
            inner,
            flee_below_percent: settings.flee_below_percent(),
        }
    }
}

impl<D: Driver> Driver for Careful<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        self.inner.run(segments)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }

    fn flee_below_percent(&self) -> u8 {
        self.flee_below_percent
    }
}

/// The part of the road a run is on, in the order they are played.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Nothing is known yet. The game is read to decide where to begin.
    #[default]
    Start,
    /// The Mystery Egg errand.
    Errand,
    /// From Elm's lab to Route 29 with Poke Balls.
    BackToRoute29,
    /// Route 29 to the Old Rod.
    Rod,
    /// The rod onto SELECT, and out to the water of Route 32.
    Water,
    /// Route 32 to a lead that knows Headbutt.
    Headbutt,
    /// In Ilex Forest, to a tree.
    Tree,
    /// Ilex Forest to the Day Care.
    DayCare,
}

/// What a run has done that the game does not show on every map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    pub(crate) stage: Stage,
    pub(crate) errand_hops: u32,
    pub(crate) rod: rod::Road,
    pub(crate) tree: tree::Road,
}

impl Memory {
    pub fn stage(&self) -> Stage {
        self.stage
    }

    /// Refuse a stop that lies behind this run.
    pub(crate) fn not_past(&self, last: Stage, stop: &str) -> Result<()> {
        if self.stage > last {
            return Err(format!(
                "This run is already past the {stop} stop: it is on the {:?} part of the road",
                self.stage
            )
            .into());
        }
        Ok(())
    }
}

/// What the callback after a hop wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    GoOn,
    Stop,
}

/// Where a hop ended.
pub struct Hop<'a> {
    pub observation: &'a Observation,
    /// Keep this with a checkpoint made here; see `Run::keep`.
    pub memory: &'a Memory,
}

/// How a road ended without an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Went {
    Arrived(Observation),
    /// The callback said stop. `Trip::memory` is what to go on with.
    Stopped(Observation),
}

type Callback<'a, D> = Box<dyn FnMut(&mut D, &Hop<'_>) -> Result<Next> + 'a>;

/// One run along the roads: its settings, its memory, and who is asked after
/// each hop.
pub struct Trip<'a, D> {
    pub settings: Settings,
    pub memory: Memory,
    on_hop: Option<Callback<'a, D>>,
}

impl<D> Default for Trip<'_, D> {
    fn default() -> Self {
        Self::new(Settings::default())
    }
}

impl<'a, D> Trip<'a, D> {
    pub fn new(settings: Settings) -> Self {
        Self::resume(settings, Memory::default())
    }

    /// Go on with what an earlier part of the run remembered.
    pub fn resume(settings: Settings, memory: Memory) -> Self {
        Self {
            settings,
            memory,
            on_hop: None,
        }
    }

    /// Call `on_hop` after each hop, with the driver, so that it can make a
    /// checkpoint there.
    pub fn on_hop(mut self, on_hop: impl FnMut(&mut D, &Hop<'_>) -> Result<Next> + 'a) -> Self {
        self.on_hop = Some(Box::new(on_hop));
        self
    }

    pub(crate) fn hopped(&mut self, driver: &mut D, observation: &Observation) -> Result<Next> {
        let hop = Hop {
            observation,
            memory: &self.memory,
        };
        match self.on_hop.as_mut() {
            Some(on_hop) => on_hop(driver, &hop),
            None => Ok(Next::GoOn),
        }
    }
}

/// The end of a road that is played without a callback, which cannot stop.
pub(crate) fn arrived(went: Went) -> Observation {
    match went {
        Went::Arrived(observation) | Went::Stopped(observation) => observation,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossKind {
    /// One of the player's Pokemon reached 0 HP.
    Faint,
    /// No Pokemon was left that could fight.
    LostBattle,
    /// The player was sent back to the last place of healing.
    Blackout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Loss {
    pub what: LossKind,
    /// Frames of the recording when it was read.
    pub frame: u64,
    /// Where the last Pokemon went down. A blackout is read after that, on
    /// the way to the place the player is sent to.
    pub map: Option<String>,
    /// The Pokemon across from the player.
    pub opponent: Option<String>,
}

/// Where and with how much money the last Pokemon went down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Beaten {
    place: Option<(MapKey, u8, u8)>,
    map: Option<String>,
    money: Option<u32>,
}

/// Counts losses from observations alone.
///
/// A battle is lost when no Pokemon that can fight has HP left while it is
/// open, whatever the game does next: the first rival battle heals the party
/// and the story goes on. It is a blackout when the player is then found
/// poorer or in another place, which is also how a party that falls to
/// poison between battles is read.
///
/// Limits: a loss that begins and ends between two observations is not seen.
/// The roads read the game at least every few presses in a battle. A script
/// that moves the player after a lost battle would read as a blackout; no
/// battle on these roads has one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Losses {
    pub faints: u32,
    pub blackouts: u32,
    pub lost_battles: u32,
    pub log: Vec<Loss>,
    /// Party members at 0 HP in the last reading.
    down: u32,
    /// The player's Pokemon was read with HP in this battle. Before that the
    /// battle record can still hold the one that fell in the last battle.
    stood: bool,
    /// This battle was counted as lost.
    lost: bool,
    beaten: Option<Beaten>,
    /// The DVs of Eggs in the party. What comes out of an Egg has 0 HP for a
    /// moment, which is no faint: it counts from its first reading with HP.
    eggs: Vec<Dvs>,
}

impl Losses {
    /// The counters are what the log lists.
    fn agree_with_log(&self) -> bool {
        [
            (LossKind::Faint, self.faints),
            (LossKind::LostBattle, self.lost_battles),
            (LossKind::Blackout, self.blackouts),
        ]
        .into_iter()
        .all(|(what, count)| {
            self.log.iter().filter(|loss| loss.what == what).count() == count as usize
        })
    }

    /// Read one observation. True when something was added to `log`; its
    /// frame is filled in by the caller.
    pub(crate) fn see(&mut self, observation: &Observation) -> bool {
        let before = self.log.len();
        let unread = observation.unknown.contains_key("battle");
        let battle = observation.battle.as_ref();
        if battle.is_none() && !unread && observation.scene != Scene::Battle {
            self.stood = false;
            self.lost = false;
        }
        // An unread party says nothing about who has fallen.
        let Some(party) = observation.party.as_ref() else {
            return false;
        };
        let mut down = 0;
        let mut able = 0;
        for member in party {
            if member.egg {
                if !self.eggs.contains(&member.dvs) {
                    self.eggs.push(member.dvs);
                }
            } else if member.hp > 0 {
                able += 1;
                self.eggs.retain(|dvs| *dvs != member.dvs);
            } else if !self.eggs.contains(&member.dvs) {
                down += 1;
            }
        }
        if let Some(battle) = battle {
            let active = &battle.player;
            self.stood |= active.hp > 0;
            // The battle record falls to 0 before the party's copy does.
            let standing_copy = party.iter().any(|member| {
                !member.egg
                    && member.hp > 0
                    && member.species_index == active.species_index
                    && member.dvs == active.dvs
            });
            if self.stood && active.hp == 0 && standing_copy {
                down += 1;
                able -= 1;
            }
        }
        for _ in self.down..down {
            self.faints += 1;
            self.add(LossKind::Faint, observation);
        }
        self.down = down;
        if able == 0 && down > 0 {
            if battle.is_some() && !self.lost {
                self.lost = true;
                self.lost_battles += 1;
                self.add(LossKind::LostBattle, observation);
            }
            if self.beaten.is_none() {
                self.beaten = Some(Beaten {
                    place: place(observation),
                    map: map_name(observation),
                    money: observation.player.as_ref().map(|player| player.money),
                });
            }
        }
        if battle.is_none() && !unread && observation.scene != Scene::Battle {
            self.settle(able, observation);
        }
        self.log.len() > before
    }

    /// Outside battle: decide whether the last defeat was a blackout.
    fn settle(&mut self, able: u32, observation: &Observation) {
        let Some(beaten) = self.beaten.take() else {
            return;
        };
        let poorer = matches!(
            (beaten.money, observation.player.as_ref()),
            (Some(before), Some(player)) if player.money < before
        );
        let moved = match (beaten.place, place(observation)) {
            (Some((map, x, y)), Some((now, nx, ny))) => {
                map != now || x.abs_diff(nx) > 1 || y.abs_diff(ny) > 1
            }
            _ => false,
        };
        if poorer || moved {
            self.blackouts += 1;
            self.log.push(Loss {
                what: LossKind::Blackout,
                frame: 0,
                map: beaten.map,
                opponent: None,
            });
        } else if able == 0 || observation.scene != Scene::Overworld {
            // Not decided yet. A party that is healed and has the controls
            // where it stood was not sent back: the story went on.
            self.beaten = Some(beaten);
        }
    }

    fn add(&mut self, what: LossKind, observation: &Observation) {
        self.log.push(Loss {
            what,
            frame: 0,
            map: map_name(observation),
            opponent: observation
                .battle
                .as_ref()
                .and_then(|battle| battle.opponent.species.clone()),
        });
    }
}

fn map_name(observation: &Observation) -> Option<String> {
    observation.location.as_ref()?.map.clone()
}

fn place(observation: &Observation) -> Option<(MapKey, u8, u8)> {
    let location = observation.location.as_ref()?;
    Some((map_key(observation)?, location.x, location.y))
}

/// Drives a worker from power-on, records its inputs, and counts its losses.
/// Going back to a checkpoint or a mark goes back in all of them.
pub struct Run<'a, D> {
    recorder: Recorder<'a, D>,
    losses: Losses,
    /// Every moment since power-on was observed or restored with its count.
    whole: bool,
    checkpoints: BTreeMap<String, (Losses, bool)>,
    mark: Option<(Losses, bool)>,
}

impl<'a, D: SearchDriver> Run<'a, D> {
    /// The worker must not have run a frame yet.
    pub fn new(inner: &'a mut D) -> Self {
        Self {
            whole: inner.frames() == 0,
            recorder: Recorder::new(inner),
            losses: Losses::default(),
            checkpoints: BTreeMap::new(),
            mark: None,
        }
    }

    /// The losses since power-on, or None when a part of the run was not
    /// seen, so that a count is never short without saying so.
    pub fn losses(&self) -> Option<&Losses> {
        self.whole.then_some(&self.losses)
    }

    /// Make a checkpoint here and return it with everything a run needs to
    /// go on from it: what the road remembers, the losses, and the way from
    /// power-on. `start` is the save the console was switched on with.
    pub fn keep(
        &mut self,
        label: &str,
        start: &[u8],
        settings: Settings,
        memory: &Memory,
    ) -> Result<Kept> {
        let losses = self
            .losses()
            .ok_or("The losses before this point are not known")?
            .clone();
        let inputs = self
            .recorder
            .log()
            .whole(None)
            .ok_or("The inputs before this point are not known")?;
        let checkpoint = self.checkpoint(label)?;
        Ok(Kept {
            notes: Notes {
                schema_version: NOTES_SCHEMA,
                checkpoint,
                frames: inputs.frames(),
                start_sha256: sha256(start),
                inputs_sha256: sha256(inputs.encode().as_bytes()),
                settings,
                memory: memory.clone(),
                losses,
            },
            way: Way {
                start: start.to_vec(),
                inputs,
            },
        })
    }

    /// Go to a kept checkpoint, in this worker or in another one, with its
    /// count and its recording. `Kept::trip` gives the road its memory back.
    pub fn go_to(&mut self, kept: &Kept) -> Result<()> {
        let id = &kept.notes.checkpoint;
        self.recorder.know(id, kept.way.inputs.clone());
        self.checkpoints
            .insert(id.clone(), (kept.notes.losses.clone(), true));
        self.restore(id)
    }
}

impl Run<'_, WorkerDriver<'_>> {
    /// Publish the save memory as it is. Plays no frame, so there is nothing
    /// to record.
    pub fn flush(&mut self) -> Result<u64> {
        self.recorder.inner().flush()
    }
}

impl<D: SearchDriver> Driver for Run<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        // A request that fails may still have played frames.
        let whole = std::mem::take(&mut self.whole);
        let observation = self.recorder.run(segments)?;
        self.whole = whole;
        let seen = self.losses.log.len();
        if self.losses.see(&observation) {
            let frame = self.recorder.log().inputs.frames();
            for loss in &mut self.losses.log[seen..] {
                loss.frame = frame;
            }
        }
        Ok(observation)
    }

    fn frames(&self) -> u64 {
        self.recorder.frames()
    }

    fn sampled(&self) -> &[u8] {
        self.recorder.sampled()
    }
}

impl<D: SearchDriver> SearchDriver for Run<'_, D> {
    fn game(&self) -> crate::game::Game {
        self.recorder.game()
    }

    fn restore(&mut self, checkpoint: &str) -> Result<()> {
        self.whole = false;
        self.recorder.restore(checkpoint)?;
        (self.losses, self.whole) = self
            .checkpoints
            .get(checkpoint)
            .cloned()
            .unwrap_or_default();
        self.mark = None;
        Ok(())
    }

    fn mark(&mut self) -> Result<()> {
        self.recorder.mark()?;
        self.mark = Some((self.losses.clone(), self.whole));
        Ok(())
    }

    fn rewind(&mut self) -> Result<()> {
        self.whole = false;
        self.recorder.rewind()?;
        (self.losses, self.whole) = self.mark.clone().unwrap_or_default();
        Ok(())
    }

    /// Waiting presses nothing, so no battle can be lost in it.
    fn idle(&mut self, frames: u64) -> Result<()> {
        let whole = std::mem::take(&mut self.whole);
        self.recorder.idle(frames)?;
        self.whole = whole;
        Ok(())
    }

    /// Played without an observation, so the count is no longer whole.
    fn play(&mut self, segments: &[Segment]) -> Result<()> {
        self.whole = false;
        self.recorder.play(segments)
    }

    fn checkpoint(&mut self, label: &str) -> Result<String> {
        let id = self.recorder.checkpoint(label)?;
        self.checkpoints
            .insert(id.clone(), (self.losses.clone(), self.whole));
        Ok(id)
    }

    fn alive(&mut self) -> bool {
        self.recorder.alive()
    }

    fn memory(&self) -> &[u8] {
        self.recorder.memory()
    }

    fn recorded(&self) -> Option<Taken> {
        self.recorder.recorded()
    }

    fn note_match(&mut self) {
        self.recorder.note_match();
    }
}

/// Version 1 had no hashes.
const NOTES_SCHEMA: u32 = 2;
const MAX_NOTES: usize = 4 * 1024 * 1024;

/// What the engine's state does not hold about a run at a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notes {
    pub schema_version: u32,
    pub checkpoint: String,
    /// Frames from power-on to the checkpoint.
    pub frames: u64,
    /// SHA-256 of the starting save and of the inputs, as `Way` holds them.
    pub start_sha256: String,
    pub inputs_sha256: String,
    pub settings: Settings,
    pub memory: Memory,
    pub losses: Losses,
}

/// The notes as they are on disk. The hash is over the notes written without
/// spaces. It finds damage, not forgery: whoever changes the notes on
/// purpose can write a new one.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sealed {
    sha256: String,
    notes: Notes,
}

impl Notes {
    fn digest(&self) -> Result<String> {
        Ok(sha256(&serde_json::to_vec(self)?))
    }
}

/// A checkpoint of a run, with its notes and the way there from power-on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub notes: Notes,
    pub way: Way,
}

impl Kept {
    /// The road from here, with its settings and its memory.
    pub fn trip<'a, D>(&self) -> Trip<'a, D> {
        Trip::resume(self.notes.settings, self.notes.memory.clone())
    }

    fn file(session: &Path, checkpoint: &str) -> PathBuf {
        session.join("roads").join(format!("{checkpoint}.json"))
    }

    /// Write the notes and the way beside the session's checkpoints. The
    /// notes come last: without them the checkpoint is not gone on from.
    /// Returns the directory of the recording.
    pub fn save(&self, session: &Path) -> Result<PathBuf> {
        // This also refuses an id that is not a checkpoint's.
        let route = evidence::save_route(session, &self.notes.checkpoint, &self.way)?;
        let file = Self::file(session, &self.notes.checkpoint);
        durable::create_dir_all(&session.join("roads"))?;
        let staged = file.with_extension("pending");
        let sealed = Sealed {
            sha256: self.notes.digest()?,
            notes: self.notes.clone(),
        };
        write_new(&staged, &serde_json::to_vec_pretty(&sealed)?)?;
        durable::rename(&staged, &file)?;
        Ok(route)
    }

    pub fn load(session: &Path, checkpoint: &str) -> Result<Self> {
        let way = evidence::load_route(session, checkpoint).map_err(|error| {
            format!(
                "How {checkpoint} was reached is not known, so no road goes on from it: {error}"
            )
        })?;
        let bytes = crate::game::read_bounded(
            &Self::file(session, checkpoint),
            MAX_NOTES,
            "road notes",
        )
        .map_err(|error| {
            format!("What the road remembered at {checkpoint} was not kept, so no road goes on from it: {error}")
        })?;
        // Notes of another version may have another form, so theirs is read
        // before the rest.
        if let Ok(form) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            let version = form
                .get("schema_version")
                .or(form["notes"].get("schema_version"));
            if let Some(version) = version.filter(|version| **version != NOTES_SCHEMA) {
                return Err(format!(
                    "The road notes of {checkpoint} have version {version}, and this program \
                     reads version {NOTES_SCHEMA}, so no road goes on from it"
                )
                .into());
            }
        }
        let Sealed {
            sha256: seal,
            notes,
        } = serde_json::from_slice(&bytes)
            .map_err(|error| format!("The road notes of {checkpoint} cannot be read: {error}"))?;
        if seal != notes.digest()? {
            return Err(format!(
                "The road notes of {checkpoint} are damaged, so no road goes on from it"
            )
            .into());
        }
        if notes.checkpoint != checkpoint {
            return Err(format!("The road notes of {checkpoint} do not match it").into());
        }
        if notes.frames != way.inputs.frames()
            || notes.start_sha256 != sha256(&way.start)
            || notes.inputs_sha256 != sha256(way.inputs.encode().as_bytes())
        {
            return Err(format!(
                "The recording of {checkpoint} is not the one its road notes were written with, \
                 so no road goes on from it"
            )
            .into());
        }
        if !notes.losses.agree_with_log() {
            return Err(format!(
                "The losses noted at {checkpoint} do not add up, so no road goes on from it"
            )
            .into());
        }
        notes.settings.check()?;
        Ok(Self { notes, way })
    }
}

/// Unwrap an arrival, or return the stop to the caller.
macro_rules! arrive {
    ($went:expr) => {
        match $went {
            $crate::road::Went::Arrived(observation) => observation,
            stopped => return Ok(stopped),
        }
    };
}

/// Tell the trip that a hop ended, and return if it says stop.
macro_rules! hopped {
    ($trip:expr, $driver:expr, $observation:expr) => {
        if $trip.hopped($driver, &$observation)? == $crate::road::Next::Stop {
            return Ok($crate::road::Went::Stopped($observation));
        }
    };
}

pub(crate) use {arrive, hopped};

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        game::{Game, methods},
        observation::{BattleKind, Location, Player, Story},
        testkit::{Scratch, Script, battle, mon, overworld},
    };

    const LEAD: u8 = 155;

    /// Crystal on `map` with one lead at `hp` and this much money.
    pub(crate) fn standing(map: &str, x: u8, y: u8, hp: u16, money: u32) -> Observation {
        let mut observation = overworld(vec![mon(LEAD, [0x12, 0x34], hp)], 0);
        observation.game_id = Game::Crystal.id().into();
        let (group, number) = methods::map_key(map).unwrap();
        observation.location = Some(Location {
            map_group: Some(group),
            map_id: number,
            map: Some(map.into()),
            x,
            y,
        });
        observation.player = Some(Player {
            name: "A".into(),
            trainer_id: 1,
            money,
            badges: 0,
        });
        observation
    }

    /// The same moment in a trainer battle, the lead's record at `hp`.
    fn fighting(base: &Observation, hp: u16) -> Observation {
        let mut shown = battle(base, mon(158, [0x21, 0x43], 18), &[]);
        let open = shown.battle.as_mut().unwrap();
        open.kind = BattleKind::Trainer;
        open.player.hp = hp;
        shown
    }

    fn scripted(mut shown: Observation) -> Observation {
        shown.scene = Scene::Scripted;
        shown
    }

    /// Faints, lost battles, and blackouts read from these observations.
    fn count(shown: &[Observation]) -> (u32, u32, u32) {
        let mut losses = Losses::default();
        for observation in shown {
            losses.see(observation);
        }
        let of = |what| losses.log.iter().filter(|loss| loss.what == what).count() as u32;
        let counts = (losses.faints, losses.lost_battles, losses.blackouts);
        assert_eq!(
            counts,
            (
                of(LossKind::Faint),
                of(LossKind::LostBattle),
                of(LossKind::Blackout)
            )
        );
        counts
    }

    #[test]
    fn the_first_rival_battle_is_lost_without_a_blackout() {
        let up = standing("CHERRYGROVE_CITY", 33, 6, 20, 3000);
        let down = standing("CHERRYGROVE_CITY", 33, 6, 0, 3000);
        let shown = [
            up.clone(),
            fighting(&up, 20),
            // The battle record falls first, then the party's own copy.
            fighting(&up, 0),
            fighting(&down, 0),
            fighting(&down, 0),
            scripted(down.clone()),
            scripted(up.clone()),
            up.clone(),
            // Walking on afterwards is not being sent back.
            standing("ROUTE_29", 5, 5, 20, 3000),
        ];
        assert_eq!(count(&shown), (1, 1, 0));
    }

    #[test]
    fn a_blackout_is_read_from_the_money_or_the_place() {
        let up = standing("AZALEA_GYM", 5, 8, 20, 3000);
        let down = standing("AZALEA_GYM", 5, 8, 0, 3000);
        let lost = [
            fighting(&up, 20),
            fighting(&up, 0),
            fighting(&down, 0),
            scripted(down.clone()),
        ];
        let with = |rest: &[Observation]| count(&[&lost[..], rest].concat());
        // Half the money goes before the warp, and both together are one.
        let poorer = scripted(standing("AZALEA_GYM", 5, 8, 20, 1500));
        let sent = standing("AZALEA_TOWN", 15, 10, 20, 1500);
        assert_eq!(with(&[poorer, sent.clone(), sent.clone()]), (1, 1, 1));
        assert_eq!(with(&[scripted(sent)]), (1, 1, 1));
        // With no money to lose, and on the map it fell on.
        let up = standing("AZALEA_TOWN", 5, 10, 20, 0);
        let down = standing("AZALEA_TOWN", 5, 10, 0, 0);
        let sent = standing("AZALEA_TOWN", 15, 10, 20, 0);
        assert_eq!(
            count(&[fighting(&up, 9), fighting(&up, 0), scripted(down), sent]),
            (1, 1, 1)
        );
        // A party that falls to poison between battles lost no battle.
        let walked = [
            standing("ROUTE_31", 5, 5, 1, 900),
            scripted(standing("ROUTE_31", 5, 6, 0, 900)),
            standing("VIOLET_CITY", 31, 26, 20, 450),
        ];
        assert_eq!(count(&walked), (1, 0, 1));
        // Lost where the player is sent back to: only the money tells.
        let door = |hp, money| standing("AZALEA_TOWN", 15, 10, hp, money);
        let shown = [fighting(&door(20, 900), 20), fighting(&door(0, 900), 0)];
        let at_home = [shown.as_slice(), &[door(20, 450)]].concat();
        assert_eq!(count(&at_home), (1, 1, 1));
        // With no money to lose, one step from the battle is a step, and a
        // script may take it. Two are a blackout.
        let broke = |x, hp| standing("AZALEA_TOWN", x, 10, hp, 0);
        for (x, blackouts) in [(15, 0), (16, 0), (14, 0), (17, 1), (13, 1)] {
            let shown = [
                fighting(&broke(15, 20), 20),
                fighting(&broke(15, 0), 0),
                broke(x, 20),
            ];
            assert_eq!(count(&shown), (1, 1, blackouts), "{x}");
        }
        // Winning, and spending money, are not losses.
        let up = standing("AZALEA_TOWN", 5, 10, 20, 900);
        let spent = standing("AZALEA_TOWN", 5, 10, 20, 100);
        assert_eq!(count(&[fighting(&up, 3), up, spent]), (0, 0, 0));
    }

    #[test]
    fn a_faint_with_another_pokemon_left_is_not_a_lost_battle() {
        let second = mon(16, [0x55, 0x55], 12);
        let mut egg = mon(175, [0x66, 0x66], 0);
        egg.egg = true;
        let party = |lead_hp| {
            let mut shown = standing("VIOLET_GYM", 5, 2, lead_hp, 3000);
            let members = shown.party.as_mut().unwrap();
            members.push(second.clone());
            members.push(egg.clone());
            shown
        };
        let mut sent_out = fighting(&party(0), 0);
        sent_out.battle.as_mut().unwrap().player = second.clone();
        let shown = [
            fighting(&party(20), 20),
            fighting(&party(20), 0),
            fighting(&party(0), 0),
            sent_out,
            party(0),
            // Healed, and down again in a later battle: a second faint.
            party(20),
            fighting(&party(20), 20),
            fighting(&party(0), 0),
        ];
        assert_eq!(count(&shown), (2, 0, 0));
        // An Egg cannot fight, so the last other member decides.
        let mut last = party(0);
        last.party.as_mut().unwrap()[1].hp = 0;
        assert_eq!(count(&[fighting(&last, 0)]), (2, 1, 0));
    }

    #[test]
    fn what_comes_out_of_an_egg_has_not_fainted() {
        let party = |egg, hp| {
            let mut shown = standing("ROUTE_33", 11, 13, 20, 3000);
            let mut member = mon(175, [0x66, 0x66], hp);
            member.egg = egg;
            shown.party.as_mut().unwrap().push(member);
            shown
        };
        // Route 33, frame 799,473 of a recorded run: the Egg is a Togepi and
        // its HP is not written yet.
        let hatched = [party(true, 0), scripted(party(false, 0)), party(false, 17)];
        assert_eq!(count(&hatched), (0, 0, 0));
        // From then on it can faint as any other.
        let mut later = hatched.to_vec();
        later.push(party(false, 0));
        assert_eq!(count(&later), (1, 0, 0));
    }

    #[test]
    fn the_last_battles_record_and_unread_fields_count_nothing() {
        let up = standing("ROUTE_32", 5, 5, 20, 3000);
        let down = standing("ROUTE_32", 5, 5, 0, 3000);
        // The battle opens on a record that still holds the fallen lead.
        assert_eq!(
            count(&[up.clone(), fighting(&up, 0), fighting(&up, 20)]),
            (0, 0, 0)
        );
        let mut unread = fighting(&down, 0);
        unread.party = None;
        unread.battle = None;
        unread.unknown.insert("battle".into(), "torn".into());
        // Torn readings inside one lost battle do not make it two.
        let shown = [
            fighting(&up, 20),
            unread.clone(),
            fighting(&down, 0),
            unread,
            fighting(&down, 0),
        ];
        assert_eq!(count(&shown), (1, 1, 0));
    }

    /// A worker whose checkpoints hold the observations still to come.
    pub(crate) struct Worker {
        pub(crate) script: Script,
        /// Every request to play or go back fails after this many of them.
        fails_after: Option<u32>,
        kept: Vec<(u64, std::collections::VecDeque<Observation>)>,
    }

    impl Worker {
        pub(crate) fn new(shown: &[Observation]) -> Self {
            Self {
                script: Script::new(shown.to_vec(), standing("ROUTE_29", 5, 5, 20, 1)),
                fails_after: None,
                kept: Vec::new(),
            }
        }

        fn answer(&mut self) -> Result<()> {
            match self.fails_after.as_mut() {
                Some(0) => Err("the worker is gone".into()),
                Some(left) => {
                    *left -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
        }
    }

    impl Driver for Worker {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            self.answer()?;
            self.script.run(segments)
        }

        fn frames(&self) -> u64 {
            self.script.frames
        }
    }

    impl SearchDriver for Worker {
        fn game(&self) -> Game {
            Game::Crystal
        }

        fn restore(&mut self, checkpoint: &str) -> Result<()> {
            self.answer()?;
            let index: usize = checkpoint.trim_start_matches("checkpoint-").parse()?;
            if let Some((_, next)) = self.kept.get(index) {
                self.script.next.clone_from(next);
            }
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            self.answer()
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            self.answer()?;
            self.script.frames += frames;
            Ok(())
        }

        fn checkpoint(&mut self, _: &str) -> Result<String> {
            self.kept
                .push((self.script.frames, self.script.next.clone()));
            Ok(format!("checkpoint-{}", self.kept.len() - 1))
        }
    }

    const STEP: [Segment; 1] = [Segment { keys: 1, frames: 4 }];

    pub(crate) fn lost_battle() -> Vec<Observation> {
        let up = standing("AZALEA_GYM", 5, 8, 20, 3000);
        let down = standing("AZALEA_GYM", 5, 8, 0, 3000);
        vec![
            fighting(&up, 20),
            fighting(&down, 0),
            standing("AZALEA_TOWN", 15, 10, 20, 1500),
        ]
    }

    #[test]
    fn going_back_takes_back_the_losses_and_the_inputs() {
        let mut worker = Worker::new(&lost_battle());
        let mut run = Run::new(&mut worker);
        run.run(&STEP).unwrap();
        let before = run.checkpoint("before").unwrap();
        run.mark().unwrap();
        run.run(&STEP).unwrap();
        run.run(&STEP).unwrap();
        let losses = run.losses().unwrap().clone();
        assert_eq!(
            (losses.faints, losses.lost_battles, losses.blackouts),
            (1, 1, 1)
        );
        let read: Vec<_> = losses
            .log
            .iter()
            .map(|loss| (loss.what, loss.frame))
            .collect();
        assert_eq!(
            read,
            [
                (LossKind::Faint, 8),
                (LossKind::LostBattle, 8),
                (LossKind::Blackout, 12)
            ]
        );
        // A blackout names the place of the defeat, not where it led.
        assert_eq!(losses.log[2].map.as_deref(), Some("AZALEA_GYM"));
        run.rewind().unwrap();
        assert_eq!(run.losses().unwrap().faints, 0);
        run.run(&STEP).unwrap();
        run.restore(&before).unwrap();
        assert_eq!(run.losses().unwrap().faints, 0);
        // Played again from there: counted once, not twice.
        run.run(&STEP).unwrap();
        run.run(&STEP).unwrap();
        assert_eq!(run.losses(), Some(&losses));
        // A checkpoint of unknown origin has no count, and says so.
        run.restore("checkpoint-77").unwrap();
        assert_eq!(run.losses(), None);
        assert!(
            run.keep("x", &[], Settings::default(), &Memory::default())
                .is_err()
        );
    }

    #[test]
    fn a_kept_checkpoint_goes_on_in_another_worker_with_all_it_knew() {
        let scratch = Scratch::new("road");
        let shown = lost_battle();
        let start = crate::game::blank_save();
        let mut worker = Worker::new(&shown);
        let mut run = Run::new(&mut worker);
        run.idle(30).unwrap();
        run.run(&STEP).unwrap();
        run.run(&STEP).unwrap();
        let mut memory = Memory {
            stage: Stage::Rod,
            ..Memory::default()
        };
        memory
            .rod
            .lost(&standing("VIOLET_CITY", 31, 26, 20, 50))
            .unwrap();
        assert_ne!(memory.rod, rod::Road::default());
        let settings = Settings {
            gym_level: 16,
            heal_below_percent: 70,
        };
        let kept = run.keep("mid", &start, settings, &memory).unwrap();
        kept.save(&scratch.0).unwrap();
        let id = kept.notes.checkpoint.clone();
        let read = Kept::load(&scratch.0, &id).unwrap();
        assert_eq!(read, kept);
        assert_eq!(read.way.inputs.encode(), "0:30 1:8");

        // The defeat is behind the checkpoint and the blackout ahead of it.
        let mut other = Worker::new(&shown[2..]);
        let mut run = Run::new(&mut other);
        run.go_to(&read).unwrap();
        run.run(&STEP).unwrap();
        let losses = run.losses().unwrap();
        assert_eq!((losses.lost_battles, losses.blackouts), (1, 1));
        assert_eq!(losses.log[2].frame, 42);
        let trip: Trip<'_, Script> = read.trip();
        assert_eq!((trip.settings, &trip.memory), (settings, &memory));
        let whole = run.keep("end", &start, settings, &memory).unwrap();
        assert_eq!(whole.way.inputs.encode(), "0:30 1:12");

        let file = scratch.0.join("roads").join(format!("{id}.json"));
        std::fs::remove_file(&file).unwrap();
        let error = Kept::load(&scratch.0, &id).unwrap_err().to_string();
        assert!(error.contains("was not kept"), "{error}");
        let error = Kept::load(&scratch.0, "checkpoint-5")
            .unwrap_err()
            .to_string();
        assert!(error.contains("no road goes on"), "{error}");
        assert!(Kept::load(&scratch.0, "../checkpoint-5").is_err());
    }

    /// One defeat, kept with its recording in a session.
    fn kept_defeat(scratch: &Scratch) -> (Kept, PathBuf, PathBuf) {
        let mut worker = Worker::new(&lost_battle());
        let mut run = Run::new(&mut worker);
        run.idle(30).unwrap();
        run.run(&STEP).unwrap();
        run.run(&[Segment {
            keys: 32,
            frames: 16,
        }])
        .unwrap();
        let start = crate::game::blank_save();
        let kept = run
            .keep("x", &start, Settings::default(), &Memory::default())
            .unwrap();
        let route = kept.save(&scratch.0).unwrap().join("route.json");
        let notes = Kept::file(&scratch.0, &kept.notes.checkpoint);
        (kept, route, notes)
    }

    #[test]
    fn a_damaged_recording_or_damaged_notes_are_refused() {
        let scratch = Scratch::new("damage");
        let (kept, route, notes) = kept_defeat(&scratch);
        let id = &kept.notes.checkpoint;
        let refused = |file: &Path, from: &str, to: &str| {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.contains(from), "{from} is not in {text}");
            std::fs::write(file, text.replacen(from, to, 1)).unwrap();
            let error = Kept::load(&scratch.0, id).unwrap_err().to_string();
            std::fs::write(file, text).unwrap();
            assert_eq!(Kept::load(&scratch.0, id).unwrap(), kept);
            error
        };
        // One other button for the same time: every length still agrees.
        let error = refused(&route, "32:16", "16:16");
        assert!(error.contains("recording of"), "{error}");
        for (from, to) in [
            ("\"faints\": 1", "\"faints\": 0"),
            ("\"what\": \"faint\"", "\"what\": \"blackout\""),
            ("\"frames\": 50", "\"frames\": 51"),
            ("\"gym_level\": 14", "\"gym_level\": 15"),
            ("\"stage\": \"start\"", "\"stage\": \"rod\""),
        ] {
            let error = refused(&notes, from, to);
            assert!(error.contains("are damaged"), "{from}: {error}");
        }
        let error = refused(&notes, "\"rod\"", "\"rood\"");
        assert!(error.contains("cannot be read"), "{error}");
    }

    #[test]
    fn notes_that_contradict_themselves_or_the_recording_are_refused() {
        let scratch = Scratch::new("contradiction");
        let (kept, _, file) = kept_defeat(&scratch);
        let id = &kept.notes.checkpoint;
        // Written with a hash of their own, so only their content is wrong.
        let refused = |change: fn(&mut Notes)| {
            let mut notes = kept.notes.clone();
            change(&mut notes);
            let sealed = Sealed {
                sha256: notes.digest().unwrap(),
                notes,
            };
            std::fs::write(&file, serde_json::to_vec(&sealed).unwrap()).unwrap();
            Kept::load(&scratch.0, id).unwrap_err().to_string()
        };
        type Change = fn(&mut Notes);
        let changes: [(Change, &str); 9] = [
            (|notes| notes.frames += 1, "recording of"),
            (|notes| notes.start_sha256 = sha256(b""), "recording of"),
            (|notes| notes.inputs_sha256 = sha256(b""), "recording of"),
            (
                |notes| notes.checkpoint = "checkpoint-9".into(),
                "not match",
            ),
            (|notes| notes.schema_version = 1, "have version 1"),
            (|notes| notes.losses.faints += 1, "do not add up"),
            (|notes| notes.losses.lost_battles = 0, "do not add up"),
            (|notes| notes.losses.blackouts = 3, "do not add up"),
            (|notes| notes.settings.gym_level = 0, "gym level"),
        ];
        for (change, why) in changes {
            let error = refused(change);
            assert!(error.contains(why), "{why}: {error}");
        }
        // The first form was the notes alone.
        let mut first = serde_json::to_value(&kept.notes).unwrap();
        first["schema_version"] = 1.into();
        first.as_object_mut().unwrap().remove("inputs_sha256");
        std::fs::write(&file, first.to_string()).unwrap();
        let error = Kept::load(&scratch.0, id).unwrap_err().to_string();
        assert!(error.contains("have version 1"), "{error}");
    }

    #[test]
    fn notes_that_could_not_be_written_whole_are_not_there() {
        let scratch = Scratch::new("staged");
        let (mut kept, _, _) = kept_defeat(&scratch);
        kept.notes.checkpoint = "checkpoint-44".into();
        let file = Kept::file(&scratch.0, "checkpoint-44");
        // Where the notes are staged, nothing can be written.
        std::fs::create_dir(file.with_extension("pending")).unwrap();
        assert!(kept.save(&scratch.0).is_err());
        assert!(!file.exists());
        assert!(Kept::load(&scratch.0, "checkpoint-44").is_err());
    }

    #[test]
    fn a_count_that_may_be_short_is_not_given() {
        // The worker had already played.
        let mut worker = Worker::new(&[]);
        worker.script.frames = 1;
        assert_eq!(Run::new(&mut worker).losses(), None);
        // Played without a reading.
        let mut worker = Worker::new(&[]);
        let mut run = Run::new(&mut worker);
        assert!(run.losses().is_some());
        run.play(&STEP).unwrap();
        assert_eq!(run.losses(), None);
        // A request that failed, whichever it was.
        type Request = fn(&mut Run<'_, Worker>) -> Result<()>;
        let requests: [Request; 5] = [
            |run| run.run(&STEP).map(drop),
            |run| run.idle(5),
            |run| run.play(&STEP),
            |run| run.restore("checkpoint-0"),
            |run| run.rewind(),
        ];
        for (index, request) in requests.into_iter().enumerate() {
            let mut worker = Worker::new(&[]);
            worker.fails_after = Some(1);
            let mut run = Run::new(&mut worker);
            run.checkpoint("x").unwrap();
            run.mark().unwrap();
            run.run(&STEP).unwrap();
            assert!(run.losses().is_some());
            assert!(request(&mut run).is_err(), "{index}");
            assert_eq!(run.losses(), None, "{index}");
        }
    }

    #[test]
    fn a_road_stops_when_the_callback_says_so_and_goes_on_from_there() {
        let route = standing("ROUTE_29", 5, 5, 20, 100);
        let city = standing("CHERRYGROVE_CITY", 39, 7, 20, 100);
        let opening = || Script::new(vec![route.clone(); 4], city.clone());
        let mut seen = Vec::new();
        let mut driver = opening();
        let mut trip = Trip::default().on_hop(|driver: &mut Script, hop| {
            seen.push((driver.frames, hop.memory.clone(), map_key(hop.observation)));
            Ok(Next::Stop)
        });
        let went = rod::fetch_old_rod_with(&mut driver, &mut trip).unwrap();
        assert_eq!(went, Went::Stopped(city.clone()));
        let memory = trip.memory.clone();
        drop(trip);
        assert_eq!(memory.stage, Stage::Rod);
        assert_eq!(seen, [(driver.frames, memory.clone(), map_key(&city))]);
        // An error of the callback is an error of the road.
        let mut trip = Trip::default().on_hop(|_: &mut Script, _| Err("disk full".into()));
        let error = rod::fetch_old_rod_with(&mut opening(), &mut trip).unwrap_err();
        assert_eq!(error.to_string(), "disk full");
        // The next part knows the first one's hops and stops again.
        let route_30 = standing("ROUTE_30", 7, 53, 20, 100);
        let mut driver = Script::new(vec![city; 4], route_30.clone());
        let mut trip = Trip::resume(Settings::default(), memory.clone())
            .on_hop(|_: &mut Script, _| Ok(Next::Stop));
        let went = rod::fetch_old_rod_with(&mut driver, &mut trip).unwrap();
        assert_eq!(went, Went::Stopped(route_30));
        assert_ne!(trip.memory, memory);
    }

    #[test]
    fn a_finished_or_unfinished_errand_is_gone_on_with_or_refused() {
        let starter = crate::search::CrystalStarter::Cyndaquil;
        // Stopped as the aide handed over the balls: the errand is over.
        let mut lab = standing("ELMS_LAB", 5, 10, 20, 100);
        lab.bag = overworld(Vec::new(), 0).bag;
        lab.bag.as_mut().unwrap().balls = vec![crate::observation::ItemCount {
            item: crate::errand::POKE_BALL,
            count: 5,
        }];
        let on_errand = || Memory {
            stage: Stage::Errand,
            ..Memory::default()
        };
        let mut trip = Trip::resume(Settings::default(), on_errand());
        let mut driver = Script::new([], lab.clone());
        let went = crate::errand::fetch_poke_balls_with(&mut driver, &mut trip).unwrap();
        assert_eq!(went, Went::Arrived(lab.clone()));
        assert!(driver.presses.is_empty());
        assert!(crate::errand::fetch_poke_balls(&mut Script::new([], lab)).is_err());

        // On Route 30 with the egg's flag clear: the rod road refuses, and
        // the road that includes the errand goes on with it.
        let mut middle = standing("ROUTE_30", 7, 30, 20, 100);
        middle.story = Some(Story::default());
        let mut driver = Script::new([], middle.clone());
        let error = rod::fetch_old_rod(&mut driver).unwrap_err().to_string();
        assert!(error.contains("Mystery Egg has not reached Elm"), "{error}");
        assert!(driver.presses.is_empty());
        let house = standing("MR_POKEMONS_HOUSE", 3, 7, 20, 100);
        let mut trip = Trip::default().on_hop(|_: &mut Script, _| Ok(Next::Stop));
        let mut driver = Script::new(vec![middle; 10], house.clone());
        let went = rod::reach_route_32_with_rod_with(&mut driver, starter, &mut trip).unwrap();
        assert_eq!(went, Went::Stopped(house));
        assert_eq!(trip.memory.stage, Stage::Errand);
        assert_eq!(trip.memory.errand_hops, 1);

        // A stop that lies behind the run is refused before any frame.
        let past = Memory {
            stage: Stage::Headbutt,
            ..Memory::default()
        };
        let mut driver = Script::new([], standing("ROUTE_32", 11, 60, 20, 100));
        let mut trip = Trip::resume(Settings::default(), past);
        let error = rod::reach_route_32_with_rod_with(&mut driver, starter, &mut trip)
            .unwrap_err()
            .to_string();
        assert!(error.contains("already past the old-rod stop"), "{error}");
        assert_eq!(driver.frames, 0);
    }

    #[test]
    fn the_settings_default_to_the_road_as_it_was_and_are_checked() {
        let settings = Settings::default();
        assert_eq!((settings.gym_level, settings.heal_below_percent), (14, 50));
        assert!(settings.check().is_ok());
        for (gym_level, heal_below_percent) in [(0, 50), (31, 50), (100, 50), (14, 101)] {
            let settings = Settings {
                gym_level,
                heal_below_percent,
            };
            assert!(settings.check().is_err());
        }
        let hurt = standing("ROUTE_31", 5, 5, 11, 0);
        let at = |heal_below_percent| Settings {
            heal_below_percent,
            ..settings
        };
        // 11 of 20 HP is 55 percent.
        assert!(!rod::worn(&hurt, &at(50)));
        assert!(!rod::worn(&hurt, &at(55)));
        assert!(rod::worn(&hurt, &at(56)));
        assert!(!rod::worn(&hurt, &at(0)));
        // The lead never runs above the limit at which it goes back.
        for (heal, flee) in [(0, 0), (1, 1), (39, 39), (40, 40), (50, 40), (100, 40)] {
            assert_eq!(at(heal).flee_below_percent(), flee);
            let mut script = Script::new([], hurt.clone());
            assert_eq!(
                Careful::new(&mut script, &at(heal)).flee_below_percent(),
                flee
            );
            assert_eq!(script.flee_below_percent(), 40);
        }
    }
}

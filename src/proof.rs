//! A find that anyone with the same ROM and engine can play again.
//!
//! A proof is the save the console was switched on with and every button
//! pressed from then until the Pokemon was met, and saved when it was. It
//! starts at power-on and not at a checkpoint, because engine state can be
//! edited to hold anything. `pokebrute verify` plays the inputs again and
//! compares memory, species, DVs, and the final save.

use crate::{
    Result,
    game::{
        self, Dvs, Game,
        gen3::{self, Starter},
        leafgreen::Ram,
        observe::Snapshot,
    },
    observation::Observation,
    protocol::{MAX_RUN_FRAMES, MAX_SEGMENTS, Segment},
    routine::Driver,
    search::SearchDriver,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 1;
/// The same proof of a Gen 3 Pokemon, which has other values than DVs.
pub const GEN3_SCHEMA_VERSION: u32 = 2;
/// Where the bridge starts the cartridge clock, `PB_RTC_EPOCH_MS` in
/// native/bridge.c.
pub const CLOCK_EPOCH_MS: i64 = 1_767_268_800_000;
/// More frames than the longest hunt plays. A proof that asks for more is
/// refused instead of running for days.
pub const MAX_FRAMES: u64 = 20_000_000;
/// Room for the inputs of the longest hunt.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

/// What a verified proof shows, and what it does not.
pub const SHOWS: &str = "On this ROM and engine, switching on with start.sav and pressing these inputs gives this Pokemon.";
pub const DOES_NOT_SHOW: &str = "It does not show where start.sav came from, that a person or a real console played this, how many attempts were made, or that the Pokemon is legitimate or allowed anywhere.";

/// Buttons held for a number of frames, equal neighbors joined.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inputs(Vec<(u8, u32)>);

impl Inputs {
    pub fn push(&mut self, keys: u8, frames: u32) {
        let keys = released(keys);
        match self.0.last_mut() {
            _ if frames == 0 => {}
            Some((held, total)) if *held == keys && total.checked_add(frames).is_some() => {
                *total += frames;
            }
            _ => self.0.push((keys, frames)),
        }
    }

    pub fn extend(&mut self, more: &Self) {
        for &(keys, frames) in &more.0 {
            self.push(keys, frames);
        }
    }

    pub fn frames(&self) -> u64 {
        self.0.iter().map(|&(_, frames)| u64::from(frames)).sum()
    }

    /// Run-length encoded `(keys, frames)` segments.
    pub fn runs(&self) -> &[(u8, u32)] {
        &self.0
    }

    /// `KEYS:FRAMES` pairs, such as `0:120 1:4`. KEYS is the sum of A 1, B 2,
    /// Select 4, Start 8, Right 16, Left 32, Up 64, and Down 128.
    pub fn encode(&self) -> String {
        let pairs: Vec<String> = self
            .0
            .iter()
            .map(|(keys, frames)| format!("{keys}:{frames}"))
            .collect();
        pairs.join(" ")
    }

    pub fn decode(text: &str) -> Result<Self> {
        let mut inputs = Self::default();
        for pair in text.split_ascii_whitespace() {
            let parsed = pair.split_once(':').and_then(|(keys, frames)| {
                Some((keys.parse::<u8>().ok()?, frames.parse::<u32>().ok()?))
            });
            match parsed {
                Some((keys, frames)) if frames > 0 && released(keys) == keys => {
                    inputs.push(keys, frames);
                }
                _ => return Err(format!("'{pair}' is not an input of a proof").into()),
            }
        }
        Ok(inputs)
    }

    /// The same inputs as schedules a worker accepts.
    pub fn schedules(&self) -> Vec<Vec<Segment>> {
        let mut schedules: Vec<Vec<Segment>> = Vec::new();
        let mut room = 0;
        for &(keys, frames) in &self.0 {
            let mut left = frames;
            while left > 0 {
                if room == 0 || schedules.last().is_none_or(|all| all.len() == MAX_SEGMENTS) {
                    schedules.push(Vec::new());
                    room = MAX_RUN_FRAMES;
                }
                let step = left.min(room);
                if let (Some(schedule), Ok(frames)) = (schedules.last_mut(), u16::try_from(step)) {
                    schedule.push(Segment {
                        keys: u16::from(keys),
                        frames,
                    });
                }
                left -= step;
                room -= step;
            }
        }
        schedules
    }

    /// The key mask of every frame.
    fn masks(&self) -> impl Iterator<Item = u8> {
        self.0
            .iter()
            .flat_map(|&(keys, frames)| std::iter::repeat_n(keys, frames as usize))
    }
}

/// The mask the worker plays: opposing directions release each other.
fn released(mut keys: u8) -> u8 {
    for pair in [48, 192] {
        if keys & pair == pair {
            keys &= !pair;
        }
    }
    keys
}

/// Inputs since power-on, or since a checkpoint made elsewhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Log {
    pub from: Option<String>,
    pub inputs: Inputs,
    /// A run failed partway, so the frames played are not known.
    broken: bool,
}

impl Log {
    pub fn since_power_on(inputs: Inputs) -> Self {
        Self {
            inputs,
            ..Self::default()
        }
    }

    /// The whole way from power-on, given the way to the checkpoint this log
    /// starts from. None when that is not known.
    pub fn whole(&self, before: Option<&Inputs>) -> Option<Inputs> {
        if self.broken {
            return None;
        }
        let mut inputs = match &self.from {
            None => Inputs::default(),
            Some(_) => before?.clone(),
        };
        inputs.extend(&self.inputs);
        Some(inputs)
    }
}

/// A moment of play: the inputs up to it, and a hash of memory there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub log: Log,
    pub memory_sha256: String,
}

/// Wraps a driver and keeps the inputs that lead to the state it is in.
/// Going back to a checkpoint or a mark goes back in the inputs too, so what
/// was tried and discarded in between is not part of them.
pub struct Recorder<'a, D> {
    inner: &'a mut D,
    now: Log,
    checkpoints: BTreeMap<String, Log>,
    mark: Option<Log>,
    matched: Option<Taken>,
}

impl<'a, D: SearchDriver> Recorder<'a, D> {
    /// Record a worker from power-on: it must not have run a frame yet.
    pub fn new(inner: &'a mut D) -> Self {
        Self {
            now: Log {
                broken: inner.frames() != 0,
                ..Log::default()
            },
            inner,
            checkpoints: BTreeMap::new(),
            mark: None,
            matched: None,
        }
    }

    /// Say how a checkpoint made by an earlier run was reached.
    pub fn know(&mut self, checkpoint: &str, inputs: Inputs) {
        self.checkpoints
            .insert(checkpoint.into(), Log::since_power_on(inputs));
    }

    pub fn log(&self) -> &Log {
        &self.now
    }

    /// The driver under the recording, for requests that play no frame.
    pub(crate) fn inner(&mut self) -> &mut D {
        self.inner
    }

    /// The moment `note_match` was called, if it was.
    pub fn matched(&self) -> Option<&Taken> {
        self.matched.as_ref()
    }

    fn track<T>(&mut self, result: Result<T>) -> Result<T> {
        self.now.broken |= result.is_err();
        result
    }
}

fn gb_segments(segments: &[Segment]) -> Result<Vec<(u8, u32)>> {
    segments
        .iter()
        .map(|segment| {
            let keys = u8::try_from(segment.keys)
                .map_err(|_| "Proof schema records Game Boy buttons only (0..=255)")?;
            Ok((keys, segment.frames.into()))
        })
        .collect()
}

impl<D: SearchDriver> Driver for Recorder<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let recorded = gb_segments(segments)?;
        let result = self.inner.run(segments);
        for (keys, frames) in recorded {
            self.now.inputs.push(keys, frames);
        }
        self.track(result)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }

    fn sampled(&self) -> &[u8] {
        self.inner.sampled()
    }
}

impl<D: SearchDriver> SearchDriver for Recorder<'_, D> {
    fn game(&self) -> Game {
        self.inner.game()
    }

    fn restore(&mut self, checkpoint: &str) -> Result<()> {
        let restored = self.inner.restore(checkpoint);
        self.track(restored)?;
        self.now = self
            .checkpoints
            .get(checkpoint)
            .cloned()
            .unwrap_or_else(|| Log {
                from: Some(checkpoint.into()),
                ..Log::default()
            });
        self.mark = None;
        Ok(())
    }

    fn mark(&mut self) -> Result<()> {
        self.inner.mark()?;
        self.mark = Some(self.now.clone());
        Ok(())
    }

    fn rewind(&mut self) -> Result<()> {
        let rewound = self.inner.rewind();
        self.track(rewound)?;
        match &self.mark {
            Some(mark) => self.now.clone_from(mark),
            None => self.now.broken = true,
        }
        Ok(())
    }

    fn idle(&mut self, frames: u64) -> Result<()> {
        let result = self.inner.idle(frames);
        self.now.broken |= u32::try_from(frames).is_err();
        self.now
            .inputs
            .push(0, u32::try_from(frames).unwrap_or_default());
        self.track(result)
    }

    fn play(&mut self, segments: &[Segment]) -> Result<()> {
        let recorded = gb_segments(segments)?;
        let result = self.inner.play(segments);
        for (keys, frames) in recorded {
            self.now.inputs.push(keys, frames);
        }
        self.track(result)
    }

    fn checkpoint(&mut self, label: &str) -> Result<String> {
        let id = self.inner.checkpoint(label)?;
        self.checkpoints.insert(id.clone(), self.now.clone());
        Ok(id)
    }

    fn alive(&mut self) -> bool {
        self.inner.alive()
    }

    fn memory(&self) -> &[u8] {
        self.inner.memory()
    }

    fn recorded(&self) -> Option<Taken> {
        let memory = self.inner.memory();
        (!self.now.broken && !memory.is_empty()).then(|| Taken {
            log: self.now.clone(),
            memory_sha256: game::sha256(memory),
        })
    }

    fn way_to(&self, checkpoint: &str) -> Option<Inputs> {
        self.checkpoints.get(checkpoint)?.whole(None)
    }

    fn note_match(&mut self) {
        self.matched = self.recorded();
    }
}

/// Where the Pokemon is when it is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// Across from the player in a wild battle.
    Opponent,
    Party,
}

/// The values that tell one Pokemon from another of its species.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Values {
    Dvs(Dvs),
    Starter(Starter),
}

impl From<Dvs> for Values {
    fn from(dvs: Dvs) -> Self {
        Self::Dvs(dvs)
    }
}

impl From<Starter> for Values {
    fn from(starter: Starter) -> Self {
        Self::Starter(starter)
    }
}

impl std::fmt::Display for Values {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dvs(dvs) => write!(
                formatter,
                "{}/{}/{}/{}",
                dvs.attack, dvs.defense, dvs.speed, dvs.special
            ),
            Self::Starter(starter) => write!(
                formatter,
                "{}, personality {:#010x}, trainer {}/{}",
                starter.describe(),
                starter.personality,
                starter.trainer_id,
                starter.secret_id
            ),
        }
    }
}

/// The frame a find was read at, and what was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Found {
    pub frame: u64,
    pub place: Place,
    pub species_index: u8,
    /// Gen 1 and 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dvs: Option<Dvs>,
    /// Gen 3, in a proof of schema 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starter: Option<Starter>,
    pub memory_sha256: String,
}

/// The last frame, after the in-game save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    pub memory_sha256: String,
    pub sram_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub schema_version: u32,
    pub game_id: String,
    pub rom_sha256: String,
    /// The emulator build. Another one may play the same inputs differently.
    pub engine: String,
    pub bridge_abi: u32,
    pub bridge_sha256: String,
    /// The console model in the engine's state header.
    pub model: u8,
    pub clock_epoch_ms: i64,
    pub start_sha256: String,
    /// `starter`, or the hunt method and its map.
    pub method: String,
    /// Every frame from power-on; see `Inputs::encode`.
    pub inputs: String,
    pub frames: u64,
    pub found: Found,
    pub saved: Option<Saved>,
    pub shows: String,
    pub does_not_show: String,
}

impl Proof {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let proof: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("This is not a proof this version can read: {error}"))?;
        let supported = match proof.schema_version {
            SCHEMA_VERSION => proof.found.dvs.is_some() && proof.found.starter.is_none(),
            GEN3_SCHEMA_VERSION => proof.found.dvs.is_none() && proof.found.starter.is_some(),
            _ => {
                return Err(
                    format!("Proof schema {} is not supported", proof.schema_version).into(),
                );
            }
        };
        if !supported {
            return Err("The proof does not name its find the way its schema does".into());
        }
        Ok(proof)
    }

    /// The inputs, if they add up to the frames the proof names.
    pub fn schedule(&self) -> Result<Inputs> {
        let inputs = Inputs::decode(&self.inputs)?;
        let frames = inputs.frames();
        if frames != self.frames || frames > MAX_FRAMES {
            return Err(format!(
                "The proof names {} frames and its inputs hold {frames}, of at most {MAX_FRAMES}",
                self.frames
            )
            .into());
        }
        let end = self.found.frame == frames;
        if self.found.frame < 2 || self.found.frame > frames || (self.saved.is_none() && !end) {
            return Err("The proof's find is not at a frame its inputs reach".into());
        }
        Ok(inputs)
    }
}

/// A console that has just been switched on with the proof's ROM and save.
pub trait Machine {
    /// Play one frame per key mask, at most `MAX_RUN_FRAMES`.
    fn run(&mut self, keys: &[u8]) -> Result<()>;
    fn memory(&mut self) -> Result<Vec<u8>>;
    fn sram(&mut self) -> Result<Vec<u8>>;
    fn model(&mut self) -> Result<u8>;
}

/// What playing the inputs gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replayed {
    /// Memory at the find and one frame earlier, which reading it needs.
    before: Vec<u8>,
    found: Vec<u8>,
    end: Vec<u8>,
    sram: Vec<u8>,
    model: u8,
}

impl Replayed {
    pub fn from_parts(
        before: Vec<u8>,
        found: Vec<u8>,
        end: Vec<u8>,
        sram: Vec<u8>,
        model: u8,
    ) -> Self {
        Self {
            before,
            found,
            end,
            sram,
            model,
        }
    }

    pub fn found_memory(&self) -> &[u8] {
        &self.found
    }

    pub fn end_memory(&self) -> &[u8] {
        &self.end
    }

    pub fn sram(&self) -> &[u8] {
        &self.sram
    }

    pub fn model(&self) -> u8 {
        self.model
    }
}

fn play(
    machine: &mut impl Machine,
    masks: &mut impl Iterator<Item = u8>,
    mut frames: u64,
) -> Result<()> {
    while frames > 0 {
        let step = frames.min(u64::from(MAX_RUN_FRAMES));
        let keys: Vec<u8> = masks.by_ref().take(step as usize).collect();
        machine.run(&keys)?;
        frames -= step;
    }
    Ok(())
}

/// Play `inputs` from power-on, sampling memory at frame `found`.
pub fn replay(machine: &mut impl Machine, inputs: &Inputs, found: u64) -> Result<Replayed> {
    let model = machine.model()?;
    let rest = inputs
        .frames()
        .checked_sub(found)
        .filter(|_| found > 0)
        .ok_or("The find is not at a frame the inputs reach")?;
    let mut masks = inputs.masks();
    play(machine, &mut masks, found - 1)?;
    let before = machine.memory()?;
    play(machine, &mut masks, 1)?;
    let found = machine.memory()?;
    play(machine, &mut masks, rest)?;
    Ok(Replayed {
        before,
        found,
        end: machine.memory()?,
        sram: machine.sram()?,
        model,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub expected: String,
    pub got: String,
}

impl Check {
    pub fn new(name: &'static str, expected: impl ToString, got: impl ToString) -> Self {
        let (expected, got) = (expected.to_string(), got.to_string());
        Self {
            name,
            ok: expected == got,
            expected,
            got,
        }
    }
}

type Seen = (u16, Values);

fn describe((species, values): &Seen) -> String {
    format!("species {species} with {values}")
}

fn list(found: &[Seen]) -> String {
    let found: Vec<String> = found.iter().map(describe).collect();
    if found.is_empty() {
        "no Pokemon read".into()
    } else {
        found.join(", ")
    }
}

impl Found {
    /// What the proof says was found.
    fn seen(&self) -> Result<Seen> {
        let values = match (self.dvs, self.starter) {
            (Some(dvs), None) => dvs.into(),
            (None, Some(starter)) => starter.into(),
            _ => return Err("The proof does not name one Pokemon".into()),
        };
        Ok((self.species_index.into(), values))
    }
}

/// Whether `found` holds the proof's Pokemon.
fn holds(name: &'static str, wanted: &Seen, found: &[Seen]) -> Check {
    Check {
        name,
        ok: found.contains(wanted),
        expected: describe(wanted),
        got: list(found),
    }
}

/// The party of a save; empty when the save is not valid.
fn saved_party(game: Game, save: &[u8]) -> Vec<Seen> {
    if game.gen3() {
        let party = gen3::saved_starters(game, save).unwrap_or_default();
        return party
            .into_iter()
            .map(|member| (member.species_index, member.into()))
            .collect();
    }
    game.inspect_save(save)
        .map(|save| save.party)
        .unwrap_or_default()
        .into_iter()
        .map(|member| (member.species_index.into(), member.dvs.into()))
        .collect()
}

/// Every Pokemon that is at `place` in the memory of the find.
fn there(
    game: Game,
    rom: &[u8],
    place: Place,
    frame: u64,
    replayed: &Replayed,
) -> Result<Vec<Seen>> {
    if game == Game::LeafGreen {
        let found = Ram::new(&replayed.found)?.only_member();
        return Ok(found
            .filter(|_| place == Place::Party)
            .map(|(starter, _)| (starter.species_index, starter.into()))
            .into_iter()
            .collect());
    }
    let seen = game::observe(
        game,
        Some(rom),
        &Snapshot::new(replayed.before.clone())?,
        &Snapshot::new(replayed.found.clone())?,
        frame,
    )?;
    Ok(match place {
        Place::Opponent => seen
            .battle
            .into_iter()
            .map(|battle| {
                let opponent = battle.opponent;
                (opponent.species_index.into(), opponent.dvs.into())
            })
            .collect(),
        Place::Party => seen
            .party
            .unwrap_or_default()
            .into_iter()
            .map(|member| (member.species_index.into(), member.dvs.into()))
            .collect(),
    })
}

/// Compare a replay with everything the proof says.
pub fn compare(
    proof: &Proof,
    game: Game,
    rom: &[u8],
    start: &[u8],
    replayed: &Replayed,
) -> Result<Vec<Check>> {
    let mut checks = vec![
        Check::new("console model", proof.model, replayed.model),
        Check::new(
            "memory at the find",
            &proof.found.memory_sha256,
            game::sha256(&replayed.found),
        ),
    ];
    let wanted = proof.found.seen()?;
    let there = there(game, rom, proof.found.place, proof.found.frame, replayed)?;
    let name = match wanted.1 {
        Values::Dvs(_) => "species and DVs",
        Values::Starter(_) => "species, personality, IVs, and trainer",
    };
    checks.push(holds(name, &wanted, &there));
    // A Pokemon the starting save already carries was not found here. Only
    // the party is looked at. The game can still load a save that does not
    // read here, from its backup copy, so such a save proves nothing.
    let blank = start == game.blank_save();
    let start_reads = match game.inspect_save(start) {
        Ok(_) => "reads".to_owned(),
        Err(_) if blank => "blank".to_owned(),
        Err(error) => error.to_string(),
    };
    checks.push(Check {
        name: "starting save is blank or reads",
        ok: matches!(start_reads.as_str(), "reads" | "blank"),
        expected: "reads or blank".into(),
        got: start_reads,
    });
    let carried = saved_party(game, start);
    checks.push(Check {
        name: "not in the starting party",
        ok: !carried.contains(&wanted),
        expected: format!("no {}", describe(&wanted)),
        got: list(&carried),
    });
    if let Some(saved) = &proof.saved {
        checks.push(Check::new(
            "memory at the end",
            &saved.memory_sha256,
            game::sha256(&replayed.end),
        ));
        checks.push(Check::new(
            "final save",
            &saved.sram_sha256,
            game::sha256(&replayed.sram),
        ));
        let kept = saved_party(game, &replayed.sram);
        checks.push(holds("party in the final save", &wanted, &kept));
    }
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{
        make_valid_yellow_save,
        observe::{SNAPSHOT_BYTES, tests as yellow},
    };

    /// A console that gives a Pikachu 20 frames after A is first held, and
    /// saves it once Start is held after that. Every frame's keys and the
    /// starting save leave a trace in memory, as they do on a real one.
    struct Console {
        start: Vec<u8>,
        frame: u64,
        trace: u8,
        asked: Option<u64>,
        saved: bool,
    }

    impl Console {
        fn on(start: &[u8]) -> Self {
            Self {
                start: start.to_vec(),
                frame: 0,
                trace: start[0],
                asked: None,
                saved: false,
            }
        }

        fn has_pikachu(&self) -> bool {
            self.asked.is_some_and(|asked| self.frame >= asked + 20)
        }
    }

    impl Machine for Console {
        fn run(&mut self, keys: &[u8]) -> Result<()> {
            assert!((1..=MAX_RUN_FRAMES as usize).contains(&keys.len()));
            for &keys in keys {
                self.frame += 1;
                self.trace = self.trace.wrapping_mul(31).wrapping_add(keys + 1);
                if keys == 1 {
                    self.asked.get_or_insert(self.frame);
                }
                self.saved |= keys == 8 && self.has_pikachu();
            }
            Ok(())
        }

        fn memory(&mut self) -> Result<Vec<u8>> {
            let mut memory = yellow::blank();
            if self.has_pikachu() {
                memory = yellow::with_pikachu(memory);
            }
            memory[SNAPSHOT_BYTES - 1] = self.trace;
            Ok(memory)
        }

        fn sram(&mut self) -> Result<Vec<u8>> {
            Ok(if self.saved {
                pikachu_save()
            } else {
                self.start.clone()
            })
        }

        fn model(&mut self) -> Result<u8> {
            Ok(0x80)
        }
    }

    /// The save of the Pikachu `with_pikachu` puts in memory.
    fn pikachu_save() -> Vec<u8> {
        let mut save = make_valid_yellow_save();
        save[0x2f34 + 27] = 0xa7;
        save[0x2f34 + 28] = 0x3c;
        save[0x3523] = !save[0x2598..0x3523]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        save
    }

    const ROM: &[u8] = b"rom";

    fn proven() -> (Proof, Vec<u8>) {
        let start = game::blank_save();
        let mut inputs = Inputs::default();
        for (keys, frames) in [(0, 8000), (1, 4), (0, 30)] {
            inputs.push(keys, frames);
        }
        let find = inputs.frames();
        inputs.push(8, 4);
        inputs.push(0, 12);
        let played = replay(&mut Console::on(&start), &inputs, find).unwrap();
        let proof = Proof {
            schema_version: SCHEMA_VERSION,
            game_id: Game::Yellow.id().into(),
            rom_sha256: game::sha256(ROM),
            engine: "stand-in".into(),
            bridge_abi: 1,
            bridge_sha256: "bridge".into(),
            model: played.model,
            clock_epoch_ms: CLOCK_EPOCH_MS,
            start_sha256: game::sha256(&start),
            method: "starter".into(),
            inputs: inputs.encode(),
            frames: inputs.frames(),
            found: Found {
                frame: find,
                place: Place::Party,
                species_index: 0x54,
                dvs: Some(Dvs::from_packed([0xa7, 0x3c])),
                starter: None,
                memory_sha256: game::sha256(&played.found),
            },
            saved: Some(Saved {
                memory_sha256: game::sha256(&played.end),
                sram_sha256: game::sha256(&played.sram),
            }),
            shows: SHOWS.into(),
            does_not_show: DOES_NOT_SHOW.into(),
        };
        (proof, start)
    }

    /// Names of the checks a proof fails when it is played from `start`.
    fn failures(proof: &Proof, start: &[u8]) -> Vec<&'static str> {
        let inputs = proof.schedule().unwrap();
        let played = replay(&mut Console::on(start), &inputs, proof.found.frame).unwrap();
        compare(proof, Game::Yellow, ROM, start, &played)
            .unwrap()
            .into_iter()
            .filter(|check| !check.ok)
            .map(|check| check.name)
            .collect()
    }

    #[test]
    fn a_proof_holds_and_every_changed_part_of_it_fails() {
        let (proof, start) = proven();
        assert_eq!(failures(&proof, &start), [""; 0]);
        let read = Proof::read(&serde_json::to_vec(&proof).unwrap()).unwrap();
        assert_eq!(read, proof);

        type Change = fn(&mut Proof);
        let changes: [(Change, &[&str]); 9] = [
            (|p| p.model = 0, &["console model"]),
            (
                |p| p.found.species_index = 0x55,
                &["species and DVs", "party in the final save"],
            ),
            (
                |p| p.found.dvs.as_mut().unwrap().attack = 15,
                &["species and DVs", "party in the final save"],
            ),
            (|p| p.found.memory_sha256.push('0'), &["memory at the find"]),
            (|p| p.found.frame -= 1, &["memory at the find"]),
            (|p| p.found.place = Place::Opponent, &["species and DVs"]),
            // One frame of one button, with the same number of frames.
            (
                |p| p.inputs = p.inputs.replace("8:4 0:12", "8:3 0:13"),
                &["memory at the end"],
            ),
            (
                |p| p.inputs = p.inputs.replace("0:8000 1:4", "0:7999 1:5"),
                &["memory at the find", "memory at the end"],
            ),
            (
                |p| p.saved.as_mut().unwrap().sram_sha256.push('0'),
                &["final save"],
            ),
        ];
        for (index, (change, expected)) in changes.into_iter().enumerate() {
            let mut tampered = proof.clone();
            change(&mut tampered);
            assert_ne!(tampered, proof, "change {index} changed nothing");
            assert_eq!(failures(&tampered, &start), expected, "change {index}");
        }

        // Another starting save, and one that already holds the Pokemon.
        let mut other = start.clone();
        other[0] = 7;
        assert_eq!(
            failures(&proof, &other),
            [
                "memory at the find",
                "starting save is blank or reads",
                "memory at the end"
            ]
        );
        assert!(failures(&proof, &pikachu_save()).contains(&"not in the starting party"));
    }

    #[test]
    fn a_proof_whose_parts_disagree_is_refused_before_it_is_played() {
        type Change = fn(&mut Proof);
        let (proof, _) = proven();
        let changes: [Change; 9] = [
            |p| p.frames += 1,
            |p| p.inputs.push_str(" 0:1"),
            |p| p.inputs.push_str(" 0:0"),
            |p| p.inputs.push_str(" 256:1"),
            |p| p.inputs.push_str(" 48:1"),
            |p| p.inputs.push_str(" 1"),
            |p| p.found.frame = p.frames + 1,
            |p| p.found.frame = 1,
            // Without a save the find is the last frame.
            |p| p.saved = None,
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let mut tampered = proof.clone();
            change(&mut tampered);
            assert!(tampered.schedule().is_err(), "change {index}");
        }
        let mut endless = proof.clone();
        endless.inputs = "0:4294967295 1:4294967295".into();
        endless.frames = 2 * u64::from(u32::MAX);
        assert!(endless.schedule().is_err());

        let mut later = proof.clone();
        later.schema_version += 1;
        assert!(Proof::read(&serde_json::to_vec(&later).unwrap()).is_err());
        let mut extra = serde_json::to_value(&proof).unwrap();
        extra["attempts"] = 1.into();
        assert!(Proof::read(&serde_json::to_vec(&extra).unwrap()).is_err());
    }

    #[test]
    fn inputs_join_equal_neighbors_and_keep_what_the_worker_plays() {
        let mut inputs = Inputs::default();
        for (keys, frames) in [
            (0, 2),
            (0, 3),
            (1, 0),
            (1, 4),
            (48 | 2, 1),
            (192, 1),
            (0, 1),
        ] {
            inputs.push(keys, frames);
        }
        // Left with Right, and Up with Down, reach the game as neither.
        assert_eq!(inputs.encode(), "0:5 1:4 2:1 0:2");
        assert_eq!(inputs.frames(), 12);
        assert_eq!(Inputs::decode(&inputs.encode()).unwrap(), inputs);
        assert_eq!(inputs.masks().count(), 12);
        let mut long = Inputs::default();
        long.push(0, u32::MAX);
        long.push(0, 5);
        assert_eq!(long.frames(), u64::from(u32::MAX) + 5);
    }

    #[test]
    fn the_clock_epoch_is_the_bridges() {
        let bridge = include_str!("../native/bridge.c");
        assert!(bridge.contains(&format!("#define PB_RTC_EPOCH_MS {CLOCK_EPOCH_MS}LL")));
    }

    /// A worker whose memory is the inputs it was given.
    #[derive(Default)]
    struct Worker {
        frames: u64,
        fail: bool,
        memory: Vec<u8>,
    }

    impl Driver for Worker {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            if self.fail {
                return Err("lost".into());
            }
            self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
            self.memory = vec![1];
            Ok(crate::testkit::overworld(Vec::new(), 0))
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for Worker {
        fn game(&self) -> Game {
            Game::Yellow
        }

        fn restore(&mut self, _: &str) -> Result<()> {
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            self.frames += frames;
            self.memory.clear();
            Ok(())
        }

        fn checkpoint(&mut self, label: &str) -> Result<String> {
            Ok(label.into())
        }

        fn memory(&self) -> &[u8] {
            &self.memory
        }
    }

    #[test]
    fn a_recorder_follows_checkpoints_and_marks_back() {
        let press = |keys| [Segment { keys, frames: 4 }];
        let mut worker = Worker::default();
        let mut driver = Recorder::new(&mut worker);
        let inputs = |driver: &Recorder<Worker>, before: Option<&Inputs>| {
            driver.log().whole(before).map(|inputs| inputs.encode())
        };
        driver.run(&press(1)).unwrap();
        driver.checkpoint("base").unwrap();
        driver.idle(5).unwrap();
        // No memory was read here, so there is nothing to prove.
        assert!(driver.recorded().is_none());
        driver.mark().unwrap();
        driver.run(&press(2)).unwrap();
        assert_eq!(inputs(&driver, None).unwrap(), "1:4 0:5 2:4");
        driver.rewind().unwrap();
        driver.run(&press(8)).unwrap();
        driver.note_match();
        assert_eq!(inputs(&driver, None).unwrap(), "1:4 0:5 8:4");
        driver.restore("base").unwrap();
        driver.run(&press(4)).unwrap();
        assert_eq!(inputs(&driver, None).unwrap(), "1:4 4:4");
        let matched = driver.matched().unwrap().log.whole(None).unwrap();
        assert_eq!(matched.encode(), "1:4 0:5 8:4");

        // A checkpoint from elsewhere needs the way to it.
        driver.restore("elsewhere").unwrap();
        driver.run(&press(1)).unwrap();
        assert_eq!(inputs(&driver, None), None);
        let before = Inputs::decode("0:9 1:1").unwrap();
        assert_eq!(inputs(&driver, Some(&before)).unwrap(), "0:9 1:5");
        driver.know("elsewhere", before);
        driver.restore("elsewhere").unwrap();
        assert_eq!(inputs(&driver, None).unwrap(), "0:9 1:1");
    }

    #[test]
    fn a_failed_run_ends_a_recording_until_a_known_point_is_restored() {
        let mut worker = Worker::default();
        let mut driver = Recorder::new(&mut worker);
        driver.checkpoint("base").unwrap();
        driver.inner.fail = true;
        assert!(driver.run(&[Segment { keys: 1, frames: 4 }]).is_err());
        assert!(driver.log().whole(None).is_none() && driver.recorded().is_none());
        driver.restore("base").unwrap();
        assert!(driver.log().whole(None).is_some());

        // A worker that already ran is not at power-on.
        let mut late = Worker {
            frames: 1,
            ..Worker::default()
        };
        assert!(Recorder::new(&mut late).log().whole(None).is_none());
    }

    #[test]
    fn a_gen_3_proof_compares_the_whole_starter_from_a_blank_flash() {
        use crate::game::{
            gen3::tests::{record, write_slot},
            leafgreen::tests::Memory,
        };
        let game = Game::LeafGreen;
        let team = [record(4, 0x1234_5678, 0x0007_0009, 0x2bad_cafe)];
        let mut memory = Memory::blank();
        memory.give(&team[0]);
        let mut sram = game.blank_save();
        write_slot(game, &mut sram, 1, &team);
        let played = Replayed {
            before: memory.0.clone(),
            model: 0,
            found: memory.0.clone(),
            end: memory.0,
            sram,
        };
        let (mut proof, _) = proven();
        let starter = Starter::read(&team[0]).unwrap().0;
        proof.schema_version = GEN3_SCHEMA_VERSION;
        proof.game_id = game.id().into();
        proof.model = 0;
        proof.found.species_index = 4;
        proof.found.dvs = None;
        proof.found.starter = Some(starter);
        proof.found.memory_sha256 = game::sha256(&played.found);
        proof.saved = Some(Saved {
            memory_sha256: game::sha256(&played.end),
            sram_sha256: game::sha256(&played.sram),
        });
        let failed = |proof: &Proof, start: &[u8]| -> Vec<&'static str> {
            compare(proof, game, ROM, start, &played)
                .unwrap()
                .into_iter()
                .filter(|check| !check.ok)
                .map(|check| check.name)
                .collect()
        };
        let read = Proof::read(&serde_json::to_vec(&proof).unwrap()).unwrap();
        assert_eq!(read, proof);
        assert_eq!(failed(&read, &game.blank_save()), [""; 0]);
        // A flash of zeros is neither new nor a save, and the finished save
        // already carries the starter.
        assert_eq!(
            failed(&proof, &vec![0; game.save_bytes()]),
            ["starting save is blank or reads"]
        );
        assert_eq!(failed(&proof, &played.sram), ["not in the starting party"]);
        // The same roll for another trainer is another starter.
        proof.found.starter.as_mut().unwrap().secret_id += 1;
        assert_eq!(
            failed(&proof, &game.blank_save()),
            [
                "species, personality, IVs, and trainer",
                "party in the final save"
            ]
        );
    }

    #[test]
    fn recorder_rejects_shoulder_buttons_before_running_or_logging() {
        let mut worker = Worker::default();
        let mut recorder = Recorder::new(&mut worker);
        let bad = [
            Segment { keys: 1, frames: 4 },
            Segment {
                keys: crate::protocol::KEY_L,
                frames: 1,
            },
        ];
        assert!(recorder.run(&bad).is_err());
        assert!(recorder.play(&bad).is_err());
        assert!(!recorder.log().broken);
        assert_eq!(recorder.log().whole(None).unwrap().frames(), 0);
        assert_eq!(recorder.inner.frames, 0);
        // A valid Game Boy schedule still records cleanly after the refusals.
        assert!(recorder.run(&[Segment { keys: 1, frames: 4 }]).is_ok());
        assert_eq!(recorder.log().whole(None).unwrap().frames(), 4);
        assert_eq!(recorder.inner.frames, 4);
    }
}

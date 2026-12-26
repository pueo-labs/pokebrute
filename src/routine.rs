//! Deterministic gameplay routines driven by observations. Each routine has a
//! frame budget and returns an error instead of looping when it stalls.

use crate::{
    Result,
    client::Client,
    control::Owner,
    game::observe::{SNAPSHOT_BYTES, Snapshot},
    observation::{Observation, Scene},
    protocol::{Command, Reply, Segment},
};

pub const A: u8 = 1;
pub const B: u8 = 2;
pub const SELECT: u8 = 4;
pub const START: u8 = 8;
pub const RIGHT: u8 = 16;
pub const LEFT: u8 = 32;
pub const UP: u8 = 64;
pub const DOWN: u8 = 128;

/// Frames of one waiting request. A worker that does not answer in time is
/// ended, and a wait must not get there on a machine that is full of other work.
pub(crate) const IDLE_FRAMES: u64 = 120;

/// Executes schedules and returns the observation after them.
pub trait Driver {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation>;
    /// Total frames executed through this driver.
    fn frames(&self) -> u64;
    /// Memory at the last frame played, or empty when it was not read.
    fn sampled(&self) -> &[u8] {
        &[]
    }

    /// The share of its HP below which the lead runs from a wild Pokemon.
    fn flee_below_percent(&self) -> u8 {
        crate::errand::FLEE_BELOW_PERCENT
    }
}

/// Drives an owned worker as the agent under the current control epoch.
pub struct WorkerDriver<'a> {
    pub client: &'a mut Client,
    pub epoch: u64,
    pub frames: u64,
    /// The game the worker reported when control was taken.
    pub game: crate::game::Game,
    /// The session's verified ROM, read once for decoders that need it.
    rom: Option<Vec<u8>>,
    /// The two memory samples of the last observed run, or empty once the
    /// worker has moved on without one.
    samples: Vec<u8>,
    /// The session's newest revision, when the player asked to go back past
    /// it. See `Command::Restore`.
    pub instead_of: Option<u64>,
}

impl<'a> WorkerDriver<'a> {
    /// Take agent control of an owned worker.
    pub fn start(client: &'a mut Client) -> Result<Self> {
        let reply = client.request(Command::Control {
            owner: Owner::Agent,
        })?;
        if let Some(error) = reply.header.error {
            return Err(error.into());
        }
        let game = crate::game::Game::from_id(&reply.header.game_id)
            .ok_or("Worker reported an unsupported game")?;
        // The session ROM is immutable and verified when the worker opens it.
        let rom = crate::game::read_bounded(
            &client.session().join("game.gb"),
            crate::game::MAX_ROM_SIZE,
            "ROM",
        )
        .ok();
        Ok(Self {
            epoch: reply.header.epoch,
            client,
            frames: 0,
            game,
            rom,
            samples: Vec::new(),
            instead_of: None,
        })
    }

    /// Memory at the last frame played, or empty when it was not read there.
    pub fn memory(&self) -> &[u8] {
        &self.samples[self.samples.len() / 2..]
    }

    pub fn checkpoint(&mut self, label: &str) -> Result<String> {
        let reply = self.client.request(Command::Checkpoint {
            label: label.into(),
            epoch: self.epoch,
            owner: Owner::Agent,
        })?;
        match (
            reply.header.checkpoint,
            reply.header.error,
            reply.header.save_error,
        ) {
            (Some(id), None, None) => Ok(id),
            (_, error, save_error) => Err(error
                .or(save_error)
                .unwrap_or_else(|| "Checkpoint was not created".into())
                .into()),
        }
    }

    /// Restore a checkpoint and adopt the epoch the worker advanced to.
    pub fn restore(&mut self, checkpoint: &str) -> Result<()> {
        self.samples.clear();
        let reply = self.client.request(Command::Restore {
            checkpoint: checkpoint.into(),
            epoch: self.epoch,
            owner: Owner::Agent,
            instead_of: self.instead_of,
        })?;
        if let Some(error) = reply.header.error {
            return Err(error.into());
        }
        self.epoch = reply.header.epoch;
        Ok(())
    }

    /// Keep the current state in worker memory; see `Command::Mark`.
    pub fn mark(&mut self) -> Result<()> {
        let reply = self.client.request(Command::Mark {
            epoch: self.epoch,
            owner: Owner::Agent,
        })?;
        match reply.header.error {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }

    /// Return to the mark and adopt the epoch the worker advanced to.
    pub fn rewind(&mut self) -> Result<()> {
        self.samples.clear();
        let reply = self.client.request(Command::Rewind {
            epoch: self.epoch,
            owner: Owner::Agent,
        })?;
        if let Some(error) = reply.header.error {
            return Err(error.into());
        }
        self.epoch = reply.header.epoch;
        Ok(())
    }

    fn request(&mut self, segments: &[Segment]) -> Result<Reply> {
        self.samples.clear();
        let reply = self.client.request(Command::Run {
            segments: segments.to_vec(),
            epoch: self.epoch,
            owner: Owner::Agent,
            video: false,
            observe: true,
        })?;
        if let Some(error) = reply
            .header
            .error
            .as_ref()
            .or(reply.header.save_error.as_ref())
        {
            let error = error.clone();
            return Err(error.into());
        }
        self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
        Ok(reply)
    }

    /// Run a schedule and keep the memory at its end for `memory`, for a game
    /// that has no `Observation`.
    pub fn play(&mut self, segments: &[Segment]) -> Result<()> {
        self.samples = self.request(segments)?.memory;
        Ok(())
    }

    /// Run `frames` frames without input or observation.
    pub fn idle(&mut self, mut frames: u64) -> Result<()> {
        while frames > 0 {
            self.samples.clear();
            let step = frames.min(IDLE_FRAMES);
            let reply = self.client.request(Command::Run {
                segments: vec![Segment {
                    keys: 0,
                    frames: u16::try_from(step)?,
                }],
                epoch: self.epoch,
                owner: Owner::Agent,
                video: false,
                observe: false,
            })?;
            if let Some(error) = reply.header.error.or(reply.header.save_error) {
                return Err(error.into());
            }
            self.frames += step;
            frames -= step;
        }
        Ok(())
    }

    /// Publish the game's save if it is valid and has new progress, and
    /// return the session's newest revision.
    pub fn flush(&mut self) -> Result<u64> {
        let reply = self.client.request(Command::Flush)?;
        if let Some(error) = reply.header.error.or(reply.header.save_error) {
            return Err(error.into());
        }
        Ok(reply.header.revision)
    }

    /// Save in the game and confirm that a new revision was published, so
    /// "saved" is never claimed from the screen alone.
    pub fn save_and_confirm(&mut self) -> Result<Observation> {
        let before = self.flush()?;
        let observation = crate::search::save_in_game(self)?;
        let after = self.flush()?;
        if after <= before {
            return Err(not_published(before).into());
        }
        Ok(observation)
    }

    /// Persist current SRAM and publish a checked export.
    pub fn export(&mut self) -> Result<String> {
        let reply = self.client.request(Command::Export)?;
        reply.header.export.ok_or_else(|| {
            reply
                .header
                .error
                .or(reply.header.save_error)
                .unwrap_or_else(|| "No export returned".into())
                .into()
        })
    }

    /// Decode a reply without ROM-backed fields (such as the Crystal map view).
    pub fn observation(reply: &Reply) -> Result<Observation> {
        Self::decode(reply, None)
    }

    /// Decode a reply with the session ROM where decoders need it.
    pub fn decode(reply: &Reply, rom: Option<&[u8]>) -> Result<Observation> {
        let game = crate::game::Game::from_id(&reply.header.game_id)
            .ok_or("Worker reported an unsupported game")?;
        if game.gen3() {
            return Err(crate::game::unread(game));
        }
        if reply.memory.len() != 2 * SNAPSHOT_BYTES {
            return Err("Worker returned no memory samples".into());
        }
        let previous = Snapshot::new(reply.memory[..SNAPSHOT_BYTES].to_vec())?;
        let current = Snapshot::new(reply.memory[SNAPSHOT_BYTES..].to_vec())?;
        crate::game::observe(game, rom, &previous, &current, reply.header.frame)
    }
}

impl Driver for WorkerDriver<'_> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let reply = self.request(segments)?;
        let observation = Self::decode(&reply, self.rom.as_deref())?;
        self.samples = reply.memory;
        Ok(observation)
    }

    fn frames(&self) -> u64 {
        self.frames
    }

    fn sampled(&self) -> &[u8] {
        self.memory()
    }
}

/// Wraps a driver and writes one line to standard error whenever the scene,
/// the place, the battle, or the text changes. For reading a run afterwards.
pub struct Traced<'a, D: Driver> {
    pub inner: &'a mut D,
    last: String,
}

impl<'a, D: Driver> Traced<'a, D> {
    pub fn new(inner: &'a mut D) -> Self {
        Self {
            inner,
            last: String::new(),
        }
    }
}

impl<D: Driver> Driver for Traced<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let observation = self.inner.run(segments)?;
        let place = observation.location.as_ref().map(|location| {
            format!(
                "{} {},{}",
                location.map.as_deref().unwrap_or("?"),
                location.x,
                location.y
            )
        });
        let battle = observation.battle.as_ref().map(|battle| {
            format!(
                "{:?} {}/{} vs {} L{} {}/{}",
                battle.kind,
                battle.player.hp,
                battle.player.max_hp,
                battle.opponent.species.as_deref().unwrap_or("?"),
                battle.opponent.level,
                battle.opponent.hp,
                battle.opponent.max_hp
            )
        });
        let text = observation.screen_text.as_ref().map(|lines| {
            lines
                .iter()
                .map(|line| line.trim())
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" / ")
        });
        let line = format!(
            "{:?} place={place:?} battle={battle:?} text={text:?}",
            observation.scene
        );
        if line != self.last {
            eprintln!(
                "trace {} keys={:?} {line}",
                self.inner.frames(),
                segments.first().map(|segment| segment.keys)
            );
            self.last = line;
        }
        Ok(observation)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }

    fn sampled(&self) -> &[u8] {
        self.inner.sampled()
    }
}

/// The error for an in-game save after which the revision is still `before`.
pub fn not_published(before: u64) -> String {
    format!(
        "The game showed its save message, but no new save was published (still revision {before}); earlier saves are intact"
    )
}

fn press(keys: u8, hold: u16, wait: u16) -> Vec<Segment> {
    vec![
        Segment {
            keys: u16::from(keys),
            frames: hold,
        },
        Segment {
            keys: 0,
            frames: wait,
        },
    ]
}

/// Press A through text until `done` holds, or fail after `budget` frames.
pub fn advance_until(
    driver: &mut impl Driver,
    budget: u64,
    mut done: impl FnMut(&Observation) -> bool,
) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    while !done(&observation) {
        if driver.frames() >= limit {
            return Err(format!(
                "Routine exceeded its {budget}-frame budget in scene {:?}",
                observation.scene
            )
            .into());
        }
        observation = driver.run(&press(A, 4, 12))?;
    }
    Ok(observation)
}

/// Wait without input until `done` holds, or fail after `budget` frames.
pub fn wait_until(
    driver: &mut impl Driver,
    budget: u64,
    mut done: impl FnMut(&Observation) -> bool,
) -> Result<Observation> {
    let limit = driver.frames() + budget;
    loop {
        let observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
        if done(&observation) {
            return Ok(observation);
        }
        if driver.frames() >= limit {
            return Err(format!("Wait exceeded its {budget}-frame budget").into());
        }
    }
}

fn shows(observation: &Observation, needle: &str) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains(needle)))
}

/// From a freshly booted new game, pass the title, intro, and naming screens
/// until the player controls the bedroom. Preset names are chosen instead of
/// NEW NAME so no keyboard entry is needed.
pub fn start_new_game(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut presses = 0u64;
    loop {
        let in_bedroom = observation.scene == Scene::Overworld
            && position(&observation).is_some_and(|(map, _, _)| map == REDS_HOUSE_2F);
        if in_bedroom {
            return Ok(observation);
        }
        // Continuing a save that has a Pokemon never reaches a new game.
        if observation.scene == Scene::Overworld
            && observation
                .party
                .as_ref()
                .is_some_and(|party| !party.is_empty())
        {
            return Err("The title continued a saved game that already has a Pokemon".into());
        }
        if driver.frames() >= limit {
            return Err(
                format!("New game did not reach the bedroom within {budget} frames").into(),
            );
        }
        observation = if shows(&observation, "NEW NAME") {
            driver.run(&[press(DOWN, 4, 12), press(A, 4, 30)].concat())?
        } else {
            presses += 1;
            // Start leaves the title screen; A advances text and selects NEW GAME.
            let keys = if observation.scene == Scene::OutsideMap && presses.is_multiple_of(4) {
                START
            } else {
                A
            };
            driver.run(&press(keys, 4, 12))?
        };
    }
}

/// Boot a saved game: leave the title with Start, choose CONTINUE (the first
/// main-menu entry), and dismiss the save summary until the map is live.
pub fn continue_saved_game(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut presses = 0u64;
    loop {
        if observation.scene == Scene::Overworld {
            let settled = settle(driver, budget)?;
            if settled.scene == Scene::Overworld {
                return Ok(settled);
            }
            observation = settled;
        }
        if driver.frames() >= limit {
            return Err(format!(
                "Saved game did not reach free control (scene {:?})",
                observation.scene
            )
            .into());
        }
        // Buttons are for the title, the menu, and the save summary, which
        // are all outside the map. Once the map is loading nothing is
        // pressed: the save may face a person or a tree, and an A that
        // lands as control returns would talk to it.
        observation = if observation.scene == Scene::OutsideMap {
            presses += 1;
            let keys = if presses.is_multiple_of(4) { START } else { A };
            driver.run(&press(keys, 4, 20))?
        } else {
            driver.run(&[Segment {
                keys: 0,
                frames: 24,
            }])?
        };
    }
}

pub const REDS_HOUSE_2F: u8 = 0x26;
pub const REDS_HOUSE_1F: u8 = 0x25;
pub const PALLET_TOWN: u8 = 0x00;
pub const OAKS_LAB: u8 = 0x28;

/// Wait until the scene and position agree across three consecutive readings
/// 16 frames apart. Warps update the map id before coordinates, so a single
/// stable-looking sample after a map change can still describe a transition.
pub fn settle(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut previous = driver.run(&[Segment {
        keys: 0,
        frames: 16,
    }])?;
    let mut agreeing = 0;
    loop {
        let next = driver.run(&[Segment {
            keys: 0,
            frames: 16,
        }])?;
        if next.scene == previous.scene && position(&next) == position(&previous) {
            agreeing += 1;
            if agreeing >= 2 {
                return Ok(next);
            }
        } else {
            agreeing = 0;
        }
        if driver.frames() >= limit {
            return Err("State did not settle within its budget".into());
        }
        previous = next;
    }
}

pub fn position(observation: &Observation) -> Option<(u8, u8, u8)> {
    observation
        .location
        .as_ref()
        .map(|location| (location.map_id, location.x, location.y))
}

/// How a battle ended, judged from the last observation inside it. The party
/// afterward is not evidence: some scripted battles restore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleOutcome {
    /// The opponent's active Pokemon had no HP left.
    Won,
    /// The player's active Pokemon had no HP left.
    Lost,
    /// Neither side was observed at 0 HP (for example, running away).
    Ended,
    /// The player's active Pokemon has no HP left and the battle is still
    /// open. Only `fight_with` returns this, when asked to.
    LeadFainted,
    /// The game offered a move that does not fit, and nothing was answered.
    /// Only `fight_with` returns this, when asked to.
    NewMove,
}

/// When `fight_with` stops and gives the controller back instead of
/// playing on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Returns {
    /// Stop as soon as the lead has no HP, with the battle still open.
    pub on_faint: bool,
    /// Stop when the game says a Pokemon is trying to learn a move that
    /// does not fit, before any answer.
    pub on_new_move: bool,
}

impl Returns {
    /// Play the battle to its end and decline a move that does not fit.
    pub const NEVER: Self = Self {
        on_faint: false,
        on_new_move: false,
    };
    /// Give the controller back on a faint and on a move offer.
    pub const TO_PLAYER: Self = Self {
        on_faint: true,
        on_new_move: true,
    };
}

fn text_contains(observation: &Observation, needle: &str) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains(needle)))
}

fn text_contains_ci(observation: &Observation, needle: &str) -> bool {
    let lower = needle.to_ascii_lowercase();
    observation.screen_text.as_ref().is_some_and(|lines| {
        lines
            .iter()
            .any(|line| line.to_ascii_lowercase().contains(&lower))
    })
}

/// The entry immediately after the `▶` cursor glyph on the current menu row.
fn cursor_entry(cursor_line: &str) -> Option<&str> {
    cursor_line.split('▶').nth(1).map(str::trim)
}

/// Which slot of the 2x2 battle command menu (`FIGHT`/`PKMN`/`PACK`/`RUN`)
/// currently holds the cursor, if this observation shows the main battle menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainMenuCursor {
    Fight,
    Pkmn,
    Pack,
    Run,
}

fn main_battle_menu_cursor(observation: &Observation) -> Option<MainMenuCursor> {
    let line = observation.menu.as_ref()?.cursor_line.as_str();
    if text_contains(observation, "TYPE/")
        || text_contains_ci(observation, "which pkmn?")
        || text_contains(observation, "CANCEL")
    {
        return None;
    }
    let marked = cursor_entry(line)?;
    let has_pair = line.contains("FIGHT")
        || line.contains("PKMN")
        || line.contains("PACK")
        || line.contains("ITEM")
        || line.contains("RUN");
    if !has_pair {
        return None;
    }
    if marked.starts_with("FIGHT") {
        Some(MainMenuCursor::Fight)
    } else if marked.starts_with("PKMN") {
        Some(MainMenuCursor::Pkmn)
    } else if marked.starts_with("PACK") || marked.starts_with("ITEM") {
        Some(MainMenuCursor::Pack)
    } else if marked.starts_with("RUN") {
        Some(MainMenuCursor::Run)
    } else {
        None
    }
}

/// How the scripted battler chooses moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovePolicy {
    /// Original power * accuracy * STAB * type effectiveness heuristic.
    LegacyTypeOnly,
    /// Gen 1/2 stat-aware expected damage, KO preference, and PP conservation.
    ExpectedDamage,
}

/// Checked battle policy for `fight_with_plan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BattlePlan {
    pub move_policy: MovePolicy,
    /// Maximum accuracy-lowering moves (Smokescreen, Sand-Attack, Flash,
    /// Kinesis) used per trainer opponent. Zero disables setup.
    pub max_accuracy_drops: u8,
    /// Minimum estimated turns to KO before opening with an accuracy drop.
    pub setup_min_turns: u8,
    /// Rule 1 (#163): cure sleep, paralysis, poison, burn, or freeze with
    /// bag items when the bag is read.
    #[serde(default)]
    pub use_cures: bool,
    /// Rule 2 (#163): heal with bag items when observed incoming damage
    /// threatens a knockout and healing buys at least one net turn.
    #[serde(default)]
    pub use_heals: bool,
    /// Rule 3 (#163): switch when the active lead cannot hurt the opponent
    /// and a healthy party member can.
    #[serde(default)]
    pub switch_on_wall: bool,
    /// Rule 4 (#163): accept a strictly stronger level-up move without
    /// replacing protected field/HM moves or guessing on unreadable text.
    #[serde(default)]
    pub learn_better_moves: bool,
}

impl BattlePlan {
    /// Original baseline before #149, kept for paired arena comparisons.
    pub const LEGACY: Self = Self {
        move_policy: MovePolicy::LegacyTypeOnly,
        max_accuracy_drops: 0,
        setup_min_turns: 0,
        use_cures: false,
        use_heals: false,
        switch_on_wall: false,
        learn_better_moves: false,
    };
    /// Stat-aware expected damage, KO preference, and PP conservation only.
    pub const DAMAGE_ONLY: Self = Self {
        move_policy: MovePolicy::ExpectedDamage,
        max_accuracy_drops: 0,
        setup_min_turns: 0,
        use_cures: false,
        use_heals: false,
        switch_on_wall: false,
        learn_better_moves: false,
    };
    /// Stat-aware expected damage plus up to two accuracy drops against
    /// tough trainer opponents that take at least four turns to knock out.
    pub const SMOKESCREEN: Self = Self {
        move_policy: MovePolicy::ExpectedDamage,
        max_accuracy_drops: 2,
        setup_min_turns: 4,
        use_cures: false,
        use_heals: false,
        switch_on_wall: false,
        learn_better_moves: false,
    };
    /// #149 default plus status cures from bag items.
    pub const WITH_CURES: Self = Self {
        use_cures: true,
        ..Self::SMOKESCREEN
    };
    /// #149 default plus net-turn healing from bag items.
    pub const WITH_HEALS: Self = Self {
        use_heals: true,
        ..Self::SMOKESCREEN
    };
    /// #149 default plus switching when the lead cannot hurt the foe.
    pub const WITH_SWITCH: Self = Self {
        switch_on_wall: true,
        ..Self::SMOKESCREEN
    };
    /// #149 default plus accepting strictly better level-up moves.
    pub const WITH_NEW_MOVES: Self = Self {
        learn_better_moves: true,
        ..Self::SMOKESCREEN
    };
    /// All four #163 rules enabled for paired comparison against `DEFAULT`.
    pub const TACTICAL: Self = Self {
        use_cures: true,
        use_heals: true,
        switch_on_wall: true,
        learn_better_moves: true,
        ..Self::SMOKESCREEN
    };
    /// Default policy used by `fight` and `fight_with` (unchanged until a
    /// live Morty paired benchmark confirms promotion).
    pub const DEFAULT: Self = Self::SMOKESCREEN;
}

impl Default for BattlePlan {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// High-level action selected for one turn in a trainer or wild battle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleAction {
    UseMove(usize),
    UseItem { item: u8, name: &'static str },
    SwitchTo(usize),
}

const MAX_CURES_PER_OPPONENT: u8 = 3;
const MAX_PACK_POCKET_SWITCHES: u8 = 4;
const MAX_PACK_ROWS: u8 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpponentKey {
    species_index: u8,
    level: u8,
    max_hp: u16,
    dvs: crate::game::Dvs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlayerKey {
    species_index: u8,
    level: u8,
    dvs: crate::game::Dvs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingItem {
    item: u8,
    name: &'static str,
    count_before: u8,
    is_cure: bool,
    pocket_switches: u8,
    rows_seen: u8,
    selected: bool,
    left_main_menu: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingSwitch {
    party_slot: usize,
    attempted: bool,
    left_main_menu: bool,
}

/// Per-battle state keeping setup, cures, heals, switches, and move learning
/// bounded and loop-free.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BattleState {
    opponent: Option<OpponentKey>,
    last_opponent_hp: u16,
    last_player: Option<PlayerKey>,
    last_player_hp: u16,
    max_observed_hit_on_us: u32,
    active_party_slot: usize,
    drops_used: u8,
    pending_drop: bool,
    cures_used: u8,
    switch_blocked: bool,
    failed_items: Vec<u8>,
    pending_item: Option<PendingItem>,
    pending_switch: Option<PendingSwitch>,
    pending_new_move_id: Option<u8>,
}

impl BattleState {
    fn observe(&mut self, observation: &Observation) {
        if let Some(battle) = &observation.battle {
            let opp_key = OpponentKey {
                species_index: battle.opponent.species_index,
                level: battle.opponent.level,
                max_hp: battle.opponent.max_hp,
                dvs: battle.opponent.dvs,
            };
            if self.opponent != Some(opp_key)
                || (self.last_opponent_hp == 0 && battle.opponent.hp > 0)
            {
                self.opponent = Some(opp_key);
                self.drops_used = 0;
                self.pending_drop = false;
                self.cures_used = 0;
                self.switch_blocked = false;
                self.max_observed_hit_on_us = 0;
            }
            self.last_opponent_hp = battle.opponent.hp;

            let player_key = PlayerKey {
                species_index: battle.player.species_index,
                level: battle.player.level,
                dvs: battle.player.dvs,
            };
            if self.last_player != Some(player_key) {
                if let Some(party) = &observation.party
                    && let Some(idx) = party.iter().position(|mon| {
                        !mon.egg
                            && mon.species_index == player_key.species_index
                            && mon.dvs == player_key.dvs
                            && mon.level == player_key.level
                    })
                {
                    self.active_party_slot = idx;
                }
                self.last_player = Some(player_key);
                self.last_player_hp = battle.player.hp;
                self.max_observed_hit_on_us = 0;
                self.pending_switch = None;
            } else {
                if battle.player.hp < self.last_player_hp {
                    let drop = u32::from(self.last_player_hp - battle.player.hp);
                    self.max_observed_hit_on_us = self.max_observed_hit_on_us.max(drop);
                }
                self.last_player_hp = battle.player.hp;
            }
        }
        let in_move_menu = observation.scene == Scene::Battle
            && text_contains(observation, "TYPE/")
            && observation.menu.is_some();
        if self.pending_drop
            && observation.scene != Scene::Unknown
            && (!in_move_menu || self.last_opponent_hp == 0)
        {
            self.drops_used = self.drops_used.saturating_add(1);
            self.pending_drop = false;
        }
        if let Some(game) = crate::game::Game::from_id(&observation.game_id)
            && let Some(lines) = observation.screen_text.as_deref()
            && (text_contains(observation, "trying to") || text_contains(observation, "make room"))
            && let Some(move_id) = parse_offered_move(game, lines)
        {
            self.pending_new_move_id = Some(move_id);
        }
        let on_main_menu = main_battle_menu_cursor(observation).is_some();
        if observation.scene == Scene::Battle && !on_main_menu {
            if let Some(pending) = self.pending_item.as_mut() {
                pending.left_main_menu = true;
            }
            if let Some(pending) = self.pending_switch.as_mut() {
                pending.left_main_menu = true;
            }
        }
        if on_main_menu {
            if self
                .pending_item
                .is_some_and(|pending| pending.left_main_menu)
                && let Some(pending) = self.pending_item.take()
            {
                let count_now = observation
                    .pockets
                    .as_ref()
                    .and_then(|pockets| pockets.item_count(pending.item));
                match count_now {
                    Some(now) if now < pending.count_before => {
                        if pending.is_cure {
                            self.cures_used = self.cures_used.saturating_add(1);
                        }
                    }
                    _ if pending.selected && !self.failed_items.contains(&pending.item) => {
                        self.failed_items.push(pending.item);
                    }
                    _ => {}
                }
            }
            if self
                .pending_switch
                .is_some_and(|pending| pending.left_main_menu)
                && let Some(pending) = self.pending_switch.take()
                && pending.attempted
                && self.active_party_slot != pending.party_slot
            {
                self.switch_blocked = true;
            }
        }
    }

    pub fn drops_used(&self) -> u8 {
        self.drops_used
    }

    pub fn cures_used(&self) -> u8 {
        self.cures_used
    }

    pub fn switch_blocked(&self) -> bool {
        self.switch_blocked
    }
}

fn has_guaranteed_ko(
    game: crate::game::Game,
    attacker: &crate::observation::Pokemon,
    defender: &crate::observation::Pokemon,
) -> bool {
    let opponent_hp = u32::from(defender.hp);
    if opponent_hp == 0 {
        return false;
    }
    (0..4).any(|slot| {
        let id = attacker.moves.ids[slot];
        id != 0
            && attacker.moves.pp[slot] > 0
            && crate::game::estimate_move(game, id, attacker, defender)
                .is_some_and(|est| est.min_damage >= opponent_hp)
    })
}

fn can_hurt_opponent(
    game: crate::game::Game,
    attacker: &crate::observation::Pokemon,
    defender: &crate::observation::Pokemon,
) -> u32 {
    (0..4)
        .filter(|&slot| attacker.moves.ids[slot] != 0 && attacker.moves.pp[slot] > 0)
        .filter_map(|slot| {
            crate::game::estimate_move(game, attacker.moves.ids[slot], attacker, defender)
                .map(|est| est.expected_score)
        })
        .max()
        .unwrap_or(0)
}

fn choose_cure_item(
    observation: &Observation,
    plan: &BattlePlan,
    state: &BattleState,
) -> Option<(u8, &'static str, u8)> {
    if !plan.use_cures || state.cures_used >= MAX_CURES_PER_OPPONENT {
        return None;
    }
    let battle = observation.battle.as_ref()?;
    if battle.kind != crate::observation::BattleKind::Trainer {
        return None;
    }
    let game = crate::game::Game::from_id(&observation.game_id)?;
    if game != crate::game::Game::Crystal {
        return None;
    }
    let items = observation.pockets.as_ref()?.items.as_ref()?;
    let status = crate::story::decode_gen2_status(battle.player.status);
    let incapacitating = matches!(
        status,
        crate::story::StatusCondition::Asleep { .. } | crate::story::StatusCondition::Frozen
    );
    if matches!(
        status,
        crate::story::StatusCondition::Healthy | crate::story::StatusCondition::Other(_)
    ) {
        return None;
    }
    if u32::from(battle.player.hp) * 3 <= u32::from(battle.player.max_hp) {
        return None;
    }
    if !incapacitating && has_guaranteed_ko(game, &battle.player, &battle.opponent) {
        return None;
    }
    for entry in crate::game::crystal_care::CRYSTAL_CURE_ITEMS {
        if !entry.effect.cures(status) || state.failed_items.contains(&entry.item) {
            continue;
        }
        let count = items
            .iter()
            .filter(|stack| stack.item == entry.item)
            .fold(0u8, |total, stack| total.saturating_add(stack.count));
        if count > 0 {
            return Some((entry.item, entry.name, count));
        }
    }
    None
}

fn choose_heal_item(
    observation: &Observation,
    plan: &BattlePlan,
    state: &BattleState,
) -> Option<(u8, &'static str, u8)> {
    if !plan.use_heals {
        return None;
    }
    let battle = observation.battle.as_ref()?;
    if battle.kind != crate::observation::BattleKind::Trainer {
        return None;
    }
    let game = crate::game::Game::from_id(&observation.game_id)?;
    if game != crate::game::Game::Crystal {
        return None;
    }
    let items = observation.pockets.as_ref()?.items.as_ref()?;
    let hp = u32::from(battle.player.hp);
    let max_hp = u32::from(battle.player.max_hp);
    if hp == 0 || hp >= max_hp {
        return None;
    }
    let threat = if state.max_observed_hit_on_us > 0 {
        state.max_observed_hit_on_us
    } else if hp * 3 <= max_hp {
        (max_hp / 3).max(1)
    } else {
        return None;
    };
    if hp > threat {
        return None;
    }
    let faster = battle.player.stats.speed > battle.opponent.stats.speed;
    if faster && has_guaranteed_ko(game, &battle.player, &battle.opponent) {
        return None;
    }
    for entry in crate::game::crystal_care::CRYSTAL_HEAL_ITEMS {
        if state.failed_items.contains(&entry.item) {
            continue;
        }
        let count = items
            .iter()
            .filter(|stack| stack.item == entry.item)
            .fold(0u8, |total, stack| total.saturating_add(stack.count));
        if count == 0 {
            continue;
        }
        let healed_hp = match entry.amount {
            Some(amount) => (hp + u32::from(amount)).min(max_hp),
            None => max_hp,
        };
        let buys_net_turn = if faster {
            healed_hp > threat
        } else {
            healed_hp > threat.saturating_mul(2)
        };
        if buys_net_turn {
            return Some((entry.item, entry.name, count));
        }
    }
    None
}

fn choose_switch_slot(
    observation: &Observation,
    plan: &BattlePlan,
    state: &BattleState,
) -> Option<usize> {
    if !plan.switch_on_wall || state.switch_blocked {
        return None;
    }
    let battle = observation.battle.as_ref()?;
    if battle.kind != crate::observation::BattleKind::Trainer || battle.opponent.hp == 0 {
        return None;
    }
    let game = crate::game::Game::from_id(&observation.game_id)?;
    if can_hurt_opponent(game, &battle.player, &battle.opponent) > 0 {
        return None;
    }
    let party = observation.party.as_ref()?;
    let active_key = (
        battle.player.species_index,
        battle.player.dvs,
        battle.player.level,
    );
    party
        .iter()
        .enumerate()
        .filter(|(idx, mon)| {
            *idx != state.active_party_slot
                && !mon.egg
                && mon.hp > 0
                && (mon.species_index, mon.dvs, mon.level) != active_key
        })
        .filter_map(|(idx, mon)| {
            let score = can_hurt_opponent(game, mon, &battle.opponent);
            (score > 0).then_some((score, mon.hp, std::cmp::Reverse(idx), idx))
        })
        .max()
        .map(|(_, _, _, idx)| idx)
}

/// Choose the highest-priority battle action under `plan` and `state`.
pub fn choose_battle_action(
    observation: &Observation,
    plan: &BattlePlan,
    state: &BattleState,
) -> Option<BattleAction> {
    if let Some((item, name, _)) = choose_cure_item(observation, plan, state) {
        return Some(BattleAction::UseItem { item, name });
    }
    if let Some((item, name, _)) = choose_heal_item(observation, plan, state) {
        return Some(BattleAction::UseItem { item, name });
    }
    if let Some(slot) = choose_switch_slot(observation, plan, state) {
        return Some(BattleAction::SwitchTo(slot));
    }
    choose_move(observation, plan, state).map(BattleAction::UseMove)
}

/// Parse the offered move ID from Crystal/Yellow level-up move-learning text.
/// Returns `None` when the text is truncated, ambiguous, or names an unknown move.
pub fn parse_offered_move(game: crate::game::Game, rows: &[String]) -> Option<u8> {
    let joined = rows
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let lower = joined.to_ascii_lowercase();
    let tail = if let Some(idx) = lower.find("trying to learn ") {
        &joined[idx + "trying to learn ".len()..]
    } else {
        let idx = lower.find("make room for ")?;
        &joined[idx + "make room for ".len()..]
    };
    let candidate = tail
        .split(['!', '?', '.', '\n'])
        .next()
        .map(str::trim)
        .filter(|name| !name.is_empty())?;
    crate::game::find_move_id(game, candidate)
}

/// Choose which move slot (0..4) to replace with `new_move_id`, never touching
/// `protected_moves` and only replacing when `new_move_id` scores strictly higher
/// than the weakest replaceable move.
pub fn choose_forgotten_slot(
    game: crate::game::Game,
    learner: &crate::observation::Pokemon,
    new_move_id: u8,
    protected_moves: &[u8],
) -> Option<usize> {
    let new_score = crate::game::move_keep_score(game, new_move_id, learner);
    if new_score == 0 {
        return None;
    }
    let worst = (0..4)
        .filter_map(|slot| {
            let id = learner.moves.ids[slot];
            if id == 0 || protected_moves.contains(&id) {
                return None;
            }
            let score = crate::game::move_keep_score(game, id, learner);
            Some((score, std::cmp::Reverse(slot), slot))
        })
        .min()?;
    (new_score > worst.0).then_some(worst.2)
}

fn default_protected_moves(game: crate::game::Game) -> &'static [u8] {
    match game {
        crate::game::Game::Crystal => crate::game::crystal_care::PROTECTED_HM_MOVES,
        _ => &[],
    }
}

fn pack_row_matches(cursor_line: &str, name: &str) -> bool {
    let cleaned = cursor_line
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_ascii_uppercase();
    let needle = name.to_ascii_uppercase();
    let Some(rest) = cleaned.strip_prefix(&needle) else {
        return false;
    };
    rest.is_empty() || rest.starts_with([' ', '×', 'x', 'X'])
}

/// The best-scoring usable damaging move slot for the active battler, using
/// Gen 1/2 split stats, KO preference, accuracy, and PP conservation.
/// Stateless callers never receive setup moves (preventing loops).
pub fn best_move(observation: &Observation) -> Option<usize> {
    choose_move(
        observation,
        &BattlePlan::DAMAGE_ONLY,
        &BattleState::default(),
    )
}

/// Choose a usable move slot under `plan` and the current `state`.
pub fn choose_move(
    observation: &Observation,
    plan: &BattlePlan,
    state: &BattleState,
) -> Option<usize> {
    let battle = observation.battle.as_ref()?;
    let game = crate::game::Game::from_id(&observation.game_id)?;
    let moves = &battle.player.moves;
    let usable: Vec<usize> = (0..4)
        .filter(|&slot| moves.ids[slot] != 0 && moves.pp[slot] > 0)
        .collect();
    if usable.is_empty() {
        return None;
    }
    if plan.move_policy == MovePolicy::LegacyTypeOnly {
        let attacker = crate::game::species_types(game, battle.player.species_index)?;
        let defender = crate::game::species_types(game, battle.opponent.species_index)?;
        return usable.into_iter().max_by_key(|&slot| {
            (
                crate::game::move_score(game, moves.ids[slot], attacker, defender),
                std::cmp::Reverse(slot),
            )
        });
    }
    let opponent_hp = u32::from(battle.opponent.hp);
    let mut best_ko: Option<(u8, u8, u32, u8, u8, std::cmp::Reverse<usize>)> = None;
    let mut best_damage_key: Option<(u32, u8, u8, u8, std::cmp::Reverse<usize>)> = None;
    let mut best_avg_damage = 0u32;
    for &slot in &usable {
        let Some(est) =
            crate::game::estimate_move(game, moves.ids[slot], &battle.player, &battle.opponent)
        else {
            continue;
        };
        let remaining_pp = moves.pp[slot];
        if opponent_hp > 0 && est.min_damage >= opponent_hp {
            // Guaranteed KO on hit: maximize accuracy, then conserve low-PP
            // strong moves (prefer higher max PP, then higher remaining PP).
            let key = (
                2u8,
                est.accuracy,
                0u32,
                est.max_pp,
                remaining_pp,
                std::cmp::Reverse(slot),
            );
            if best_ko.is_none_or(|best| key > best) {
                best_ko = Some(key);
            }
        } else if opponent_hp > 0 && est.average_damage >= opponent_hp {
            // Roll-dependent KO: prefer higher accuracy, then higher expected
            // damage (higher KO odds), then PP conservation.
            let key = (
                1u8,
                est.accuracy,
                est.expected_score,
                est.max_pp,
                remaining_pp,
                std::cmp::Reverse(slot),
            );
            if best_ko.is_none_or(|best| key > best) {
                best_ko = Some(key);
            }
        }
        let dmg_key = (
            est.expected_score,
            est.accuracy,
            est.max_pp,
            remaining_pp,
            std::cmp::Reverse(slot),
        );
        if best_damage_key.is_none_or(|best| dmg_key > best) {
            best_damage_key = Some(dmg_key);
            best_avg_damage = est.average_damage;
        }
    }
    if let Some((_, _, _, _, _, std::cmp::Reverse(slot))) = best_ko {
        return Some(slot);
    }
    let Some((_, _, _, _, std::cmp::Reverse(dmg_slot))) = best_damage_key else {
        // No usable damaging move scored; fall back to the first usable slot.
        return usable.first().copied();
    };
    let can_setup = battle.kind == crate::observation::BattleKind::Trainer
        && plan.max_accuracy_drops > 0
        && !state.pending_drop
        && state.drops_used < plan.max_accuracy_drops
        && best_avg_damage > 0
        && opponent_hp.div_ceil(best_avg_damage) >= u32::from(plan.setup_min_turns)
        && u32::from(battle.player.hp) * 2 > u32::from(battle.player.max_hp)
        && opponent_hp * 2 >= u32::from(battle.opponent.max_hp);
    if can_setup
        && let Some(setup_slot) = usable
            .iter()
            .copied()
            .filter(|&slot| crate::game::is_accuracy_drop_move(game, moves.ids[slot]))
            .max_by_key(|&slot| {
                let accuracy =
                    crate::game::move_data(game, moves.ids[slot]).map_or(0, |d| d.accuracy);
                (accuracy, moves.pp[slot], std::cmp::Reverse(slot))
            })
    {
        return Some(setup_slot);
    }
    Some(dmg_slot)
}

/// The current HP on a party list row such as `▶  QUILAVA     0/ 45`: the
/// number before the slash. None when the row has no slash.
fn row_hp(row: &str) -> Option<u32> {
    // The HP is the last field of the row, so a slash in a nickname is
    // not mistaken for it.
    let before = &row[..row.rfind('/')?];
    let digits: String = before
        .chars()
        .rev()
        .skip_while(|character| character.is_whitespace())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.chars().rev().collect::<String>().parse().ok()
}

/// Input for one battle decision under the given plan, state, and protected moves.
fn battle_input_with_plan_and_protected(
    observation: &Observation,
    plan: &BattlePlan,
    state: &mut BattleState,
    protected_moves: &[u8],
) -> Vec<Segment> {
    let cursor = observation.menu.as_ref();
    let game = crate::game::Game::from_id(&observation.game_id);
    // Level-up move replacement prompt: accept only when enabled, readable,
    // strictly stronger, and without overwriting any protected move.
    if text_contains(observation, "make room")
        && let Some(menu) = cursor
    {
        let accept = plan
            .learn_better_moves
            .then_some(())
            .and(game)
            .and_then(|game| {
                let new_move = state.pending_new_move_id.or_else(|| {
                    observation
                        .screen_text
                        .as_deref()
                        .and_then(|rows| parse_offered_move(game, rows))
                })?;
                let learner = observation.battle.as_ref().map(|b| &b.player)?;
                state.pending_new_move_id = Some(new_move);
                choose_forgotten_slot(game, learner, new_move, protected_moves)
            })
            .is_some();
        return if accept {
            if menu.cursor_line.contains("▶YES") {
                press(A, 4, 16)
            } else {
                press(UP, 4, 8)
            }
        } else {
            state.pending_new_move_id = None;
            press(B, 4, 16)
        };
    }
    if text_contains(observation, "Which move")
        && let Some(menu) = cursor
    {
        let slot = plan
            .learn_better_moves
            .then_some(())
            .and(game)
            .and_then(|game| {
                let new_move = state.pending_new_move_id?;
                let learner = observation.battle.as_ref().map(|b| &b.player)?;
                choose_forgotten_slot(game, learner, new_move, protected_moves)
            });
        return match slot {
            Some(target) => {
                let current = usize::from(menu.current_item).saturating_sub(1);
                match current.cmp(&target) {
                    std::cmp::Ordering::Less => press(DOWN, 4, 8),
                    std::cmp::Ordering::Greater => press(UP, 4, 8),
                    std::cmp::Ordering::Equal => {
                        state.pending_new_move_id = None;
                        press(A, 4, 16)
                    }
                }
            }
            None => {
                state.pending_new_move_id = None;
                press(B, 4, 16)
            }
        };
    }
    // "Will PLAYER change POKeMON?" after a trainer's Pokemon faints, when
    // the party has another that can battle. The lead stays in.
    if text_contains(observation, "change")
        && text_contains(observation, "Will")
        && cursor.is_some_and(|menu| menu.cursor_line.contains("▶YES"))
    {
        return press(B, 4, 16);
    }
    // Submenu after picking a party member during a planned switch.
    if state.pending_switch.is_some()
        && let Some(menu) = cursor
        && menu.cursor_line.starts_with("▶SWITCH")
    {
        if let Some(pending) = state.pending_switch.as_mut() {
            pending.attempted = true;
        }
        return press(A, 4, 16);
    }
    // Crystal's party list: forced faint replacement, planned switch, or item target
    // ("Which PKMN?" on faint/switch, "Use on which PKMN?" on battle item use).
    if text_contains_ci(observation, "which pkmn?")
        && let Some(menu) = cursor
    {
        if let Some(pending) = state.pending_switch {
            let current = usize::from(menu.current_item).saturating_sub(1);
            return match current.cmp(&pending.party_slot) {
                std::cmp::Ordering::Less => press(DOWN, 4, 10),
                std::cmp::Ordering::Greater => press(UP, 4, 10),
                std::cmp::Ordering::Equal => {
                    if let Some(slot_state) = state.pending_switch.as_mut() {
                        slot_state.attempted = true;
                    }
                    press(A, 4, 16)
                }
            };
        }
        if let Some(pending) = state.pending_item.as_mut() {
            let current = usize::from(menu.current_item).saturating_sub(1);
            return match current.cmp(&state.active_party_slot) {
                std::cmp::Ordering::Less => press(DOWN, 4, 10),
                std::cmp::Ordering::Greater => press(UP, 4, 10),
                std::cmp::Ordering::Equal => {
                    pending.selected = true;
                    press(A, 4, 16)
                }
            };
        }
        return if row_hp(&menu.cursor_line).is_some_and(|hp| hp > 0) {
            press(A, 4, 16)
        } else {
            press(DOWN, 4, 12)
        };
    }
    let main_cursor = main_battle_menu_cursor(observation);
    // Battle Pack navigation for an active `pending_item`.
    if let Some(mut pending) = state.pending_item
        && let Some(menu) = cursor
        && main_cursor.is_none()
        && !text_contains(observation, "TYPE/")
    {
        let marked = cursor_entry(&menu.cursor_line).unwrap_or(menu.cursor_line.trim());
        // Crystal opens a `▶USE` / `CANCEL` submenu after selecting an item.
        if marked.starts_with("USE") {
            pending.selected = true;
            state.pending_item = Some(pending);
            return press(A, 4, 16);
        }
        if pack_row_matches(&menu.cursor_line, pending.name) {
            state.pending_item = Some(pending);
            return press(A, 4, 16);
        }
        if marked.contains("CANCEL") || pending.rows_seen >= MAX_PACK_ROWS {
            if pending.pocket_switches >= MAX_PACK_POCKET_SWITCHES {
                if !state.failed_items.contains(&pending.item) {
                    state.failed_items.push(pending.item);
                }
                state.pending_item = None;
                return press(B, 4, 16);
            }
            pending.pocket_switches = pending.pocket_switches.saturating_add(1);
            pending.rows_seen = 0;
            state.pending_item = Some(pending);
            return press(LEFT, 4, 12);
        }
        pending.rows_seen = pending.rows_seen.saturating_add(1);
        state.pending_item = Some(pending);
        return press(DOWN, 4, 10);
    }
    // Top-level 2x2 battle menu: choose cure/heal/switch, or navigate back to FIGHT.
    if let Some(which) = main_cursor {
        if let Some((item, name, count_before)) = choose_cure_item(observation, plan, state) {
            state.pending_item = Some(PendingItem {
                item,
                name,
                count_before,
                is_cure: true,
                pocket_switches: 0,
                rows_seen: 0,
                selected: false,
                left_main_menu: false,
            });
            return match which {
                MainMenuCursor::Pack => press(A, 4, 16),
                MainMenuCursor::Fight => press(DOWN, 4, 10),
                MainMenuCursor::Pkmn | MainMenuCursor::Run => press(LEFT, 4, 10),
            };
        }
        if let Some((item, name, count_before)) = choose_heal_item(observation, plan, state) {
            state.pending_item = Some(PendingItem {
                item,
                name,
                count_before,
                is_cure: false,
                pocket_switches: 0,
                rows_seen: 0,
                selected: false,
                left_main_menu: false,
            });
            return match which {
                MainMenuCursor::Pack => press(A, 4, 16),
                MainMenuCursor::Fight => press(DOWN, 4, 10),
                MainMenuCursor::Pkmn | MainMenuCursor::Run => press(LEFT, 4, 10),
            };
        }
        if let Some(party_slot) = choose_switch_slot(observation, plan, state) {
            state.pending_switch = Some(PendingSwitch {
                party_slot,
                attempted: false,
                left_main_menu: false,
            });
            return match which {
                MainMenuCursor::Pkmn => press(A, 4, 16),
                MainMenuCursor::Fight => press(RIGHT, 4, 10),
                MainMenuCursor::Pack | MainMenuCursor::Run => press(UP, 4, 10),
            };
        }
        return match which {
            MainMenuCursor::Fight => press(A, 4, 16),
            MainMenuCursor::Pack => press(UP, 4, 10),
            MainMenuCursor::Pkmn | MainMenuCursor::Run => press(LEFT, 4, 10),
        };
    }
    if text_contains(observation, "TYPE/")
        && let (Some(menu), Some(best)) = (cursor, choose_move(observation, plan, state))
    {
        // The move list cursor is 1-based in wCurrentMenuItem.
        let current = usize::from(menu.current_item).saturating_sub(1);
        return match current.cmp(&best) {
            std::cmp::Ordering::Less => press(DOWN, 4, 8),
            std::cmp::Ordering::Greater => press(UP, 4, 8),
            std::cmp::Ordering::Equal => {
                if let (Some(battle), Some(game)) = (observation.battle.as_ref(), game)
                    && crate::game::is_accuracy_drop_move(game, battle.player.moves.ids[best])
                {
                    state.pending_drop = true;
                }
                press(A, 4, 16)
            }
        };
    }
    press(A, 4, 12)
}

#[cfg(test)]
fn battle_input(observation: &Observation) -> Vec<Segment> {
    let mut state = BattleState::default();
    let protected =
        crate::game::Game::from_id(&observation.game_id).map_or(&[][..], default_protected_moves);
    battle_input_with_plan_and_protected(observation, &BattlePlan::DEFAULT, &mut state, protected)
}

/// Fight the current battle with the local scripted policy: FIGHT, then the
/// move chosen by `BattlePlan::DEFAULT`, declining to replace moves on
/// level-up and advancing all other text. Returns once the battle has ended
/// and the state settles.
pub fn fight(driver: &mut impl Driver, budget: u64) -> Result<(Observation, BattleOutcome)> {
    fight_with(driver, budget, Returns::NEVER)
}

/// `fight`, with the stops in `returns`. A stop presses nothing more: the
/// faint text or the move offer is left on screen for the player.
pub fn fight_with(
    driver: &mut impl Driver,
    budget: u64,
    returns: Returns,
) -> Result<(Observation, BattleOutcome)> {
    fight_with_plan(driver, budget, returns, BattlePlan::DEFAULT)
}

/// `fight_with`, using an explicit `BattlePlan`.
pub fn fight_with_plan(
    driver: &mut impl Driver,
    budget: u64,
    returns: Returns,
    plan: BattlePlan,
) -> Result<(Observation, BattleOutcome)> {
    fight_with_plan_and_protected(driver, budget, returns, plan, None)
}

/// `fight_with_plan`, optionally overriding the protected move list that
/// level-up move learning may never overwrite (defaults to HM moves in Crystal).
pub fn fight_with_plan_and_protected(
    driver: &mut impl Driver,
    budget: u64,
    returns: Returns,
    plan: BattlePlan,
    protected_override: Option<&[u8]>,
) -> Result<(Observation, BattleOutcome)> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut last = None;
    let mut left_battle = 0;
    let mut state = BattleState::default();
    loop {
        state.observe(&observation);
        if let Some(battle) = &observation.battle {
            last = Some((battle.player.hp, battle.opponent.hp));
            if returns.on_faint && observation.scene == Scene::Battle && battle.player.hp == 0 {
                return Ok((observation, BattleOutcome::LeadFainted));
            }
        }
        // "X is trying to learn Y!" comes before the question, in both games.
        if returns.on_new_move && text_contains(&observation, "trying to") {
            return Ok((observation, BattleOutcome::NewMove));
        }
        if observation.scene == Scene::Battle || observation.scene == Scene::Unknown {
            left_battle = 0;
        } else {
            left_battle += 1;
            // The battle byte clears before its closing text finishes.
            if left_battle >= 3 {
                let outcome = match last {
                    Some((_, 0)) => BattleOutcome::Won,
                    Some((0, _)) => BattleOutcome::Lost,
                    _ => BattleOutcome::Ended,
                };
                return Ok((settle(driver, budget)?, outcome));
            }
        }
        if driver.frames() >= limit {
            return Err(format!("Battle did not end within {budget} frames").into());
        }
        let input = if observation.scene == Scene::Battle {
            let protected = protected_override.unwrap_or_else(|| {
                crate::game::Game::from_id(&observation.game_id)
                    .map_or(&[][..], default_protected_moves)
            });
            battle_input_with_plan_and_protected(&observation, &plan, &mut state, protected)
        } else {
            press(A, 4, 12)
        };
        observation = driver.run(&input)?;
    }
}

/// Shortest walkable path in the observed map view from the player to the
/// step nearest `target` (view coordinates, possibly outside the view).
/// Returns the first direction to press, or None when no reachable step is
/// closer to the target than the player's own.
pub fn plan_step(view: &[String], target: (i32, i32)) -> Option<u8> {
    use std::collections::VecDeque;
    let rows: Vec<&[u8]> = view.iter().map(|row| row.as_bytes()).collect();
    let height = rows.len() as i32;
    let width = rows.first().map_or(0, |row| row.len()) as i32;
    let open = |x: i32, y: i32| {
        (0..width).contains(&x)
            && (0..height).contains(&y)
            && matches!(rows[y as usize][x as usize], b'.' | b',' | b'@')
    };
    let start = (4, 4);
    let distance = |(x, y): (i32, i32)| (x - target.0).abs() + (y - target.1).abs();
    // Breadth-first search records the first move that reaches each step.
    let mut first = vec![vec![None::<u8>; width as usize]; height as usize];
    let mut seen = vec![vec![false; width as usize]; height as usize];
    seen[4][4] = true;
    let mut queue = VecDeque::from([start]);
    let mut best = (distance(start), 0, start);
    let mut depth = vec![vec![0u32; width as usize]; height as usize];
    while let Some((x, y)) = queue.pop_front() {
        let here = (distance((x, y)), depth[y as usize][x as usize], (x, y));
        if (here.0, here.1) < (best.0, best.1) {
            best = here;
        }
        for (dx, dy, key) in [(0, -1, UP), (0, 1, DOWN), (-1, 0, LEFT), (1, 0, RIGHT)] {
            let (nx, ny) = (x + dx, y + dy);
            if open(nx, ny) && !seen[ny as usize][nx as usize] {
                seen[ny as usize][nx as usize] = true;
                depth[ny as usize][nx as usize] = depth[y as usize][x as usize] + 1;
                first[ny as usize][nx as usize] = first[y as usize][x as usize].or(Some(key));
                queue.push_back((nx, ny));
            }
        }
    }
    let (_, _, (bx, by)) = best;
    first[by as usize][bx as usize]
}

/// Walk to (x, y) on `map` using the observed map view: plan a path each
/// step (sprites move), and press toward the target directly when no
/// visible step is closer, which covers doors and map edges. Dismisses text,
/// waits out scripts, and returns on arrival, a map change, or a battle.
pub fn navigate_to(
    driver: &mut impl Driver,
    map: u8,
    x: u8,
    y: u8,
    budget: u64,
) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = settle(driver, budget)?;
    let mut stalls = 0;
    // Tiles the game refused although the view showed them walkable
    // (furniture, invisible walls): remembered for this navigation.
    let mut refused: Vec<(u8, i32, i32)> = Vec::new();
    let mut last_stall: Option<(u8, u8, u8, u8)> = None;
    loop {
        if driver.frames() >= limit {
            return Err(format!(
                "Navigation to ({x}, {y}) stalled at {:?}",
                position(&observation)
            )
            .into());
        }
        // A map change ends navigation whatever the scene: entering a building
        // can start a script at once.
        if position(&observation).is_some_and(|(current_map, _, _)| current_map != map) {
            return Ok(observation);
        }
        match observation.scene {
            Scene::Overworld => {}
            Scene::Battle => return Ok(observation),
            Scene::TextOrMenu => {
                observation = driver.run(&press(A, 4, 12))?;
                continue;
            }
            _ => {
                observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
                continue;
            }
        }
        let (Some((current_map, px, py)), Some(view)) =
            (position(&observation), observation.map_view.as_ref())
        else {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        };
        if current_map != map || (px, py) == (x, y) {
            return Ok(observation);
        }
        let target = (
            4 + i32::from(x) - i32::from(px),
            4 + i32::from(y) - i32::from(py),
        );
        let mut view = view.clone();
        for &(refused_map, rx, ry) in &refused {
            let (vx, vy) = (4 + rx - i32::from(px), 4 + ry - i32::from(py));
            if refused_map == current_map && (0..10).contains(&vx) && (0..9).contains(&vy) {
                view[vy as usize].replace_range(vx as usize..vx as usize + 1, "#");
            }
        }
        let direction = plan_step(&view, target).unwrap_or({
            // Nothing visible is closer: push toward the target (a door,
            // warp, or the edge of the view) along its longer axis.
            let (dx, dy) = (target.0 - 4, target.1 - 4);
            if dx.abs() >= dy.abs() {
                if dx > 0 { RIGHT } else { LEFT }
            } else if dy > 0 {
                DOWN
            } else {
                UP
            }
        });
        let next = driver.run(&press(direction, 16, 2))?;
        if position(&next) == Some((current_map, px, py)) && next.scene == Scene::Overworld {
            stalls += 1;
            let (dx, dy) = match direction {
                UP => (0, -1),
                DOWN => (0, 1),
                LEFT => (-1, 0),
                _ => (1, 0),
            };
            let tile = (current_map, i32::from(px) + dx, i32::from(py) + dy);
            // The first press in a new direction can only turn the player
            // (Crystal); refuse the tile only after a repeated attempt fails.
            let attempt = (current_map, px, py, direction);
            if last_stall == Some(attempt) && !refused.contains(&tile) {
                refused.push(tile);
            }
            last_stall = Some(attempt);
            if stalls > 8 {
                return Err(format!(
                    "Navigation to ({x}, {y}) on map {map} is blocked at ({px}, {py}) on map {current_map}"
                )
                .into());
            }
        } else {
            stalls = 0;
        }
        observation = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|row| (*row).to_owned()).collect()
    }

    #[test]
    fn plans_around_walls_and_toward_off_view_targets() {
        let grid = view(&[
            "##########",
            "#........#",
            "#.######.#",
            "#.#....#.#",
            "#.#.@#.#.#",
            "#.#..#.#.#",
            "#.####.#.#",
            "#........#",
            "##########",
        ]);
        // The target right of the wall is reached around it, through row 3.
        assert_eq!(plan_step(&grid, (6, 4)), Some(UP));
        // A step directly beside the player is taken directly.
        assert_eq!(plan_step(&grid, (3, 4)), Some(LEFT));
        // Nothing reachable is closer to a target beyond a solid wall.
        let boxed = view(&[
            "##########",
            "##########",
            "##########",
            "###...####",
            "###.@.####",
            "###...####",
            "##########",
            "##########",
            "##########",
        ]);
        assert_eq!(plan_step(&boxed, (4, 20)), Some(DOWN));
        assert_eq!(plan_step(&boxed, (4, 5)), Some(DOWN));
        let stuck = view(&[
            "##########",
            "##########",
            "##########",
            "##########",
            "####@#####",
            "##########",
            "##########",
            "##########",
            "##########",
        ]);
        assert_eq!(plan_step(&stuck, (4, 20)), None);
    }

    #[test]
    fn the_lead_stays_in_when_a_trainer_battle_offers_a_switch() {
        use crate::testkit::{battle, mon, overworld};

        let base = overworld(vec![mon(25, [0x12, 0x34], 20)], 0);
        let asked = battle(
            &base,
            mon(16, [0x12, 0x34], 10),
            &["▶YES", "NO", "Will A", "change POKéMON?"],
        );
        assert_eq!(battle_input(&asked)[0].keys, u16::from(B));
        // After a faint the list is read: a fainted row and an Egg row are
        // passed over, and a row with HP left is sent out.
        assert_eq!(row_hp("▶  QUILAVA     0/ 45"), Some(0));
        assert_eq!(row_hp("▶  PIDGEY     15/ 15"), Some(15));
        assert_eq!(row_hp("▶  QUILAVA    10/ 45"), Some(10));
        assert_eq!(row_hp("▶  EGG"), None);
        assert_eq!(row_hp("▶  A/7        0/ 45"), Some(0));
        let list = |row: &str| {
            let shown = battle(
                &base,
                mon(16, [0x12, 0x34], 10),
                &[row, "CANCEL", "Which PKMN?"],
            );
            battle_input(&shown)[0].keys
        };
        assert_eq!(list("▶  QUILAVA     0/ 45"), u16::from(DOWN));
        assert_eq!(list("▶  EGG"), u16::from(DOWN));
        assert_eq!(list("▶  PIDGEY     15/ 15"), u16::from(A));
        // The same cursor under any other text is not that question.
        let other = battle(
            &base,
            mon(16, [0x12, 0x34], 10),
            &["▶YES", "NO", "Give up?"],
        );
        assert_eq!(battle_input(&other)[0].keys, u16::from(A));
    }

    #[test]
    fn move_choice_uses_stats_ko_accuracy_pp_and_bounded_smokescreen() {
        use crate::game::{Dvs, Game};
        use crate::observation::{Battle, BattleKind, Menu, Moves, Pokemon, Stats};
        use crate::testkit::{Script, overworld};

        const TACKLE: u8 = 33;
        const EMBER: u8 = 52;
        const FLAMETHROWER: u8 = 53;
        const FIRE_BLAST: u8 = 126;
        const SMOKESCREEN: u8 = 108;

        let crystal_mon =
            |species_index, level, hp, max_hp, ids: [u8; 4], pp: [u8; 4], stats| Pokemon {
                species_index,
                species: None,
                nickname: None,
                level,
                hp,
                max_hp,
                status: 0,
                dvs: Dvs::from_packed([0x88, 0x88]),
                moves: Moves { ids, pp },
                stats,
                experience: None,
                shiny: None,
                held_item: None,
                egg: false,
            };
        let make_obs = |kind, player: Pokemon, opponent: Pokemon, current_item: u8| {
            let mut obs = overworld(vec![player.clone()], 0);
            obs.game_id = Game::Crystal.id().into();
            obs.scene = Scene::Battle;
            obs.battle = Some(Battle {
                kind,
                player,
                opponent,
            });
            obs.screen_text = Some(vec!["TYPE/".into()]);
            obs.menu = Some(Menu {
                cursor_line: "▶MOVE".into(),
                current_item,
                max_item: 4,
            });
            obs
        };
        let quilava_stats = Stats {
            attack: 36,
            defense: 34,
            speed: 44,
            special: 43,
            special_defense: Some(36),
        };
        let croconaw_stats = Stats {
            attack: 40,
            defense: 40,
            speed: 31,
            special: 32,
            special_defense: Some(33),
        };

        // Exact Quilava vs Croconaw case: legacy chooses Tackle (slot 0),
        // expected damage chooses Ember (slot 1), and Smokescreen plan
        // chooses Smokescreen (slot 2) on turns 1 and 2, then Ember.
        let quilava = crystal_mon(
            156,
            22,
            56,
            56,
            [TACKLE, EMBER, SMOKESCREEN, 0],
            [35, 25, 20, 0],
            quilava_stats,
        );
        let croconaw = crystal_mon(
            159,
            20,
            54,
            54,
            [TACKLE, 0, 0, 0],
            [35, 0, 0, 0],
            croconaw_stats,
        );
        let obs = make_obs(BattleKind::Trainer, quilava.clone(), croconaw.clone(), 1);
        assert_eq!(
            choose_move(&obs, &BattlePlan::LEGACY, &BattleState::default()),
            Some(0)
        );
        assert_eq!(
            choose_move(&obs, &BattlePlan::DAMAGE_ONLY, &BattleState::default()),
            Some(1)
        );
        assert_eq!(best_move(&obs), Some(1));
        assert_eq!(
            choose_move(&obs, &BattlePlan::SMOKESCREEN, &BattleState::default()),
            Some(2)
        );

        // Wild battles never use Smokescreen.
        let wild = make_obs(BattleKind::Wild, quilava.clone(), croconaw.clone(), 1);
        assert_eq!(
            choose_move(&wild, &BattlePlan::SMOKESCREEN, &BattleState::default()),
            Some(1)
        );

        // Low player HP or weakened opponent skips Smokescreen.
        let hurt_player = crystal_mon(
            156,
            22,
            28,
            56,
            [TACKLE, EMBER, SMOKESCREEN, 0],
            [35, 25, 20, 0],
            quilava_stats,
        );
        let hurt_obs = make_obs(BattleKind::Trainer, hurt_player, croconaw.clone(), 1);
        assert_eq!(
            choose_move(&hurt_obs, &BattlePlan::SMOKESCREEN, &BattleState::default()),
            Some(1)
        );
        let low_enemy = crystal_mon(
            159,
            20,
            26,
            54,
            [TACKLE, 0, 0, 0],
            [35, 0, 0, 0],
            croconaw_stats,
        );
        let low_enemy_obs = make_obs(BattleKind::Trainer, quilava.clone(), low_enemy, 1);
        assert_eq!(
            choose_move(
                &low_enemy_obs,
                &BattlePlan::SMOKESCREEN,
                &BattleState::default()
            ),
            Some(1)
        );

        // KO preference: guaranteed KO (Ember, 100% acc, 25 max PP) beats
        // stronger low-PP moves (Flamethrower 15 PP, Fire Blast 5 PP) and
        // lower-accuracy Tackle (95% acc), even when Ember has fewer PP left.
        let strong = crystal_mon(
            156,
            30,
            80,
            80,
            [FIRE_BLAST, FLAMETHROWER, EMBER, TACKLE],
            [5, 15, 10, 35],
            Stats {
                attack: 50,
                defense: 48,
                speed: 60,
                special: 65,
                special_defense: Some(50),
            },
        );
        let weak_foe = crystal_mon(
            19,
            5,
            10,
            10,
            [TACKLE, 0, 0, 0],
            [35, 0, 0, 0],
            Stats {
                attack: 12,
                defense: 10,
                speed: 12,
                special: 9,
                special_defense: Some(10),
            },
        );
        let ko_obs = make_obs(BattleKind::Trainer, strong, weak_foe, 1);
        assert_eq!(best_move(&ko_obs), Some(2));

        // When max PP ties, higher remaining PP wins.
        let tied = crystal_mon(
            156,
            30,
            80,
            80,
            [1, 10, 0, 0], // Pound and Scratch (both Normal, 40 power, 100 acc, 35 PP)
            [5, 30, 0, 0],
            Stats {
                attack: 50,
                defense: 48,
                speed: 60,
                special: 65,
                special_defense: Some(50),
            },
        );
        let tied_foe = crystal_mon(
            19,
            5,
            10,
            10,
            [TACKLE, 0, 0, 0],
            [35, 0, 0, 0],
            Stats {
                attack: 12,
                defense: 10,
                speed: 12,
                special: 9,
                special_defense: Some(10),
            },
        );
        assert_eq!(
            best_move(&make_obs(BattleKind::Wild, tied, tied_foe, 1)),
            Some(1)
        );

        // Full state transition test: exactly 2 Smokescreens against Croconaw,
        // then Ember; resets to 0 on a new tough opponent.
        let mut state = BattleState::default();
        let menu = make_obs(BattleKind::Trainer, quilava.clone(), croconaw.clone(), 3);
        let mut text = menu.clone();
        text.screen_text = Some(vec!["QUILAVA used SMOKESCREEN!".into()]);
        text.menu = None;
        for expected in [1u8, 2] {
            state.observe(&menu);
            assert_eq!(
                choose_move(&menu, &BattlePlan::SMOKESCREEN, &state),
                Some(2)
            );
            assert_eq!(
                battle_input_with_plan_and_protected(
                    &menu,
                    &BattlePlan::SMOKESCREEN,
                    &mut state,
                    &[]
                )[0]
                .keys,
                u16::from(A)
            );
            state.observe(&text);
            assert_eq!(state.drops_used(), expected);
        }
        state.observe(&menu);
        assert_eq!(
            choose_move(&menu, &BattlePlan::SMOKESCREEN, &state),
            Some(1)
        );
        // Switching to a different tough opponent (different DVs) resets the counter.
        let mut other_foe = croconaw.clone();
        other_foe.dvs = Dvs::from_packed([0x99, 0x99]);
        let next_menu = make_obs(BattleKind::Trainer, quilava, other_foe, 3);
        state.observe(&next_menu);
        assert_eq!(state.drops_used(), 0);
        assert_eq!(
            choose_move(&next_menu, &BattlePlan::SMOKESCREEN, &state),
            Some(2)
        );

        // `BattlePlan` round-trips through JSON and rejects unknown fields.
        let json = serde_json::to_string(&BattlePlan::SMOKESCREEN).unwrap();
        let parsed: BattlePlan = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, BattlePlan::SMOKESCREEN);
        assert!(
            serde_json::from_str::<BattlePlan>(
                r#"{"move_policy":"expected_damage","max_accuracy_drops":2,"setup_min_turns":4,"bogus":1}"#
            )
            .is_err()
        );

        // `fight_with_plan` runs end-to-end and never loops on Smokescreen.
        let mut ended = overworld(vec![], 0);
        ended.game_id = Game::Crystal.id().into();
        let mut script = Script::new(
            vec![
                menu.clone(),
                text.clone(),
                menu.clone(),
                text.clone(),
                menu.clone(),
            ],
            ended,
        );
        let (_, outcome) =
            fight_with_plan(&mut script, 5000, Returns::NEVER, BattlePlan::SMOKESCREEN).unwrap();
        assert_eq!(outcome, BattleOutcome::Ended);
        // Third menu frame chooses Ember (slot 1), so cursor moves UP from slot 3 (index 2).
        assert_eq!(script.presses[4], UP);
    }

    #[test]
    fn tactical_cures_heals_switches_and_move_learning_behave_safely() {
        use crate::game::{
            Dvs, Game,
            crystal_care::{
                ITEM_ANTIDOTE, ITEM_AWAKENING, ITEM_FULL_HEAL, ITEM_FULL_RESTORE, ITEM_POTION,
                ITEM_SUPER_POTION, MOVE_CUT, MOVE_HEADBUTT, PROTECTED_HM_MOVES,
            },
        };
        use crate::observation::{Battle, BattleKind, ItemCount, Menu, Moves, Pokemon, Stats};
        use crate::story::Pockets;
        use crate::testkit::overworld;

        const TACKLE: u8 = 33;
        const LEER: u8 = 43;
        const EMBER: u8 = 52;
        const SMOKESCREEN: u8 = 108;
        const FLAME_WHEEL: u8 = 172;
        const BITE: u8 = 44;

        let crystal_mon = |species_index, level, hp, max_hp, status, ids, pp, stats| Pokemon {
            species_index,
            species: None,
            nickname: None,
            level,
            hp,
            max_hp,
            status,
            dvs: Dvs::from_packed([0x88, 0x88]),
            moves: Moves { ids, pp },
            stats,
            experience: None,
            shiny: None,
            held_item: None,
            egg: false,
        };
        let base_stats = Stats {
            attack: 36,
            defense: 36,
            speed: 40,
            special: 42,
            special_defense: Some(36),
        };
        let make_battle =
            |kind, player: Pokemon, opponent: Pokemon, items: Option<Vec<ItemCount>>| {
                let mut obs = overworld(vec![player.clone()], 0);
                obs.game_id = Game::Crystal.id().into();
                obs.scene = Scene::Battle;
                obs.pockets = Some(Pockets {
                    items,
                    key_items: Some(vec![]),
                    balls: Some(vec![]),
                    tm_hms: Some(vec![]),
                });
                obs.battle = Some(Battle {
                    kind,
                    player,
                    opponent,
                });
                obs.menu = Some(Menu {
                    cursor_line: "▶FIGHT  PKMN".into(),
                    current_item: 1,
                    max_item: 4,
                });
                obs
            };

        // Rule 1: Cure picks most specific item (Awakening over Full Heal / Full Restore),
        // skips wild battles and unread pockets, cures sleep even with a KO move, and caps at 3.
        let asleep_lead = crystal_mon(
            156,
            28,
            60,
            70,
            0x02,
            [EMBER, TACKLE, 0, 0],
            [25, 35, 0, 0],
            base_stats,
        );
        let weak_foe = crystal_mon(
            93,
            20,
            5,
            50,
            0,
            [TACKLE, 0, 0, 0],
            [35, 0, 0, 0],
            Stats {
                attack: 20,
                defense: 20,
                speed: 35,
                special: 30,
                special_defense: Some(20),
            },
        );
        let bag = Some(vec![
            ItemCount {
                item: ITEM_FULL_RESTORE,
                count: 1,
            },
            ItemCount {
                item: ITEM_FULL_HEAL,
                count: 2,
            },
            ItemCount {
                item: ITEM_AWAKENING,
                count: 1,
            },
            ItemCount {
                item: ITEM_ANTIDOTE,
                count: 1,
            },
        ]);
        let obs = make_battle(
            BattleKind::Trainer,
            asleep_lead.clone(),
            weak_foe.clone(),
            bag.clone(),
        );
        assert_eq!(
            choose_battle_action(&obs, &BattlePlan::WITH_CURES, &BattleState::default()),
            Some(BattleAction::UseItem {
                item: ITEM_AWAKENING,
                name: "AWAKENING",
            })
        );
        assert_eq!(
            choose_battle_action(&obs, &BattlePlan::DEFAULT, &BattleState::default()),
            Some(BattleAction::UseMove(0))
        );
        let wild = make_battle(
            BattleKind::Wild,
            asleep_lead.clone(),
            weak_foe.clone(),
            bag.clone(),
        );
        assert_eq!(
            choose_battle_action(&wild, &BattlePlan::WITH_CURES, &BattleState::default()),
            Some(BattleAction::UseMove(0))
        );
        let unread = make_battle(
            BattleKind::Trainer,
            asleep_lead.clone(),
            weak_foe.clone(),
            None,
        );
        assert_eq!(
            choose_battle_action(&unread, &BattlePlan::WITH_CURES, &BattleState::default()),
            Some(BattleAction::UseMove(0))
        );
        let poisoned = crystal_mon(
            156,
            28,
            60,
            70,
            0x08,
            [EMBER, TACKLE, 0, 0],
            [25, 35, 0, 0],
            base_stats,
        );
        // Poisoned with a guaranteed 1-turn KO: attack instead of wasting Antidote.
        let poison_ko = make_battle(
            BattleKind::Trainer,
            poisoned.clone(),
            weak_foe.clone(),
            bag.clone(),
        );
        assert_eq!(
            choose_battle_action(&poison_ko, &BattlePlan::WITH_CURES, &BattleState::default()),
            Some(BattleAction::UseMove(0))
        );
        let mut sturdy_foe = weak_foe.clone();
        sturdy_foe.hp = 60;
        let poison_long = make_battle(BattleKind::Trainer, poisoned, sturdy_foe.clone(), bag);
        assert_eq!(
            choose_battle_action(
                &poison_long,
                &BattlePlan::WITH_CURES,
                &BattleState::default()
            ),
            Some(BattleAction::UseItem {
                item: ITEM_ANTIDOTE,
                name: "ANTIDOTE",
            })
        );
        let capped = BattleState {
            cures_used: MAX_CURES_PER_OPPONENT,
            ..BattleState::default()
        };
        assert_eq!(
            choose_battle_action(&poison_long, &BattlePlan::WITH_CURES, &capped),
            Some(BattleAction::UseMove(0))
        );

        // Rule 2: Net-turn heal check (slower at 20 HP vs 22 hit skips Potion 40 <= 44,
        // picks Super Potion 70 > 44; faster accepts Potion 40 > 22).
        let slower_hurt = crystal_mon(
            156,
            28,
            20,
            70,
            0,
            [EMBER, 0, 0, 0],
            [25, 0, 0, 0],
            Stats {
                speed: 30,
                ..base_stats
            },
        );
        let fast_foe = crystal_mon(
            93,
            28,
            60,
            60,
            0,
            [TACKLE, 0, 0, 0],
            [35, 0, 0, 0],
            Stats {
                attack: 25,
                defense: 35,
                speed: 55,
                special: 40,
                special_defense: Some(35),
            },
        );
        let potions = Some(vec![
            ItemCount {
                item: ITEM_POTION,
                count: 2,
            },
            ItemCount {
                item: ITEM_SUPER_POTION,
                count: 2,
            },
        ]);
        let heal_obs = make_battle(
            BattleKind::Trainer,
            slower_hurt,
            fast_foe.clone(),
            potions.clone(),
        );
        let mut hit_state = BattleState {
            max_observed_hit_on_us: 22,
            ..BattleState::default()
        };
        assert_eq!(
            choose_battle_action(&heal_obs, &BattlePlan::WITH_HEALS, &hit_state),
            Some(BattleAction::UseItem {
                item: ITEM_SUPER_POTION,
                name: "SUPER POTION",
            })
        );
        let faster_hurt = crystal_mon(
            156,
            28,
            20,
            70,
            0,
            [EMBER, 0, 0, 0],
            [25, 0, 0, 0],
            Stats {
                speed: 65,
                ..base_stats
            },
        );
        let fast_obs = make_battle(BattleKind::Trainer, faster_hurt, fast_foe.clone(), potions);
        assert_eq!(
            choose_battle_action(&fast_obs, &BattlePlan::WITH_HEALS, &hit_state),
            Some(BattleAction::UseItem {
                item: ITEM_POTION,
                name: "POTION",
            })
        );
        // Item failure blacklist prevents looping on the same item.
        hit_state.failed_items.push(ITEM_SUPER_POTION);
        assert_eq!(
            choose_battle_action(&heal_obs, &BattlePlan::WITH_HEALS, &hit_state),
            Some(BattleAction::UseMove(0))
        );

        // Rule 3: Switch when lead cannot hurt Ghost opponent (Normal-only moves),
        // skipping Eggs, fainted allies, and allies that also cannot hurt Ghost.
        let normal_only = crystal_mon(
            19,
            25,
            50,
            50,
            0,
            [TACKLE, 0, 0, 0],
            [35, 0, 0, 0],
            base_stats,
        );
        let mut egg = normal_only.clone();
        egg.egg = true;
        let fainted_dark = crystal_mon(
            197,
            25,
            0,
            60,
            0,
            [BITE, 0, 0, 0],
            [25, 0, 0, 0],
            base_stats,
        );
        let mut healthy_dark = fainted_dark.clone();
        healthy_dark.hp = 60;
        let mut switch_obs = make_battle(BattleKind::Trainer, normal_only.clone(), fast_foe, None);
        switch_obs.party = Some(vec![normal_only, egg, fainted_dark, healthy_dark]);
        assert_eq!(
            choose_battle_action(
                &switch_obs,
                &BattlePlan::WITH_SWITCH,
                &BattleState::default()
            ),
            Some(BattleAction::SwitchTo(3))
        );
        let blocked = BattleState {
            switch_blocked: true,
            ..BattleState::default()
        };
        assert_eq!(
            choose_switch_slot(&switch_obs, &BattlePlan::WITH_SWITCH, &blocked),
            None
        );
        assert_eq!(
            choose_battle_action(&switch_obs, &BattlePlan::WITH_SWITCH, &blocked),
            Some(BattleAction::UseMove(0))
        );

        // Rule 4: Move learning parses offered move, protects HM/field moves,
        // picks Leer (0) before Smokescreen (500) before Tackle, and fails closed
        // on unknown or weaker moves.
        assert_eq!(
            parse_offered_move(
                Game::Crystal,
                &[
                    "QUILAVA is".into(),
                    "trying to learn".into(),
                    "FLAME WHEEL!".into(),
                ]
            ),
            Some(FLAME_WHEEL)
        );
        assert_eq!(
            parse_offered_move(Game::Crystal, &["make room for ???".into()]),
            None
        );
        let learner = crystal_mon(
            156,
            31,
            70,
            70,
            0,
            [MOVE_CUT, SMOKESCREEN, LEER, TACKLE],
            [30, 20, 30, 35],
            base_stats,
        );
        assert_eq!(
            choose_forgotten_slot(Game::Crystal, &learner, FLAME_WHEEL, PROTECTED_HM_MOVES),
            Some(2)
        );
        let hm_learner = crystal_mon(
            156,
            31,
            70,
            70,
            0,
            [MOVE_CUT, MOVE_HEADBUTT, EMBER, TACKLE],
            [30, 15, 25, 35],
            base_stats,
        );
        assert_eq!(
            choose_forgotten_slot(
                Game::Crystal,
                &hm_learner,
                FLAME_WHEEL,
                &[MOVE_CUT, MOVE_HEADBUTT]
            ),
            Some(3)
        );
        // Offering a weaker move (Leer) returns None so the prompt is declined.
        assert_eq!(
            choose_forgotten_slot(Game::Crystal, &hm_learner, LEER, PROTECTED_HM_MOVES),
            None
        );

        // Backward-compatible BattlePlan JSON without #163 fields defaults all 4 to false.
        let legacy_json =
            r#"{"move_policy":"expected_damage","max_accuracy_drops":2,"setup_min_turns":4}"#;
        let parsed: BattlePlan = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed, BattlePlan::SMOKESCREEN);
        assert!(
            !parsed.use_cures
                && !parsed.use_heals
                && !parsed.switch_on_wall
                && !parsed.learn_better_moves
        );

        // Pack row matching avoids prefix traps (POTION vs SUPER POTION).
        assert!(pack_row_matches("▶POTION × 3", "POTION"));
        assert!(!pack_row_matches("▶SUPER POTION × 2", "POTION"));
        assert!(pack_row_matches("▶AWAKENING", "AWAKENING"));

        // Pack exhaustion after MAX_PACK_POCKET_SWITCHES blacklists item instead of looping.
        let mut pack_state = BattleState {
            pending_item: Some(PendingItem {
                item: ITEM_AWAKENING,
                name: "AWAKENING",
                count_before: 1,
                is_cure: true,
                pocket_switches: MAX_PACK_POCKET_SWITCHES,
                rows_seen: 0,
                selected: false,
                left_main_menu: true,
            }),
            ..BattleState::default()
        };
        let mut cancel_obs = obs.clone();
        cancel_obs.menu = Some(Menu {
            cursor_line: "▶CANCEL".into(),
            current_item: 1,
            max_item: 1,
        });
        assert_eq!(
            battle_input_with_plan_and_protected(
                &cancel_obs,
                &BattlePlan::WITH_CURES,
                &mut pack_state,
                PROTECTED_HM_MOVES,
            )[0]
            .keys,
            u16::from(B)
        );
        assert!(pack_state.pending_item.is_none());
        assert!(pack_state.failed_items.contains(&ITEM_AWAKENING));

        // Crystal battle Pack `▶USE` submenu and `"Use on which PKMN?"` (lowercase w),
        // followed by returning to `▶PACK` which reconciles `pending_item` and increments
        // `cures_used`.
        let mut use_state = BattleState {
            pending_item: Some(PendingItem {
                item: ITEM_AWAKENING,
                name: "AWAKENING",
                count_before: 1,
                is_cure: true,
                pocket_switches: 0,
                rows_seen: 0,
                selected: false,
                left_main_menu: true,
            }),
            active_party_slot: 0,
            ..BattleState::default()
        };
        let mut use_submenu = obs.clone();
        use_submenu.screen_text = Some(vec!["USE".into(), "CANCEL".into()]);
        use_submenu.menu = Some(Menu {
            cursor_line: "▶USE".into(),
            current_item: 1,
            max_item: 2,
        });
        assert_eq!(
            battle_input_with_plan_and_protected(
                &use_submenu,
                &BattlePlan::WITH_CURES,
                &mut use_state,
                PROTECTED_HM_MOVES,
            )[0]
            .keys,
            u16::from(A)
        );
        let mut target_prompt = obs.clone();
        target_prompt.screen_text = Some(vec!["Use on which PKMN?".into()]);
        target_prompt.menu = Some(Menu {
            cursor_line: "▶QUILAVA 60/ 70".into(),
            current_item: 1,
            max_item: 1,
        });
        assert_eq!(
            battle_input_with_plan_and_protected(
                &target_prompt,
                &BattlePlan::WITH_CURES,
                &mut use_state,
                PROTECTED_HM_MOVES,
            )[0]
            .keys,
            u16::from(A)
        );
        assert!(use_state.pending_item.unwrap().selected);
        let mut back_on_pack = obs.clone();
        back_on_pack.pockets = Some(Pockets {
            items: Some(vec![]),
            key_items: Some(vec![]),
            balls: Some(vec![]),
            tm_hms: Some(vec![]),
        });
        back_on_pack.menu = Some(Menu {
            cursor_line: "▶PACK   RUN".into(),
            current_item: 1,
            max_item: 2,
        });
        use_state.observe(&back_on_pack);
        assert!(use_state.pending_item.is_none());
        assert_eq!(use_state.cures_used(), 1);

        // Mean Look / unchanged active mon returning to `FIGHT  ▶PKMN` latches
        // `switch_blocked` and navigates LEFT back to `▶FIGHT`.
        let mut blocked_state = BattleState {
            pending_switch: Some(PendingSwitch {
                party_slot: 3,
                attempted: true,
                left_main_menu: true,
            }),
            active_party_slot: 0,
            last_player: Some(PlayerKey {
                species_index: switch_obs.battle.as_ref().unwrap().player.species_index,
                level: switch_obs.battle.as_ref().unwrap().player.level,
                dvs: switch_obs.battle.as_ref().unwrap().player.dvs,
            }),
            ..BattleState::default()
        };
        let mut pkmn_cursor = switch_obs.clone();
        pkmn_cursor.menu = Some(Menu {
            cursor_line: "FIGHT  ▶PKMN".into(),
            current_item: 2,
            max_item: 2,
        });
        blocked_state.observe(&pkmn_cursor);
        assert!(blocked_state.switch_blocked());
        assert!(blocked_state.pending_switch.is_none());
        assert_eq!(
            battle_input_with_plan_and_protected(
                &pkmn_cursor,
                &BattlePlan::WITH_SWITCH,
                &mut blocked_state,
                PROTECTED_HM_MOVES,
            )[0]
            .keys,
            u16::from(LEFT)
        );

        // When no item/switch applies, `▶PACK` moves UP and `PACK   ▶RUN` moves LEFT to `▶FIGHT`.
        let mut plain_state = BattleState::default();
        let mut on_pack = obs.clone();
        on_pack.menu = Some(Menu {
            cursor_line: "▶PACK   RUN".into(),
            current_item: 1,
            max_item: 2,
        });
        assert_eq!(
            battle_input_with_plan_and_protected(
                &on_pack,
                &BattlePlan::DEFAULT,
                &mut plain_state,
                PROTECTED_HM_MOVES,
            )[0]
            .keys,
            u16::from(UP)
        );
        let mut on_run = obs.clone();
        on_run.menu = Some(Menu {
            cursor_line: "PACK   ▶RUN".into(),
            current_item: 2,
            max_item: 2,
        });
        assert_eq!(
            battle_input_with_plan_and_protected(
                &on_run,
                &BattlePlan::DEFAULT,
                &mut plain_state,
                PROTECTED_HM_MOVES,
            )[0]
            .keys,
            u16::from(LEFT)
        );
    }
}

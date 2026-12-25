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
        Segment { keys, frames: hold },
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

/// The best-scoring usable move slot for the active battler, if any has PP.
pub fn best_move(observation: &Observation) -> Option<usize> {
    let battle = observation.battle.as_ref()?;
    let game = crate::game::Game::from_id(&observation.game_id)?;
    let attacker = crate::game::species_types(game, battle.player.species_index)?;
    let defender = crate::game::species_types(game, battle.opponent.species_index)?;
    let moves = &battle.player.moves;
    let usable = (0..4).filter(|&slot| moves.ids[slot] != 0 && moves.pp[slot] > 0);
    usable.max_by_key(|&slot| {
        (
            crate::game::move_score(game, moves.ids[slot], attacker, defender),
            std::cmp::Reverse(slot),
        )
    })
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

/// Input for one battle decision under the local scripted policy.
fn battle_input(observation: &Observation) -> Vec<Segment> {
    let cursor = observation.menu.as_ref();
    // Keep the current moves when a new one cannot fit.
    if text_contains(observation, "make room") && cursor.is_some() {
        return press(B, 4, 16);
    }
    // "Will PLAYER change POKeMON?" after a trainer's Pokemon faints, when
    // the party has another that can battle. The lead stays in.
    if text_contains(observation, "change")
        && text_contains(observation, "Will")
        && cursor.is_some_and(|menu| menu.cursor_line.contains("▶YES"))
    {
        return press(B, 4, 16);
    }
    // Crystal's party list after the lead faints: "Which PKMN?". Send out
    // the first row that shows HP left. An Egg row shows no HP.
    if text_contains(observation, "Which PKMN?")
        && let Some(menu) = cursor
    {
        return if row_hp(&menu.cursor_line).is_some_and(|hp| hp > 0) {
            press(A, 4, 16)
        } else {
            press(DOWN, 4, 12)
        };
    }
    if cursor.is_some_and(|menu| menu.cursor_line.starts_with("▶FIGHT")) {
        return press(A, 4, 16);
    }
    if text_contains(observation, "TYPE/")
        && let (Some(menu), Some(best)) = (cursor, best_move(observation))
    {
        // The move list cursor is 1-based in wCurrentMenuItem.
        let current = usize::from(menu.current_item).saturating_sub(1);
        return match current.cmp(&best) {
            std::cmp::Ordering::Less => press(DOWN, 4, 8),
            std::cmp::Ordering::Greater => press(UP, 4, 8),
            std::cmp::Ordering::Equal => press(A, 4, 16),
        };
    }
    press(A, 4, 12)
}

/// Fight the current battle with the local scripted policy: FIGHT, then the
/// usable move with the best expected damage against the opponent's types,
/// declining to replace moves on level-up and advancing all other text.
/// Returns once the battle has ended and the state settles.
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
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut last = None;
    let mut left_battle = 0;
    loop {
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
            battle_input(&observation)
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
        assert_eq!(battle_input(&asked)[0].keys, B);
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
        assert_eq!(list("▶  QUILAVA     0/ 45"), DOWN);
        assert_eq!(list("▶  EGG"), DOWN);
        assert_eq!(list("▶  PIDGEY     15/ 15"), A);
        // The same cursor under any other text is not that question.
        let other = battle(
            &base,
            mon(16, [0x12, 0x34], 10),
            &["▶YES", "NO", "Give up?"],
        );
        assert_eq!(battle_input(&other)[0].keys, A);
    }
}

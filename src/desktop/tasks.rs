//! Co-player tasks that run on the supervisor thread while the window shows
//! them: grinding and the starter search. Each task holds the agent's
//! controller epoch; any user input revokes it and the task stops.

use super::{
    Activity, Choice, HuntRequest, HuntView, State, audio, gamepad::GamepadBackend, notify,
    thousands,
};
use pokebrute::{
    Result,
    client::Client,
    control::Owner,
    game::{Dvs, Game},
    observation::Observation,
    protocol::{Command, MAX_RUN_FRAMES, Reply, Segment},
    search,
    session::starter_result,
};
use std::{
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

/// The open session's files, which the starter search branches from.
pub struct SessionFiles<'a> {
    pub session: &'a Path,
    pub backend: &'a Path,
    /// The verified session ROM, for decoders such as the Crystal map view.
    pub rom: Option<&'a [u8]>,
    /// The program background workers run: this one, outside tests.
    pub program: &'a Path,
}

/// Error text marking a user takeover, which ends a task without failure.
pub const TAKEN_OVER: &str = "You took the controller";

/// Drives the worker for a routine while rendering each step in the window.
/// Schedules are split into chunks of `speed` frames and paced to real time
/// (times the chosen speed). Before every chunk it checks whether the user
/// paused or took the controller, and stops the routine if so.
pub struct UiDriver<'a> {
    pub client: Option<&'a mut Client>,
    pub state: &'a Arc<Mutex<State>>,
    pub pads: Option<&'a mut dyn GamepadBackend>,
    pub held_pad_mask: u8,
    pub audio: Option<&'a (u32, audio::Sink)>,
    pub audio_rate: u32,
    pub epoch: u64,
    pub worker_owner: Owner,
    pub frames: u64,
    pub game: Game,
    /// The session ROM, for decoders such as the Crystal map view.
    pub rom: Option<&'a [u8]>,
    /// The sentence shown while the routine runs; the lead's summary follows.
    pub activity: &'static str,
    /// Play as fast as the worker allows instead of at the chosen speed.
    pub rush: bool,
}

impl UiDriver<'_> {
    fn poll_takeover(&mut self) {
        if let Some(pads) = self.pads.as_mut() {
            let (pad_keys, connected) = pads.poll();
            self.held_pad_mask &= pad_keys;
            let fresh = pad_keys & !self.held_pad_mask;
            if fresh != 0 {
                let mut state = self.state.lock().unwrap();
                if state.choosing {
                    // Held now, so it is not a new press after the answer.
                    self.held_pad_mask |= fresh;
                    return;
                }
                state.input_seen = true;
                state.owner = Owner::Manual;
                state.keys = pad_keys;
                state.gamepads = connected;
            }
        }
    }

    fn still_agent(&mut self) -> Result<()> {
        self.poll_takeover();
        let state = self.state.lock().unwrap();
        if state.owner != Owner::Agent || state.closed {
            return Err(TAKEN_OVER.into());
        }
        Ok(())
    }

    /// Send a state-changing request as the agent. Refuses once the user has
    /// the controller, and reports a rejected epoch as a takeover.
    fn agent_request(&mut self, command: Command) -> Result<Reply> {
        self.still_agent()?;
        let client = self
            .client
            .as_mut()
            .expect("Client required for agent request");
        let reply = client.request(command)?;
        if let Some(error) = reply.header.error.clone() {
            self.still_agent()?;
            return Err(error.into());
        }
        if let Some(error) = reply.header.save_error.clone() {
            self.epoch = reply.header.epoch;
            self.worker_owner = Owner::Paused;
            self.state.lock().unwrap().owner = Owner::Paused;
            return Err(format!("Save preservation failed: {error}").into());
        }
        self.epoch = reply.header.epoch;
        self.state
            .lock()
            .unwrap()
            .note_revision(reply.header.revision);
        Ok(reply)
    }
}

impl pokebrute::routine::Driver for UiDriver<'_> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let mut keys: Vec<u8> = Vec::new();
        for segment in segments {
            keys.extend(std::iter::repeat_n(
                segment.keys,
                usize::from(segment.frames),
            ));
        }
        let speed = if self.rush {
            // Still short enough that a key press stops it at once.
            120
        } else {
            self.state.lock().unwrap().speed.max(1) as usize
        };
        let mut chunks: Vec<&[u8]> = keys.chunks(speed).collect();
        // The observed final request needs at least two frames.
        if chunks.len() >= 2 && chunks[chunks.len() - 1].len() < 2 {
            let last = chunks.len() - 2;
            chunks[last] = &keys[last * speed..];
            chunks.pop();
        }
        let mut observation = None;
        for (index, chunk) in chunks.iter().enumerate() {
            let started = Instant::now();
            let last = index + 1 == chunks.len();
            let mut schedule: Vec<Segment> = Vec::new();
            for &key in chunk.iter() {
                match schedule.last_mut() {
                    Some(segment) if segment.keys == key => segment.frames += 1,
                    _ => schedule.push(Segment {
                        keys: key,
                        frames: 1,
                    }),
                }
            }
            let reply = self.agent_request(Command::Run {
                segments: schedule,
                epoch: self.epoch,
                owner: Owner::Agent,
                video: true,
                observe: last,
            })?;
            if let Some((_, sink)) = self.audio
                && self.audio_rate != 0
            {
                sink.push(&reply.audio);
            }
            self.frames += chunk.len() as u64;
            let current = if last {
                Some(pokebrute::routine::WorkerDriver::decode(&reply, self.rom)?)
            } else {
                None
            };
            {
                let mut state = self.state.lock().unwrap();
                state.frame = reply.header.frame;
                state.frame_received = Instant::now();
                if !reply.pixels.is_empty() {
                    state.pixels = Some(reply.pixels);
                }
                if let Some(current) = &current {
                    state.note(current);
                    let phrase = state
                        .phrase
                        .clone()
                        .unwrap_or_else(|| self.activity.to_owned());
                    state.activity.text = lead_summary(&phrase, current);
                }
            }
            observation = current.or(observation);
            let period = Duration::from_nanos(16_742_706 * chunk.len() as u64 / speed as u64);
            if !self.rush {
                thread::sleep(period.saturating_sub(started.elapsed()));
            }
        }
        observation.ok_or_else(|| "Empty schedule".into())
    }

    fn frames(&self) -> u64 {
        self.frames
    }
}

impl search::SearchDriver for UiDriver<'_> {
    fn game(&self) -> Game {
        self.game
    }

    fn restore(&mut self, checkpoint: &str) -> Result<()> {
        let command = Command::Restore {
            checkpoint: checkpoint.into(),
            epoch: self.epoch,
            owner: Owner::Agent,
            instead_of: None,
        };
        self.agent_request(command).map(drop)
    }

    fn mark(&mut self) -> Result<()> {
        let command = Command::Mark {
            epoch: self.epoch,
            owner: Owner::Agent,
        };
        self.agent_request(command).map(drop)
    }

    fn rewind(&mut self) -> Result<()> {
        let command = Command::Rewind {
            epoch: self.epoch,
            owner: Owner::Agent,
        };
        self.agent_request(command).map(drop)
    }

    /// Idle frames run as fast as the worker allows, without video.
    fn idle(&mut self, mut frames: u64) -> Result<()> {
        while frames > 0 {
            let step = frames.min(u64::from(MAX_RUN_FRAMES));
            let command = Command::Run {
                segments: vec![Segment {
                    keys: 0,
                    frames: u16::try_from(step)?,
                }],
                epoch: self.epoch,
                owner: Owner::Agent,
                video: false,
                observe: false,
            };
            let reply = self.agent_request(command)?;
            self.frames += step;
            frames -= step;
            self.state.lock().unwrap().frame = reply.header.frame;
        }
        Ok(())
    }

    fn checkpoint(&mut self, label: &str) -> Result<String> {
        let command = Command::Checkpoint {
            label: label.into(),
            epoch: self.epoch,
            owner: Owner::Agent,
        };
        self.agent_request(command)?
            .header
            .checkpoint
            .ok_or_else(|| "Checkpoint was not created".into())
    }
}

fn lead_summary(activity: &str, observation: &Observation) -> String {
    match observation.party.as_ref().and_then(|party| party.first()) {
        Some(lead) => format!(
            "{activity}. {} Lv {}, HP {}/{}.",
            lead.species.as_deref().unwrap_or("Lead"),
            lead.level,
            lead.hp,
            lead.max_hp
        ),
        None => format!("{activity}."),
    }
}

/// Take the agent controller and mark a task as running. Returns the reply
/// epoch and game, or None when the worker refused (for example during
/// recovery) or when a newer user action (pause, take control, key input, or
/// close) superseded `expected_generation` before or during IPC.
fn begin(
    client: &mut Client,
    state: &Arc<Mutex<State>>,
    expected_generation: u64,
    title: &str,
    text: &str,
) -> Result<Option<(u64, Game)>> {
    begin_with(
        |owner| client.request(Command::Control { owner }),
        state,
        expected_generation,
        title,
        text,
    )
}

fn begin_with<F>(
    request_control: F,
    state: &Arc<Mutex<State>>,
    expected_generation: u64,
    title: &str,
    text: &str,
) -> Result<Option<(u64, Game)>>
where
    F: FnOnce(Owner) -> Result<pokebrute::protocol::Reply>,
{
    {
        let mut state = state.lock().unwrap();
        if state.closed || state.intent_generation != expected_generation {
            return Ok(None);
        }
        // Asked for while the game was paused already. A pause after the
        // request changes the generation, and then nothing needs saying.
        if state.owner == Owner::Paused {
            state.panel = Some("play");
            state.activity = Activity::idle(
                "The game is paused",
                "Nothing was started. Choose Resume, then hand over again.",
            );
            return Ok(None);
        }
    }
    let reply = request_control(Owner::Agent)?;
    if let Some(error) = reply.header.error {
        let mut state = state.lock().unwrap();
        state.activity = Activity::idle("The co-player could not start", &error);
        return Ok(None);
    }
    let game = Game::from_id(&reply.header.game_id).ok_or("Worker reported an unsupported game")?;
    let mut state = state.lock().unwrap();
    if state.closed
        || state.owner == Owner::Paused
        || state.intent_generation != expected_generation
    {
        return Ok(None);
    }
    state.owner = Owner::Agent;
    state.task_running = true;
    state.choice = None;
    state.keys = 0;
    state.panel = Some("task");
    state.activity = Activity {
        title: title.into(),
        text: text.into(),
        primary: "Take control".into(),
        ..Activity::default()
    };
    state.event(title);
    Ok(Some((reply.header.epoch, game)))
}

fn restore_owner_after_cancelled_begin(state: &Arc<Mutex<State>>) -> Owner {
    let guard = state.lock().unwrap();
    if guard.owner == Owner::Paused {
        Owner::Paused
    } else {
        Owner::Manual
    }
}

/// End a task: hand the controller back unless the user paused, and show
/// the outcome. The supervisor then issues the new owner, which advances the
/// epoch and revokes anything the task planned.
fn finish(state: &Arc<Mutex<State>>, title: &str, text: String) {
    let mut state = state.lock().unwrap();
    state.task_running = false;
    state.hunt = None;
    state.choice = None;
    state.phrase = None;
    state.coplay = false;
    state.keys = 0;
    state.panel = Some("play");
    state.event(title);
    state.activity = Activity::idle(title, &text);
    if state.owner == Owner::Agent {
        state.owner = Owner::Manual;
    }
}

/// Run the local co-player (grind one level on Route 1) with live rendering.
/// Returns the controller owner and epoch the supervisor continues with.
pub fn co_play(
    client: &mut Client,
    state: &Arc<Mutex<State>>,
    pads: &mut dyn GamepadBackend,
    audio: Option<&(u32, audio::Sink)>,
    audio_rate: u32,
    rom: Option<&[u8]>,
    expected_generation: u64,
) -> Result<(Owner, u64)> {
    let (pad_keys, _) = pads.poll();
    let held_pad_mask = pad_keys;
    let Some((epoch, game)) = begin(
        client,
        state,
        expected_generation,
        "Co-player: grinding a level",
        "Starting. Press any key to take the controller.",
    )?
    else {
        let owner = restore_owner_after_cancelled_begin(state);
        let reply = client.request(Command::Control { owner })?;
        return Ok((reply.header.owner, reply.header.epoch));
    };
    let mut driver = UiDriver {
        client: Some(client),
        state,
        pads: Some(pads),
        held_pad_mask,
        audio,
        audio_rate,
        epoch,
        worker_owner: Owner::Agent,
        frames: 0,
        game,
        rom,
        activity: "Grinding on Route 1",
        rush: false,
    };
    let result = (|| -> Result<pokebrute::grind::Report> {
        let mut start = pokebrute::routine::settle(&mut driver, 2000)?;
        if start.scene == pokebrute::observation::Scene::OutsideMap {
            // From the title screen, continue the saved game first.
            start = pokebrute::routine::continue_saved_game(&mut driver, 6000)?;
        }
        let level = start
            .party
            .as_ref()
            .and_then(|party| party.first())
            .map(|lead| lead.level)
            .ok_or("Start or continue a game with a party first")?;
        let goal_line = format!(
            "Goal: the lead reaches Lv {} on Route 1, healing below 40% HP, within 30 battles. It fights wild Pokemon.",
            level.saturating_add(1)
        );
        {
            let mut state = driver.state.lock().unwrap();
            state.coplay = true;
            state.activity.facts = vec![goal_line.clone()];
            state.phrase = Some("Walking to Route 1".into());
        }
        pokebrute::grind::to_route_1(&mut driver)?;
        state.lock().unwrap().phrase = Some("Grinding on Route 1".into());
        let goal = pokebrute::grind::Goal {
            target_level: level.saturating_add(1),
            heal_below_percent: 40,
            max_battles: 30,
            wild: pokebrute::journey::Wild::Fight,
        };
        let notify = |report: &pokebrute::grind::Report| {
            let mut state = state.lock().unwrap();
            state.activity.facts = vec![
                goal_line.clone(),
                format!(
                    "Battles won {}, lost {}. Heals {}.",
                    report.won, report.lost, report.heals
                ),
            ];
            let Some(event) = report.events.last() else {
                return;
            };
            match event.kind.as_str() {
                "battle" => state.event(&event.detail),
                "level" => {
                    let reached = event.detail.rsplit(' ').next().unwrap_or_default();
                    state.event(&format!("The lead reached Lv {reached}"));
                }
                "healing" => {
                    state.phrase = Some("Walking to heal".into());
                    state.event(&format!("Heading to heal at {}", event.detail));
                }
                "heal" => {
                    state.phrase = Some("Grinding on Route 1".into());
                    state.event("Healed");
                }
                _ => {}
            }
        };
        pokebrute::grind::grind(
            &mut driver,
            goal,
            |driver| pokebrute::grind::heal(driver, pokebrute::grind::HealAt::Auto, goal.wild),
            600_000,
            notify,
        )
    })();
    let epoch = driver.epoch;
    let worker_owner = driver.worker_owner;
    match result {
        Ok(report) => finish(
            state,
            "Co-player finished",
            format!(
                "{}: Lv {} to Lv {}, {} battles won, {} heals. You have the controller.",
                report.stop_reason, report.start_level, report.end_level, report.won, report.heals
            ),
        ),
        Err(error) if error.to_string() == TAKEN_OVER => finish(
            state,
            "You took the controller",
            "The co-player stopped; nothing it planned will run.".into(),
        ),
        Err(error) => finish(
            state,
            "Co-player paused",
            if worker_owner == Owner::Paused {
                format!("{error}. Game paused to protect your save.")
            } else {
                format!("{error}. You have the controller.")
            },
        ),
    }
    Ok((worker_owner, epoch))
}

/// The four stored DVs and derived HP as stat bars.
pub fn stat_bars(dvs: &Dvs) -> Vec<(String, i32, i32)> {
    [
        ("ATK", dvs.attack),
        ("DEF", dvs.defense),
        ("SPD", dvs.speed),
        ("SPC", dvs.special),
        ("HP (derived)", dvs.hp),
    ]
    .into_iter()
    .map(|(label, value)| (label.to_owned(), i32::from(value), 15))
    .collect()
}

fn describe(dvs: &Dvs, game: Game) -> String {
    let shiny = if game == Game::Crystal && pokebrute::game::gen2_shiny(dvs) {
        "shiny, "
    } else {
        ""
    };
    format!(
        "{shiny}DVs {}/{}/{}/{}",
        dvs.attack, dvs.defense, dvs.speed, dvs.special
    )
}

fn species(game: Game, request: &HuntRequest) -> &'static str {
    match game {
        Game::Yellow => "Pikachu",
        Game::Red | Game::Blue => request.kanto.name(),
        Game::Crystal => match request.starter {
            search::CrystalStarter::Cyndaquil => "Cyndaquil",
            search::CrystalStarter::Totodile => "Totodile",
            search::CrystalStarter::Chikorita => "Chikorita",
        },
        // The task is not offered for these games.
        Game::LeafGreen | Game::Emerald => "Starter",
    }
}

/// Search for a starter from this session: walk to it live, search in
/// admitted background workers branched from that point, then let the player
/// keep, extend, or set aside the best result. Keeping replays the attempt here
/// and saves it in the game. Any key, pausing, or closing stops the search.
/// Returns the controller owner and epoch the supervisor continues with.
pub fn hunt(
    client: &mut Client,
    state: &Arc<Mutex<State>>,
    pads: &mut dyn GamepadBackend,
    audio: Option<&(u32, audio::Sink)>,
    audio_rate: u32,
    files: &SessionFiles<'_>,
    request: HuntRequest,
) -> Result<(Owner, u64)> {
    let (pad_keys, _) = pads.poll();
    let held_pad_mask = pad_keys;
    let Some((epoch, game)) = begin(
        client,
        state,
        request.generation,
        "Co-player: finding a starter",
        "Walking to the starter. Press any key to take the controller.",
    )?
    else {
        let owner = restore_owner_after_cancelled_begin(state);
        let reply = client.request(Command::Control { owner })?;
        return Ok((reply.header.owner, reply.header.epoch));
    };
    let mut driver = UiDriver {
        client: Some(client),
        state,
        pads: Some(pads),
        held_pad_mask,
        audio,
        audio_rate,
        epoch,
        worker_owner: Owner::Agent,
        frames: 0,
        game,
        rom: files.rom,
        activity: "Walking to the starter",
        rush: false,
    };
    let result = run_hunt(&mut driver, files, request);
    let epoch = driver.epoch;
    let worker_owner = driver.worker_owner;
    match result {
        Ok((title, text)) => finish(state, &title, text),
        Err(error) if error.to_string() == TAKEN_OVER => finish(
            state,
            "You took the controller",
            "The search stopped; nothing it planned will run.".into(),
        ),
        Err(error) => finish(
            state,
            "Starter search stopped",
            if worker_owner == Owner::Paused {
                format!("{error}. Game paused to protect your save.")
            } else {
                format!("{error}. You have the controller.")
            },
        ),
    }
    Ok((worker_owner, epoch))
}

/// Wait for Keep, Search more, or Not now. Nothing is being played, so a
/// stray key or pad press is not an answer and cannot set a find aside.
/// Pausing or closing is, and hands the controller back; the result stays
/// recorded either way.
fn choose(driver: &mut UiDriver<'_>) -> Choice {
    {
        let mut state = driver.state.lock().unwrap();
        // An answer to an earlier question does not answer this one.
        state.choice = None;
        state.choosing = true;
        state.reviewing = false;
    }
    let choice = loop {
        driver.poll_takeover();
        {
            let mut state = driver.state.lock().unwrap();
            if let Some(choice) = state.choice.take() {
                break choice;
            }
            if state.owner != Owner::Agent || state.closed {
                break Choice::Later;
            }
        }
        thread::sleep(Duration::from_millis(50));
    };
    driver.state.lock().unwrap().choosing = false;
    choice
}

/// Receive a found starter in the player's own game: replay its attempt from
/// `base`, save in the game, check the published save, and only then remove
/// the search copy at `copy`.
fn keep(
    driver: &mut UiDriver,
    files: &SessionFiles,
    name: &str,
    base: &str,
    delay: u32,
    found: Dvs,
    copy: Option<&str>,
) -> Result<(String, String)> {
    let game = driver.game;
    let state = driver.state;
    // The branch worker's result is reproduced here through
    // ordinary play: the same delay from the same checkpoint gives
    // the same DVs.
    driver.activity = "Receiving the starter";
    let dvs = search::search_one(driver, base, delay)?;
    if dvs != found {
        return Err(format!(
            "replaying attempt {} gave {} instead; the found starter stays in {}",
            delay,
            describe(&dvs, game),
            copy.unwrap_or("its search copy")
        )
        .into());
    }
    driver.activity = "Saving in the game";
    search::save_in_game(driver)?;
    // The search copy may hold the only other copy of this
    // starter. It is removed only once the game's save is
    // published and an export of it holds these exact DVs.
    let kept_copy = copy.unwrap_or("its search copy");
    let reply = driver.agent_request(Command::Export)?;
    let export = reply.header.export.ok_or_else(|| {
        format!("the save was not confirmed, so the found starter stays in {kept_copy}")
    })?;
    let saved = pokebrute::game::read_bounded(Path::new(&export), game.save_bytes(), "export")
        .and_then(|bytes| game.inspect_save(&bytes));
    let confirmed = saved
        .as_ref()
        // The starter is the first member, as the command line checks.
        .is_ok_and(|saved| saved.party.first().map(|member| member.dvs) == Some(found));
    if !confirmed {
        return Err(format!(
            "the saved game does not show the starter with {}; it stays in {kept_copy}",
            describe(&found, game)
        )
        .into());
    }
    if let Ok(Some(mut receipt)) = starter_result::load(files.session) {
        receipt.kept = true;
        let _ = starter_result::save(files.session, &receipt);
        driver.state.lock().unwrap().saved_starter = None;
    }
    if let Some(session_path) = copy
        && let Err(error) = pokebrute::session::remove_branch(Path::new(session_path))
    {
        state
            .lock()
            .unwrap()
            .event(&format!("The search copy was kept: {error}"));
    }
    Ok((
        format!("{name} is yours"),
        format!(
            "Kept {} and saved it in the game; the save was checked. A copy is in {export}. You have the controller.",
            describe(&found, game)
        ),
    ))
}

/// Keep the result an earlier search recorded in this session. The attempt is
/// replayed from the checkpoint its search copy was branched from.
pub fn keep_recorded(
    client: &mut Client,
    state: &Arc<Mutex<State>>,
    pads: &mut dyn GamepadBackend,
    audio: Option<&(u32, audio::Sink)>,
    audio_rate: u32,
    files: &SessionFiles<'_>,
    generation: u64,
) -> Result<(Owner, u64)> {
    let (held_pad_mask, _) = pads.poll();
    let Some((epoch, game)) = begin(
        client,
        state,
        generation,
        "Receiving the starter",
        "Replaying the recorded attempt in your game.",
    )?
    else {
        let owner = restore_owner_after_cancelled_begin(state);
        let reply = client.request(Command::Control { owner })?;
        return Ok((reply.header.owner, reply.header.epoch));
    };
    let mut driver = UiDriver {
        client: Some(client),
        state,
        pads: Some(pads),
        held_pad_mask,
        audio,
        audio_rate,
        epoch,
        worker_owner: Owner::Agent,
        frames: 0,
        game,
        rom: files.rom,
        activity: "Receiving the starter",
        rush: false,
    };
    let result = (|| -> Result<(String, String)> {
        let receipt = starter_result::load(files.session)?
            .filter(|receipt| !receipt.kept)
            .ok_or("no unkept result is recorded in this session")?;
        let (copy, base) = receipt.copy(files.session)?;
        keep(
            &mut driver,
            files,
            "Your starter",
            &base,
            receipt.delay,
            receipt.dvs,
            copy.to_str(),
        )
    })();
    let (epoch, worker_owner) = (driver.epoch, driver.worker_owner);
    match result {
        Ok((title, text)) => finish(state, &title, text),
        Err(error) if error.to_string() == TAKEN_OVER => finish(
            state,
            "You took the controller",
            "The starter was not kept. It is still recorded; open it from Hand over.".into(),
        ),
        Err(error) => finish(
            state,
            "The starter was not kept",
            format!("{error}. It is still recorded; nothing was removed."),
        ),
    }
    Ok((worker_owner, epoch))
}

/// What the title says when the search ended and nothing met its target.
fn not_yet(target: Option<search::Target>, name: &str) -> String {
    match target {
        Some(target) if target.shiny && target.attack < 15 => format!("No shiny {name} yet"),
        Some(target) if target.shiny => format!("No perfect shiny {name} yet"),
        _ => format!("No perfect {name} yet"),
    }
}

/// What one search has found over all its batches: Search more adds one.
#[derive(Default)]
struct Batches {
    count: u32,
    /// Time spent searching, without the time a result waited for an answer.
    time: Duration,
    /// Every delay tried.
    delays: std::collections::BTreeSet<u32>,
    /// Every readable attempt's delay and DVs.
    outcomes: Vec<(u32, Dvs)>,
    readable: u32,
    best: Option<search::Candidate>,
}

impl Batches {
    fn finished(&self) -> u32 {
        u32::try_from(self.delays.len()).unwrap_or(u32::MAX)
    }

    /// Counters for the next batch. They know what came before, so the best
    /// and the distinct outcomes shown are those of the whole search.
    fn progress(&self, target: Option<search::Target>) -> search::Progress {
        let progress = search::Progress::default();
        for (delay, dvs) in &self.outcomes {
            progress.offer(target, *delay, *dvs);
        }
        progress
    }

    /// Add a finished batch. Returns the copy of the game that holds the
    /// lesser of the two results, when there are two.
    fn add(
        &mut self,
        target: Option<search::Target>,
        report: &search::Report,
        time: Duration,
    ) -> Option<String> {
        self.count += 1;
        self.time += time;
        self.delays
            .extend(report.attempts.iter().map(|attempt| attempt.delay));
        self.outcomes.extend(
            report
                .attempts
                .iter()
                .filter_map(|attempt| Some((attempt.delay, attempt.dvs?))),
        );
        self.readable += report.completed;
        let found = report.best.clone()?;
        let rank = |best: &search::Candidate| search::Target::rank(target, &best.dvs);
        let lesser = match self.best.take() {
            Some(known) if rank(&known) >= rank(&found) => {
                self.best = Some(known);
                Some(found)
            }
            known => {
                self.best = Some(found);
                known
            }
        };
        lesser.and_then(|lesser| lesser.session)
    }
}

/// Record a search's result. Then the better one is on record, so the other
/// batch's copy of the game is of no more use, and goes. One that holds more
/// than its result stays, and so does every copy when nothing was recorded.
fn record(
    session: &Path,
    receipt: &starter_result::StarterResultReceipt,
    beaten_copy: Option<&str>,
) -> Result<()> {
    starter_result::save(session, receipt)?;
    if let Some(copy) = beaten_copy {
        let _ = pokebrute::session::remove_branch(Path::new(copy));
    }
    Ok(())
}

fn run_hunt(
    driver: &mut UiDriver,
    files: &SessionFiles,
    request: HuntRequest,
) -> Result<(String, String)> {
    use search::SearchDriver;
    let game = driver.game;
    let name = species(game, &request);
    match game {
        Game::Yellow => search::route_to_starter(driver)?,
        Game::Crystal => search::route_to_crystal_starter(driver, request.starter)?,
        Game::Red | Game::Blue => search::route_to_kanto_starter(driver, request.kanto)?,
        Game::LeafGreen | Game::Emerald => return Err(pokebrute::game::unread(game)),
    };
    // Finding the point to search from plays the dialogue a few times.
    driver.rush = true;
    let approached = search::approach_roll(driver);
    driver.rush = false;
    approached?;
    let base = driver.checkpoint(search::BASE_LABEL)?;
    let state = driver.state;
    let mut first_delay = 0;
    let mut batches = Batches::default();
    loop {
        let progress = Arc::new(batches.progress(request.target));
        let started = Instant::now();
        {
            let mut state = state.lock().unwrap();
            state.activity.title = format!("Searching for {name}");
            state.hunt = Some(HuntView {
                progress: Arc::clone(&progress),
                started,
                prior_time: batches.time,
                attempts: request.attempts,
                shiny: request.target.is_some_and(|target| target.shiny),
                perfect_shiny: request
                    .target
                    .is_some_and(|target| target.shiny && target.attack == 15),
                workers: request.workers,
                prior_finished: batches.finished(),
                prior_readable: batches.readable,
                prior_unreadable: batches.finished().saturating_sub(batches.readable),
                batch: batches.count + 1,
            });
        }
        let options = search::Parallel {
            executable: files.program,
            backend: files.backend,
            parent: files.session,
            base: &base,
            workers: request.workers,
            admission: search::Admission::Measured,
            first_delay,
            attempts: request.attempts.min(search::MAX_ATTEMPTS - first_delay),
            target: request.target,
            memory: Some(crate::hostmem::sample),
        };
        let report = thread::scope(|scope| {
            let search = scope.spawn(|| search::search_parallel(&options, &progress));
            while !search.is_finished() {
                driver.poll_takeover();
                let stop = {
                    let state = state.lock().unwrap();
                    state.owner != Owner::Agent || state.closed
                };
                if stop {
                    progress.cancel.store(true, Ordering::Release);
                }
                thread::sleep(Duration::from_millis(50));
            }
            search
                .join()
                .unwrap_or_else(|_| Err("the search thread panicked".into()))
        });
        state.lock().unwrap().hunt = None;
        let report = report?;
        let beaten_copy = batches.add(request.target, &report, started.elapsed());
        first_delay = search::next_untried_delay(first_delay, &batches.delays);
        let searched = batches.finished();
        // A takeover or close still records the best found so far first.
        let cancelled = progress.cancel.load(Ordering::Acquire);
        let Some(best) = batches.best.clone() else {
            if cancelled {
                return Err(TAKEN_OVER.into());
            }
            return Err(format!("no attempt produced a starter ({})", report.stop_reason).into());
        };
        // Persist receipt so it is discoverable even if user closes or takes control.
        let receipt = starter_result::StarterResultReceipt::from_params(
            starter_result::StarterCandidateParams {
                session_id: best.session.as_deref().unwrap_or("current"),
                parent_session: files.session.to_str().unwrap_or(""),
                candidate_checkpoint: &best.checkpoint,
                branch_session: best.session.clone(),
                game,
                engine: "mGBA",
                goal: match request.target {
                    Some(target) if target == search::Target::perfect(game) => {
                        if target.shiny {
                            "The perfect shiny"
                        } else {
                            "Perfect stats"
                        }
                    }
                    Some(target) if target.shiny => "A shiny",
                    _ => "Best stats in the budget",
                },
                delay: best.delay,
                dvs: best.dvs,
                attempts: u64::from(searched),
                readable_attempts: u64::from(batches.readable),
                save_revision: driver.state.lock().unwrap().revision.unwrap_or(0),
            },
        );
        match record(files.session, &receipt, beaten_copy.as_deref()) {
            Ok(()) => {}
            Err(error) => state.lock().unwrap().event(&format!(
                "The search result could not be recorded ({error}); the starter stays in {}",
                best.session.as_deref().unwrap_or("its search copy")
            )),
        }
        driver.state.lock().unwrap().saved_starter = Some(receipt);
        if cancelled {
            return Err(TAKEN_OVER.into());
        }
        let beaten = batches
            .outcomes
            .iter()
            .filter(|(_, dvs)| search::score(dvs) < search::score(&best.dvs))
            .count();
        let shiny = game == Game::Crystal && pokebrute::game::gen2_shiny(&best.dvs);
        let wanted = request.target.is_none_or(|target| target.met(&best.dvs));
        {
            let mut state = state.lock().unwrap();
            state.panel = Some("result");
            state.event(&format!("Search found {}", describe(&best.dvs, game)));
            state.activity = Activity {
                title: if shiny {
                    format!("A shiny {name}")
                } else if wanted {
                    format!("Best {name} found")
                } else {
                    not_yet(request.target, name)
                },
                text: if shiny {
                    format!(
                        "Found after {} attempts (timing {}). A shiny appears about once in 8,192 attempts.",
                        thousands(searched as u64),
                        thousands(u64::from(best.delay))
                    )
                } else {
                    format!(
                        "Found after {} attempts (timing {}). Better than {:.1}% of them.",
                        thousands(searched as u64),
                        thousands(u64::from(best.delay)),
                        // Round down so the best of all never reads as 100%.
                        (1000.0 * beaten as f64 / batches.outcomes.len().max(1) as f64).floor() / 10.0
                    )
                },
                stats: stat_bars(&best.dvs),
                stats_title: "DVS, 15 IS THE MAXIMUM".into(),
                facts: [
                    shiny.then(|| "Shiny because Defense, Speed, and Special are 10 and Attack is 2, 3, 6, 7, 10, 11, 14, or 15.".to_owned()),
                    Some("Keep it replays this attempt and saves it in your game.".to_owned()),
                    Some("Not now leaves your game just before the starter. This result stays recorded; open it from Hand over.".to_owned()),
                ]
                .into_iter()
                .flatten()
                .collect(),
                ..Activity::default()
            };
        }
        notify::show(&if shiny {
            format!("Found a shiny {name}. It waits for you to keep it.")
        } else {
            format!("The {name} search finished. The result waits for you.")
        });
        match choose(driver) {
            Choice::More => {
                if first_delay >= search::MAX_ATTEMPTS {
                    let msg = if batches.finished() >= search::MAX_ATTEMPTS {
                        format!("All {} timings were searched.", search::MAX_ATTEMPTS)
                    } else {
                        format!(
                            "Search limit reached ({} of {} timings were searched).",
                            batches.finished(),
                            search::MAX_ATTEMPTS
                        )
                    };
                    return Ok(("Search limit reached".into(), msg));
                }
                state.lock().unwrap().panel = Some("task");
                continue;
            }
            Choice::Later => {
                return Ok((
                    "Set aside for now".into(),
                    format!(
                        "Your game waits just before the starter. The best, {}, stays recorded in {}; open it from Hand over. You have the controller.",
                        describe(&best.dvs, game),
                        best.session.as_deref().unwrap_or("its search copy")
                    ),
                ));
            }
            Choice::Keep => {
                {
                    let mut state = state.lock().unwrap();
                    state.panel = Some("task");
                    state.activity = Activity {
                        title: format!("Receiving {name}"),
                        text: format!("Replaying attempt {} in your game.", best.delay),
                        primary: "Take control".into(),
                        ..Activity::default()
                    };
                }
                return keep(
                    driver,
                    files,
                    name,
                    &base,
                    best.delay,
                    best.dvs,
                    best.session.as_deref(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::gamepad::{A, B, START, TestPad};
    use std::sync::atomic::{AtomicBool, Ordering};

    fn test_driver<'a>(
        state: &'a Arc<Mutex<State>>,
        pads: &'a mut TestPad,
        held_pad_mask: u8,
    ) -> UiDriver<'a> {
        UiDriver {
            client: None,
            state,
            pads: Some(pads),
            held_pad_mask,
            audio: None,
            audio_rate: 0,
            epoch: 1,
            worker_owner: Owner::Agent,
            frames: 0,
            game: Game::Yellow,
            rom: None,
            activity: "Testing",
            rush: false,
        }
    }

    #[test]
    fn co_play_takeover_by_gamepad_press() {
        let state = Arc::new(Mutex::new(State::new()));
        state.lock().unwrap().owner = Owner::Agent;
        let (mut pad, pad_keys) = TestPad::new();

        let mut driver = test_driver(&state, &mut pad, 0);
        assert!(driver.still_agent().is_ok());

        // Press A button.
        pad_keys.store(A, Ordering::Relaxed);
        let result = driver.still_agent();
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().to_string(), TAKEN_OVER);

        let guard = state.lock().unwrap();
        assert_eq!(guard.owner, Owner::Manual);
        assert!(guard.input_seen);
        assert_eq!(guard.keys, A);
    }

    #[test]
    fn button_held_at_task_start_is_not_takeover_until_released_and_pressed_again() {
        let state = Arc::new(Mutex::new(State::new()));
        state.lock().unwrap().owner = Owner::Agent;
        let (mut pad, pad_keys) = TestPad::new();
        pad_keys.store(START, Ordering::Relaxed);

        // Task starts while START button is already held.
        let mut driver = test_driver(&state, &mut pad, START);
        assert!(driver.still_agent().is_ok());
        assert_eq!(state.lock().unwrap().owner, Owner::Agent);

        // Still holding START: still not a takeover.
        assert!(driver.still_agent().is_ok());

        // Release START button.
        pad_keys.store(0, Ordering::Relaxed);
        assert!(driver.still_agent().is_ok());

        // Press START button again: now it IS a takeover.
        pad_keys.store(START, Ordering::Relaxed);
        let result = driver.still_agent();
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().to_string(), TAKEN_OVER);
        assert_eq!(state.lock().unwrap().owner, Owner::Manual);
    }

    /// Answer the open question from another thread after a while, so the
    /// test sees what happened before the answer.
    fn answer_later(state: &Arc<Mutex<State>>, choice: Choice) -> thread::JoinHandle<bool> {
        let state = Arc::clone(state);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            let mut state = state.lock().unwrap();
            let waiting = state.choosing && state.owner == Owner::Agent;
            state.choice = Some(choice);
            waiting
        })
    }

    #[test]
    fn a_pad_press_does_not_answer_a_result() {
        let state = Arc::new(Mutex::new(State::new()));
        state.lock().unwrap().owner = Owner::Agent;
        let (mut pad, pad_keys) = TestPad::new();
        let mut driver = test_driver(&state, &mut pad, 0);
        pad_keys.store(B, Ordering::Relaxed);
        let answer = answer_later(&state, Choice::Keep);
        assert_eq!(choose(&mut driver), Choice::Keep);
        assert!(
            answer.join().unwrap(),
            "the press must not end the question"
        );
        // The button is still down and is not a new press that takes over.
        assert!(driver.still_agent().is_ok());
        pad_keys.store(0, Ordering::Relaxed);
        assert!(driver.still_agent().is_ok());
        pad_keys.store(B, Ordering::Relaxed);
        assert!(driver.still_agent().is_err());
    }

    #[test]
    fn an_old_answer_does_not_answer_a_new_result() {
        let state = Arc::new(Mutex::new(State::new()));
        {
            let mut state = state.lock().unwrap();
            state.owner = Owner::Agent;
            state.choice = Some(Choice::Later);
        }
        let (mut pad, _) = TestPad::new();
        let mut driver = test_driver(&state, &mut pad, 0);
        let answer = answer_later(&state, Choice::Keep);
        assert_eq!(choose(&mut driver), Choice::Keep);
        assert!(answer.join().unwrap());
        assert!(!state.lock().unwrap().choosing);
    }

    #[test]
    fn pausing_or_closing_sets_a_result_aside() {
        for close in [false, true] {
            let state = Arc::new(Mutex::new(State::new()));
            {
                let mut state = state.lock().unwrap();
                state.owner = if close { Owner::Agent } else { Owner::Paused };
                state.closed = close;
            }
            let (mut pad, _) = TestPad::new();
            let mut driver = test_driver(&state, &mut pad, 0);
            assert_eq!(choose(&mut driver), Choice::Later);
        }
    }

    #[test]
    fn search_wait_takeover_by_gamepad_press() {
        let state = Arc::new(Mutex::new(State::new()));
        state.lock().unwrap().owner = Owner::Agent;
        let (mut pad, pad_keys) = TestPad::new();

        let mut driver = test_driver(&state, &mut pad, 0);
        let cancel = AtomicBool::new(false);

        // Check before press.
        driver.poll_takeover();
        let stop = {
            let guard = state.lock().unwrap();
            guard.owner != Owner::Agent || guard.closed
        };
        assert!(!stop);
        assert!(!cancel.load(Ordering::Relaxed));

        // Press pad button during search wait.
        pad_keys.store(A, Ordering::Relaxed);
        driver.poll_takeover();
        let stop = {
            let guard = state.lock().unwrap();
            guard.owner != Owner::Agent || guard.closed
        };
        if stop {
            cancel.store(true, Ordering::Release);
        }
        assert!(stop);
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(state.lock().unwrap().owner, Owner::Manual);
    }

    fn ok_control_reply(epoch: u64) -> pokebrute::protocol::Reply {
        pokebrute::protocol::Reply {
            header: pokebrute::protocol::Header {
                protocol: pokebrute::protocol::VERSION,
                game_id: Game::Yellow.id().to_owned(),
                frame: 1,
                epoch,
                owner: Owner::Agent,
                title_byte: 0,
                pixel_bytes: 0,
                memory_bytes: 0,
                audio_frames: 0,
                export: None,
                checkpoint: None,
                revision: 0,
                recovery: None,
                save_error: None,
                error: None,
            },
            pixels: Vec::new(),
            memory: Vec::new(),
            audio: Vec::new(),
        }
    }

    #[test]
    fn pause_during_control_ipc_prevents_task_startup_from_overwriting_owner() {
        use std::sync::mpsc;

        for (title, text) in [
            (
                "Co-player: grinding a level",
                "Starting. Press any key to take the controller.",
            ),
            (
                "Co-player: finding a starter",
                "Walking to the starter. Press any key to take the controller.",
            ),
        ] {
            let state = Arc::new(Mutex::new(State::new()));
            let start_gen = state.lock().unwrap().intent_generation;

            let (entered_tx, entered_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let worker_state = Arc::clone(&state);

            let handle = std::thread::spawn(move || {
                begin_with(
                    |owner| {
                        assert_eq!(owner, Owner::Agent);
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        Ok(ok_control_reply(7))
                    },
                    &worker_state,
                    start_gen,
                    title,
                    text,
                )
            });

            // Wait until IPC is in flight (UI mutex is unlocked), then pause.
            entered_rx.recv().unwrap();
            {
                let mut guard = state.lock().unwrap();
                guard.owner = Owner::Paused;
                guard.bump_intent();
            }
            release_tx.send(()).unwrap();

            let begun = handle.join().unwrap().unwrap();
            assert!(begun.is_none(), "paused startup must not enter task loop");
            let guard = state.lock().unwrap();
            assert_eq!(guard.owner, Owner::Paused);
            assert!(!guard.task_running);
            drop(guard);
            assert_eq!(restore_owner_after_cancelled_begin(&state), Owner::Paused);
        }
    }

    /// A task, a search, and keeping a result all start here. Asked for while
    /// the game is paused, they start nothing and say so on the play panel.
    #[test]
    fn a_task_asked_for_while_paused_says_why_nothing_starts() {
        let state = Arc::new(Mutex::new(State::new()));
        let generation = {
            let mut state = state.lock().unwrap();
            state.owner = Owner::Paused;
            state.panel = Some("search-setup");
            state.intent_generation
        };
        let ask = |_| panic!("the worker was asked for control");
        let begun = begin_with(ask, &state, generation, "Finding a starter", "Starting.");
        assert!(begun.unwrap().is_none());
        {
            let state = state.lock().unwrap();
            assert_eq!(state.panel, Some("play"));
            assert_eq!(state.activity.title, "The game is paused");
            assert!(state.activity.text.contains("Resume"));
            assert!(!state.task_running && state.owner == Owner::Paused);
        }
        // A request that a later pause made void has nothing to say.
        state.lock().unwrap().activity = Activity::idle("Paused", "");
        let begun = begin_with(ask, &state, generation + 1, "Finding a starter", "");
        assert!(begun.unwrap().is_none());
        assert_eq!(state.lock().unwrap().activity.title, "Paused");
    }

    #[test]
    fn a_missed_target_is_named_after_what_was_asked_for() {
        let title = |target| not_yet(Some(target), "Pikachu");
        let perfect = search::Target::perfect(Game::Yellow);
        assert_eq!(title(perfect), "No perfect Pikachu yet");
        let shiny = search::Target::perfect(Game::Crystal);
        assert_eq!(title(shiny), "No perfect shiny Pikachu yet");
        let any = search::Target { attack: 0, ..shiny };
        assert_eq!(title(any), "No shiny Pikachu yet");
    }

    #[test]
    fn more_batches_add_up_and_leave_one_copy() {
        let batch = |first: u32, packed: &[[u8; 2]], copy: &str| {
            let dvs: Vec<_> = packed.iter().map(|dvs| Dvs::from_packed(*dvs)).collect();
            let best = (0..dvs.len()).max_by_key(|&at| search::score(&dvs[at]));
            let attempts: Vec<_> = (first..)
                .zip(&dvs)
                .map(|(delay, dvs)| search::Attempt {
                    index: delay,
                    delay,
                    dvs: Some(*dvs),
                    failure: None,
                })
                // One attempt more could not be read.
                .chain([search::Attempt {
                    index: first + dvs.len() as u32,
                    delay: first + dvs.len() as u32,
                    dvs: None,
                    failure: Some("unread".into()),
                }])
                .collect();
            search::Report {
                schema_version: 1,
                game_id: Game::Yellow.id().into(),
                policy: String::new(),
                base_checkpoint: String::new(),
                target: None,
                target_met: false,
                stop_reason: String::new(),
                workers: 1,
                attempts,
                completed: dvs.len() as u32,
                distinct_outcomes: 0,
                duplicate_outcomes: 0,
                best: best.map(|at| search::Candidate {
                    attempt: first + at as u32,
                    delay: first + at as u32,
                    dvs: dvs[at],
                    checkpoint: "checkpoint-1".into(),
                    session: Some(copy.into()),
                    replay: None,
                }),
                frames: 0,
                elapsed_ms: 0,
                worker_failures: Vec::new(),
                admission: None,
                ledger: None,
            }
        };
        let second = Duration::from_secs(1);
        let mut batches = Batches::default();
        let one = batch(0, &[[0x11, 0x11], [0x99, 0x99]], "one");
        assert_eq!(batches.add(None, &one, second), None);
        // Better: the first batch's copy is beaten. One outcome repeats.
        let two = batch(3, &[[0x11, 0x11], [0xff, 0xf0]], "two");
        assert_eq!(batches.add(None, &two, second).as_deref(), Some("one"));
        // Worse: this batch's own copy goes, and so on a tie.
        for copy in ["three", "four"] {
            let first = batches.finished();
            let next = batch(first, &[[0xff, 0xf0]], copy);
            assert_eq!(batches.add(None, &next, second).as_deref(), Some(copy));
        }
        // Nothing readable changes nothing but the count.
        let none = batch(batches.finished(), &[], "none");
        assert_eq!(batches.add(None, &none, second), None);
        assert_eq!((batches.count, batches.time), (5, 5 * second));
        assert_eq!((batches.finished(), batches.readable), (11, 6));
        assert_eq!(batches.best.as_ref().unwrap().delay, 4);
        let next = batches.progress(None);
        assert_eq!(next.distinct_outcomes(), 3);
        assert_eq!(next.best().unwrap().0, 4);
        // The next batch counts its own attempts from zero.
        assert_eq!(next.finished.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_beaten_copy_stays_until_the_better_result_is_recorded() {
        let root = std::env::temp_dir().join(format!("pokebrute-beaten-{}", std::process::id()));
        let copy = root.join("copy");
        std::fs::create_dir_all(&copy).unwrap();
        let manifest = r#"{"schema_version":3,"session_id":"copy","game_id":"yellow-en-canonical","rom_sha256":"x","source_save":null,"parent":{"session_id":"p","checkpoint":"c","save_sha256":"s"}}"#;
        std::fs::write(copy.join("session.json"), manifest).unwrap();
        let receipt = starter_result::StarterResultReceipt::from_params(
            starter_result::StarterCandidateParams {
                session_id: "better",
                parent_session: "",
                candidate_checkpoint: "checkpoint-1",
                branch_session: None,
                game: Game::Yellow,
                engine: "mGBA",
                goal: "",
                delay: 1,
                dvs: Dvs::from_packed([0xff, 0xff]),
                attempts: 1,
                readable_attempts: 1,
                save_revision: 0,
            },
        );
        // A file where the session's folder should be stands in for a disk
        // that takes no more.
        let full = root.join("full");
        std::fs::write(&full, b"").unwrap();
        assert!(record(&full, &receipt, copy.to_str()).is_err());
        assert!(copy.is_dir());
        let session = root.join("session");
        record(&session, &receipt, copy.to_str()).unwrap();
        assert!(!copy.exists());
        assert!(starter_result::load(&session).unwrap().is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn take_control_during_control_ipc_invalidates_task_startup() {
        use std::sync::mpsc;

        let state = Arc::new(Mutex::new(State::new()));
        let start_gen = state.lock().unwrap().intent_generation;
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker_state = Arc::clone(&state);

        let handle = std::thread::spawn(move || {
            begin_with(
                |_owner| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok(ok_control_reply(9))
                },
                &worker_state,
                start_gen,
                "Co-player: grinding a level",
                "Starting.",
            )
        });

        entered_rx.recv().unwrap();
        {
            let mut guard = state.lock().unwrap();
            guard.owner = Owner::Manual;
            guard.bump_intent();
        }
        release_tx.send(()).unwrap();

        let begun = handle.join().unwrap().unwrap();
        assert!(begun.is_none());
        let guard = state.lock().unwrap();
        assert_eq!(guard.owner, Owner::Manual);
        assert!(!guard.task_running);
        drop(guard);
        assert_eq!(restore_owner_after_cancelled_begin(&state), Owner::Manual);
    }

    /// The whole path on the commercial ROM: search, press a pad button at the
    /// result, choose Not now, then keep the recorded result later.
    #[test]
    #[ignore = "Requires the private Crystal fixture, the native bridge, and a built pokebrute; see docs/development.md"]
    fn a_result_set_aside_can_be_kept_later() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let fixtures = root.join(".local/fixtures/crystal");
        let built = |name: &str, fallback: &str| {
            std::env::var_os(name).map_or_else(|| root.join(fallback), std::path::PathBuf::from)
        };
        let backend = built("POKEBRUTE_BACKEND", "build/native/libpokebrute_runtime.so");
        let program = built("POKEBRUTE_PROGRAM", "target/release/pokebrute");
        let scratch = std::env::temp_dir().join(format!("pokebrute-keep-{}", std::process::id()));
        let session = pokebrute::session::prepare(
            &fixtures.join("crystal.gbc"),
            Some(&fixtures.join("progress.sav")),
            &scratch,
        )
        .unwrap();
        let rom = std::fs::read(session.join("game.gb")).unwrap();
        let files = SessionFiles {
            session: &session,
            backend: &backend,
            rom: Some(&rom),
            program: &program,
        };
        let state = Arc::new(Mutex::new(State::new()));
        state.lock().unwrap().speed = 120;
        let mut client = Client::spawn(&program, &session, &backend).unwrap();
        let (mut pad, pad_keys) = TestPad::new();
        let request = HuntRequest {
            target: None,
            starter: search::CrystalStarter::Totodile,
            kanto: search::KantoStarter::Squirtle,
            attempts: 12,
            workers: 2,
            generation: state.lock().unwrap().intent_generation,
        };
        let answer = {
            let state = Arc::clone(&state);
            thread::spawn(move || {
                while !state.lock().unwrap().choosing {
                    assert!(state.lock().unwrap().panel != Some("play"), "ended early");
                    thread::sleep(Duration::from_millis(20));
                }
                pad_keys.store(B, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(300));
                pad_keys.store(0, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(100));
                let mut state = state.lock().unwrap();
                assert!(state.choosing, "the pad press ended the question");
                state.choice = Some(Choice::Later);
            })
        };
        state.lock().unwrap().panel = None;
        hunt(&mut client, &state, &mut pad, None, 0, &files, request).unwrap();
        answer.join().unwrap();
        let recorded = starter_result::load(&session).unwrap().unwrap();
        assert!(!recorded.kept);
        assert_eq!(pokebrute::session::branches_for(&session).unwrap().len(), 1);

        let generation = state.lock().unwrap().intent_generation;
        keep_recorded(&mut client, &state, &mut pad, None, 0, &files, generation).unwrap();
        let shown = state.lock().unwrap().activity.title.clone();
        assert_eq!(
            shown,
            "Your starter is yours",
            "{}",
            state.lock().unwrap().activity.text
        );
        assert!(starter_result::load(&session).unwrap().unwrap().kept);
        assert!(state.lock().unwrap().saved_starter.is_none());
        client.stop().unwrap();
        // A fresh opening of the session holds exactly the recorded starter.
        let reopened = pokebrute::session::Session::open(&session).unwrap();
        let saved = Game::Crystal.inspect_save(&reopened.save).unwrap();
        assert_eq!(saved.party.len(), 1);
        assert_eq!(saved.party[0].species_index, 158);
        assert_eq!(saved.party[0].dvs, recorded.dvs);
        // The search copy went only after that save was checked.
        assert!(
            pokebrute::session::branches_for(&session)
                .unwrap()
                .is_empty()
        );
        drop(reopened);
        std::fs::remove_dir_all(scratch).unwrap();
    }
}

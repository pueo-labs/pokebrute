mod audio;
mod fanout_view;
mod gamepad;
mod library;
mod notify;
pub(crate) mod replay;
mod show;
mod start;
mod story_view;
mod tasks;
mod theme;
mod view;

use pokebrute::{
    Result,
    client::Client,
    control::Owner,
    game::Game,
    observation::Observation,
    protocol::{Command, Reply, Segment},
    search,
    session::starter_result::StarterResultReceipt,
};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer,
    SharedString, Timer, TimerMode, VecModel,
};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use theme::ThemeKind;
use view::{App, SaveRow, StatBar, TaskOption, TeamMember};

/// Goal selected on the Let's Play start card (#158).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeGoal {
    NextBadge,
    Episode1Headbutt,
}

/// Value preference selected on the Let's Play start card (#158).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeValue {
    Safe,
    RareFinds,
    Fast,
}

/// Shared Let's Play preferences selected on `StartWindow` before opening a
/// session (read by `watch_episode_one` without modifying `src/main.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LetsPlayPrefs {
    pub goal: EpisodeGoal,
    pub value: EpisodeValue,
}

static LETS_PLAY_GOAL: AtomicU8 = AtomicU8::new(0);
static LETS_PLAY_VALUE: AtomicU8 = AtomicU8::new(0);

pub(crate) fn set_lets_play_prefs(goal: i32, value: i32) {
    LETS_PLAY_GOAL.store(goal.clamp(0, 1) as u8, Ordering::Relaxed);
    LETS_PLAY_VALUE.store(value.clamp(0, 2) as u8, Ordering::Relaxed);
}

pub(crate) fn lets_play_prefs() -> LetsPlayPrefs {
    let goal = match LETS_PLAY_GOAL.load(Ordering::Relaxed) {
        1 => EpisodeGoal::Episode1Headbutt,
        _ => EpisodeGoal::NextBadge,
    };
    let value = match LETS_PLAY_VALUE.load(Ordering::Relaxed) {
        1 => EpisodeValue::RareFinds,
        2 => EpisodeValue::Fast,
        _ => EpisodeValue::Safe,
    };
    LetsPlayPrefs { goal, value }
}

/// What the companion panel says about the current activity.
#[derive(Debug, Clone, Default, PartialEq)]
struct Activity {
    title: String,
    text: String,
    /// Fraction done and its caption.
    progress: Option<(f32, String)>,
    facts: Vec<String>,
    /// Label, value, and maximum for each bar.
    stats: Vec<(String, i32, i32)>,
    stats_title: String,
    /// Label of the running task's stop action.
    primary: String,
}

impl Activity {
    fn idle(title: &str, text: &str) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
            ..Self::default()
        }
    }
}

/// The player's answer to a search result. `Later` deletes nothing: the
/// result stays recorded and can be reviewed from Hand over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Keep,
    More,
    Later,
}

/// What the player chose in the starter search form.
#[derive(Debug, Clone)]
struct HuntRequest {
    target: Option<search::Target>,
    starter: search::CrystalStarter,
    /// The Red and Blue choice, from the same picker (fire, water, grass).
    kanto: search::KantoStarter,
    attempts: u32,
    workers: usize,
    nickname: String,
    generation: u64,
}

/// A running search's live counters for the panel.
struct HuntView {
    progress: Arc<search::Progress>,
    started: Instant,
    /// How long the batches before this one searched.
    prior_time: Duration,
    attempts: u32,
    shiny: bool,
    /// Only the best shiny, Attack 15: one in 65,536 instead of 8,192.
    perfect_shiny: bool,
    workers: usize,
    prior_finished: u32,
    prior_readable: u32,
    prior_unreadable: u32,
    batch: u32,
}

/// A party member as the team card shows it.
#[derive(Debug, Clone, PartialEq)]
struct Member {
    name: String,
    level: u8,
    hp: u16,
    max_hp: u16,
    shiny: bool,
}

struct State {
    owner: Owner,
    keys: u16,
    export: bool,
    closed: bool,
    finished: bool,
    force_close: bool,
    close_failed: bool,
    recovering: bool,
    acknowledge_recovery: bool,
    failed: bool,
    pixels: Option<Vec<u8>>,
    frame: u64,
    revision: Option<u64>,
    frame_received: Instant,
    /// Emulated frames per displayed frame: 1, 2, or 4.
    speed: u32,
    gamepads: usize,
    audio: String,
    /// The user asked the co-player to grind (tagged with the intent generation).
    task_requested: Option<u64>,
    /// Live Crystal Episode 1 watch was requested (#155).
    episode_requested: Option<u64>,
    /// Live Crystal Episode 1 watch is active; game keys stay ignored until T or Stop episode.
    episode_running: bool,
    /// A starter search the user asked to start (tagged with the intent generation).
    hunt_requested: Option<HuntRequest>,
    /// Monotonic counter incremented on user ownership/pause/close changes so an
    /// in-flight task startup cannot overwrite a newer user action.
    intent_generation: u64,
    /// The co-player holds the controller.
    task_running: bool,
    /// Panel to show next; the window also switches panels on its own.
    panel: Option<&'static str>,
    activity: Activity,
    /// The running search's counters, while its workers run.
    hunt: Option<HuntView>,
    choice: Option<Choice>,
    /// A search result waits for an answer. Nothing is being played, so game
    /// keys and pads do nothing until the player chooses.
    choosing: bool,
    /// The result shown is an earlier one, opened from Hand over.
    reviewing: bool,
    /// A starter search is active (live hunt, hit replay, or keep card).
    /// Game keys and gamepad buttons must not stop the hunt accidentally;
    /// only the explicit Stop button or pressing T takes control back.
    hunting: bool,
    /// Live starter-hunt show state (dot map, wall, replay caption, keep card).
    show: Option<show::ShowState>,
    /// Shared controls for the active 1x winning-attempt replay, when running.
    replay_control: Option<Arc<Mutex<show::WinningReplayState>>>,
    /// Active starter name shown on dot hover tooltips.
    hunt_species: String,
    /// Latest nickname typed in the pre-hunt setup or find keep-card.
    hunt_nickname: String,
    /// Keep the recorded result (tagged with the intent generation).
    keep_requested: Option<u64>,
    events: VecDeque<(Instant, String)>,
    /// None until the game shows a party.
    team: Option<Vec<Member>>,
    player: Option<String>,
    location: Option<String>,
    /// When and where the game last saved during this window.
    saved: Option<(Instant, Option<String>)>,
    /// The session holds no in-game save yet: a new game nobody saved in.
    unsaved: bool,
    /// The player has pressed a game key; the controls hint can go.
    input_seen: bool,
    /// The session's game, for game-specific readings such as growth curves.
    game: Option<Game>,
    /// What the running task is doing now, when it differs from its default.
    phrase: Option<String>,
    /// The lead's progress to its next level, when its growth curve is known.
    level_progress: Option<(f32, String)>,
    /// Co-play is running; its panel shows the lead's level progress.
    coplay: bool,
    theme: ThemeKind,
    saved_starter: Option<StarterResultReceipt>,
    /// A library reading is in progress on its own thread.
    library_loading: bool,
    /// A finished library reading the window has not shown yet.
    library: Option<library::Shown>,
    /// W3C-style flash limiter applied to the final displayed game frame.
    flash_limiter: pokebrute::flash::FlashLimiter,
    /// App-level reduced-motion toggle (tightens flash limit and disables transitions).
    reduced_motion: bool,
    /// Chrome-free 1080p local capture layout (connects to nothing).
    clean_capture: bool,
    /// Monotonic clock origin for rolling 1,000 ms flash limiter timestamps.
    render_clock: Instant,
    /// Crystal story view overlay (#155).
    story_open: bool,
    /// Fan-out and family tree overlay (#157).
    fanout_open: bool,
    story_presenter: story_view::StoryPresenter,
    story_context: pokebrute::skill::SkillContext,
    story_snapshot: story_view::StorySnapshot,
    story_dirty: bool,
    fanout_presenter: fanout_view::FanoutPresenter,
    fanout_dirty: bool,
    fanout_last_effect_count: usize,
    fanout_opened_at_ms: u64,
}

const PLAYING: &str =
    "Use the keyboard or a gamepad. Hand over when you want the co-player to take a turn.";

/// What the window says while the player has the controller. It promises no
/// co-player for a game whose memory is not read.
fn playing(game: Option<Game>) -> Activity {
    let text = if game.is_some_and(Game::gen3) {
        "Use the keyboard (Q is L, E is R) or a gamepad. The co-player cannot play this game yet."
    } else {
        PLAYING
    };
    Activity::idle("You're playing", text)
}

impl State {
    pub(crate) fn new() -> Self {
        Self {
            owner: Owner::Manual,
            keys: 0,
            export: false,
            closed: false,
            finished: false,
            force_close: false,
            close_failed: false,
            recovering: false,
            acknowledge_recovery: false,
            failed: false,
            pixels: None,
            frame: 0,
            revision: None,
            frame_received: Instant::now(),
            speed: 1,
            gamepads: 0,
            audio: String::new(),
            task_requested: None,
            episode_requested: None,
            episode_running: false,
            hunt_requested: None,
            intent_generation: 0,
            task_running: false,
            panel: None,
            activity: playing(None),
            hunt: None,
            choice: None,
            choosing: false,
            reviewing: false,
            hunting: false,
            show: None,
            replay_control: None,
            hunt_species: String::new(),
            hunt_nickname: String::new(),
            keep_requested: None,
            events: VecDeque::new(),
            team: None,
            player: None,
            location: None,
            saved: None,
            unsaved: false,
            input_seen: false,
            game: None,
            phrase: None,
            level_progress: None,
            coplay: false,
            theme: ThemeKind::Night,
            saved_starter: None,
            library_loading: false,
            library: None,
            flash_limiter: pokebrute::flash::FlashLimiter::new(),
            reduced_motion: false,
            clean_capture: false,
            render_clock: Instant::now(),
            story_open: false,
            fanout_open: false,
            story_presenter: story_view::StoryPresenter::new(),
            story_context: pokebrute::skill::SkillContext::default(),
            story_snapshot: story_view::StoryPresenter::demo_snapshot(),
            story_dirty: true,
            fanout_presenter: fanout_view::FanoutPresenter::demo_presenter(),
            fanout_dirty: true,
            fanout_last_effect_count: 0,
            fanout_opened_at_ms: 0,
        }
    }

    /// Record a user ownership or lifecycle change, invalidating any in-flight
    /// task startup from an older generation.
    fn bump_intent(&mut self) {
        self.intent_generation = self.intent_generation.wrapping_add(1);
    }

    /// Record an event for the timeline, keeping the most recent few.
    fn event(&mut self, text: &str) {
        self.events.push_front((Instant::now(), text.to_owned()));
        self.events.truncate(5);
    }

    /// Take team, player, and place from an observation. Unknown fields keep
    /// what was known.
    fn note(&mut self, observation: &Observation) {
        use pokebrute::observation::Scene;
        // Title screens and menus leave stale or default values in memory,
        // and right after power-on it holds whatever it holds: the scene is
        // then unknown, and map 0 is Pallet Town.
        if matches!(observation.scene, Scene::OutsideMap | Scene::Unknown) {
            return;
        }
        if let Some(lead) = observation.party.as_ref().and_then(|party| party.first())
            && self.game.is_some_and(Game::gen1)
            && let Some(experience) = lead.experience
            && let Some(fraction) =
                pokebrute::game::yellow_level_progress(lead.species_index, lead.level, experience)
        {
            self.level_progress = Some((
                fraction,
                format!(
                    "{} is {:.0}% of the way to Lv {}",
                    lead.species.as_deref().unwrap_or("The lead"),
                    (fraction * 100.0).floor(),
                    lead.level.saturating_add(1).min(100)
                ),
            ));
        }
        if let Some(party) = &observation.party {
            self.team = Some(
                party
                    .iter()
                    .map(|member| Member {
                        name: member
                            .species
                            .clone()
                            .unwrap_or_else(|| format!("#{}", member.species_index)),
                        level: member.level,
                        hp: member.hp,
                        max_hp: member.max_hp,
                        shiny: member.shiny == Some(true),
                    })
                    .collect(),
            );
        }
        // A battle someone else fights to show how, such as Oak's for
        // Pikachu, puts their name where the player's is.
        if let Some(player) = &observation.player
            && observation.scene != Scene::Battle
        {
            self.player = Some(player.name.clone());
        }
        if let Some(map) = observation
            .location
            .as_ref()
            .and_then(|location| location.map.as_deref())
        {
            self.location = Some(place(map));
        }
        if self.game == Some(Game::Crystal) {
            self.note_crystal_story(observation);
        }
    }

    /// Feed a live Crystal observation into `StoryPresenter`, replacing the
    /// `(DEMO DATA)` preview with real skills, campaign progress, pacing, and
    /// timeline markers (#155).
    fn note_crystal_story(&mut self, observation: &Observation) {
        let menu = pokebrute::skill::inspect_skills(observation, &self.story_context, None);
        let goal = pokebrute::skill::Milestone::HiveBadge;
        let choice = pokebrute::skill::choose_skill(
            goal,
            observation,
            &self.story_context.memory,
            &menu.offered,
        );
        let eval = observation.story_facts.as_ref().map(|facts| {
            pokebrute::campaign::evaluate_campaign(
                pokebrute::game::crystal_campaign::CRYSTAL_CAMPAIGN,
                facts,
            )
        });
        self.story_snapshot = self.story_presenter.update_from_observation(
            observation,
            goal,
            &self.story_context,
            &menu,
            choice.as_ref(),
            eval.as_ref(),
            1,
            0,
        );
        self.story_dirty = true;
    }

    /// Replace the fan-out presenter with a real persisted `fanout::LayerPlan`
    /// (`is_demo == false`), preserving calm and mute preferences (#157).
    fn load_fanout_plan(
        &mut self,
        plan: &pokebrute::fanout::LayerPlan,
        stake_line: String,
    ) -> Result<()> {
        let calm = self.reduced_motion;
        let muted = self.fanout_presenter.muted;
        let mut live = fanout_view::FanoutPresenter::from_layer_plan(plan, stake_line)?;
        live.calm = calm;
        live.muted = muted;
        self.fanout_presenter = live;
        self.fanout_dirty = true;
        self.fanout_last_effect_count = usize::MAX;
        Ok(())
    }

    /// A new save revision means the game saved; the first one seen is the
    /// save the session opened with.
    fn note_revision(&mut self, revision: u64) {
        if let Some(known) = self.revision
            && known != revision
        {
            self.saved = Some((Instant::now(), self.location.clone()));
            self.unsaved = false;
            let text = match &self.location {
                Some(place) => format!("Saved in game at {place}"),
                None => "Saved in game".to_owned(),
            };
            self.event(&text);
        }
        self.revision = Some(revision);
    }
}

/// "NEW_BARK_TOWN" as "New Bark Town"; possessive map names keep their
/// apostrophe.
fn place(map: &str) -> String {
    map.split('_')
        .map(|word| match word {
            "REDS" => "Red's".to_owned(),
            "BLUES" => "Blue's".to_owned(),
            "OAKS" => "Oak's".to_owned(),
            "ELMS" => "Elm's".to_owned(),
            "PLAYERS" => "Player's".to_owned(),
            _ if word.chars().any(|c| c.is_ascii_digit()) => word.to_owned(),
            _ => {
                let lower = word.to_lowercase();
                let mut letters = lower.chars();
                letters
                    .next()
                    .map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 16090 as "16,090".
fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn ago(since: Instant) -> String {
    match since.elapsed().as_secs() {
        0..60 => "just now".into(),
        seconds @ 60..3600 => format!("{} min ago", seconds / 60),
        seconds => format!("{} h ago", seconds / 3600),
    }
}

/// Tasks the co-player can take from here, with the reason when it cannot.
fn tasks(
    game: Game,
    team: Option<&[Member]>,
    saved_starter: Option<&StarterResultReceipt>,
) -> Vec<(String, String, bool)> {
    let has_team = team.is_some_and(|team| !team.is_empty());
    // An unknown team (the title screen) allows grinding: the task continues
    // the save and checks the party itself.
    let no_team = team.is_some_and(<[Member]>::is_empty);
    let grind = match (game, no_team) {
        (Game::Yellow | Game::Blue | Game::Red, false) => (
            "Walks to Route 1, battles with the best moves, heals at home, and stops one level up."
                .to_owned(),
            true,
        ),
        (Game::Yellow | Game::Blue | Game::Red, true) => {
            ("Needs a Pokémon first.".to_owned(), false)
        }
        (Game::Crystal | Game::LeafGreen | Game::Emerald, _) => (
            "Co-play routes are written for Red, Blue, and Yellow so far.".to_owned(),
            false,
        ),
    };
    let starter = if game == Game::LeafGreen {
        (
            "Not in this window yet. The command pokebrute starter-search does it from a new game."
                .to_owned(),
            false,
        )
    } else if game.gen3() {
        (format!("Not written for {} yet.", game.name()), false)
    } else if has_team {
        (
            "This game already has a Pokémon. Start from a new game (Yellow, Blue) or a save before the starter (Crystal).".to_owned(),
            false,
        )
    } else {
        match game {
            Game::Yellow => (
                "Tries many timings for Pikachu's hidden stats in background copies, then lets you keep the best.".to_owned(),
                true,
            ),
            Game::Crystal | Game::Blue | Game::Red | Game::LeafGreen | Game::Emerald => (
                "Tries many timings for the starter's hidden stats or a shiny in background copies, then lets you keep it.".to_owned(),
                true,
            ),
        }
    };
    let mut list = vec![
        ("Grind a level on Route 1".into(), grind.0, grind.1),
        ("Find a starter".into(), starter.0, starter.1),
    ];
    if game == Game::Crystal {
        list.push((
            "Watch Crystal Episode 1".into(),
            "Plays through Poke Balls, Zephyr, Old Rod, Hive Badge, and Headbutt with live story view (4x seen walking, 1x events). Only T or Stop episode ends it.".into(),
            true,
        ));
    }
    if let Some(saved) = saved_starter {
        list.push((
            "Review preserved starter".into(),
            format!(
                "Candidate from earlier search (timing {}, DVs {}/{}/{}/{}).",
                saved.delay,
                saved.dvs.attack,
                saved.dvs.defense,
                saved.dvs.speed,
                saved.dvs.special
            ),
            true,
        ));
    }
    list
}

/// Default output device name and sample rate.
pub fn output_device() -> Result<(String, u32)> {
    audio::probe_output()
}

/// Connected gamepad names. An initialisation failure is returned.
pub fn gamepad_names() -> Result<Vec<String>> {
    gamepad::list_names()
}

/// Open one session's window, paused at `checkpoint` if one is named.
pub fn run(session: &Path, backend: &Path, checkpoint: Option<&str>) -> Result<()> {
    pokebrute::session::require_session(session)?;
    select_renderer()?;
    play(session, backend, ThemeKind::Night, checkpoint)
}

/// Open the Library start screen on the sessions in `root`, then the window
/// of the session the player opens there.
pub fn start(root: &Path, backend: &Path) -> Result<()> {
    select_renderer()?;
    match start::choose(root)? {
        Some((session, theme)) => play(&session, backend, theme, None),
        None => Ok(()),
    }
}

/// Open the replay window for a verified proof recording.
pub fn replay(proof: &Path, rom: &Path, backend: &Path) -> Result<()> {
    select_renderer()?;
    replay::run(proof, rom, backend)
}

fn select_renderer() -> Result<()> {
    // Select the only renderer in this experimental build explicitly.
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()?;
    // Linux desktops identify a window by this ID. Without it the ID is empty.
    slint::set_xdg_app_id("pokebrute")?;
    Ok(())
}

fn play(session: &Path, backend: &Path, theme: ThemeKind, checkpoint: Option<&str>) -> Result<()> {
    // The worker and the supervisor keep the path as it was given. Only the
    // library compares it with the folders it lists, so only that gets the
    // canonical form.
    let listed_as = &pokebrute::session::require_session(session)?;
    let app = App::new()?;
    theme::apply(&app, theme);
    // The game comes from the session manifest; the worker validates it again.
    let manifest: pokebrute::session::Manifest =
        pokebrute::game::read_json(&session.join("session.json"), 16384, "session manifest")?;
    let game = Game::from_id(&manifest.game_id).ok_or("Unsupported session game")?;
    // Only Crystal shows shiny Pokémon; Crystal and Blue offer three starters.
    app.set_shiny_supported(game == Game::Crystal);
    app.set_tasks_supported(!game.gen3());
    app.set_choose_starter(matches!(game, Game::Crystal | Game::Blue | Game::Red));
    app.set_kanto_starters(game.red_or_blue());
    app.set_nickname_note(
        if game == Game::Crystal {
            "Crystal: typed on the game's keyboard after the roll. Blank keeps the default name."
        } else {
            "Optional nickname field; blank keeps the game's default name."
        }
        .into(),
    );
    let state = Arc::new(Mutex::new(State::new()));
    {
        let mut state = state.lock().unwrap();
        state.game = Some(game);
        state.activity = playing(state.game);
        state.theme = theme;
        // Unread, the worker says why the session does not open.
        state.unsaved =
            pokebrute::game::read_bounded(&session.join("working.sav"), game.save_bytes(), "save")
                .is_ok_and(|save| game.inspect_save(&save).is_err());
    }
    // The stream stays on this thread; the supervisor only feeds its queue.
    let (_output, sink) = match audio::Output::start() {
        Ok((output, sink)) => {
            state.lock().unwrap().audio = format!("Audio {} Hz", output.rate);
            let rate = output.rate;
            (Some(output), Some((rate, sink)))
        }
        Err(error) => {
            state.lock().unwrap().audio = format!("Audio unavailable: {error}");
            (None, None)
        }
    };
    connect(&app, &state, game, listed_as);
    let supervisor = {
        let state = Arc::clone(&state);
        let session = session.to_owned();
        let backend = backend.to_owned();
        let checkpoint = checkpoint.map(str::to_owned);
        thread::spawn(move || {
            if let Err(error) = supervise(&state, &session, &backend, sink, checkpoint.as_deref()) {
                let mut state = state.lock().unwrap();
                state.owner = Owner::Paused;
                state.failed = true;
                state.task_running = false;
                state.hunt = None;
                state.panel = Some("play");
                state.activity = Activity::idle(
                    "Session stopped",
                    &format!("{error}. Saved progress stays in its revisions."),
                );
            }
        })
    };
    let timer = Timer::default();
    {
        let weak = app.as_weak();
        let state = Arc::clone(&state);
        let mut shown = Shown::default();
        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let mut state = state.lock().unwrap();
            if state.finished {
                drop(state);
                if let Err(error) = slint::quit_event_loop() {
                    eprintln!("Could not close window: {error}");
                }
                return;
            }
            render(&app, &mut state, game, &mut shown);
        });
    }
    app.invoke_focus_game();
    let result = app.run();
    state.lock().unwrap().closed = true;
    supervisor
        .join()
        .map_err(|_| "Session supervisor panicked")?;
    result?;
    Ok(())
}

/// Wire window callbacks to the shared state.
/// Clears the reading flag when the reading thread ends, however it ends,
/// so one failed reading does not block every later one.
struct LibraryReading(Arc<Mutex<State>>);

impl Drop for LibraryReading {
    fn drop(&mut self) {
        // A poisoned lock still holds the flag.
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.library_loading = false;
    }
}

/// Start one reading of the saved games for the Library screen, unless one
/// is already running. What was shown before is replaced at once by a
/// reading line, so an earlier count is never shown as the current one.
fn read_library(state: &Arc<Mutex<State>>, session: &Path) -> Option<thread::JoinHandle<()>> {
    {
        let mut state = state.lock().unwrap();
        if state.library_loading {
            return None;
        }
        state.library_loading = true;
        state.library = Some(library::Shown {
            dex: vec!["Reading the saved revisions.".into()],
            saves: Vec::new(),
        });
    }
    // Reading and hashing the saved revisions happens off the window
    // thread and without the state lock.
    let reading = LibraryReading(Arc::clone(state));
    let session = session.to_owned();
    Some(thread::spawn(move || {
        let root = session.parent().unwrap_or(&session);
        let shown = match pokebrute::session::library::list(root) {
            Ok(listed) => library::shown(&listed, &session, std::time::SystemTime::now(), place),
            Err(error) => library::Shown {
                dex: vec![format!("The saved games could not be listed: {error}")],
                saves: Vec::new(),
            },
        };
        reading.0.lock().unwrap().library = Some(shown);
    }))
}

/// A press on one of the result's buttons. A running search reads `choice`.
/// An earlier result, opened from Hand over with no search running, is
/// answered here.
fn answer(state: &mut State, choice: Choice) {
    if state.choosing {
        state.choice = Some(choice);
        return;
    }
    if !state.reviewing || state.task_running {
        return;
    }
    state.reviewing = false;
    match choice {
        Choice::Keep => state.keep_requested = Some(state.intent_generation),
        Choice::More => state.panel = Some("search-setup"),
        Choice::Later => {
            state.panel = Some("play");
            state.activity = playing(state.game);
        }
    }
}

/// Validate the editable Keep Card nickname before committing `Choice::Keep`,
/// so an invalid edit leaves the Keep Card open instead of stopping the hunt.
fn try_keep_result(state: &mut State, raw_nickname: &str) {
    match show::sanitize_nickname(raw_nickname) {
        Ok(clean) => {
            state.hunt_nickname = clean;
            state
                .activity
                .facts
                .retain(|fact| !fact.starts_with("Invalid nickname:"));
            answer(state, Choice::Keep);
        }
        Err(error) => {
            let line = format!("Invalid nickname: {error}");
            state
                .activity
                .facts
                .retain(|fact| !fact.starts_with("Invalid nickname:"));
            state.activity.facts.push(line);
        }
    }
}

fn handle_toggle_story_view(state: &mut State) {
    state.story_open = !state.story_open;
    if state.story_open {
        state.fanout_open = false;
        state.story_dirty = true;
    }
}

fn handle_toggle_fanout_view(state: &mut State) {
    state.fanout_open = !state.fanout_open;
    if state.fanout_open {
        state.story_open = false;
        state.fanout_dirty = true;
        state.fanout_opened_at_ms = state.render_clock.elapsed().as_millis() as u64;
        state.fanout_last_effect_count = usize::MAX;
    }
}

fn handle_toggle_fanout_mute(state: &mut State) {
    state.fanout_presenter.muted = !state.fanout_presenter.muted;
    state.fanout_dirty = true;
}

fn handle_pick_fanout_winner(state: &mut State, index: i32) {
    if index >= 0 && state.fanout_presenter.pick_winner(index as usize).is_some() {
        state.fanout_dirty = true;
    }
}

fn handle_open_set_aside(state: &mut State) {
    let target = state
        .fanout_presenter
        .tree
        .set_aside_runs()
        .into_iter()
        .find(|node| node.is_openable())
        .map(|node| node.id.clone());
    if let Some(id) = target
        && let Ok(branch) = state.fanout_presenter.open_set_aside(&id)
    {
        let msg = format!("Opened set-aside branch: {}", branch.name);
        state.events.push_front((Instant::now(), msg));
        state.fanout_dirty = true;
    }
}

fn handle_takeover_key(state: &mut State) {
    state.bump_intent();
    if state.task_running || state.hunting || state.episode_running {
        state.owner = Owner::Manual;
    }
}

fn handle_key_input(state: &mut State, keys: i32, down: bool) {
    // During the starter hunt show, Episode 1 watch, or result choice, stray
    // game keys must never stop the show or dismiss a find. Only the explicit
    // Stop button or pressing T takes control back.
    if state.choosing || state.hunting || state.episode_running {
        return;
    }
    state.input_seen = true;
    if down {
        state.bump_intent();
    }
    if down && state.task_running {
        // Any key takes the controller back immediately.
        state.owner = Owner::Manual;
    }
    if state.failed || state.closed || state.owner != Owner::Manual {
        return;
    }
    if down {
        state.keys |= keys as u16;
    } else {
        state.keys &= !(keys as u16);
    }
}

fn connect(app: &App, state: &Arc<Mutex<State>>, game: Game, session: &Path) {
    let shared = |f: fn(&mut State)| {
        let state = Arc::clone(state);
        move || f(&mut state.lock().unwrap())
    };
    app.on_cycle_speed(shared(|state| {
        state.speed = match state.speed {
            1 => 2,
            2 => 4,
            _ => 1,
        };
    }));
    app.on_toggle_pause(shared(|state| {
        if state.recovering {
            state.acknowledge_recovery = true;
        }
        state.owner = if state.owner == Owner::Paused {
            Owner::Manual
        } else {
            Owner::Paused
        };
        state.bump_intent();
        state.keys = 0;
    }));
    app.on_take_control(shared(|state| {
        state.bump_intent();
        if state.task_running {
            state.owner = Owner::Manual;
        }
    }));
    app.on_takeover_key(shared(handle_takeover_key));
    app.on_toggle_flash_limiter(shared(|state| {
        let next = !state.flash_limiter.enabled();
        state.flash_limiter.set_enabled(next);
    }));
    app.on_toggle_reduced_motion(shared(|state| {
        state.reduced_motion = !state.reduced_motion;
        state.flash_limiter.set_reduced_motion(state.reduced_motion);
        state.fanout_presenter.calm = state.reduced_motion;
        state.fanout_dirty = true;
    }));
    app.on_toggle_story_view(shared(handle_toggle_story_view));
    {
        let state = Arc::clone(state);
        let plan_path = session.join("fanout-plan.json");
        app.on_toggle_fanout_view(move || {
            let loaded = if plan_path.exists() {
                pokebrute::fanout::read_layer_plan(&plan_path).ok()
            } else {
                None
            };
            let mut state = state.lock().unwrap();
            if let Some(plan) = loaded.as_ref() {
                let stake = format!("AT STAKE: layer {} checkpoint", plan.layer);
                let _ = state.load_fanout_plan(plan, stake);
            }
            handle_toggle_fanout_view(&mut state);
        });
    }
    app.on_toggle_fanout_mute(shared(handle_toggle_fanout_mute));
    {
        let state = Arc::clone(state);
        app.on_pick_fanout_winner(move |index| {
            handle_pick_fanout_winner(&mut state.lock().unwrap(), index);
        });
    }
    app.on_open_set_aside_branch(shared(handle_open_set_aside));
    {
        let weak = app.as_weak();
        let state = Arc::clone(state);
        app.on_toggle_clean_capture(move || {
            let clean = {
                let mut state = state.lock().unwrap();
                state.clean_capture = !state.clean_capture;
                state.clean_capture
            };
            if let Some(app) = weak.upgrade() {
                app.set_clean_capture(clean);
                let (w, h) = if clean {
                    (1920u32, 1080u32)
                } else {
                    (1120u32, 700u32)
                };
                app.window()
                    .set_size(slint::LogicalSize::new(w as f32, h as f32));
            }
        });
    }
    {
        let state = Arc::clone(state);
        app.on_set_show_view(move |index| {
            let mut state = state.lock().unwrap();
            if let Some(show) = state.show.as_mut() {
                show.set_view(show::ShowView::from_index(index));
            }
        });
    }
    {
        let state = Arc::clone(state);
        app.on_set_show_wall_size(move |index| {
            let mut state = state.lock().unwrap();
            if let Some(show) = state.show.as_mut() {
                show.set_wall_size(show::WallSize::from_index(index));
            }
        });
    }
    {
        let state = Arc::clone(state);
        app.on_show_inspect(move |nx, ny| {
            let mut state = state.lock().unwrap();
            let species = state.hunt_species.clone();
            if let Some(show) = state.show.as_mut() {
                show.hover_text = show
                    .dot_map
                    .inspect_at(nx, ny, &species)
                    .unwrap_or_else(|| {
                        "Point at any dot to see which starter and try it was.".into()
                    });
            }
        });
    }
    {
        let state = Arc::clone(state);
        app.on_toggle_replay_pause(move || {
            let control = state.lock().unwrap().replay_control.clone();
            if let Some(control) = control {
                let mut replay = control.lock().unwrap();
                if !(replay.finished && replay.paused) {
                    replay.paused = !replay.paused;
                }
            }
        });
    }
    {
        let state = Arc::clone(state);
        app.on_cycle_replay_speed(move || {
            let control = state.lock().unwrap().replay_control.clone();
            if let Some(control) = control {
                let mut replay = control.lock().unwrap();
                replay.speed = replay.speed.cycle();
            }
        });
    }
    {
        let state = Arc::clone(state);
        let weak = app.as_weak();
        app.on_keep_result(move || {
            let mut state = state.lock().unwrap();
            let raw = weak
                .upgrade()
                .map(|app| app.get_hunt_nickname().to_string())
                .unwrap_or_else(|| state.hunt_nickname.clone());
            try_keep_result(&mut state, &raw);
        });
    }
    app.on_search_more(shared(|state| answer(state, Choice::More)));
    app.on_later_result(shared(|state| answer(state, Choice::Later)));
    app.on_force_close(shared(|state| {
        state.force_close = true;
        state.closed = true;
        state.bump_intent();
    }));
    app.on_release_keys(shared(|state| state.keys = 0));
    app.on_export_save(shared(|state| state.export = true));
    app.set_library_cartridge(ModelRc::new(VecModel::from(
        library::CARTRIDGE
            .iter()
            .map(|line| SharedString::from(*line))
            .collect::<Vec<_>>(),
    )));
    {
        let state = Arc::clone(state);
        let session = session.to_owned();
        app.on_open_library(move || {
            read_library(&state, &session);
        });
    }
    {
        let state = Arc::clone(state);
        app.on_key_input(move |keys, down| {
            handle_key_input(&mut state.lock().unwrap(), keys, down);
        });
    }
    {
        let weak = app.as_weak();
        let state = Arc::clone(state);
        app.on_cycle_theme(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let mut state = state.lock().unwrap();
            let theme = state.theme.next();
            state.theme = theme;
            if let Some(show) = state.show.as_mut() {
                show.set_theme(theme);
            }
            theme::apply(&app, theme);
        });
    }
    {
        let state = Arc::clone(state);
        let weak = app.as_weak();
        app.on_choose_task(move |index| {
            let mut state = state.lock().unwrap();
            let options = tasks(game, state.team.as_deref(), state.saved_starter.as_ref());
            let available = usize::try_from(index)
                .ok()
                .and_then(|index| options.get(index))
                .is_some_and(|option| option.2);
            if !available || state.task_running || state.failed || state.recovering {
                return;
            }
            let Some(title) = usize::try_from(index)
                .ok()
                .and_then(|idx| options.get(idx))
                .map(|option| option.0.as_str())
            else {
                return;
            };
            match title {
                "Grind a level on Route 1" => state.task_requested = Some(state.intent_generation),
                "Find a starter" => {
                    if let Some(app) = weak.upgrade() {
                        app.set_panel("search-setup".into());
                    }
                }
                "Watch Crystal Episode 1" => {
                    state.episode_requested = Some(state.intent_generation);
                }
                "Review preserved starter" => {
                    if let Some(saved) = state.saved_starter.clone() {
                        state.panel = Some("result");
                        state.reviewing = true;
                        let name = match game {
                            Game::Yellow => "Pikachu",
                            _ => "Starter",
                        };
                        state.activity = Activity {
                            title: if saved.shiny {
                                format!("A shiny {name}")
                            } else {
                                format!("Preserved {name}")
                            },
                            text: format!(
                                "Found after {} attempts (timing {}).",
                                thousands(saved.attempts),
                                thousands(u64::from(saved.delay))
                            ),
                            stats: tasks::stat_bars(&saved.dvs),
                            stats_title: "DVS, 15 IS THE MAXIMUM".into(),
                            facts: vec![
                                "Candidate from earlier search preserved in this session.".into(),
                                "Keep it replays this attempt and saves it in your game.".into(),
                                "Not now leaves it recorded here.".into(),
                            ],
                            primary: "Keep it in my game".into(),
                            ..Activity::default()
                        };
                        if let Some(app) = weak.upgrade() {
                            app.set_panel("result".into());
                        }
                    }
                }
                _ => {}
            }
        });
    }
    {
        let state = Arc::clone(state);
        let weak = app.as_weak();
        app.on_start_hunt(move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            // The last budget is "Until found": every delay the search tries.
            const BUDGETS: [u32; 4] = [500, 5_000, 50_000, search::MAX_ATTEMPTS];
            // The first goal is the game's perfect starter; the search stops
            // when it is found, so the default budget is the largest.
            let target = match (game == Game::Crystal, app.get_hunt_target()) {
                (_, 0) => Some(search::Target::perfect(game)),
                (true, 1) => Some(search::Target {
                    attack: 0,
                    defense: 0,
                    speed: 0,
                    special: 0,
                    shiny: true,
                }),
                _ => None,
            };
            let starter = match app.get_hunt_starter() {
                1 => search::CrystalStarter::Totodile,
                2 => search::CrystalStarter::Chikorita,
                _ => search::CrystalStarter::Cyndaquil,
            };
            let kanto = match app.get_hunt_starter() {
                1 => search::KantoStarter::Squirtle,
                2 => search::KantoStarter::Bulbasaur,
                _ => search::KantoStarter::Charmander,
            };
            let attempts = usize::try_from(app.get_hunt_budget())
                .ok()
                .and_then(|index| BUDGETS.get(index).copied())
                .unwrap_or(BUDGETS[1]);
            let workers = usize::try_from(app.get_hunt_workers().clamp(1, 16)).unwrap_or(1);
            let nickname = app.get_hunt_nickname().trim().to_owned();
            if let Err(error) = show::sanitize_nickname(&nickname) {
                let mut state = state.lock().unwrap();
                state.activity = Activity::idle("Check the nickname", &error.to_string());
                state.panel = Some("search-setup");
                return;
            }
            let mut state = state.lock().unwrap();
            if !state.task_running && !state.failed && !state.recovering && !state.closed {
                let generation = state.intent_generation;
                state.hunt_nickname = nickname.clone();
                state.hunt_requested = Some(HuntRequest {
                    target,
                    starter,
                    kanto,
                    attempts,
                    workers,
                    nickname,
                    generation,
                });
            }
        });
    }
    {
        let state = Arc::clone(state);
        app.window().on_close_requested(move || {
            let mut state = state.lock().unwrap();
            if state.failed {
                return CloseRequestResponse::HideWindow;
            }
            state.closed = true;
            state.keys = 0;
            state.activity = Activity::idle("Closing", "Preserving saved progress before closing.");
            CloseRequestResponse::KeepWindowShown
        });
    }
}

/// Models last pushed to the window, so they are rebuilt only on change.
#[derive(Default)]
struct Shown {
    team: Option<Vec<Member>>,
    activity: Option<Activity>,
    events: Vec<String>,
    tasks: Vec<(String, String, bool)>,
}

fn strings(items: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        items.iter().map(SharedString::from).collect::<Vec<_>>(),
    ))
}

/// The panel's view of a running search.
fn search_activity(hunt: &HuntView, title: &str) -> Activity {
    let batch_finished = hunt.progress.finished.load(Ordering::Relaxed);
    let total_finished = hunt.prior_finished + batch_finished;
    let readable_batch = hunt.progress.readable.load(Ordering::Relaxed);
    let total_readable = hunt.prior_readable + readable_batch;
    let unreadable_batch =
        if readable_batch == 0 && batch_finished > 0 && hunt.progress.best().is_none() {
            batch_finished
        } else {
            hunt.progress.unreadable.load(Ordering::Relaxed)
        };
    let total_unreadable = hunt.prior_unreadable + unreadable_batch;
    let distinct = hunt.progress.distinct_outcomes();

    let time = hunt.prior_time + hunt.started.elapsed();
    let rate = f64::from(total_finished) / time.as_secs_f64().max(0.001);
    let mut facts = vec![format!(
        "{rate:.1} attempts per second with {} background copies (up to {}).",
        hunt.progress.workers.load(Ordering::Relaxed),
        hunt.workers
    )];
    if hunt.shiny {
        let target = if hunt.perfect_shiny {
            Some(search::Target::perfect(Game::Crystal))
        } else {
            Some(search::Target {
                attack: 0,
                defense: 0,
                speed: 0,
                special: 0,
                shiny: true,
            })
        };
        if let Some((odds, what)) = show::odds_denominator(target, Game::Crystal) {
            let label = thousands(odds);
            if total_readable > 0 {
                let chance = show::cumulative_odds(u64::from(total_readable), odds);
                facts.push(format!(
                    "Game-rule baseline: 1 in {label} per attempt. Assuming independent uniform trials, {} readable attempts would find {what} in {:.0}% of searches; timings may not be independent.",
                    thousands(u64::from(total_readable)),
                    100.0 * chance
                ));
            } else {
                facts.push(format!(
                    "Game-rule baseline: 1 in {label} per attempt. Unreadable attempts are not confirmed non-shinies."
                ));
            }
        }
    }
    if total_unreadable > 0 {
        facts.push(format!(
            "Observed: {} readable ({} distinct DV outcomes), {} unreadable.",
            thousands(u64::from(total_readable)),
            thousands(distinct as u64),
            thousands(u64::from(total_unreadable)),
        ));
    } else if total_readable > 0 {
        facts.push(format!(
            "Observed: {} readable candidates with {} distinct DV outcomes.",
            thousands(u64::from(total_readable)),
            thousands(distinct as u64),
        ));
    }
    if hunt.batch > 1 {
        facts.push(format!(
            "Batch {}: {} of {} attempts this batch; {} total finished across batches.",
            hunt.batch,
            thousands(u64::from(batch_finished)),
            thousands(u64::from(hunt.attempts)),
            thousands(u64::from(total_finished)),
        ));
    }
    let (stats, stats_title) = match hunt.progress.best() {
        Some((delay, dvs)) => (
            tasks::stat_bars(&dvs),
            format!(
                "BEST SO FAR, ATTEMPT {}{}",
                thousands(u64::from(delay)),
                if pokebrute::game::gen2_shiny(&dvs) && hunt.shiny {
                    ", SHINY"
                } else {
                    ""
                }
            ),
        ),
        None => (Vec::new(), String::new()),
    };
    // A batch can end early, when it meets the target.
    let total_budget = hunt.prior_finished.saturating_add(hunt.attempts);
    let (progress_fraction, progress_label) = if hunt.batch > 1 {
        (
            total_finished as f32 / total_budget.max(1) as f32,
            format!(
                "{} of {} attempts (batch {})",
                thousands(u64::from(total_finished)),
                thousands(u64::from(total_budget)),
                hunt.batch
            ),
        )
    } else {
        (
            total_finished as f32 / hunt.attempts.max(1) as f32,
            format!(
                "{} of {} attempts",
                thousands(u64::from(total_finished)),
                thousands(u64::from(hunt.attempts))
            ),
        )
    };
    Activity {
        title: title.to_owned(),
        text: "Background copies of your game are trying different timings. Press Stop search or T to end it; game keys do not stop the hunt.".into(),
        progress: Some((progress_fraction, progress_label)),
        facts,
        stats,
        stats_title,
        primary: "Stop search".into(),
    }
}

fn render(app: &App, state: &mut State, game: Game, shown: &mut Shown) {
    let ts_ms = state.render_clock.elapsed().as_millis() as u64;
    if let Some(mut pixels) = state.pixels.take() {
        let (width, height) = game.platform().screen();
        state
            .flash_limiter
            .process(&mut pixels, width as u32, height as u32, ts_ms);
        let buffer =
            SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&pixels, width as u32, height as u32);
        app.set_game_image(Image::from_rgba8(buffer));
    }
    app.set_flash_limiter_enabled(state.flash_limiter.enabled());
    app.set_reduced_motion(state.reduced_motion);
    app.set_clean_capture(state.clean_capture);
    app.set_flashes_limited(state.flash_limiter.total_limited().min(i32::MAX as u64) as i32);
    app.set_story_open(state.story_open);
    app.set_fanout_open(state.fanout_open);
    app.set_fanout_muted(state.fanout_presenter.muted);
    if state.story_open && !state.clean_capture && state.story_dirty {
        let palette = show::ShowPalette::for_theme(state.theme);
        let rgba = story_view::render_story_board(&state.story_snapshot, 1280, 720, &palette);
        let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, 1280, 720);
        app.set_story_image(Image::from_rgba8(buffer));
        app.set_story_summary_text(
            format!(
                "{} | Pace: {} ({}) | {}",
                state.story_snapshot.goal_title,
                state.story_snapshot.pace.speed.label(),
                state.story_snapshot.pace.reason,
                state.story_snapshot.losses_line
            )
            .into(),
        );
        state.story_dirty = false;
    }
    if state.fanout_open && !state.clean_capture {
        let rel_ms = ts_ms.saturating_sub(state.fanout_opened_at_ms);
        let effect_count = state
            .fanout_presenter
            .effects
            .visible_at(
                rel_ms,
                state.fanout_presenter.calm,
                state.fanout_presenter.muted,
            )
            .len();
        if state.fanout_dirty || effect_count != state.fanout_last_effect_count {
            let palette = show::ShowPalette::for_theme(state.theme);
            let rgba = fanout_view::render_fanout_board(
                &state.fanout_presenter,
                rel_ms,
                1280,
                720,
                &palette,
            );
            let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, 1280, 720);
            app.set_fanout_image(Image::from_rgba8(buffer));
            app.set_fanout_summary_text(state.fanout_presenter.summary_line().into());
            let branches: Vec<String> = state
                .fanout_presenter
                .stage
                .branches
                .iter()
                .map(|b| b.name.clone())
                .collect();
            app.set_fanout_branches(strings(&branches));
            state.fanout_dirty = false;
            state.fanout_last_effect_count = effect_count;
        }
    }
    if let Some(hunt) = state.hunt.as_ref() {
        let progress = Arc::clone(&hunt.progress);
        if let Some(show) = state.show.as_mut() {
            show.absorb_dots(&progress);
            show.absorb_wall();
        }
    }
    let total_tries = state
        .hunt
        .as_ref()
        .map(|hunt| u64::from(hunt.prior_finished + hunt.progress.finished.load(Ordering::Relaxed)))
        .or_else(|| state.show.as_ref().map(|show| show.dot_map.total_plotted))
        .unwrap_or(0);
    if let Some(replay_control) = state.replay_control.clone() {
        let mut replay = replay_control.lock().unwrap();
        let pixels = replay.pixels.take();
        let caption = replay.caption();
        let badge = replay.mode_badge();
        let paused = replay.paused;
        let speed = replay.speed;
        drop(replay);
        if let Some(mut pixels) = pixels {
            let (width, height) = game.platform().screen();
            state
                .flash_limiter
                .process(&mut pixels, width as u32, height as u32, ts_ms);
            let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &pixels,
                width as u32,
                height as u32,
            );
            app.set_game_image(Image::from_rgba8_premultiplied(buffer));
        }
        if let Some(show) = state.show.as_mut() {
            show.replay_caption = caption;
            show.replay_badge = badge;
            show.replay_paused = paused;
            show.replay_speed = speed;
        }
    }
    if let Some(show) = state.show.as_mut() {
        app.set_show_active(show.active);
        app.set_show_view(show.view.index());
        app.set_show_wall_size(show.wall.size().index());
        let phase_code = match show.phase {
            show::ShowPhase::Idle => 0,
            show::ShowPhase::Hunting => 1,
            show::ShowPhase::Replay => 2,
            show::ShowPhase::KeepCard => 3,
        };
        app.set_show_phase(phase_code);
        app.set_show_hover_text(show.hover_text.clone().into());
        app.set_show_wall_label(show.wall_label(total_tries).into());
        app.set_show_replay_badge(show.replay_badge.into());
        app.set_show_replay_caption(show.replay_caption.clone().into());
        app.set_show_replay_paused(show.replay_paused);
        app.set_show_replay_speed(show.replay_speed.label().into());
        if let Some(card) = &show.keep_card {
            let title = if card.shiny {
                format!("A shiny {}!", card.species)
            } else if card.target_met {
                format!("{} found!", card.species)
            } else {
                format!("Best {} found", card.species)
            };
            app.set_show_celebration_title(title.into());
            app.set_show_celebration_subtitle(
                format!(
                    "{}  |  {} tries  |  {}  |  {}",
                    card.rarity,
                    thousands(card.tries),
                    show::format_duration(card.elapsed),
                    card.hand_estimate
                )
                .into(),
            );
        }
        let misses: Vec<String> = show
            .dot_map
            .near_misses
            .iter()
            .map(|miss| {
                format!(
                    "#{}: {}/{}/{}/{} - {}",
                    thousands(u64::from(miss.delay)),
                    miss.dvs.attack,
                    miss.dvs.defense,
                    miss.dvs.speed,
                    miss.dvs.special,
                    miss.reason
                )
            })
            .collect();
        app.set_show_near_misses(strings(&misses));
        if show.phase == show::ShowPhase::Hunting {
            match show.view {
                show::ShowView::DotMap => {
                    let w = show.dot_map.width();
                    let h = show.dot_map.height();
                    if let Some(pixels) = show.dot_map.pixels_if_dirty() {
                        let buffer =
                            SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, w, h);
                        app.set_show_dot_image(Image::from_rgba8(buffer));
                    }
                }
                show::ShowView::Wall => {
                    if show.wall.take_dirty() {
                        let layout = show.wall.layout();
                        let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                            show.wall.pixels(),
                            layout.width,
                            layout.height,
                        );
                        app.set_show_wall_image(Image::from_rgba8_premultiplied(buffer));
                    }
                }
            }
        }
    } else {
        app.set_show_active(false);
        app.set_show_phase(0);
    }
    if let Some(panel) = state.panel.take() {
        app.set_panel(panel.into());
    }
    if let Some(shown) = state.library.take() {
        app.set_library_dex(ModelRc::new(VecModel::from(
            shown
                .dex
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )));
        app.set_library_saves(ModelRc::new(VecModel::from(
            shown
                .saves
                .into_iter()
                .map(|(title, detail)| SaveRow {
                    title: title.into(),
                    detail: detail.into(),
                })
                .collect::<Vec<_>>(),
        )));
    }
    let mut line = vec![game.name().to_owned()];
    line.extend(state.player.clone());
    line.extend(state.location.clone());
    app.set_game_line(line.join("  \u{b7}  ").into());
    let (save_line, warning) = match &state.saved {
        Some((when, place)) => {
            let stale = when.elapsed() > Duration::from_secs(15 * 60);
            let place = place
                .as_ref()
                .map(|place| format!(" at {place}"))
                .unwrap_or_default();
            (
                format!("Saved in game {}{place}", ago(*when)),
                stale && state.owner == Owner::Manual,
            )
        }
        None if state.unsaved => (
            "This game has not been saved yet. Save inside the game to keep your progress."
                .to_owned(),
            false,
        ),
        None => (
            "Playing from your last in-game save. Save inside the game to keep new progress."
                .to_owned(),
            false,
        ),
    };
    app.set_save_line(save_line.into());
    app.set_save_warning(warning);
    let (kind, owner) = if state.failed {
        (3, "Stopped")
    } else {
        match state.owner {
            Owner::Manual => (0, "You"),
            Owner::Agent => (1, "Co-player"),
            Owner::Paused => (2, "Paused"),
        }
    };
    app.set_owner_kind(kind);
    app.set_owner_text(owner.into());
    app.set_speed_text(format!("{}x", state.speed).into());
    app.set_failed(state.failed);
    app.set_closing(state.closed);
    app.set_close_failed(state.close_failed);
    app.set_recovering(state.recovering);
    app.set_show_hint(!state.input_seen);

    if shown.team.as_ref() != state.team.as_ref() || shown.team.is_none() {
        let members: Vec<TeamMember> = state
            .team
            .iter()
            .flatten()
            .map(|member| TeamMember {
                name: member.name.clone().into(),
                level: i32::from(member.level),
                hp: i32::from(member.hp),
                max_hp: i32::from(member.max_hp),
                note: if member.shiny { "Shiny" } else { "" }.into(),
            })
            .collect();
        app.set_team(ModelRc::new(VecModel::from(members)));
        app.set_team_note(
            match &state.team {
                Some(_) => "No Pokémon yet.",
                None if game.gen3() => "This game's team is not read during play. The Library shows the team in each save.",
                None => "Your team appears once the game shows it.",
            }
            .into(),
        );
        shown.team = Some(state.team.clone().unwrap_or_default());
    }

    let activity = match &state.hunt {
        Some(hunt) => search_activity(hunt, &state.activity.title),
        None if state.coplay => Activity {
            progress: state.level_progress.clone(),
            ..state.activity.clone()
        },
        None => state.activity.clone(),
    };
    if shown.activity.as_ref() != Some(&activity) {
        app.set_activity_title(activity.title.clone().into());
        app.set_activity_text(activity.text.clone().into());
        app.set_progress_visible(activity.progress.is_some());
        if let Some((fraction, caption)) = &activity.progress {
            app.set_progress(*fraction);
            app.set_progress_text(caption.clone().into());
        }
        app.set_facts(strings(&activity.facts));
        app.set_stats(ModelRc::new(VecModel::from(
            activity
                .stats
                .iter()
                .map(|(label, value, maximum)| StatBar {
                    label: label.clone().into(),
                    value: *value,
                    maximum: *maximum,
                })
                .collect::<Vec<_>>(),
        )));
        app.set_stats_title(activity.stats_title.clone().into());
        app.set_primary_text(
            if activity.primary.is_empty() {
                "Take control"
            } else {
                &activity.primary
            }
            .into(),
        );
        shown.activity = Some(activity);
    }

    let events: Vec<String> = state
        .events
        .iter()
        .map(|(when, text)| format!("{text}, {}", ago(*when)))
        .collect();
    if shown.events != events {
        app.set_events(strings(&events));
        shown.events = events;
    }
    let options = tasks(game, state.team.as_deref(), state.saved_starter.as_ref());
    if shown.tasks != options {
        app.set_tasks(ModelRc::new(VecModel::from(
            options
                .iter()
                .map(|(title, detail, available)| TaskOption {
                    title: title.clone().into(),
                    detail: detail.clone().into(),
                    available: *available,
                })
                .collect::<Vec<_>>(),
        )));
        shown.tasks = options;
    }
    let muted = if state.speed > 1 {
        " (muted while fast)"
    } else {
        ""
    };
    app.set_details_text(
        format!(
            "Frame {}, save revision {}, updated {} ms ago.\n{}{muted}. Gamepads connected: {}.\nCo-play is local and scripted; no model or network.",
            state.frame,
            state
                .revision
                .map_or("unknown".to_owned(), |revision| revision.to_string()),
            state.frame_received.elapsed().as_millis(),
            state.audio,
            state.gamepads
        )
        .into(),
    );
}

/// Frames between observations during manual play, to keep the team card
/// and location current without decoding every frame.
const OBSERVE_EVERY: u64 = 30;

/// Load a checkpoint and leave the game paused there. The reply holds the
/// picture it settled on and what was observed with it.
fn open_checkpoint(client: &mut Client, checkpoint: &str) -> Result<Reply> {
    let taken = client.request(Command::Control {
        owner: Owner::Agent,
    })?;
    let restored = client.request(Command::Restore {
        checkpoint: checkpoint.into(),
        epoch: taken.header.epoch,
        owner: Owner::Agent,
        instead_of: None,
    })?;
    if let Some(error) = restored.header.error {
        return Err(format!("The checkpoint was not opened: {error}").into());
    }
    // A match is often kept while the battle is still fading in. Its text
    // waits for a button, so wait without one until the picture stands still.
    let mut shown: Option<Reply> = None;
    let mut still = 0;
    for _ in 0..OPENING_LIMIT {
        let reply = client.request(Command::Run {
            segments: vec![Segment { keys: 0, frames: 2 }],
            epoch: restored.header.epoch,
            owner: Owner::Agent,
            video: true,
            observe: true,
        })?;
        if let Some(error) = &reply.header.error {
            return Err(format!("The checkpoint was not shown: {error}").into());
        }
        let same = shown
            .as_ref()
            .is_some_and(|before| before.pixels == reply.pixels);
        still = if same && !is_blank(&reply.pixels) {
            still + 1
        } else {
            0
        };
        shown = Some(reply);
        if still >= OPENING_STILL {
            break;
        }
    }
    client.request(Command::Control {
        owner: Owner::Paused,
    })?;
    shown.ok_or_else(|| "The checkpoint was not shown".into())
}

/// Most requests of two frames to wait for a picture: ten seconds of play,
/// which run in well under one.
const OPENING_LIMIT: u32 = 300;
/// Requests in a row with the same picture that count as standing still.
const OPENING_STILL: u32 = 10;

/// Whether every pixel has the same color.
fn is_blank(pixels: &[u8]) -> bool {
    let (pixels, _) = pixels.as_chunks::<4>();
    pixels.windows(2).all(|pair| pair[0] == pair[1])
}

fn poll_fanout_plan(
    fanout_path: &Path,
    last_sig: &mut Option<(u64, Option<std::time::SystemTime>)>,
    state: &Arc<Mutex<State>>,
) {
    // Poll file metadata and parse strictly outside the UI mutex.
    let Ok(meta) = std::fs::metadata(fanout_path) else {
        return;
    };
    let sig = (meta.len(), meta.modified().ok());
    if *last_sig == Some(sig) {
        return;
    }
    let Ok(plan) = pokebrute::fanout::read_layer_plan(fanout_path) else {
        return;
    };
    let stake = format!("AT STAKE: layer {} checkpoint", plan.layer);
    if state.lock().unwrap().load_fanout_plan(&plan, stake).is_ok() {
        *last_sig = Some(sig);
    }
}

fn supervise(
    state: &Arc<Mutex<State>>,
    session: &Path,
    backend: &Path,
    audio: Option<(u32, audio::Sink)>,
    checkpoint: Option<&str>,
) -> Result<()> {
    let program = std::env::current_exe()?;
    let mut client = Client::spawn(&program, session, backend)?;
    // The session ROM is immutable and verified when the worker opens it;
    // routines need it for the Crystal map view.
    let rom = pokebrute::game::read_bounded(
        &session.join("game.gb"),
        pokebrute::game::MAX_ROM_SIZE,
        "ROM",
    )
    .ok();
    let mut pads = gamepad::Pads::new();
    // Audio is captured only at normal speed; 0 disables it in the worker.
    let mut audio_rate = 0;
    if let Ok(Some(receipt)) = pokebrute::session::starter_result::load(session)
        && !receipt.kept
    {
        state.lock().unwrap().saved_starter = Some(receipt);
    }
    let initial = client.request(Command::Control {
        owner: Owner::Paused,
    })?;
    {
        let mut state = state.lock().unwrap();
        state.unsaved &= initial.header.revision == 0;
        state.note_revision(initial.header.revision);
    }
    if let Some(recovery) = initial.header.recovery {
        let mut state = state.lock().unwrap();
        state.owner = Owner::Paused;
        state.recovering = true;
        state.keys = 0;
        state.activity = Activity::idle("Recovered progress needs your review", &recovery);
        if checkpoint.is_some() {
            return Err("Review the recovered progress first, then open the checkpoint".into());
        }
    }
    if let Some(checkpoint) = checkpoint {
        let shown = open_checkpoint(&mut client, checkpoint)?;
        // A game whose memory is not read still opens at its checkpoint.
        let gen3 = state.lock().unwrap().game.is_some_and(Game::gen3);
        let observed = match gen3 {
            true => None,
            false => Some(pokebrute::routine::WorkerDriver::decode(
                &shown,
                rom.as_deref(),
            )?),
        };
        let mut state = state.lock().unwrap();
        if let Some(observed) = &observed {
            state.note(observed);
        }
        state.frame = shown.header.frame;
        state.pixels = Some(shown.pixels);
        state.owner = Owner::Paused;
        state.keys = 0;
        state.activity = Activity::idle(
            "Opened at a checkpoint",
            "The game is paused at the moment that was kept. Play from here, and save in the game to keep what you do.",
        );
    }
    let mut owner = Owner::Paused;
    let mut epoch = 0;
    let mut tick: u64 = 0;
    let mut last_fanout_poll = Instant::now()
        .checked_sub(Duration::from_secs(2))
        .unwrap_or_else(Instant::now);
    let mut last_fanout_sig: Option<(u64, Option<std::time::SystemTime>)> = None;
    let fanout_path = session.join("fanout-plan.json");
    loop {
        if last_fanout_poll.elapsed() >= Duration::from_secs(1) {
            last_fanout_poll = Instant::now();
            poll_fanout_plan(&fanout_path, &mut last_fanout_sig, state);
        }
        let started = Instant::now();
        let (pad_keys, connected) = pads.poll();
        let (desired, mut keys, export, closed, force_close, acknowledge, speed) = {
            let mut state = state.lock().unwrap();
            state.gamepads = connected;
            if pad_keys != 0 {
                state.input_seen = true;
            }
            let keys = state.keys | pad_keys;
            let export = std::mem::take(&mut state.export);
            let acknowledge = std::mem::take(&mut state.acknowledge_recovery);
            (
                state.owner,
                keys,
                export,
                state.closed,
                state.force_close,
                acknowledge,
                state.speed,
            )
        };
        if let Some((rate, sink)) = &audio {
            let wanted = if speed == 1 { *rate } else { 0 };
            if wanted != audio_rate {
                let reply = client.request(Command::Audio { rate: wanted })?;
                if let Some(error) = reply.header.error {
                    return Err(error.into());
                }
                audio_rate = wanted;
                sink.clear();
            }
        }
        if closed {
            if force_close {
                state.lock().unwrap().finished = true;
                break;
            }
            match client.stop() {
                Ok(()) => {
                    state.lock().unwrap().finished = true;
                    break;
                }
                Err(error) => {
                    let mut state = state.lock().unwrap();
                    state.closed = false;
                    state.close_failed = true;
                    state.owner = Owner::Paused;
                    state.activity = Activity::idle(
                        "Close blocked",
                        &format!(
                            "{error}. Unsaved progress is still at risk; retry saving, or close using the last saved revision."
                        ),
                    );
                    continue;
                }
            }
        }
        let hunt_request = state.lock().unwrap().hunt_requested.take();
        if let Some(request) = hunt_request {
            (owner, epoch) = tasks::hunt(
                &mut client,
                state,
                &mut pads,
                audio.as_ref(),
                audio_rate,
                &tasks::SessionFiles {
                    session,
                    backend,
                    rom: rom.as_deref(),
                    program: &program,
                },
                request,
            )?;
            continue;
        }
        let keep = state.lock().unwrap().keep_requested.take();
        if let Some(generation) = keep {
            (owner, epoch) = tasks::keep_recorded(
                &mut client,
                state,
                &mut pads,
                audio.as_ref(),
                audio_rate,
                &tasks::SessionFiles {
                    session,
                    backend,
                    rom: rom.as_deref(),
                    program: &program,
                },
                generation,
            )?;
            continue;
        }
        let episode_request = state.lock().unwrap().episode_requested.take();
        if let Some(generation) = episode_request {
            let prefs = lets_play_prefs();
            (owner, epoch) = tasks::watch_episode_one(
                &mut client,
                state,
                &mut pads,
                audio.as_ref(),
                audio_rate,
                &tasks::SessionFiles {
                    session,
                    backend,
                    rom: rom.as_deref(),
                    program: &program,
                },
                tasks::EpisodeWatchOptions {
                    prefs,
                    expected_generation: generation,
                },
            )?;
            continue;
        }
        let requested = state.lock().unwrap().task_requested.take();
        if let Some(generation) = requested {
            (owner, epoch) = tasks::co_play(
                &mut client,
                state,
                &mut pads,
                audio.as_ref(),
                audio_rate,
                rom.as_deref(),
                generation,
            )?;
            continue;
        }
        if acknowledge {
            let reply = client.request(Command::AcknowledgeRecovery)?;
            if let Some(error) = reply.header.error {
                return Err(error.into());
            }
            state.lock().unwrap().recovering = false;
        }
        if desired != owner {
            let reply = client.request(Command::Control { owner: desired })?;
            if let Some(error) = reply.header.error {
                return Err(error.into());
            }
            epoch = reply.header.epoch;
            // Leaving a co-player task keeps the task's own closing message.
            let from_task = owner == Owner::Agent;
            owner = desired;
            let mut state = state.lock().unwrap();
            if !from_task && !state.close_failed && !state.recovering {
                state.activity = if owner == Owner::Paused {
                    Activity::idle(
                        "Paused",
                        "The game is stopped. Save inside the game to keep new progress.",
                    )
                } else {
                    playing(state.game)
                };
            }
        }
        if export {
            let reply = client.request(Command::Export)?;
            epoch = reply.header.epoch;
            owner = reply.header.owner;
            let mut state = state.lock().unwrap();
            state.note_revision(reply.header.revision);
            if reply.header.save_error.is_some() {
                state.owner = Owner::Paused;
            }
            match (
                reply.header.export,
                reply.header.error.or(reply.header.save_error),
            ) {
                (Some(path), _) => {
                    state.event("Exported saved progress");
                    state.activity = Activity::idle("Exported saved progress", &path);
                }
                (_, error) => {
                    state.activity = Activity::idle("Export failed", &error.unwrap_or_default());
                }
            }
        }
        if owner != Owner::Paused {
            if keys & 48 == 48 {
                keys &= !48;
            }
            if keys & 192 == 192 {
                keys &= !192;
            }
            // Observe on two consecutive frames now and then; at 1x each
            // request is one frame, so the pair spans two requests.
            let phase = tick % OBSERVE_EVERY;
            let observe = phase == 0 || (speed == 1 && phase == 1);
            let reply = client.request(Command::Run {
                segments: vec![Segment {
                    keys,
                    frames: u16::try_from(speed)?,
                }],
                epoch,
                owner,
                video: true,
                observe,
            })?;
            tick += 1;
            if let Some((_, sink)) = &audio
                && audio_rate != 0
            {
                sink.push(&reply.audio);
            }
            if let Some(error) = reply.header.error {
                return Err(error.into());
            }
            if reply.pixels.is_empty() {
                return Err("Worker returned no frame".into());
            }
            epoch = reply.header.epoch;
            owner = reply.header.owner;
            let observation = if reply.memory.is_empty() {
                None
            } else {
                pokebrute::routine::WorkerDriver::observation(&reply).ok()
            };
            let mut state = state.lock().unwrap();
            state.note_revision(reply.header.revision);
            if let Some(observation) = &observation {
                state.note(observation);
            }
            if let Some(error) = reply.header.save_error {
                state.owner = Owner::Paused;
                state.activity = Activity::idle(
                    "Save preservation failed",
                    &format!("{error}. Previous revisions remain intact."),
                );
            }
            state.pixels = Some(reply.pixels);
            state.frame = reply.header.frame;
            state.frame_received = Instant::now();
        }
        thread::sleep(frame_period(audio.as_ref(), audio_rate).saturating_sub(started.elapsed()));
    }
    Ok(())
}

/// One Game Boy frame (59.7275 Hz). While audio plays, stretch or shorten the
/// period by at most 0.5% to keep about 100 ms buffered without resampling.
fn frame_period(audio: Option<&(u32, audio::Sink)>, audio_rate: u32) -> Duration {
    const FRAME_NANOS: f64 = 16_742_706.0;
    let Some((_, sink)) = audio.filter(|_| audio_rate != 0) else {
        return Duration::from_nanos(FRAME_NANOS as u64);
    };
    let target = f64::from(audio_rate) / 10.0;
    let error = ((sink.buffered_frames() as f64 - target) / target).clamp(-1.0, 1.0);
    Duration::from_nanos((FRAME_NANOS * (1.0 + 0.005 * error)) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real Library reading: one at a time, a reading line at once,
    /// and the flag cleared when the thread ends.
    #[test]
    fn a_picture_of_one_color_is_blank() {
        assert!(is_blank(&[0, 0, 0, 255, 0, 0, 0, 255]));
        assert!(!is_blank(&[0, 0, 0, 255, 8, 0, 0, 255]));
    }

    #[test]
    fn a_library_reading_replaces_what_was_shown_and_clears_its_flag() {
        let state = Arc::new(Mutex::new(State::new()));
        let root = std::env::temp_dir().join(format!("pokebrute-reading-{}", std::process::id()));
        let session = root.join("one");
        std::fs::create_dir_all(&session).unwrap();
        // A reading already running is not started twice.
        state.lock().unwrap().library_loading = true;
        assert!(read_library(&state, &session).is_none());
        assert!(state.lock().unwrap().library.is_none());
        state.lock().unwrap().library_loading = false;
        let reading = read_library(&state, &session).unwrap();
        reading.join().unwrap();
        let mut held = state.lock().unwrap();
        assert!(!held.library_loading);
        // `one` has no manifest, so it is not among the saved games.
        assert_eq!(
            held.library.take().unwrap().dex,
            vec!["This game's folder was not found among the saved games."]
        );
        drop(held);
        // A folder that cannot be listed is reported, and the flag clears.
        let reading = read_library(&state, &root.join("gone/one")).unwrap();
        reading.join().unwrap();
        let held = state.lock().unwrap();
        assert!(!held.library_loading);
        assert!(
            held.library.as_ref().unwrap().dex[0]
                .starts_with("The saved games could not be listed")
        );
        drop(held);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn map_names_read_as_places() {
        assert_eq!(place("NEW_BARK_TOWN"), "New Bark Town");
        assert_eq!(place("REDS_HOUSE_2F"), "Red's House 2F");
        assert_eq!(place("ELMS_LAB"), "Elm's Lab");
        assert_eq!(place("ROUTE_1"), "Route 1");
        assert_eq!(thousands(16090), "16,090");
        assert_eq!(thousands(200_000), "200,000");
        assert_eq!(thousands(7), "7");
    }

    #[test]
    fn tasks_explain_why_they_are_unavailable() {
        let pikachu = Member {
            name: "Pikachu".into(),
            level: 5,
            hp: 20,
            max_hp: 20,
            shiny: false,
        };
        let yellow = tasks(Game::Yellow, Some(std::slice::from_ref(&pikachu)), None);
        assert!(yellow[0].2 && !yellow[1].2);
        let fresh = tasks(Game::Crystal, Some(&[]), None);
        assert!(!fresh[0].2 && fresh[1].2);
        // Before the game shows a party both may start; each task checks
        // the party itself.
        assert!(tasks(Game::Yellow, None, None)[0].2 && tasks(Game::Yellow, None, None)[1].2);
        assert!(!tasks(Game::Yellow, Some(&[]), None)[0].2);
        for game in [Game::LeafGreen, Game::Emerald] {
            assert!(!playing(Some(game)).text.contains("Hand over"));
            assert!(tasks(game, None, None).iter().all(|task| !task.2));
        }
    }

    #[test]
    fn saves_are_noted_only_after_the_opening_revision() {
        let mut state = State::new();
        state.location = Some("Route 1".into());
        state.note_revision(4);
        assert!(state.saved.is_none() && state.events.is_empty());
        state.note_revision(4);
        assert!(state.saved.is_none());
        state.note_revision(5);
        assert_eq!(state.saved.as_ref().unwrap().1.as_deref(), Some("Route 1"));
        assert_eq!(state.events[0].1, "Saved in game at Route 1");
        let dvs = pokebrute::game::Dvs::from_packed([0xaa, 0xaa]);
        assert_eq!(tasks::stat_bars(&dvs)[0], ("ATK".into(), 10, 15));
    }

    #[test]
    fn a_new_game_does_not_claim_a_save_a_place_or_another_trainer() {
        let seen = |scene: &str, name: &str, map: &str| {
            serde_json::from_value::<pokebrute::observation::Observation>(serde_json::json!({
                "schema_version": pokebrute::observation::SCHEMA_VERSION,
                "game_id": Game::Yellow.id(),
                "policy": pokebrute::observation::Policy::MemoryAssisted,
                "frame": 1,
                "scene": scene,
                "location": {"map_id": 0, "map": map, "x": 0, "y": 0},
                "player": {"name": name, "trainer_id": 1, "money": 3000, "badges": 0},
                "party": null, "battle": null, "screen_text": null, "menu": null,
                "map_view": null, "unknown": {},
            }))
            .unwrap()
        };
        let mut state = State::new();
        state.unsaved = true;
        // Memory right after power-on, then a player in the game.
        state.note(&seen("unknown", "", "PALLET_TOWN"));
        assert!(state.location.is_none() && state.player.is_none());
        state.note(&seen("overworld", "RED", "REDS_HOUSE_2F"));
        assert_eq!(state.player.as_deref(), Some("RED"));
        let place = state.location.clone();
        assert!(place.is_some());
        // Oak fights the first battle in the player's place.
        state.note(&seen("battle", "PROF.OAK", "PALLET_TOWN"));
        assert_eq!(state.player.as_deref(), Some("RED"));
        // The first save inside the game ends the new game's note.
        state.note_revision(0);
        assert!(state.unsaved);
        state.note_revision(1);
        assert!(!state.unsaved);
    }

    /// Render each companion panel offscreen with the software renderer and
    /// write PPM images to `.local/renders` for inspection. Needs no display.
    #[test]
    #[ignore = "Writes offscreen renders to .local/renders for visual inspection"]
    fn render_panels_offscreen() {
        use slint::platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
        };
        use std::rc::Rc;
        struct Offscreen(Rc<MinimalSoftwareWindow>);
        impl Platform for Offscreen {
            fn create_window_adapter(
                &self,
            ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }
        let (width, height) = (1120u32, 700u32);
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
        let app = App::new().unwrap();
        window
            .window()
            .set_size(slint::PhysicalSize::new(width, height));
        app.show().unwrap();
        let project = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let out = project.join(".local/renders");
        std::fs::create_dir_all(&out).unwrap();
        // A real Yellow frame when one is available, otherwise a plain one.
        let frame = std::fs::read_dir(project.join(".local/sessions"))
            .ok()
            .and_then(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.path().join("smoke-frame.ppm"))
                    .find(|path| path.exists())
            })
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| {
                let body = bytes.len().checked_sub(160 * 144 * 3)?;
                Some(
                    bytes[body..]
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .flat_map(|&[red, green, blue]| [red, green, blue, 255])
                        .collect::<Vec<u8>>(),
                )
            })
            .unwrap_or_else(|| vec![200; 160 * 144 * 4]);
        let pikachu = Member {
            name: "Pikachu".into(),
            level: 9,
            hp: 21,
            max_hp: 27,
            shiny: false,
        };
        let cyndaquil = Member {
            name: "Cyndaquil".into(),
            level: 5,
            hp: 18,
            max_hp: 18,
            shiny: true,
        };
        type Scenario<'a> = (&'static str, Game, Box<dyn Fn(&mut State) + 'a>);
        let scenarios: Vec<Scenario<'_>> = vec![
            (
                "play-yellow",
                Game::Yellow,
                Box::new(|state: &mut State| {
                    state.team = Some(vec![pikachu.clone()]);
                    state.player = Some("ASH".into());
                    state.location = Some("Route 1".into());
                    state.saved = Some((Instant::now(), Some("Route 1".into())));
                    state.event("Saved in game at Route 1");
                    state.panel = Some("play");
                }),
            ),
            (
                "coplay-yellow",
                Game::Yellow,
                Box::new(|state: &mut State| {
                    state.owner = Owner::Agent;
                    state.task_running = true;
                    state.coplay = true;
                    state.team = Some(vec![pikachu.clone()]);
                    state.player = Some("ASH".into());
                    state.location = Some("Route 1".into());
                    state.panel = Some("task");
                    state.level_progress =
                        Some((0.62, "Pikachu is 62% of the way to Lv 10".into()));
                    state.activity = Activity {
                        title: "Co-player: grinding a level".into(),
                        text: "Grinding on Route 1. Pikachu Lv 9, HP 21/27.".into(),
                        facts: vec![
                            "Goal: the lead reaches Lv 10 on Route 1, healing below 40% HP, within 30 battles. It fights wild Pokemon.".into(),
                            "Battles won 3, lost 0. Heals 1.".into(),
                        ],
                        primary: "Take control".into(),
                        ..Activity::default()
                    };
                    state.event("Healed");
                    state.event("Won against a wild Pidgey Lv 3");
                    state.event("Won against a wild Rattata Lv 2");
                }),
            ),
            (
                "tasks-crystal",
                Game::Crystal,
                Box::new(|state: &mut State| {
                    state.team = Some(Vec::new());
                    state.player = Some("GOLD".into());
                    state.location = Some("New Bark Town".into());
                    state.panel = Some("tasks");
                }),
            ),
            (
                "setup-crystal",
                Game::Crystal,
                Box::new(|state: &mut State| {
                    state.team = Some(Vec::new());
                    state.player = Some("GOLD".into());
                    state.location = Some("New Bark Town".into());
                    state.panel = Some("search-setup");
                }),
            ),
            (
                "search-crystal",
                Game::Crystal,
                Box::new(|state: &mut State| {
                    state.owner = Owner::Agent;
                    state.task_running = true;
                    state.team = Some(Vec::new());
                    state.player = Some("GOLD".into());
                    state.location = Some("Elm's Lab".into());
                    state.panel = Some("task");
                    state.activity.title = "Searching for Cyndaquil".into();
                    let progress = Arc::new(search::Progress::default());
                    progress.finished.store(4210, Ordering::Relaxed);
                    progress.workers.store(9, Ordering::Relaxed);
                    progress.offer(None, 2013, pokebrute::game::Dvs::from_packed([0xfe, 0xdc]));
                    progress.readable.store(4210, Ordering::Relaxed);
                    state.hunt = Some(HuntView {
                        progress,
                        started: Instant::now() - Duration::from_secs(131),
                        prior_time: Duration::from_secs(0),
                        attempts: 50_000,
                        shiny: true,
                        perfect_shiny: false,
                        workers: 12,
                        prior_finished: 0,
                        prior_readable: 0,
                        prior_unreadable: 0,
                        batch: 1,
                    });
                    state.event("Co-player: finding a starter");
                }),
            ),
            (
                "result-crystal",
                Game::Crystal,
                Box::new(|state: &mut State| {
                    state.owner = Owner::Agent;
                    state.team = Some(vec![cyndaquil.clone()]);
                    state.player = Some("GOLD".into());
                    state.location = Some("Elm's Lab".into());
                    state.panel = Some("result");
                    let dvs = pokebrute::game::Dvs::from_packed([0xaa, 0xaa]);
                    state.activity = Activity {
                        title: "A shiny Cyndaquil".into(),
                        text: "Found after 16,023 attempts (timing 16,090). A shiny appears about once in 8,192 attempts.".into(),
                        stats: tasks::stat_bars(&dvs),
                        stats_title: "DVS, 15 IS THE MAXIMUM".into(),
                        facts: vec![
                            "Shiny because Defense, Speed, and Special are 10 and Attack is 2, 3, 6, 7, 10, 11, 14, or 15.".into(),
                            "Keep it replays this attempt and saves it in your game.".into(),
                            "Not now leaves your game just before the starter. This result stays recorded; open it from Hand over.".into(),
                        ],
                        ..Activity::default()
                    };
                }),
            ),
            (
                "library-crystal",
                Game::Crystal,
                Box::new(|state: &mut State| {
                    state.team = Some(vec![cyndaquil.clone()]);
                    state.player = Some("GOLD".into());
                    state.location = Some("Route 29".into());
                    state.panel = Some("play");
                    state.library = Some(library::Shown {
                        dex: vec![
                            "Held now: 3 of 251 species, in the boxes that were read.".into(),
                            "Shiny species held: 1.".into(),
                            "The game's own Pokédex marks 4 owned.".into(),
                            "Box 3 and box 9 could not be read. A species missing here may still be held.".into(),
                            "Counted from saved revision 2, 2 hours ago.".into(),
                        ],
                        saves: vec![
                            (
                                "Crystal  \u{b7}  GOLD  \u{b7}  Route 29  (this game)".into(),
                                "Shiny Cyndaquil Lv 8, Sentret Lv 3. Saved revision 2, 2 hours ago.".into(),
                            ),
                            (
                                "Yellow  \u{b7}  ASH  \u{b7}  Viridian City".into(),
                                "Pikachu Lv 7. Saved revision 4, 3 days ago.".into(),
                            ),
                            (
                                "Crystal".into(),
                                "Not counted: Session ROM differs from its manifest".into(),
                            ),
                        ],
                    });
                }),
            ),
        ];
        for (name, game, setup) in scenarios {
            for theme_kind in ThemeKind::ALL {
                let mut state = State::new();
                state.theme = theme_kind;
                state.pixels = Some(frame.clone());
                state.audio = "Audio 48000 Hz".into();
                setup(&mut state);
                theme::apply(&app, theme_kind);
                app.set_shiny_supported(game == Game::Crystal);
                app.set_choose_starter(game == Game::Crystal);
                render(&app, &mut state, game, &mut Shown::default());
                app.set_library_open(name.starts_with("library"));
                app.set_library_cartridge(ModelRc::new(VecModel::from(
                    library::CARTRIDGE
                        .iter()
                        .map(|line| SharedString::from(*line))
                        .collect::<Vec<_>>(),
                )));
                slint::platform::update_timers_and_animations();
                // Widgets fade to a new colour scheme. Let that finish, so
                // the image is the settled screen and not the first frame.
                std::thread::sleep(Duration::from_millis(400));
                slint::platform::update_timers_and_animations();
                window.request_redraw();
                let mut buffer = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
                window.draw_if_needed(|renderer| {
                    renderer.render(&mut buffer, width as usize);
                });
                let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
                ppm.extend(
                    buffer
                        .iter()
                        .flat_map(|pixel| [pixel.red, pixel.green, pixel.blue]),
                );
                let theme_suffix = match theme_kind {
                    ThemeKind::Night => "",
                    ThemeKind::Light => "-light",
                    ThemeKind::GreenScreen => "-greenscreen",
                };
                let path = out.join(format!("{name}{theme_suffix}.ppm"));
                std::fs::write(&path, ppm).unwrap();
            }
        }

        // Input: More, then Library and saves, opens the library and asks
        // for one reading. Close shuts it again.
        use slint::platform::{PointerEventButton, WindowEvent};
        let asked = Rc::new(std::cell::Cell::new(0));
        app.on_open_library({
            let asked = asked.clone();
            move || asked.set(asked.get() + 1)
        });
        app.set_library_open(false);
        let click = |x: f32, y: f32| {
            let position = slint::LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            for event in [
                WindowEvent::PointerMoved { position },
                WindowEvent::PointerPressed { position, button },
                WindowEvent::PointerReleased { position, button },
            ] {
                window.window().dispatch_event(event);
            }
            slint::platform::update_timers_and_animations();
        };
        click(1066.0, 39.0);
        assert!(!app.get_library_open(), "More alone opens nothing");
        click(974.0, 126.0);
        assert!(
            app.get_library_open(),
            "Library and saves opens the library"
        );
        assert_eq!(asked.get(), 1);
        click(678.0, 115.0);
        assert!(!app.get_library_open(), "Close shuts the library");
        assert_eq!(asked.get(), 1);
    }

    /// Render the three starter-hunt show screens offscreen with synthetic
    /// sample frames only (no copyrighted game frames or sprites).
    #[test]
    #[ignore = "Writes offscreen show renders for visual inspection"]
    fn render_show_offscreen() {
        use slint::platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
        };
        use std::rc::Rc;
        struct Offscreen(Rc<MinimalSoftwareWindow>);
        impl Platform for Offscreen {
            fn create_window_adapter(
                &self,
            ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }
        let (width, height) = (1120u32, 700u32);
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
        let app = App::new().unwrap();
        window
            .window()
            .set_size(slint::PhysicalSize::new(width, height));
        app.show().unwrap();
        let out = std::env::var_os("POKEBRUTE_RENDER_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/renders"));
        std::fs::create_dir_all(&out).unwrap();

        let target = Some(search::Target::perfect(Game::Crystal));
        let mut show = show::ShowState::new(Game::Crystal, target, ThemeKind::Night);
        let progress = Arc::new({
            let mut p = search::Progress::default();
            p.enable_dots();
            p
        });
        for i in 0..4_000u32 {
            let h = i.wrapping_mul(2_654_435_761);
            let a = ((h >> 28) & 0x0f) as u8;
            let d = ((h >> 20) & 0x0f) as u8;
            let s = ((h >> 12) & 0x0f) as u8;
            let sp = ((h >> 4) & 0x0f) as u8;
            progress.offer(
                target,
                i,
                pokebrute::game::Dvs::from_packed([(a << 4) | d, (s << 4) | sp]),
            );
        }
        // Add clear near-miss and best-so-far sample points.
        let near = pokebrute::game::Dvs::from_packed([0xea, 0xaa]);
        let parity_miss = pokebrute::game::Dvs::from_packed([0xda, 0xaa]);
        progress.offer(target, 12_044, parity_miss);
        progress.offer(target, 16_090, near);
        show.absorb_dots(&progress);
        show.hover_text = "Try #16,090: Cyndaquil, DVs 14/10/10/10 (shiny)".into();

        // Fill 4 synthetic tiles for the wall view (pure geometric gradient).
        let synth_tile = |seed: u8| -> Vec<u8> {
            let mut px = Vec::with_capacity(160 * 144 * 4);
            for y in 0..144u32 {
                for x in 0..160u32 {
                    let stripe = ((x / 16) + (y / 16)) % 2 == 0;
                    let r = seed.wrapping_add((x / 2) as u8);
                    let g = if stripe {
                        90u8.wrapping_add((y / 3) as u8)
                    } else {
                        54
                    };
                    let b = 80u8.wrapping_add(seed / 2);
                    px.extend_from_slice(&[r, g, b, 255]);
                }
            }
            px
        };
        show.wall
            .put_tile(0, synth_tile(20), show::DotKind::Regular);
        show.wall
            .put_tile(1, synth_tile(60), show::DotKind::Regular);
        show.wall
            .put_tile(2, synth_tile(110), show::DotKind::NearMiss);
        show.wall.put_tile(3, synth_tile(180), show::DotKind::Best);

        let write_ppm = |name: &str, app: &App, window: &MinimalSoftwareWindow| {
            let _ = app;
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(200));
            slint::platform::update_timers_and_animations();
            window.request_redraw();
            let mut buffer = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
            window.draw_if_needed(|renderer| {
                renderer.render(&mut buffer, width as usize);
            });
            let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
            ppm.extend(buffer.iter().flat_map(|p| [p.red, p.green, p.blue]));
            std::fs::write(out.join(name), ppm).unwrap();
        };

        // 1. Dot-map view.
        progress.finished.store(43_118, Ordering::Relaxed);
        progress.readable.store(43_118, Ordering::Relaxed);
        progress.workers.store(12, Ordering::Relaxed);
        progress.offer(target, 16_090, near);
        let mut state = State::new();
        state.theme = ThemeKind::Night;
        state.owner = Owner::Agent;
        state.task_running = true;
        state.hunting = true;
        state.panel = Some("task");
        state.player = Some("SAMPLE".into());
        state.location = Some("Lab".into());
        state.hunt_species = "Cyndaquil".into();
        state.activity.title = "Searching for Cyndaquil".into();
        state.show = Some(show);
        state.hunt = Some(HuntView {
            progress,
            started: Instant::now() - Duration::from_secs(65),
            prior_time: Duration::ZERO,
            attempts: 60_000,
            shiny: true,
            perfect_shiny: true,
            workers: 12,
            prior_finished: 0,
            prior_readable: 0,
            prior_unreadable: 0,
            batch: 1,
        });
        theme::apply(&app, ThemeKind::Night);
        app.set_shiny_supported(true);
        app.set_choose_starter(true);
        render(&app, &mut state, Game::Crystal, &mut Shown::default());
        write_ppm("show-dot-map.ppm", &app, &window);

        // 2. Wall view (24 tiles, labelled "4 of 43,118 tries").
        state.show.as_mut().unwrap().set_view(show::ShowView::Wall);
        state
            .show
            .as_mut()
            .unwrap()
            .wall
            .resize(show::WallSize::S24);
        render(&app, &mut state, Game::Crystal, &mut Shown::default());
        write_ppm("show-wall-24.ppm", &app, &window);

        // 3. Hit celebration / Keep card with 1x replay badge and editable nickname.
        let perfect_shiny = pokebrute::game::Dvs::from_packed([0xfa, 0xaa]);
        state.hunt = None;
        state.panel = Some("result");
        state.pixels = Some(synth_tile(145));
        state.activity = Activity {
            title: "A shiny Cyndaquil".into(),
            text: "1 in 65,536 (perfect shiny, max Attack). Found after 43,118 tries (delay 43,190) in 00:40. ~22.5 days by hand (est., 45 s/try).".into(),
            stats: tasks::stat_bars(&perfect_shiny),
            stats_title: "DVS, 15 IS THE MAXIMUM".into(),
            facts: vec![
                "Ledger updated; verifiable proof will be written when kept.".into(),
                "Keep it replays this attempt, enters any nickname, and saves it in your game.".into(),
            ],
            ..Activity::default()
        };
        if let Some(show) = state.show.as_mut() {
            show.phase = show::ShowPhase::Replay;
            show.replay_badge = "REPLAY";
            show.replay_speed = pokebrute::replay::ReplaySpeed::X1;
            show.replay_caption =
                "REPLAY  |  Game time 04:05 / 04:12  |  Skipped 04:01 of game time".into();
            show.keep_card = Some(show::KeepCard {
                species: "Cyndaquil".into(),
                nickname: "Ember".into(),
                dvs: perfect_shiny,
                shiny: true,
                target_met: true,
                tries: 43_118,
                delay: 43_190,
                elapsed: Duration::from_secs(40),
                hand_estimate: show::format_hand_estimate(43_118),
                rarity: show::rarity_label(&perfect_shiny, Game::Crystal),
                proof_status: "Proof ready".into(),
            });
        }
        app.set_hunt_nickname("Ember".into());
        render(&app, &mut state, Game::Crystal, &mut Shown::default());
        write_ppm("show-hit-keep.ppm", &app, &window);
    }

    #[test]
    fn keep_result_rejects_invalid_nickname_without_closing_keep_card() {
        let mut state = State::new();
        state.choosing = true;
        state.panel = Some("result");
        state.activity.facts = vec!["Proof ready".into()];

        try_keep_result(&mut state, "Bad@Name");
        assert!(state.choosing);
        assert!(state.choice.is_none());
        assert_eq!(state.panel, Some("result"));
        assert!(
            state
                .activity
                .facts
                .iter()
                .any(|fact| fact.starts_with("Invalid nickname:"))
        );

        try_keep_result(&mut state, "ABCDEFGHIJK");
        assert!(state.choosing);
        assert!(state.choice.is_none());
        assert_eq!(
            state
                .activity
                .facts
                .iter()
                .filter(|fact| fact.starts_with("Invalid nickname:"))
                .count(),
            1
        );

        try_keep_result(&mut state, "  Ember ");
        assert_eq!(state.hunt_nickname, "Ember");
        assert_eq!(state.choice, Some(Choice::Keep));
        assert!(
            !state
                .activity
                .facts
                .iter()
                .any(|fact| fact.starts_with("Invalid nickname:"))
        );
    }

    #[test]
    fn episode_watch_ignores_game_keys_until_t_and_lists_crystal_task() {
        let crystal_tasks = tasks(Game::Crystal, None, None);
        assert!(
            crystal_tasks
                .iter()
                .any(|(title, _, avail)| title == "Watch Crystal Episode 1" && *avail)
        );
        let yellow_tasks = tasks(Game::Yellow, None, None);
        assert!(
            !yellow_tasks
                .iter()
                .any(|(title, _, _)| title == "Watch Crystal Episode 1")
        );

        let mut state = State::new();
        state.owner = Owner::Agent;
        state.episode_running = true;
        handle_key_input(&mut state, 1, true);
        assert_eq!(state.owner, Owner::Agent);
        assert_eq!(state.keys, 0);

        handle_takeover_key(&mut state);
        assert_eq!(state.owner, Owner::Manual);
    }

    #[test]
    fn lets_play_prefs_round_trip_and_clamp() {
        set_lets_play_prefs(1, 2);
        let prefs = lets_play_prefs();
        assert_eq!(prefs.goal, EpisodeGoal::Episode1Headbutt);
        assert_eq!(prefs.value, EpisodeValue::Fast);

        set_lets_play_prefs(-5, 99);
        let clamped = lets_play_prefs();
        assert_eq!(clamped.goal, EpisodeGoal::NextBadge);
        assert_eq!(clamped.value, EpisodeValue::Fast);

        set_lets_play_prefs(0, 0);
        let default = lets_play_prefs();
        assert_eq!(default.goal, EpisodeGoal::NextBadge);
        assert_eq!(default.value, EpisodeValue::Safe);
    }

    #[test]
    fn poll_fanout_plan_ignores_corrupt_and_loads_valid_plan() {
        use pokebrute::fanout::{
            CandidateStatus, RunCandidate, SafeFact, build_layer_plan, write_layer_plan,
        };
        let path =
            std::env::temp_dir().join(format!("pokebrute-poll-fanout-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let state = Arc::new(Mutex::new(State::new()));
        let mut sig = None;

        // Missing file leaves demo presenter intact.
        poll_fanout_plan(&path, &mut sig, &state);
        assert!(sig.is_none());
        assert!(state.lock().unwrap().fanout_presenter.is_demo);

        // Corrupt partial file does not cache signature.
        std::fs::write(&path, "{not-json").unwrap();
        poll_fanout_plan(&path, &mut sig, &state);
        assert!(sig.is_none());
        assert!(state.lock().unwrap().fanout_presenter.is_demo);

        // Valid LayerPlan loads cleanly and caches signature.
        let fact = SafeFact::Badge {
            count: 2,
            name: "Hive Badge".into(),
        };
        let r1 = RunCandidate {
            id: "r1".into(),
            origin_run_id: "seed-0".into(),
            parent_id: None,
            checkpoint_id: "ckpt-1".into(),
            layer: 2,
            fact: fact.clone(),
            healed: true,
            standing_still: true,
            passed: true,
            losses: 0,
            rare_finds: 0,
            player_marked: false,
            stat_score: 100,
            next_gym_score: 90,
            frames: 1_500,
            held_shiny_ids: Vec::new(),
            status: CandidateStatus::Active,
        };
        let r2 = RunCandidate {
            id: "r2".into(),
            origin_run_id: "seed-1".into(),
            parent_id: Some("r1".into()),
            checkpoint_id: "ckpt-2".into(),
            layer: 2,
            fact: fact.clone(),
            healed: true,
            standing_still: true,
            passed: false,
            losses: 1,
            rare_finds: 1,
            player_marked: false,
            stat_score: 60,
            next_gym_score: 40,
            frames: 2_100,
            held_shiny_ids: vec!["shiny-1".into()],
            status: CandidateStatus::Active,
        };
        let plan = build_layer_plan("poll-test", 2, fact, 1, vec![r1, r2], None).unwrap();
        write_layer_plan(&path, &plan).unwrap();
        poll_fanout_plan(&path, &mut sig, &state);
        let _ = std::fs::remove_file(&path);
        assert!(sig.is_some());
        let s = state.lock().unwrap();
        assert!(!s.fanout_presenter.is_demo);
        assert_eq!(s.fanout_presenter.stage.advancing_count(), 1);
        assert_eq!(s.fanout_presenter.stage.held_shiny_count(), 1);
    }

    #[test]
    fn story_and_fanout_toggles_sync_calm_and_close_each_other() {
        let mut state = State::new();
        assert!(!state.story_open);
        assert!(!state.fanout_open);
        assert!(!state.fanout_presenter.calm);
        assert!(!state.fanout_presenter.muted);

        handle_toggle_story_view(&mut state);
        assert!(state.story_open);
        assert!(!state.fanout_open);

        handle_toggle_fanout_view(&mut state);
        assert!(state.fanout_open);
        assert!(!state.story_open);

        handle_toggle_fanout_mute(&mut state);
        assert!(state.fanout_presenter.muted);

        handle_pick_fanout_winner(&mut state, 1);
        assert_eq!(
            state.fanout_presenter.stage.pick_your_winner.as_deref(),
            Some("Run 6 - Cedar")
        );

        handle_open_set_aside(&mut state);
        assert_eq!(
            state.fanout_presenter.opened_set_aside.as_deref(),
            Some("az-07")
        );

        // Reduced motion toggle drives calm mode directly.
        state.reduced_motion = true;
        state.fanout_presenter.calm = state.reduced_motion;
        assert!(state.fanout_presenter.calm);
    }

    #[test]
    fn live_crystal_observation_and_fanout_plan_replace_demo_data() {
        let mut state = State::new();
        state.game = Some(Game::Crystal);
        assert!(state.story_snapshot.is_demo);
        assert!(state.fanout_presenter.is_demo);

        use pokebrute::game::Dvs;
        use pokebrute::observation::{Location, Moves, Player, Pokemon, Policy, Scene, Stats};
        let make_mon =
            |idx: u8, name: &str, lvl: u8, hp: u16, max_hp: u16, m0: u8, p0: u8| Pokemon {
                species_index: idx,
                species: Some(name.into()),
                nickname: None,
                level: lvl,
                hp,
                max_hp,
                status: 0,
                dvs: Dvs {
                    hp: 0,
                    attack: 10,
                    defense: 10,
                    speed: 10,
                    special: 10,
                },
                moves: Moves {
                    ids: [m0, 0, 0, 0],
                    pp: [p0, 0, 0, 0],
                },
                stats: Stats {
                    attack: 30,
                    defense: 28,
                    speed: 34,
                    special: 32,
                    special_defense: None,
                },
                experience: None,
                shiny: None,
                held_item: None,
                egg: false,
            };
        let obs_one = Observation {
            schema_version: pokebrute::observation::SCHEMA_VERSION,
            game_id: Game::Crystal.id().into(),
            policy: Policy::MemoryAssisted,
            frame: 1000,
            scene: Scene::Overworld,
            location: Some(Location {
                map_group: Some(15),
                map_id: 1,
                map: Some("AZALEA_TOWN".into()),
                x: 12,
                y: 8,
            }),
            player: Some(Player {
                name: "KRIS".into(),
                trainer_id: 1234,
                money: 1200,
                badges: 1,
            }),
            party: Some(vec![make_mon(156, "Quilava", 18, 45, 52, 52, 25)]),
            battle: None,
            screen_text: None,
            menu: None,
            map_view: None,
            unknown: std::collections::BTreeMap::new(),
            time_of_day: None,
            repel_steps: None,
            encounter_kind: None,
            bug_contest: None,
            area: None,
            travel: None,
            grass_swarm: None,
            rate_music: None,
            towns_visited: None,
            registered_item: None,
            fish_swarm: None,
            facing: None,
            story: None,
            story_facts: None,
            pockets: None,
            bag: None,
        };
        state.note(&obs_one);
        assert!(!state.story_snapshot.is_demo);
        assert_eq!(state.story_snapshot.title, "Crystal Story View (LIVE)");

        // Second observation gains a badge, a party member, and a level up.
        let mut obs_two = obs_one.clone();
        obs_two.frame = 2500;
        obs_two.player.as_mut().unwrap().badges = 3;
        obs_two.player.as_mut().unwrap().money = 1800;
        obs_two.party = Some(vec![
            make_mon(156, "Quilava", 19, 48, 55, 52, 22),
            make_mon(74, "Geodude", 6, 22, 22, 33, 35),
        ]);
        state.note(&obs_two);
        assert_eq!(state.story_snapshot.timeline.len(), 3);

        // Real fanout::LayerPlan replaces demo data cleanly.
        use pokebrute::fanout::{
            CandidateStatus, LayerAction, LayerPlan, RunCandidate, SafeFact, build_layer_plan,
        };
        let fact = SafeFact::Badge {
            count: 2,
            name: "Hive Badge".into(),
        };
        let candidates: Vec<RunCandidate> = (0..5)
            .map(|i| RunCandidate {
                id: format!("run-{i}"),
                origin_run_id: format!("origin-{}", i % 2),
                parent_id: None,
                checkpoint_id: format!("ckpt-{i}"),
                layer: 1,
                fact: fact.clone(),
                healed: true,
                standing_still: true,
                passed: true,
                losses: 0,
                rare_finds: u32::from(i == 4),
                player_marked: false,
                stat_score: 100 - (i as i64) * 5,
                next_gym_score: 80 + (i as i64),
                frames: 2_000 + (i as u64) * 100,
                held_shiny_ids: if i == 4 {
                    vec!["shiny-metapod".into()]
                } else {
                    Vec::new()
                },
                status: CandidateStatus::Active,
            })
            .collect();
        let plan: LayerPlan = build_layer_plan("ep1", 1, fact, 42, candidates, None).unwrap();
        assert_eq!(plan.action, LayerAction::Advance);
        state.reduced_motion = true;
        state
            .load_fanout_plan(&plan, "AT STAKE: Hive Badge".into())
            .unwrap();
        assert!(!state.fanout_presenter.is_demo);
        assert!(state.fanout_presenter.calm);
        assert_eq!(state.fanout_presenter.stage.held_shiny_count(), 1);
        assert!(
            !state
                .fanout_presenter
                .summary_line()
                .to_ascii_lowercase()
                .contains("first try")
        );
    }

    #[test]
    fn flash_limiter_and_clean_capture_defaults_and_toggles() {
        let mut state = State::new();
        assert!(state.flash_limiter.enabled());
        assert!(!state.reduced_motion);
        assert!(!state.clean_capture);

        state.reduced_motion = true;
        state.flash_limiter.set_reduced_motion(true);
        assert_eq!(
            state.flash_limiter.max_reversals(),
            pokebrute::flash::REDUCED_MOTION_MAX_REVERSALS
        );

        state.flash_limiter.set_enabled(false);
        assert!(!state.flash_limiter.enabled());
        state.clean_capture = true;
        assert!(state.clean_capture);
    }

    /// Render the chrome-free 1080p clean capture layout offscreen using
    /// synthetic geometric frames only (no copyrighted game frames or sprites).
    #[test]
    #[ignore = "Writes offscreen clean-capture render for visual inspection"]
    fn render_clean_capture_offscreen() {
        use slint::platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
        };
        use std::rc::Rc;
        struct Offscreen(Rc<MinimalSoftwareWindow>);
        impl Platform for Offscreen {
            fn create_window_adapter(
                &self,
            ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }
        let (width, height) = (1920u32, 1080u32);
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
        let app = App::new().unwrap();
        window
            .window()
            .set_size(slint::PhysicalSize::new(width, height));
        app.show().unwrap();
        let out = std::env::var_os("POKEBRUTE_RENDER_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/renders"));
        std::fs::create_dir_all(&out).unwrap();

        let mut tile = Vec::with_capacity(160 * 144 * 4);
        for y in 0..144u32 {
            for x in 0..160u32 {
                let stripe = ((x / 16) + (y / 16)) % 2 == 0;
                let r = (x * 255 / 160) as u8;
                let g = if stripe { 140 } else { 70 };
                let b = (y * 255 / 144) as u8;
                tile.extend_from_slice(&[r, g, b, 255]);
            }
        }
        let mut state = State::new();
        state.pixels = Some(tile);
        state.clean_capture = true;
        theme::apply(&app, ThemeKind::Night);
        render(&app, &mut state, Game::Crystal, &mut Shown::default());
        slint::platform::update_timers_and_animations();
        std::thread::sleep(Duration::from_millis(100));
        slint::platform::update_timers_and_animations();
        window.request_redraw();
        let mut buffer = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut buffer, width as usize);
        });
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        ppm.extend(buffer.iter().flat_map(|p| [p.red, p.green, p.blue]));
        std::fs::write(out.join("clean-capture-1080p.ppm"), ppm).unwrap();
    }

    #[test]
    fn key_input_does_not_cancel_hunt_while_takeover_key_does() {
        let mut state = State::new();
        state.owner = Owner::Agent;
        state.task_running = true;
        state.hunting = true;
        // Game keys (A=1, B=2, Select=4, Start=8, D-pad, R=256, L=512) must be ignored during a hunt.
        for key in [1, 2, 4, 8, 16, 32, 64, 128, 256, 512] {
            handle_key_input(&mut state, key, true);
            handle_key_input(&mut state, key, false);
        }
        assert_eq!(state.owner, Owner::Agent);
        assert!(state.hunting);
        assert_eq!(state.keys, 0);
        // Non-hunt co-play still takes over on any game key.
        state.hunting = false;
        handle_key_input(&mut state, 1, true);
        assert_eq!(state.owner, Owner::Manual);
        // T takeover explicitly returns ownership to Manual during a hunt.
        state.owner = Owner::Agent;
        state.hunting = true;
        handle_takeover_key(&mut state);
        assert_eq!(state.owner, Owner::Manual);
    }

    /// Attempts that produced no readable DVs still count as finished. With
    /// 8,192 finished and no readable result, the panel must not tell the
    /// player that a shiny would have appeared by now in 63% of searches.
    #[test]
    fn shiny_odds_are_not_built_from_unreadable_attempts() {
        let progress = Arc::new(search::Progress::default());
        progress.finished.store(8192, Ordering::Relaxed);
        assert!(progress.best().is_none(), "no attempt produced DVs");
        let hunt = HuntView {
            progress,
            started: Instant::now() - Duration::from_secs(100),
            prior_time: Duration::from_secs(0),
            attempts: 50_000,
            shiny: true,
            perfect_shiny: false,
            workers: 8,
            prior_finished: 0,
            prior_readable: 0,
            prior_unreadable: 0,
            batch: 1,
        };
        let activity = search_activity(&hunt, "Searching");
        assert!(
            !activity.facts.iter().any(|fact| fact.contains('%')),
            "cumulative chance shown for attempts with no readable result: {:?}",
            activity.facts
        );
        assert!(
            activity
                .facts
                .iter()
                .any(|fact| fact.contains("Unreadable attempts are not confirmed non-shinies")),
            "missing qualification for unreadable attempts: {:?}",
            activity.facts
        );
    }

    #[test]
    fn shiny_odds_qualify_baseline_and_state_independence_assumption() {
        let progress = Arc::new(search::Progress::default());
        progress.finished.store(500, Ordering::Relaxed);
        progress.readable.store(500, Ordering::Relaxed);
        progress.offer(None, 10, pokebrute::game::Dvs::from_packed([0x88, 0x88]));
        let hunt = HuntView {
            progress,
            started: Instant::now() - Duration::from_secs(10),
            prior_time: Duration::from_secs(0),
            attempts: 1000,
            shiny: true,
            perfect_shiny: false,
            workers: 4,
            prior_finished: 0,
            prior_readable: 0,
            prior_unreadable: 0,
            batch: 1,
        };
        let activity = search_activity(&hunt, "Searching");
        assert!(
            activity
                .facts
                .iter()
                .any(|fact| fact.contains("Game-rule baseline: 1 in 8,192 per attempt")),
            "missing game-rule baseline fact: {:?}",
            activity.facts
        );
        assert!(
            activity
                .facts
                .iter()
                .any(|fact| fact.contains("independent uniform trials")),
            "missing independent trials qualification: {:?}",
            activity.facts
        );
    }

    #[test]
    fn search_activity_distinguishes_readable_unreadable_and_distinct_outcomes() {
        let progress = Arc::new(search::Progress::default());
        let dvs1 = pokebrute::game::Dvs::from_packed([0xfe, 0xdc]);
        // Two attempts with equal DVs from distinct timings
        progress.offer(None, 0, dvs1);
        progress.offer(None, 1, dvs1);
        progress.readable.store(2, Ordering::Relaxed);
        progress.unreadable.store(3, Ordering::Relaxed);
        progress.finished.store(5, Ordering::Relaxed);

        let hunt = HuntView {
            progress,
            started: Instant::now() - Duration::from_secs(5),
            prior_time: Duration::from_secs(25),
            attempts: 100,
            shiny: false,
            perfect_shiny: false,
            workers: 2,
            prior_finished: 10,
            prior_readable: 8,
            prior_unreadable: 2,
            batch: 2,
        };
        let activity = search_activity(&hunt, "Searching");
        // Total readable: 8 + 2 = 10, Total unreadable: 2 + 3 = 5
        assert!(
            activity
                .facts
                .iter()
                .any(|fact| fact.contains("10 readable") && fact.contains("5 unreadable")),
            "failed to report mixed readable/unreadable: {:?}",
            activity.facts
        );
        assert!(
            activity
                .facts
                .iter()
                .any(|fact| fact.contains("Batch 2: 5 of 100 attempts this batch")),
            "missing multi-batch progress fact: {:?}",
            activity.facts
        );
        // 15 attempts in 25 + 5 seconds, not in this batch's 5.
        assert!(
            activity.facts[0].starts_with("0.5 attempts per second"),
            "{:?}",
            activity.facts
        );
        assert_eq!(activity.progress.unwrap().1, "15 of 110 attempts (batch 2)");
    }
}

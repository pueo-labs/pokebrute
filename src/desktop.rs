mod audio;
mod gamepad;

use crate::runtime;
use pokebrute::{
    Result,
    client::Client,
    control::Owner,
    observation::Observation,
    protocol::{Command, Segment},
};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode,
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

slint::slint! {
    import { Button } from "std-widgets.slint";
    export component App inherits Window {
        title: "PokéBrute";
        preferred-width: 980px; preferred-height: 620px;
        min-width: 820px; min-height: 580px;
        background: #101719;
        default-font-size: 14px;
        in property <image> game-image;
        in property <string> status-text: "Starting your session...";
        in property <string> frame-text: "Waiting for the game";
        in property <bool> paused: false;
        in property <bool> failed: false;
        in property <bool> recovering: false;
        in property <bool> closing: false;
        in property <bool> close-failed: false;
        in property <string> speed-text: "Speed 1x";
        in property <bool> task-running: false;
        in property <string> game-name: "";
        in property <bool> co-play-supported: false;
        in property <string> io-text: "Audio starting";
        callback toggle-pause();
        callback export-save();
        callback key-input(int, bool);
        callback release-keys();
        callback focus-game();
        callback force-close();
        callback cycle-speed();
        callback co-play();
        focus-game => { game-input.focus(); }
        function key-code(text: string) -> int {
            if text == Key.UpArrow { return 64; }
            if text == Key.DownArrow { return 128; }
            if text == Key.LeftArrow { return 32; }
            if text == Key.RightArrow { return 16; }
            if text == "z" || text == "Z" { return 1; }
            if text == "x" || text == "X" { return 2; }
            if text == Key.Return { return 8; }
            if text == " " { return 4; }
            return 0;
        }
        VerticalLayout {
            padding: 20px; spacing: 16px;
            HorizontalLayout {
                height: 48px; spacing: 16px;
                Rectangle { width: 7px; background: #e5c15b; border-radius: 3px; }
                VerticalLayout {
                    Text { text: "PokéBrute"; color: #f4f0df; font-size: 28px; font-weight: 700; }
                    Text { text: "YOUR GAME. YOUR CONTROLLER."; color: #a7b4b5; font-size: 11px; letter-spacing: 1px; }
                }
                Text { text: root.game-name; color: #e5c15b; horizontal-alignment: right; vertical-alignment: center; font-weight: 700; }
            }
            HorizontalLayout {
                spacing: 24px;
                Rectangle {
                    horizontal-stretch: 1;
                    background: #1c2729; border-radius: 14px;
                    border-width: 1px; border-color: #354447;
                    VerticalLayout {
                        padding: 16px; spacing: 8px;
                        Text { text: root.paused ? "GAME PAUSED" : "LIVE GAME"; color: #b8c5c4; font-size: 11px; letter-spacing: 1px; }
                        game-input := FocusScope {
                            min-height: 280px;
                            accessible-role: groupbox;
                            accessible-label: "Yellow game. Arrow keys move, Z is A, X is B, Enter is Start, Space is Select.";
                            key-pressed(event) => {
                                if event.modifiers.control || event.modifiers.alt || event.modifiers.meta { return reject; }
                                let code = root.key-code(event.text);
                                if code != 0 { root.key-input(code, true); return accept; }
                                return reject;
                            }
                            key-released(event) => {
                                let code = root.key-code(event.text);
                                if code != 0 { root.key-input(code, false); return accept; }
                                return reject;
                            }
                            focus-lost => { root.release-keys(); }
                            Rectangle { background: #090e0f; border-radius: 4px; }
                            Image { source: root.game-image; width: parent.width; height: parent.height; image-fit: contain; image-rendering: pixelated; }
                        }
                        Text { text: root.frame-text; color: #9cadad; font-size: 12px; }
                    }
                }
                VerticalLayout {
                    width: 240px; spacing: 8px;
                    Text { text: root.task-running ? "Co-player playing" : "Manual play"; color: #f4f0df; font-size: 22px; font-weight: 600; }
                    Button { text: root.failed ? "Session stopped" : root.recovering ? "Resume recovered save" : root.paused ? "Resume game" : "Pause game"; enabled: !root.failed && !root.closing; height: 40px; clicked => { root.toggle-pause(); root.focus-game(); } }
                    Button { text: "Export saved progress"; enabled: !root.failed && !root.closing && !root.recovering; height: 40px; clicked => { root.export-save(); } }
                    Button { text: root.task-running ? "Take control" : "Co-play: grind one level"; accessible-label: root.task-running ? "Take control from the co-player" : "Let the local co-player grind one level on Route 1"; enabled: root.co-play-supported && !root.failed && !root.closing && !root.recovering; height: 40px; clicked => { root.co-play(); root.focus-game(); } }
                    Button { text: root.speed-text; accessible-label: "Game speed. Faster speeds mute audio."; enabled: !root.failed && !root.closing; height: 34px; clicked => { root.cycle-speed(); root.focus-game(); } }
                    if root.close-failed: Button { text: "Close using last saved revision"; clicked => { root.force-close(); } }
                    Rectangle { height: 1px; background: #354447; }
                    Text { text: "CONTROLS"; color: #a7b4b5; font-size: 11px; letter-spacing: 1px; }
                    Text { text: "Keyboard: arrows move, Z is A, X is B, Enter is Start, Space is Select. Click the game first.\nGamepad: d-pad or left stick; east face button is A, south is B."; color: #a7b4b5; wrap: word-wrap; font-size: 12px; }
                    Rectangle { vertical-stretch: 1; background: transparent; }
                    Text { text: "Save inside the game to keep progress. Valid saved progress is preserved automatically. Exports are separate files."; color: #b8c5c4; wrap: word-wrap; font-size: 12px; }
                }
            }
            Rectangle {
                height: root.close-failed || root.recovering ? 108px : 60px; background: #1c2729; border-radius: 8px;
                VerticalLayout { padding: 13px; spacing: 5px;
                    Text { text: root.status-text; color: #e5c15b; wrap: root.close-failed || root.recovering ? word-wrap : no-wrap; overflow: elide; }
                    Text { text: root.io-text; color: #9cadad; font-size: 12px; }
                }
            }
        }
    }
}

struct State {
    owner: Owner,
    keys: u8,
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
    revision: u64,
    status: String,
    frame_received: Instant,
    /// Emulated frames per displayed frame: 1, 2, or 4.
    speed: u32,
    gamepads: usize,
    audio: String,
    /// The user asked the co-player to start.
    task_requested: bool,
    /// The co-player holds the controller.
    task_running: bool,
}

pub fn run(session: &Path, backend: &Path) -> Result<()> {
    // Select the only renderer in this experimental build explicitly.
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()?;
    let app = App::new()?;
    // The game comes from the session manifest; the worker validates it again.
    let manifest: pokebrute::session::Manifest = serde_json::from_slice(
        &pokebrute::game::read_bounded(&session.join("session.json"), 16384)?,
    )?;
    let game =
        pokebrute::game::Game::from_id(&manifest.game_id).ok_or("Unsupported session game")?;
    app.set_game_name(game.name().to_uppercase().into());
    // Co-play routines use Yellow's maps, text, and memory.
    app.set_co_play_supported(game == pokebrute::game::Game::Yellow);
    let state = Arc::new(Mutex::new(State {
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
        revision: 0,
        status: "Starting your session...".into(),
        frame_received: Instant::now(),
        speed: 1,
        gamepads: 0,
        audio: String::new(),
        task_requested: false,
        task_running: false,
    }));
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
    {
        let state = Arc::clone(&state);
        let co_play = Arc::clone(&state);
        app.on_co_play(move || {
            let mut state = co_play.lock().unwrap();
            if state.task_running {
                state.owner = Owner::Manual;
            } else if !state.failed && !state.recovering {
                state.task_requested = true;
            }
        });
        app.on_cycle_speed(move || {
            let mut state = state.lock().unwrap();
            state.speed = match state.speed {
                1 => 2,
                2 => 4,
                _ => 1,
            };
        });
    }
    {
        let state = Arc::clone(&state);
        app.on_toggle_pause(move || {
            let mut state = state.lock().unwrap();
            if state.recovering {
                state.acknowledge_recovery = true;
            }
            state.owner = if state.owner == Owner::Paused {
                Owner::Manual
            } else {
                Owner::Paused
            };
            state.keys = 0;
        });
    }
    {
        let state = Arc::clone(&state);
        app.on_key_input(move |keys, down| {
            let mut state = state.lock().unwrap();
            if down && state.task_running {
                // Any key takes the controller back immediately.
                state.owner = Owner::Manual;
            }
            if state.failed || state.closed || state.owner != Owner::Manual {
                return;
            }
            if down {
                state.keys |= keys as u8;
            } else {
                state.keys &= !(keys as u8);
            }
        });
    }
    {
        let state = Arc::clone(&state);
        app.window().on_close_requested(move || {
            let mut state = state.lock().unwrap();
            if state.failed {
                return CloseRequestResponse::HideWindow;
            }
            state.closed = true;
            state.keys = 0;
            state.status = "Preserving saved progress before closing...".into();
            CloseRequestResponse::KeepWindowShown
        });
    }
    {
        let state = Arc::clone(&state);
        app.on_force_close(move || {
            let mut state = state.lock().unwrap();
            state.force_close = true;
            state.closed = true;
        });
    }
    {
        let state = Arc::clone(&state);
        app.on_release_keys(move || {
            state.lock().unwrap().keys = 0;
        });
    }
    {
        let state = Arc::clone(&state);
        app.on_export_save(move || {
            state.lock().unwrap().export = true;
        });
    }
    let supervisor = {
        let state = Arc::clone(&state);
        let session = session.to_owned();
        let backend = backend.to_owned();
        thread::spawn(move || {
            if let Err(error) = supervise(&state, &session, &backend, sink) {
                let mut state = state.lock().unwrap();
                state.owner = Owner::Paused;
                state.failed = true;
                state.status = format!("Session stopped: {error}");
            }
        })
    };
    let timer = Timer::default();
    {
        let weak = app.as_weak();
        let state = Arc::clone(&state);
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
            if let Some(pixels) = state.pixels.take() {
                let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&pixels, 160, 144);
                app.set_game_image(Image::from_rgba8(buffer));
            }
            app.set_paused(state.owner == Owner::Paused);
            app.set_failed(state.failed);
            app.set_closing(state.closed);
            app.set_close_failed(state.close_failed);
            app.set_recovering(state.recovering);
            app.set_status_text(state.status.clone().into());
            app.set_speed_text(format!("Speed {}x", state.speed).into());
            app.set_task_running(state.task_running);
            let muted = if state.speed > 1 { " (muted while fast)" } else { "" };
            app.set_io_text(
                format!(
                    "{}{muted}  |  Gamepads connected: {}  |  Co-play is local and scripted; no model or network.",
                    state.audio, state.gamepads
                )
                .into(),
            );
            app.set_frame_text(
                format!(
                    "Frame {}  |  Save revision {}  |  Updated {} ms ago",
                    state.frame,
                    state.revision,
                    state.frame_received.elapsed().as_millis()
                )
                .into(),
            );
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

fn supervise(
    state: &Arc<Mutex<State>>,
    session: &Path,
    backend: &Path,
    audio: Option<(u32, audio::Sink)>,
) -> Result<()> {
    let mut client = Client::spawn(&std::env::current_exe()?, session, backend)?;
    let mut pads = gamepad::Pads::new();
    // Audio is captured only at normal speed; 0 disables it in the worker.
    let mut audio_rate = 0;
    let initial = client.request(Command::Control {
        owner: Owner::Paused,
    })?;
    state.lock().unwrap().revision = initial.header.revision;
    if let Some(recovery) = initial.header.recovery {
        let mut state = state.lock().unwrap();
        state.owner = Owner::Paused;
        state.recovering = true;
        state.keys = 0;
        state.status = recovery;
    }
    let mut owner = Owner::Paused;
    let mut epoch = 0;
    loop {
        let started = Instant::now();
        let (pad_keys, connected) = pads.poll();
        let (desired, mut keys, export, closed, force_close, acknowledge, speed) = {
            let mut state = state.lock().unwrap();
            state.gamepads = connected;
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
                    state.status = format!(
                        "Close blocked: {error}. Unsaved progress is still at risk; retry saving or explicitly close using the last revision."
                    );
                    continue;
                }
            }
        }
        let requested = std::mem::take(&mut state.lock().unwrap().task_requested);
        if requested {
            let (next_owner, next_epoch) = co_play(&mut client, state, audio.as_ref(), audio_rate)?;
            owner = next_owner;
            epoch = next_epoch;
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
            if !from_task && (!state.close_failed || owner != Owner::Paused) {
                state.status = if owner == Owner::Paused {
                    "Paused. Save inside the game to preserve new progress."
                } else {
                    "You have the controller."
                }
                .into();
            }
        }
        if export {
            let reply = client.request(Command::Export)?;
            epoch = reply.header.epoch;
            owner = reply.header.owner;
            state.lock().unwrap().revision = reply.header.revision;
            if reply.header.save_error.is_some() {
                state.lock().unwrap().owner = Owner::Paused;
            }
            state.lock().unwrap().status = match (
                reply.header.export,
                reply.header.error.or(reply.header.save_error),
            ) {
                (Some(path), _) => format!("Exported: {path}"),
                (_, error) => format!("Export failed: {}", error.unwrap_or_default()),
            };
        }
        if owner != Owner::Paused {
            if keys & 48 == 48 {
                keys &= !48;
            }
            if keys & 192 == 192 {
                keys &= !192;
            }
            let reply = client.request(Command::Step {
                frames: speed,
                keys,
                epoch,
                owner,
            })?;
            if let Some((_, sink)) = &audio
                && audio_rate != 0
            {
                sink.push(&reply.audio);
            }
            if let Some(error) = reply.header.error {
                return Err(error.into());
            }
            if reply.pixels.len() != runtime::PIXELS {
                return Err("Worker returned no frame".into());
            }
            epoch = reply.header.epoch;
            owner = reply.header.owner;
            let mut state = state.lock().unwrap();
            state.revision = reply.header.revision;
            if let Some(error) = reply.header.save_error {
                state.owner = Owner::Paused;
                state.status =
                    format!("Save preservation failed: {error}. Previous revisions remain intact.");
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

/// Error text marking a user takeover, which ends a task without failure.
const TAKEN_OVER: &str = "You took the controller";

/// Drives the worker for a routine while rendering each step in the window.
/// Schedules are split into chunks of `speed` frames and paced to real time
/// (times the chosen speed). Before every chunk it checks whether the user
/// paused or took the controller, and stops the routine if so.
struct UiDriver<'a> {
    client: &'a mut Client,
    state: &'a Arc<Mutex<State>>,
    audio: Option<&'a (u32, audio::Sink)>,
    audio_rate: u32,
    epoch: u64,
    frames: u64,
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
        let speed = self.state.lock().unwrap().speed.max(1) as usize;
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
            {
                let state = self.state.lock().unwrap();
                if state.owner != Owner::Agent || state.closed {
                    return Err(TAKEN_OVER.into());
                }
            }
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
            let reply = self.client.request(Command::Run {
                segments: schedule,
                epoch: self.epoch,
                owner: Owner::Agent,
                video: true,
                observe: last,
            })?;
            if let Some(error) = reply.header.error.clone() {
                // A rejected epoch means the controller changed hands.
                let state = self.state.lock().unwrap();
                if state.owner != Owner::Agent {
                    return Err(TAKEN_OVER.into());
                }
                return Err(error.into());
            }
            if let Some(error) = reply.header.save_error.clone() {
                return Err(format!("Save preservation failed: {error}").into());
            }
            if let Some((_, sink)) = self.audio
                && self.audio_rate != 0
            {
                sink.push(&reply.audio);
            }
            self.frames += chunk.len() as u64;
            {
                let mut state = self.state.lock().unwrap();
                state.revision = reply.header.revision;
                state.frame = reply.header.frame;
                state.frame_received = Instant::now();
                if !reply.pixels.is_empty() {
                    state.pixels = Some(reply.pixels.clone());
                }
            }
            if last {
                let current = pokebrute::routine::WorkerDriver::observation(&reply)?;
                let summary = current
                    .party
                    .as_ref()
                    .and_then(|party| party.first())
                    .map(|lead| {
                        format!(
                            "Co-player grinding: {} Lv{} HP {}/{}",
                            lead.species.as_deref().unwrap_or("?"),
                            lead.level,
                            lead.hp,
                            lead.max_hp
                        )
                    });
                if let Some(summary) = summary {
                    self.state.lock().unwrap().status = summary;
                }
                observation = Some(current);
            }
            let period = Duration::from_nanos(16_742_706 * chunk.len() as u64 / speed as u64);
            thread::sleep(period.saturating_sub(started.elapsed()));
        }
        observation.ok_or_else(|| "Empty schedule".into())
    }

    fn frames(&self) -> u64 {
        self.frames
    }
}

/// Run the local co-player (grind one level on Route 1) with live rendering.
/// Returns the controller owner and epoch the supervisor continues with.
fn co_play(
    client: &mut Client,
    state: &Arc<Mutex<State>>,
    audio: Option<&(u32, audio::Sink)>,
    audio_rate: u32,
) -> Result<(Owner, u64)> {
    let reply = client.request(Command::Control {
        owner: Owner::Agent,
    })?;
    if let Some(error) = reply.header.error {
        state.lock().unwrap().status = format!("Co-player unavailable: {error}");
        return Ok((reply.header.owner, reply.header.epoch));
    }
    {
        let mut state = state.lock().unwrap();
        state.owner = Owner::Agent;
        state.task_running = true;
        state.keys = 0;
        state.status = "Co-player starting. Press any key to take the controller.".into();
    }
    let mut driver = UiDriver {
        client,
        state,
        audio,
        audio_rate,
        epoch: reply.header.epoch,
        frames: 0,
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
        pokebrute::grind::to_route_1(&mut driver)?;
        let goal = pokebrute::grind::Goal {
            target_level: level.saturating_add(1),
            heal_below_percent: 40,
            max_battles: 30,
        };
        pokebrute::grind::grind(&mut driver, goal, pokebrute::grind::heal_at_home, 600_000)
    })();
    let mut state = state.lock().unwrap();
    state.task_running = false;
    state.keys = 0;
    state.status = match result {
        Ok(report) => format!(
            "Co-player finished ({}): Lv{} to Lv{}, {} battles won, {} heals. You have the controller.",
            report.stop_reason, report.start_level, report.end_level, report.won, report.heals
        ),
        Err(error) if error.to_string() == TAKEN_OVER => {
            "You took the controller. The co-player stopped; nothing it planned will run.".into()
        }
        Err(error) => format!("Co-player paused: {error}. You have the controller."),
    };
    // Hand back to the user unless they paused; the supervisor then issues
    // the new owner, which advances the epoch and revokes the co-player.
    if state.owner == Owner::Agent {
        state.owner = Owner::Manual;
    }
    Ok((Owner::Agent, driver.epoch))
}

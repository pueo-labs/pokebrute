//! Replay window for playing back a verified proof recording with video,
//! sound (at 1x), pause, speed control, and saved-state marker jumps.

use super::{audio, theme};
use crate::{find::Bridge, runtime::Runtime};
use pokebrute::{
    Result,
    flash::FlashLimiter,
    game::{self, Game},
    proof::{self, Check, Inputs, Proof},
    replay::{Marker, PlaybackMode, ReplaySession, ReplaySpeed, status_caption},
    session::evidence,
    takeover::{TakeoverSession, owner_badge},
};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer,
    TimerMode, VecModel,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

slint::slint! {
    #[edition = "1.19"]
    import { Button, Palette } from "std-widgets.slint";

    export struct MarkerItem { label: string, frame: int }

    export component ReplayApp inherits Window {
        title: "PokéBrute Replay";
        preferred-width: 960px; preferred-height: 680px;
        min-width: 720px; min-height: 520px;
        background: #0e1416;
        default-font-size: 14px;

        in property <string> game-title: "Loading recording";
        in property <string> mode-badge: "REPLAY";
        in property <string> status-caption: "REPLAY  |  Game time 00:00 / 00:00";
        in property <string> note-text;
        in property <string> error-text;
        in property <image> game-image;
        in property <int> screen-width: 160;
        in property <int> screen-height: 144;
        in property <bool> paused: false;
        in property <bool> finished: false;
        in property <bool> taken-over: false;
        in property <bool> flash-limiter-enabled: true;
        in property <bool> reduced-motion: false;
        in property <bool> clean-capture: false;
        in property <string> speed-text: "1x";
        in property <float> progress: 0;
        in property <[MarkerItem]> markers;

        callback toggle-pause();
        callback cycle-speed();
        callback jump-marker(int);
        callback takeover-key();
        callback hand-back();
        callback game-key(int, bool);
        callback toggle-flash-limiter();
        callback toggle-reduced-motion();
        callback toggle-clean-capture();
        callback focus-player();

        focus-player => { player-input.focus(); }
        init => { Palette.color-scheme = ColorScheme.dark; }

        function gb-key-code(text: string) -> int {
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
            padding: root.clean-capture ? 0px : 16px;
            spacing: root.clean-capture ? 0px : 12px;

            if !root.clean-capture: HorizontalLayout {
                height: 44px; spacing: 12px;
                Rectangle { width: 4px; background: root.taken-over ? #e5c15b : #6e9fd4; border-radius: 2px; }
                VerticalLayout {
                    alignment: center; horizontal-stretch: 1;
                    Text {
                        text: root.game-title; color: #f4f0df;
                        font-size: 16px; font-weight: 600; overflow: elide;
                    }
                    Text {
                        text: root.status-caption; color: #c9d3d2;
                        font-size: 12px; overflow: elide;
                    }
                }
                VerticalLayout {
                    alignment: center;
                    Rectangle {
                        width: 112px; height: 32px; border-radius: 16px;
                        background: root.taken-over ? #3a3219 : #1a2d44;
                        border-width: 1px;
                        border-color: root.taken-over ? #e5c15b : #6e9fd4;
                        accessible-role: text;
                        accessible-label: "Playback mode: " + root.mode-badge;
                        Text {
                            text: root.mode-badge;
                            color: root.taken-over ? #f1d98a : #e4f0fb;
                            font-size: 13px; font-weight: 700; letter-spacing: 1px;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                    }
                }
                if root.taken-over: Button {
                    text: "Hand back"; width: 96px;
                    clicked => { root.hand-back(); root.focus-player(); }
                }
                if !root.taken-over: Button {
                    text: root.paused ? "Resume" : "Pause"; width: 92px;
                    enabled: root.error-text == "";
                    clicked => { root.toggle-pause(); root.focus-player(); }
                }
                if !root.taken-over: Button {
                    text: root.speed-text; width: 64px;
                    accessible-label: "Replay speed. Faster speeds mute audio.";
                    enabled: root.error-text == "";
                    clicked => { root.cycle-speed(); root.focus-player(); }
                }
                Button {
                    text: root.flash-limiter-enabled ? "Flash: On" : "Flash: Off"; width: 88px;
                    clicked => { root.toggle-flash-limiter(); root.focus-player(); }
                }
                Button {
                    text: root.reduced-motion ? "Motion: Low" : "Motion: Std"; width: 98px;
                    clicked => { root.toggle-reduced-motion(); root.focus-player(); }
                }
                Button {
                    text: "1080p"; width: 64px;
                    accessible-label: "Chrome-free 1080p local window. Connects to nothing.";
                    clicked => { root.toggle-clean-capture(); root.focus-player(); }
                }
            }

            Rectangle {
                vertical-stretch: 1; background: #070b0c;
                border-radius: root.clean-capture ? 0px : 10px;
                border-width: root.clean-capture ? 0px : 1px; border-color: #283538;
                player-input := FocusScope {
                    accessible-role: groupbox;
                    accessible-label: "Replay screen. Press T to take over on the displayed frame. Game keys do nothing before T.";
                    property <int> scale: max(
                        1,
                        min(
                            floor((self.width - 16px) / (root.screen-width * 1px)),
                            floor((self.height - 16px) / (root.screen-height * 1px))
                        )
                    );
                    key-pressed(event) => {
                        if event.modifiers.control || event.modifiers.alt || event.modifiers.meta {
                            return reject;
                        }
                        if event.text == Key.Escape && root.clean-capture {
                            root.toggle-clean-capture();
                            return accept;
                        }
                        if event.text == "t" || event.text == "T" {
                            root.takeover-key();
                            return accept;
                        }
                        if root.taken-over {
                            let code = root.gb-key-code(event.text);
                            if code != 0 {
                                root.game-key(code, true);
                                return accept;
                            }
                        }
                        if !root.taken-over && event.text == " " {
                            root.toggle-pause();
                            return accept;
                        }
                        if !root.taken-over && (event.text == "s" || event.text == "S") {
                            root.cycle-speed();
                            return accept;
                        }
                        return reject;
                    }
                    key-released(event) => {
                        if root.taken-over {
                            let code = root.gb-key-code(event.text);
                            if code != 0 {
                                root.game-key(code, false);
                                return accept;
                            }
                        }
                        return reject;
                    }
                    Image {
                        width: parent.scale * root.screen-width * 1px;
                        height: parent.scale * root.screen-height * 1px;
                        x: (parent.width - self.width) / 2;
                        y: (parent.height - self.height) / 2;
                        source: root.game-image;
                        image-fit: contain;
                        image-rendering: pixelated;
                    }
                    if root.error-text != "": Rectangle {
                        background: #0e1416; border-radius: 10px;
                        VerticalLayout {
                            alignment: center; padding: 32px; spacing: 8px;
                            Text {
                                text: "Replay cannot start"; color: #d9534f;
                                font-size: 20px; font-weight: 600;
                            }
                            Text {
                                text: root.error-text; color: #f4f0df;
                                font-size: 13px; wrap: word-wrap;
                            }
                        }
                    }
                }
            }

            if !root.clean-capture: Rectangle {
                height: 6px; border-radius: 3px; background: #2a383b;
                Rectangle {
                    x: 0; y: 0; height: parent.height; border-radius: 3px;
                    background: root.finished ? #5cb85c : #6e9fd4;
                    width: parent.width * max(0, min(1, root.progress));
                }
            }

            if !root.clean-capture: HorizontalLayout {
                spacing: 8px;
                Text {
                    text: "Jump to:"; color: #8fa1a2;
                    font-size: 12px; vertical-alignment: center;
                }
                for marker in root.markers: Button {
                    text: marker.label;
                    enabled: root.error-text == "" && !root.taken-over;
                    clicked => { root.jump-marker(marker.frame); root.focus-player(); }
                }
                Rectangle { horizontal-stretch: 1; }
                if root.note-text != "": Text {
                    text: root.note-text; color: #8fa1a2;
                    font-size: 11px; vertical-alignment: center; overflow: elide;
                }
            }
        }
    }
}

/// Validated proof inputs ready to run in the replay worker.
pub struct LoadedReplay {
    pub proof: Proof,
    pub game: Game,
    pub rom: Vec<u8>,
    pub start: Vec<u8>,
    pub inputs: Inputs,
    pub markers: Vec<Marker>,
    pub bridge_note: Option<String>,
}

/// Validate that the proof directory, ROM, and native bridge agree before
/// booting the replay worker.
pub fn validate_replay_inputs(
    proof_dir: &Path,
    rom_path: &Path,
    backend: &Path,
) -> Result<LoadedReplay> {
    let (proof, start) = evidence::load_proof(proof_dir)?;
    let rom = game::read_bounded(rom_path, game::MAX_ROM_SIZE, "ROM")?;
    let checks = [
        Check::new("ROM", &proof.rom_sha256, game::sha256(&rom)),
        Check::new("starting save", &proof.start_sha256, game::sha256(&start)),
    ];
    if let Some(failed) = checks.iter().find(|check| !check.ok) {
        return Err(format!("Proof {} check failed", failed.name).into());
    }
    let game = Game::identify(&rom)?;
    if proof.game_id != game.id() {
        return Err(format!(
            "Proof game '{}' does not match ROM '{}'",
            proof.game_id,
            game.id()
        )
        .into());
    }
    let inputs = proof.schedule()?;
    let bridge = Bridge::read(backend)?;
    let engine_checks = [
        Check::new("engine", &proof.engine, &bridge.engine),
        Check::new("bridge ABI", proof.bridge_abi, bridge.abi),
        Check::new("clock", proof.clock_epoch_ms, proof::CLOCK_EPOCH_MS),
    ];
    if let Some(failed) = engine_checks.iter().find(|check| !check.ok) {
        return Err(format!(
            "Cannot replay with this engine ({} mismatch: expected {}, got {})",
            failed.name, failed.expected, failed.got
        )
        .into());
    }
    let bridge_note = (proof.bridge_sha256 != bridge.sha256)
        .then(|| "Bridge binary differs from the proof build; playback may diverge.".to_owned());
    let markers = pokebrute::replay::markers_for_proof(&proof);
    Ok(LoadedReplay {
        proof,
        game,
        rom,
        start,
        inputs,
        markers,
        bridge_note,
    })
}

struct Shared {
    paused: bool,
    speed: ReplaySpeed,
    closed: bool,
    jump_to: Option<u64>,
    taken_over: bool,
    takeover_requested: bool,
    hand_back_requested: bool,
    manual_keys: u8,
    manual_logged_frames: u64,
    pixels: Option<Vec<u8>>,
    frame: u64,
    total_frames: u64,
    finished: bool,
    note: String,
    error: Option<String>,
    flash_limiter: FlashLimiter,
    reduced_motion: bool,
    clean_capture: bool,
    render_clock: Instant,
}

fn handle_replay_toggle_pause(state: &mut Shared) {
    if state.taken_over || (state.finished && state.paused) {
        return;
    }
    state.paused = !state.paused;
}

fn handle_replay_cycle_speed(state: &mut Shared) {
    if state.taken_over {
        return;
    }
    state.speed = state.speed.cycle();
}

fn handle_replay_jump_marker(state: &mut Shared, frame: i32) {
    if state.taken_over || frame < 0 {
        return;
    }
    state.jump_to = Some(frame as u64);
    state.finished = false;
}

fn handle_replay_takeover(state: &mut Shared) {
    if !state.taken_over {
        state.taken_over = true;
        state.takeover_requested = true;
        state.hand_back_requested = false;
        state.jump_to = None;
        state.manual_keys = 0;
        state.paused = true;
    }
}

fn handle_replay_hand_back(state: &mut Shared) {
    if state.taken_over {
        state.taken_over = false;
        state.hand_back_requested = true;
        state.takeover_requested = false;
        state.jump_to = None;
        state.manual_keys = 0;
    }
}

fn handle_replay_game_key(state: &mut Shared, keys: i32, down: bool) {
    // Per #156: game keys do nothing before T takes over.
    if !state.taken_over {
        return;
    }
    if down {
        state.manual_keys |= keys as u8;
    } else {
        state.manual_keys &= !(keys as u8);
    }
}

const FRAME_STEP: Duration = Duration::from_micros(16_667);

/// Optional parent session and checkpoint backing persistent replay takeover
/// via `pokebrute::session::branch` (#156).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayOrigin {
    pub session_dir: PathBuf,
    pub checkpoint_id: String,
}

/// Default sibling directory outside `session_dir` for persisted replay
/// takeover branches so the parent session directory tree is never mutated.
pub fn default_branches_root(session_dir: &Path) -> Result<PathBuf> {
    let parent = session_dir
        .parent()
        .ok_or("Session directory has no parent folder for takeover branches")?;
    Ok(parent.join("takeover-branches"))
}

/// Persist an isolated takeover branch on disk from `origin` without mutating
/// the parent session directory tree or proof directory. Refuses any
/// `branches_root` located inside (or equal to) `origin.session_dir`.
pub fn persist_takeover_branch(
    origin: &ReplayOrigin,
    branches_root: &Path,
) -> Result<(PathBuf, String)> {
    let session_canon = std::fs::canonicalize(&origin.session_dir)?;
    if branches_root.starts_with(&origin.session_dir) || branches_root.starts_with(&session_canon) {
        return Err("Takeover branches directory must live outside the parent session".into());
    }
    std::fs::create_dir_all(branches_root)?;
    let root_canon = std::fs::canonicalize(branches_root)?;
    if root_canon.starts_with(&session_canon) {
        return Err("Takeover branches directory must live outside the parent session".into());
    }
    pokebrute::session::branch(&origin.session_dir, &origin.checkpoint_id, &root_canon)
}

/// Open the replay window for a proof directory and ROM.
pub fn run(proof_dir: &Path, rom_path: &Path, backend: &Path) -> Result<()> {
    run_with_origin(proof_dir, rom_path, backend, None)
}

/// Open the replay window with an optional parent session checkpoint so
/// pressing `T` persists an isolated branch via `session::branch`.
pub fn run_with_origin(
    proof_dir: &Path,
    rom_path: &Path,
    backend: &Path,
    origin: Option<ReplayOrigin>,
) -> Result<()> {
    let loaded = validate_replay_inputs(proof_dir, rom_path, backend)?;
    let app = ReplayApp::new()?;
    let (screen_w, screen_h) = loaded.game.platform().screen();
    app.set_game_title(format!("{}  -  {}", loaded.game.name(), loaded.proof.method).into());
    app.set_mode_badge(PlaybackMode::Replay.badge().into());
    app.set_screen_width(screen_w as i32);
    app.set_screen_height(screen_h as i32);
    app.set_status_caption(status_caption(ReplaySpeed::X1, 0, loaded.proof.frames, None).into());
    app.set_markers(ModelRc::new(VecModel::from(
        loaded
            .markers
            .iter()
            .filter_map(|marker| {
                i32::try_from(marker.frame).ok().map(|frame| MarkerItem {
                    label: marker.label.clone().into(),
                    frame,
                })
            })
            .collect::<Vec<_>>(),
    )));

    let (_output, sink) = match audio::Output::start() {
        Ok((output, sink)) => {
            let rate = output.rate;
            (Some(output), Some((rate, sink)))
        }
        Err(error) => {
            eprintln!("Audio unavailable for replay: {error}");
            (None, None)
        }
    };

    let initial_note = loaded.bridge_note.clone().unwrap_or_default();
    let shared = Arc::new(Mutex::new(Shared {
        paused: false,
        speed: ReplaySpeed::X1,
        closed: false,
        jump_to: None,
        taken_over: false,
        takeover_requested: false,
        hand_back_requested: false,
        manual_keys: 0,
        manual_logged_frames: 0,
        pixels: None,
        frame: 0,
        total_frames: loaded.proof.frames,
        finished: false,
        note: initial_note,
        error: None,
        flash_limiter: FlashLimiter::new(),
        reduced_motion: false,
        clean_capture: false,
        render_clock: Instant::now(),
    }));

    {
        let shared = Arc::clone(&shared);
        app.on_toggle_pause(move || {
            handle_replay_toggle_pause(&mut shared.lock().unwrap());
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_cycle_speed(move || {
            handle_replay_cycle_speed(&mut shared.lock().unwrap());
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_jump_marker(move |frame| {
            handle_replay_jump_marker(&mut shared.lock().unwrap(), frame);
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_takeover_key(move || {
            handle_replay_takeover(&mut shared.lock().unwrap());
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_hand_back(move || {
            handle_replay_hand_back(&mut shared.lock().unwrap());
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_game_key(move |keys, down| {
            handle_replay_game_key(&mut shared.lock().unwrap(), keys, down);
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_toggle_flash_limiter(move || {
            let mut state = shared.lock().unwrap();
            let next = !state.flash_limiter.enabled();
            state.flash_limiter.set_enabled(next);
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_toggle_reduced_motion(move || {
            let mut state = shared.lock().unwrap();
            let reduced = !state.reduced_motion;
            state.reduced_motion = reduced;
            state.flash_limiter.set_reduced_motion(reduced);
        });
    }
    {
        let weak = app.as_weak();
        let shared = Arc::clone(&shared);
        app.on_toggle_clean_capture(move || {
            let clean = {
                let mut state = shared.lock().unwrap();
                state.clean_capture = !state.clean_capture;
                state.clean_capture
            };
            if let Some(app) = weak.upgrade() {
                app.set_clean_capture(clean);
                let (w, h) = if clean {
                    (1920u32, 1080u32)
                } else {
                    (960u32, 680u32)
                };
                app.window()
                    .set_size(slint::LogicalSize::new(w as f32, h as f32));
            }
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.window().on_close_requested(move || {
            shared.lock().unwrap().closed = true;
            CloseRequestResponse::HideWindow
        });
    }

    let worker = {
        let shared = Arc::clone(&shared);
        let backend = backend.to_owned();
        thread::spawn(move || {
            if let Err(error) = worker_loop(&shared, loaded, &backend, sink, origin) {
                let mut state = shared.lock().unwrap();
                state.error = Some(error.to_string());
                state.paused = true;
            }
        })
    };

    let timer = Timer::default();
    {
        let weak = app.as_weak();
        let shared = Arc::clone(&shared);
        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let mut state = shared.lock().unwrap();
            let mut pixels = state.pixels.take();
            let ts_ms = state.render_clock.elapsed().as_millis() as u64;
            if let Some(frame_buf) = pixels.as_mut() {
                state
                    .flash_limiter
                    .process(frame_buf, screen_w as u32, screen_h as u32, ts_ms);
            }
            let paused = state.paused;
            let speed = state.speed;
            let frame = state.frame;
            let total = state.total_frames;
            let finished = state.finished;
            let taken_over = state.taken_over;
            let manual_frames = state.manual_logged_frames;
            let flash_on = state.flash_limiter.enabled();
            let reduced = state.reduced_motion;
            let clean = state.clean_capture;
            let note = state.note.clone();
            let error = state.error.clone();
            drop(state);

            if let Some(pixels) = pixels {
                let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &pixels,
                    screen_w as u32,
                    screen_h as u32,
                );
                app.set_game_image(Image::from_rgba8_premultiplied(buffer));
            }
            app.set_paused(paused);
            app.set_finished(finished);
            app.set_taken_over(taken_over);
            app.set_flash_limiter_enabled(flash_on);
            app.set_reduced_motion(reduced);
            app.set_clean_capture(clean);
            app.set_mode_badge(owner_badge(taken_over).into());
            app.set_speed_text(speed.label().into());
            let caption = if taken_over {
                format!(
                    "YOU  |  Isolated branch at frame {frame} ({manual_frames} manual frames logged)"
                )
            } else {
                status_caption(speed, frame, total, None)
            };
            app.set_status_caption(caption.into());
            app.set_progress(frame as f32 / total.max(1) as f32);
            app.set_note_text(note.into());
            if let Some(error) = error {
                app.set_error_text(error.into());
            }
        });
    }

    // Touch theme module so its dark palette definition stays linked cleanly.
    let _ = theme::ThemeKind::Night;
    app.invoke_focus_player();
    let result = app.run();
    shared.lock().unwrap().closed = true;
    worker.join().map_err(|_| "Replay worker panicked")?;
    result?;
    Ok(())
}

fn worker_loop(
    shared: &Arc<Mutex<Shared>>,
    loaded: LoadedReplay,
    backend: &Path,
    sink: Option<(u32, audio::Sink)>,
    origin: Option<ReplayOrigin>,
) -> Result<()> {
    let runtime = Runtime::open(
        backend,
        loaded.game.platform(),
        &loaded.rom,
        &loaded.start,
        false,
    )?;
    let mut session = ReplaySession::new(runtime, &loaded.inputs, loaded.markers)?;
    let mut active_takeover: Option<TakeoverSession<Runtime>> = None;
    let mut audio_on = false;
    let mut next_tick = Instant::now();

    loop {
        let (closed, paused, speed, jump_to, takeover_req, hand_back_req, manual_keys) = {
            let mut state = shared.lock().unwrap();
            (
                state.closed,
                state.paused,
                state.speed,
                state.jump_to.take(),
                std::mem::take(&mut state.takeover_requested),
                std::mem::take(&mut state.hand_back_requested),
                state.manual_keys,
            )
        };
        if closed {
            break;
        }

        if takeover_req && active_takeover.is_none() {
            if audio_on {
                session.machine_mut().configure_audio(0)?;
                audio_on = false;
            }
            if let Some((_, audio_sink)) = &sink {
                audio_sink.clear();
            }
            let target_frame = session.frame();
            let branch_runtime = Runtime::open(
                backend,
                loaded.game.platform(),
                &loaded.rom,
                &loaded.start,
                false,
            )?;
            let (branch, pixels) = TakeoverSession::from_replay(
                &mut session,
                target_frame,
                &loaded.inputs,
                origin.as_ref().map(|o| o.session_dir.clone()),
                branch_runtime,
            )?;
            active_takeover = Some(branch);
            let persisted_note = if let Some(orig) = origin.as_ref() {
                let result = default_branches_root(&orig.session_dir)
                    .and_then(|root| persist_takeover_branch(orig, &root));
                match result {
                    Ok((branch_dir, _)) => format!(
                        "Isolated branch saved at {}; parent recording untouched.",
                        branch_dir.display()
                    ),
                    Err(error) => {
                        format!("Isolated branch active in memory (disk branch skipped: {error}).")
                    }
                }
            } else {
                format!("Isolated branch from frame {target_frame}; parent recording untouched.")
            };
            let mut state = shared.lock().unwrap();
            state.manual_logged_frames = 0;
            state.frame = target_frame;
            state.note = persisted_note;
            if pixels.is_some() {
                state.pixels = pixels;
            }
            next_tick = Instant::now() + FRAME_STEP;
            continue;
        }

        if hand_back_req {
            if let Some(branch) = active_takeover.take() {
                let handoff = branch.hand_back()?;
                let mut state = shared.lock().unwrap();
                state.frame = session.frame();
                state.note = format!(
                    "Handed back ({} manual frames logged from frame {}). Parent replay unchanged.",
                    handoff.manual_inputs.frames(),
                    handoff.origin.parent_frame
                );
                state.paused = false;
            }
            next_tick = Instant::now() + FRAME_STEP;
            continue;
        }

        if let Some(branch) = active_takeover.as_mut() {
            let pixels = branch.play_manual(manual_keys, 1, true)?;
            {
                let mut state = shared.lock().unwrap();
                state.frame = branch.frame();
                state.manual_logged_frames = branch.manual_inputs().frames();
                if pixels.is_some() {
                    state.pixels = pixels;
                }
            }
            let now = Instant::now();
            if next_tick > now {
                thread::sleep(next_tick - now);
                next_tick += FRAME_STEP;
            } else {
                next_tick = now + FRAME_STEP;
            }
            continue;
        }

        if let Some(target) = jump_to {
            if let Some((_, audio_sink)) = &sink {
                audio_sink.clear();
            }
            if audio_on {
                session.machine_mut().configure_audio(0)?;
                audio_on = false;
            }
            let pixels = session.jump_to(target)?;
            let mut state = shared.lock().unwrap();
            state.frame = session.frame();
            state.finished = session.finished();
            if pixels.is_some() {
                state.pixels = pixels;
            }
            next_tick = Instant::now() + FRAME_STEP;
            continue;
        }

        let want_audio = sink.is_some() && !paused && speed.audio_enabled() && !session.finished();
        if want_audio != audio_on {
            if want_audio {
                if let Some((rate, audio_sink)) = &sink {
                    audio_sink.clear();
                    session.machine_mut().configure_audio(*rate)?;
                }
            } else {
                session.machine_mut().configure_audio(0)?;
                if let Some((_, audio_sink)) = &sink {
                    audio_sink.clear();
                }
            }
            audio_on = want_audio;
        }

        if paused || session.finished() {
            thread::sleep(Duration::from_millis(15));
            next_tick = Instant::now() + FRAME_STEP;
            continue;
        }

        let outcome = session.step(speed.factor() as usize, true, audio_on)?;
        if audio_on
            && !outcome.audio.is_empty()
            && let Some((_, audio_sink)) = &sink
        {
            audio_sink.push(&outcome.audio);
        }
        {
            let mut state = shared.lock().unwrap();
            state.frame = outcome.frame;
            state.finished = outcome.finished;
            if outcome.pixels.is_some() {
                state.pixels = outcome.pixels;
            }
        }

        let now = Instant::now();
        if next_tick > now {
            thread::sleep(next_tick - now);
            next_tick += FRAME_STEP;
        } else {
            next_tick = now + FRAME_STEP;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn replay_ignores_game_keys_until_t_and_switches_owner_immediately() {
        let mut shared = Shared {
            paused: false,
            speed: ReplaySpeed::X1,
            closed: false,
            jump_to: None,
            taken_over: false,
            takeover_requested: false,
            hand_back_requested: false,
            manual_keys: 0,
            manual_logged_frames: 0,
            pixels: None,
            frame: 42,
            total_frames: 100,
            finished: false,
            note: String::new(),
            error: None,
            flash_limiter: FlashLimiter::new(),
            reduced_motion: false,
            clean_capture: false,
            render_clock: Instant::now(),
        };
        // Before T: every game key is ignored.
        for key in [1, 2, 4, 8, 16, 32, 64, 128] {
            handle_replay_game_key(&mut shared, key, true);
        }
        assert!(!shared.taken_over);
        assert_eq!(shared.manual_keys, 0);
        assert_eq!(owner_badge(shared.taken_over), "REPLAY");

        // Seed a pending jump before takeover and verify T clears it.
        handle_replay_jump_marker(&mut shared, 77);
        assert_eq!(shared.jump_to, Some(77));

        // Pressing T switches owner badge to YOU immediately and clears stale jump.
        let started = Instant::now();
        handle_replay_takeover(&mut shared);
        assert!(shared.taken_over);
        assert!(shared.takeover_requested);
        assert_eq!(shared.jump_to, None);
        assert_eq!(owner_badge(shared.taken_over), "YOU");
        assert!(started.elapsed().as_millis() < 100);

        // During takeover, replay controls (jump, speed, pause) are ignored.
        let paused_before = shared.paused;
        let speed_before = shared.speed;
        handle_replay_jump_marker(&mut shared, 12);
        handle_replay_cycle_speed(&mut shared);
        handle_replay_toggle_pause(&mut shared);
        assert_eq!(shared.jump_to, None);
        assert_eq!(shared.speed, speed_before);
        assert_eq!(shared.paused, paused_before);

        // After T: game keys flow to the isolated branch.
        handle_replay_game_key(&mut shared, 1, true);
        assert_eq!(shared.manual_keys, 1);
        handle_replay_game_key(&mut shared, 1, false);
        assert_eq!(shared.manual_keys, 0);

        // Handing back restores REPLAY badge, keeps jump cleared, and re-enables controls.
        handle_replay_hand_back(&mut shared);
        assert!(!shared.taken_over);
        assert!(shared.hand_back_requested);
        assert_eq!(shared.jump_to, None);
        assert_eq!(owner_badge(shared.taken_over), "REPLAY");
        handle_replay_jump_marker(&mut shared, 25);
        assert_eq!(shared.jump_to, Some(25));
        handle_replay_cycle_speed(&mut shared);
        assert_ne!(shared.speed, speed_before);
    }

    #[test]
    fn persist_takeover_branch_creates_isolated_session_without_touching_parent() {
        let scratch = std::env::temp_dir().join(format!(
            "pokebrute-replay-branch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&scratch).unwrap();

        // Build a minimal valid synthetic Yellow ROM matching Game::identify?
        // Actually use session::checkpoint::create directly only if ROM is present;
        // verify non-existent origin fails cleanly without touching directories.
        let missing = ReplayOrigin {
            session_dir: scratch.join("missing-session"),
            checkpoint_id: "ckpt-missing".into(),
        };
        let branches_root = scratch.join("branches");
        assert!(persist_takeover_branch(&missing, &branches_root).is_err());

        // When POKEBRUTE_CRYSTAL_ROM is set in local dev, verify real session::branch
        // keeps every parent session file byte-identical.
        if let Some(rom_path) = std::env::var_os("POKEBRUTE_CRYSTAL_ROM") {
            let parent_dir =
                pokebrute::session::prepare(Path::new(&rom_path), None, &scratch).unwrap();
            let manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(parent_dir.join("session.json")).unwrap())
                    .unwrap();
            let session_id = manifest["session_id"].as_str().unwrap();
            let rom_sha256 = manifest["rom_sha256"].as_str().unwrap();
            let mut state_bytes = vec![0u8; game::Game::Crystal.platform().state_bytes()];
            state_bytes[0..4]
                .copy_from_slice(&game::Game::Crystal.platform().state_magic().to_le_bytes());
            let save_bytes = vec![0u8; game::Game::Crystal.save_bytes()];
            let checkpoint_id = pokebrute::session::checkpoint::create(
                &parent_dir.join("checkpoints"),
                pokebrute::session::checkpoint::Capture {
                    session_id,
                    rom_sha256,
                    engine: "synthetic-test",
                    frame: 120,
                    label: "replay-takeover",
                    save_revision: 0,
                    state: &state_bytes,
                    save: &save_bytes,
                    origin: None,
                },
            )
            .unwrap();
            let before_manifest = fs::read(parent_dir.join("session.json")).unwrap();
            let before_state = fs::read(
                parent_dir
                    .join("checkpoints")
                    .join(&checkpoint_id)
                    .join("state.bin"),
            )
            .unwrap();
            let mut before_entries: Vec<String> = fs::read_dir(&parent_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            before_entries.sort();

            // Writing inside the parent session directory must be refused.
            let inside = parent_dir.join("takeover-branches");
            assert!(
                persist_takeover_branch(
                    &ReplayOrigin {
                        session_dir: parent_dir.clone(),
                        checkpoint_id: checkpoint_id.clone(),
                    },
                    &inside,
                )
                .is_err()
            );
            assert!(!inside.exists());

            // Writing to the default sibling folder succeeds and leaves the
            // parent session directory entries and contents completely unchanged.
            let sibling_root = default_branches_root(&parent_dir).unwrap();
            let (branch_dir, _) = persist_takeover_branch(
                &ReplayOrigin {
                    session_dir: parent_dir.clone(),
                    checkpoint_id: checkpoint_id.clone(),
                },
                &sibling_root,
            )
            .unwrap();
            assert!(branch_dir.join("session.json").is_file());
            assert_ne!(branch_dir, parent_dir);
            assert!(!branch_dir.starts_with(&parent_dir));
            let mut after_entries: Vec<String> = fs::read_dir(&parent_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            after_entries.sort();
            assert_eq!(after_entries, before_entries);
            assert_eq!(
                fs::read(parent_dir.join("session.json")).unwrap(),
                before_manifest
            );
            assert_eq!(
                fs::read(
                    parent_dir
                        .join("checkpoints")
                        .join(&checkpoint_id)
                        .join("state.bin"),
                )
                .unwrap(),
                before_state
            );
        }
        let _ = fs::remove_dir_all(&scratch);
    }

    #[test]
    fn validate_replay_inputs_rejects_mismatched_rom_or_start_save() {
        let scratch = std::env::temp_dir().join(format!(
            "pokebrute-replay-validate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&scratch).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(scratch.clone());

        let rom_path = scratch.join("rom.gb");
        let rom = b"synthetic-crystal-rom";
        fs::write(&rom_path, rom).unwrap();
        let start = game::blank_save();
        let proof = Proof {
            schema_version: proof::SCHEMA_VERSION,
            game_id: Game::Crystal.id().into(),
            rom_sha256: game::sha256(rom),
            engine: "test-engine".into(),
            bridge_abi: 6,
            bridge_sha256: "abc".into(),
            model: 0x80,
            clock_epoch_ms: proof::CLOCK_EPOCH_MS,
            start_sha256: game::sha256(&start),
            method: "starter".into(),
            inputs: "0:10".into(),
            frames: 10,
            found: proof::Found {
                frame: 10,
                place: proof::Place::Party,
                species_index: 155,
                dvs: Some(game::Dvs::from_packed([0xaa, 0xaa])),
                starter: None,
                memory_sha256: "deadbeef".into(),
            },
            saved: None,
            shows: proof::SHOWS.into(),
            does_not_show: proof::DOES_NOT_SHOW.into(),
        };
        let proof_dir = evidence::save_proof(&scratch, &proof, &start).unwrap();

        let wrong_rom = scratch.join("wrong.gb");
        fs::write(&wrong_rom, b"not-the-rom").unwrap();
        let err = validate_replay_inputs(&proof_dir, &wrong_rom, Path::new("missing"))
            .err()
            .unwrap();
        assert!(err.to_string().contains("ROM"), "{err}");

        let mut bad_start = start;
        bad_start[0] ^= 1;
        fs::write(proof_dir.join(evidence::START), bad_start).unwrap();
        let err = validate_replay_inputs(&proof_dir, &rom_path, Path::new("missing"))
            .err()
            .unwrap();
        assert!(err.to_string().contains("starting save"), "{err}");
    }
}

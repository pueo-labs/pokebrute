//! Replay window for playing back a verified proof recording with video,
//! sound (at 1x), pause, speed control, and saved-state marker jumps.

use super::{audio, theme};
use crate::{find::Bridge, runtime::Runtime};
use pokebrute::{
    Result,
    game::{self, Game},
    proof::{self, Check, Inputs, Proof},
    replay::{Marker, PlaybackMode, ReplaySession, ReplaySpeed, status_caption},
    session::evidence,
};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer,
    TimerMode, VecModel,
};
use std::{
    path::Path,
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
        in property <string> speed-text: "1x";
        in property <float> progress: 0;
        in property <[MarkerItem]> markers;

        callback toggle-pause();
        callback cycle-speed();
        callback jump-marker(int);
        callback focus-player();

        focus-player => { player-input.focus(); }
        init => { Palette.color-scheme = ColorScheme.dark; }

        VerticalLayout {
            padding: 16px; spacing: 12px;

            HorizontalLayout {
                height: 44px; spacing: 12px;
                Rectangle { width: 4px; background: #6e9fd4; border-radius: 2px; }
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
                        background: #1a2d44; border-width: 1px; border-color: #6e9fd4;
                        accessible-role: text;
                        accessible-label: "Playback mode: " + root.mode-badge;
                        Text {
                            text: root.mode-badge; color: #e4f0fb;
                            font-size: 13px; font-weight: 700; letter-spacing: 1px;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                    }
                }
                Button {
                    text: root.paused ? "Resume" : "Pause"; width: 92px;
                    enabled: root.error-text == "";
                    clicked => { root.toggle-pause(); root.focus-player(); }
                }
                Button {
                    text: root.speed-text; width: 64px;
                    accessible-label: "Replay speed. Faster speeds mute audio.";
                    enabled: root.error-text == "";
                    clicked => { root.cycle-speed(); root.focus-player(); }
                }
            }

            Rectangle {
                vertical-stretch: 1; background: #070b0c;
                border-radius: 10px; border-width: 1px; border-color: #283538;
                player-input := FocusScope {
                    accessible-role: groupbox;
                    accessible-label: "Replay screen. Space pauses or resumes; S changes speed. Game inputs are ignored.";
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
                        if event.text == " " {
                            root.toggle-pause();
                            return accept;
                        }
                        if event.text == "s" || event.text == "S" {
                            root.cycle-speed();
                            return accept;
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

            Rectangle {
                height: 6px; border-radius: 3px; background: #2a383b;
                Rectangle {
                    x: 0; y: 0; height: parent.height; border-radius: 3px;
                    background: root.finished ? #5cb85c : #6e9fd4;
                    width: parent.width * max(0, min(1, root.progress));
                }
            }

            HorizontalLayout {
                spacing: 8px;
                Text {
                    text: "Jump to:"; color: #8fa1a2;
                    font-size: 12px; vertical-alignment: center;
                }
                for marker in root.markers: Button {
                    text: marker.label;
                    enabled: root.error-text == "";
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
    pixels: Option<Vec<u8>>,
    frame: u64,
    total_frames: u64,
    finished: bool,
    note: String,
    error: Option<String>,
}

const FRAME_STEP: Duration = Duration::from_micros(16_667);

/// Open the replay window for a proof directory and ROM.
pub fn run(proof_dir: &Path, rom_path: &Path, backend: &Path) -> Result<()> {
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
        pixels: None,
        frame: 0,
        total_frames: loaded.proof.frames,
        finished: false,
        note: initial_note,
        error: None,
    }));

    {
        let shared = Arc::clone(&shared);
        app.on_toggle_pause(move || {
            let mut state = shared.lock().unwrap();
            if state.finished && state.paused {
                return;
            }
            state.paused = !state.paused;
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_cycle_speed(move || {
            let mut state = shared.lock().unwrap();
            state.speed = state.speed.cycle();
        });
    }
    {
        let shared = Arc::clone(&shared);
        app.on_jump_marker(move |frame| {
            let mut state = shared.lock().unwrap();
            if frame >= 0 {
                state.jump_to = Some(frame as u64);
                state.finished = false;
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
            if let Err(error) = worker_loop(&shared, loaded, &backend, sink) {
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
            let pixels = state.pixels.take();
            let paused = state.paused;
            let speed = state.speed;
            let frame = state.frame;
            let total = state.total_frames;
            let finished = state.finished;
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
            app.set_speed_text(speed.label().into());
            app.set_status_caption(status_caption(speed, frame, total, None).into());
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
) -> Result<()> {
    let runtime = Runtime::open(
        backend,
        loaded.game.platform(),
        &loaded.rom,
        &loaded.start,
        false,
    )?;
    let mut session = ReplaySession::new(runtime, &loaded.inputs, loaded.markers)?;
    let mut audio_on = false;
    let mut next_tick = Instant::now();

    loop {
        let (closed, paused, speed, jump_to) = {
            let mut state = shared.lock().unwrap();
            (
                state.closed,
                state.paused,
                state.speed,
                state.jump_to.take(),
            )
        };
        if closed {
            break;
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

use crate::{
    runtime,
    worker::{Client, Command},
};
use pokebrute::{Result, control::Owner};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};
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
        preferred-width: 980px; preferred-height: 650px;
        min-width: 820px; min-height: 620px;
        background: #101719;
        default-font-size: 14px;
        in property <image> game-image;
        in property <string> status-text: "Starting your session...";
        in property <string> frame-text: "Waiting for the game";
        in property <bool> paused: false;
        in property <bool> failed: false;
        callback toggle-pause();
        callback export-save();
        callback key-input(int, bool);
        callback pulse-input(int);
        callback release-keys();
        callback focus-game();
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
                Text { text: "YELLOW"; color: #e5c15b; horizontal-alignment: right; vertical-alignment: center; font-weight: 700; }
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
                    width: 256px; spacing: 8px;
                    Text { text: "Manual play"; color: #f4f0df; font-size: 22px; font-weight: 600; }
                    Button { text: root.failed ? "Session stopped" : root.paused ? "Resume game" : "Pause game"; enabled: !root.failed; height: 40px; clicked => { root.toggle-pause(); root.focus-game(); } }
                    Button { text: "Export saved progress"; enabled: !root.failed; height: 40px; clicked => { root.export-save(); } }
                    Rectangle { height: 1px; background: #354447; }
                    Text { text: "CONTROLLER"; color: #a7b4b5; font-size: 11px; letter-spacing: 1px; }
                    HorizontalLayout { height: 34px; spacing: 6px; Button { text: "Left"; clicked => { root.pulse-input(32); } } Button { text: "Up"; clicked => { root.pulse-input(64); } } Button { text: "Right"; clicked => { root.pulse-input(16); } } }
                    HorizontalLayout { height: 34px; spacing: 6px; Button { text: "A"; clicked => { root.pulse-input(1); } } Button { text: "Down"; clicked => { root.pulse-input(128); } } Button { text: "B"; clicked => { root.pulse-input(2); } } }
                    HorizontalLayout { height: 34px; spacing: 6px; Button { text: "Select"; clicked => { root.pulse-input(4); } } Button { text: "Start"; clicked => { root.pulse-input(8); } } }
                    Text { text: "Click the game to use the keyboard.\nArrows move. Z / X are A / B.\nEnter is Start. Space is Select."; color: #a7b4b5; wrap: word-wrap; font-size: 12px; }
                    Rectangle { vertical-stretch: 1; background: transparent; }
                    Text { text: "Save inside the game before exporting. Each export is a separate file."; color: #b8c5c4; wrap: word-wrap; font-size: 12px; }
                }
            }
            Rectangle {
                height: 60px; background: #1c2729; border-radius: 8px;
                VerticalLayout { padding: 13px; spacing: 5px;
                    Text { text: root.status-text; color: #e5c15b; overflow: elide; }
                    Text { text: "Integration build: audio, gamepads, and agent tasks are not enabled yet."; color: #9cadad; font-size: 12px; }
                }
            }
        }
    }
}

struct State {
    owner: Owner,
    keys: u8,
    pulse: (u8, u8),
    export: bool,
    closed: bool,
    failed: bool,
    pixels: Option<Vec<u8>>,
    frame: u64,
    status: String,
    frame_received: Instant,
}

pub fn run(session: &Path, backend: &Path) -> Result<()> {
    // Select the only renderer in this experimental build explicitly.
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()?;
    let app = App::new()?;
    let state = Arc::new(Mutex::new(State {
        owner: Owner::Manual,
        keys: 0,
        pulse: (0, 0),
        export: false,
        closed: false,
        failed: false,
        pixels: None,
        frame: 0,
        status: "Starting your session...".into(),
        frame_received: Instant::now(),
    }));
    {
        let state = Arc::clone(&state);
        app.on_toggle_pause(move || {
            let mut state = state.lock().unwrap();
            state.owner = if state.owner == Owner::Paused {
                Owner::Manual
            } else {
                Owner::Paused
            };
            state.keys = 0;
            state.pulse = (0, 0);
        });
    }
    {
        let state = Arc::clone(&state);
        app.on_key_input(move |keys, down| {
            let mut state = state.lock().unwrap();
            if state.failed || state.owner != Owner::Manual {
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
        app.on_pulse_input(move |keys| {
            let mut state = state.lock().unwrap();
            if !state.failed && state.owner == Owner::Manual {
                state.pulse = (keys as u8, 4);
            }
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
            if let Err(error) = supervise(&state, &session, &backend) {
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
            if let Some(pixels) = state.pixels.take() {
                let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&pixels, 160, 144);
                app.set_game_image(Image::from_rgba8(buffer));
            }
            app.set_paused(state.owner == Owner::Paused);
            app.set_failed(state.failed);
            app.set_status_text(state.status.clone().into());
            app.set_frame_text(
                format!(
                    "Frame {}  |  Updated {} ms ago",
                    state.frame,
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

fn supervise(state: &Arc<Mutex<State>>, session: &Path, backend: &Path) -> Result<()> {
    let mut client = Client::spawn(session, backend)?;
    let mut owner = Owner::Paused;
    let mut epoch = 0;
    loop {
        let started = Instant::now();
        let (desired, mut keys, export, closed) = {
            let mut state = state.lock().unwrap();
            let keys = state.keys | if state.pulse.1 > 0 { state.pulse.0 } else { 0 };
            state.pulse.1 = state.pulse.1.saturating_sub(1);
            let export = std::mem::take(&mut state.export);
            (state.owner, keys, export, state.closed)
        };
        if closed {
            break;
        }
        if desired != owner {
            let reply = client.request(Command::Control { owner: desired })?;
            epoch = reply.header.epoch;
            owner = desired;
            state.lock().unwrap().status = if owner == Owner::Paused {
                "Paused. Your working session is preserved."
            } else {
                "You have the controller."
            }
            .into();
        }
        if export {
            let reply = client.request(Command::Export)?;
            state.lock().unwrap().status = match (reply.header.export, reply.header.error) {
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
                frames: 1,
                keys,
                epoch,
                owner,
            })?;
            if let Some(error) = reply.header.error {
                return Err(error.into());
            }
            if reply.pixels.len() != runtime::PIXELS {
                return Err("Worker returned no frame".into());
            }
            let mut state = state.lock().unwrap();
            state.pixels = Some(reply.pixels);
            state.frame = reply.header.frame;
            state.frame_received = Instant::now();
        }
        thread::sleep(Duration::from_nanos(16_742_706).saturating_sub(started.elapsed()));
    }
    Ok(())
}

# Development and current integration

Updated: 2026-12-17. Version 0.2.0 is a source-only development preview: <!-- current:version --> build it from this guide. There are no binary packages and no supported release. Source is hosted in the [private repository](https://github.com/pueo-labs/pokebrute). The active checkout is under `C:\GitHub\pokebrute`; the earlier OneDrive project is a retained backup.

## What works now

The Rust integration identifies the exact English Yellow ROM by SHA-256, checks the main save checksum and party structure, and creates a separate session directory from an imported save or, for a new game, from blank SRAM. A native mGBA worker boots that game from memory-backed copies, runs bounded per-frame input schedules with or without video conversion, returns real 160x144 RGBA frames, and exposes a known ROM byte for the integration check.

Runtime checkpoints capture the raw engine state and SRAM together as immutable, hash-verified artifacts bound to the session, ROM, and exact engine build. Restoring one advances the control epoch so actions planned before the restore are refused. A real-game test shows that a restored checkpoint replays byte-identical WRAM, HRAM, and frames in the same process and in a new worker process. Memory-assisted observation decodes location, player, party (species, level, HP, status, moves/PP, experience, exact DVs), battle participants, scene, and screen text from two consecutive side-effect-free WRAM/HRAM samples. Fields that disagree between samples or fail structural checks are reported as unknown. The experimental Slint window displays those frames and plays game audio through the default output device. It provides keyboard and gamepad input (the on-screen button controller was removed to give the game view the space), 1x/2x/4x speed, pause/resume, and explicit export. The worker resamples audio to the device rate with mGBA's blip_buf and drains it after every emulated frame. The window keeps about 100 ms buffered by adjusting its frame period by at most 0.5%. Underruns play silence, and faster speeds mute audio. Gamepads are polled with gilrs using a positional Nintendo layout: the east face button is A, the south face button is B, and the d-pad or left stick moves. If no audio device or gamepad backend is available, the game still plays.

Each session has an OS-level exclusive writer lock. The controller rejects stale epochs and input while paused. A five-second request watchdog terminates an unresponsive worker; a failed worker leaves a stopped interface rather than enabling imaginary control. This is crash containment, not a filesystem sandbox or verified checkpoint recovery.

Save inspection covers the main checksum and party records, including exact DVs and derived HP. It does not validate all box records, flags, or game progress. The store publishes immutable revisions and separate export directories after flushing and reading back their contents. Reopen selects the latest valid revision. Recovery from damaged or unfinished newer publications starts paused and requires acknowledgment. Graceful close flushes current SRAM; failed preservation keeps the window open. Save inside the game first. See [save preservation](save-safety.md) for the storage contract and limits.

Starter search works headlessly for Yellow and Crystal, in parallel across isolated workers, and from the desktop window with a result the player keeps or discards. A Crystal shiny starter hunt has produced a verified shiny (see below). A local scripted co-player grinds in Yellow. A generated-ROM test, not a commercial session, checks that takeover does not wait on a delayed or late fake policy, that a shadow recommendation never becomes buttons, and that a higher progress score does not earn default control when handback is slower. Measured worker admission is shared by the command line and the desktop search. Full progress equivalence, a local model that steers the game, a commercial-ROM wild hunt, egg hunts, and the hunt scheduler are not implemented. Gamepad input has not been exercised with a physical controller, including input while the window is unfocused. The current UI owns one session. The planned hunt interface targets 1-16 simultaneous sessions, with higher counts subject to measured resource limits.

## Build on Windows, macOS, and Linux

Use Rust/Cargo and CMake for shared implementation, builds, and tests. PowerShell helpers are optional Windows conveniences. Install a C/C++ toolchain, Git, CMake, Rust, and the [Slint desktop prerequisites](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backend_winit/) for the host. Debian and Ubuntu desktop builds need ALSA and udev development headers (`libasound2-dev` and `libudev-dev`) for audio and gamepads. On Arch Linux, `pacman -S cmake` is the package this tree needed; ALSA and udev headers are already present through `alsa-lib` and `systemd-libs`. Rust is pinned to 1.100.1 with rustfmt and Clippy. <!-- current:rust_toolchain --> The locally verified Windows native toolchain is Visual Studio 2022 Build Tools with Windows SDK and CMake 4.3.2.

On 2026-10-12 an Omarchy 4.0.4 laptop (Ryzen 7 7840U, Radeon 780M) configured the native bridge in 45 s, built it in 9 s, and finished `cargo build --locked --release --features desktop` in 9 min 31 s. `cargo fmt --all -- --check` was clean. Desktop tests passed with the private-fixture tests ignored, and the headless suite did the same. `pokebrute doctor` is the install check that does not need a commercial ROM. Real gameplay on Linux is unverified.

From the project root, on all three platforms:

```text
cmake -S native -B build/native -DCMAKE_BUILD_TYPE=Release
cmake --build build/native --config Release --parallel
cargo build --locked --release --features desktop
```

CMake fetches the pinned mGBA source unless supplied an existing clean checkout with `-DMGBA_SOURCE_DIR=PATH`. The fetch is a shallow checkout of that commit and is retried when the connection drops. The first build downloads source dependencies. Normal gameplay needs no network or model service. The bridge uses mGBA 0.10.5, commit `26b7884bc25a5933960f3cdcd98bac1ae14d42e2`, with only the GB core enabled. GBA, GUI frontends, scripting, and external optional engine dependencies are disabled.

| Host | Native bridge argument |
| --- | --- |
| Windows, Visual Studio generator | `build/native/Release/pokebrute_runtime.dll` |
| Linux | `build/native/libpokebrute_runtime.so` |
| macOS | `build/native/libpokebrute_runtime.dylib` |

The Rust binary is under `target/release/`, with `.exe` on Windows. For a headless build, omit `--features desktop`. The optional Windows `scripts/build.ps1` and `scripts/run-yellow.ps1` wrap these native/Cargo workflows. No application behavior or shared test depends on PowerShell.

Toolchain, crates, lockfile, actions, runner images, and pinned native sources are kept at their latest stable releases once verified. On 2026-09-24 that meant Rust 1.98.1, the latest pinned crates (Slint 1.18.1, cpal 0.18.2, gilrs 0.11.2, serde 1.0.229, serde_json 1.0.151, sha2 0.11.0, libloading 0.9.0), mGBA 0.10.5, and the ubuntu-26.04, macos-26, and windows-2025 runners. Rust 1.98 Clippy added `chunks_exact_to_as_chunks`; constant-size chunking now uses `as_chunks`. On 2026-12-16 the direct pins are Rust 1.100.1, Slint 1.19.1, cpal 0.18.2, gilrs 0.11.2, serde 1.0.230, serde_json 1.0.157, sha2 0.11.3, libloading 0.9.1, and libc 0.2.191. mGBA remains 0.10.5. The lockfile resolves owned_ttf_parser 0.25.3 through ab_glyph 0.2.33. serde 1.0.229 and owned_ttf_parser 0.25.1 were yanked, and cargo-deny rejects yanked crates. Configure checks out the pinned mGBA commit in-process, retries a dropped download, and rejects a checkout that is not that commit or is not clean. A restored native build tree from another work directory is deleted before configure.

## Commands and verification

```text
pokebrute inspect --rom FILE --save FILE
pokebrute prepare --rom FILE [--save FILE] --sessions DIRECTORY
pokebrute doctor [--json] [--backend LIBRARY]
pokebrute smoke --session DIRECTORY [--backend LIBRARY]
pokebrute starter-search --session DIRECTORY [--backend LIBRARY] [--attempts N] [--target ATK,DEF,SPD,SPC|shiny] [--starter cyndaquil|totodile|chikorita] [--checkpoint ID [--delay N]] [--workers N [--admission measured|fixed]] [--save best]
pokebrute grind --session DIRECTORY [--backend LIBRARY] --target-level N [--heal-below PERCENT] [--max-battles N] [--save]
pokebrute hunt --session DIRECTORY --map NAME [--backend LIBRARY] [--target shiny|perfect|species:N|item:N] [--frames N]
pokebrute reach --session DIRECTORY [--backend LIBRARY] [--starter cyndaquil|totodile|chikorita]
pokebrute play --session DIRECTORY [--backend LIBRARY]
pokebrute --version
```

Without `--backend`, the native bridge is found next to the executable, or in `build/native/Release` or `build/native` when running from `target/<profile>/`. Otherwise the command stops with the paths it searched. `inspect` reads files and emits JSON. Missing paths name the role and the file. `prepare` writes new session copies. `doctor` loads the bridge, boots a generated test ROM in a worker (no commercial game data), checks a frame hash and a WRAM byte, and reports the session directory. With the desktop feature it also names the default audio device and connected gamepads; a missing device or gamepad is a warning. `smoke` boots a child worker, exercises bounded title/menu input, verifies ROM/frame output, rejects stale/paused actions, and writes a checked export plus a PPM frame into that private session. It does not prove full gameplay or hardware compatibility. `play` requires the `desktop` Cargo feature and reopens the latest valid saved revision. `prepare` always creates a separate session; give it the private ROM/save paths you want to copy, or omit `--save` to start a new game from blank SRAM. `grind --save` is a flag. `hunt` continues one English Crystal 1.1 session already on the named map, prints each trial, and does not save or seal. `reach` plays one English Crystal 1.1 session from a new game, or from the house, Elm's lab, New Bark Town, or Route 29, stops on land once grass is visible, and saves in the game. It does not hunt and does not seal. `worker` is an internal child-process mode and is not an interactive entry point. `--version` prints the crate version, the git commit compiled into the binary, and the mGBA revision the bridge reports.

The default session directory is `$POKEBRUTE_SESSIONS`, or `$XDG_DATA_HOME/pokebrute/sessions` (`~/.local/share/pokebrute/sessions` when `XDG_DATA_HOME` is unset) on Unix, or `%LOCALAPPDATA%\pokebrute\sessions` on Windows. `doctor` creates that directory when it checks that the location is writable.

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
cargo test --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --no-default-features -- -D warnings
```

The ordinary suite uses synthetic data, including one native worker test that boots a generated Game Boy image (`tests/native_probe.rs`). Build the native bridge before `cargo test`. Both feature sets are required when shared code changes. Real-game tests are deliberately separate:

```text
cargo test --locked --no-default-features --test private_fixtures -- --ignored
cargo test --locked --no-default-features --test native_recovery -- --ignored
cargo test --locked --no-default-features --test native_checkpoints -- --ignored
cargo test --locked --release --no-default-features --test native_starter -- --ignored
cargo test --locked --release --no-default-features --test bench_throughput -- --ignored --nocapture
```

These portable Rust tests require user-owned `.local/fixtures/yellow/{yellow.gb,progress.sav,early.sav}`. The native recovery test additionally requires the built bridge at the platform path above, or an explicit `POKEBRUTE_BACKEND` environment override. The storage test covers sixteen independent session directories, writer exclusion, latest-save reopen, exports, lock release, and unchanged fixtures. It does not run sixteen emulators or establish hunt throughput.

The native recovery test forces a publication failure, checks pause and stale-control rejection, verifies that failed shutdown keeps the worker usable, retries successfully, terminates/reopens a worker, corrupts a revision outside the main checksum, and verifies explicit recovery plus source protection. All modifications occur in a newly created temporary session. No physical cartridge or original library file is written.

The checkpoint test continues the progress save, compares observed party species, levels, and DVs with the save decoder, captures a checkpoint, replays an input schedule after restoring it in the same and a new worker, and requires identical memory and frames. It also checks stale-epoch and malformed-identifier refusal. A new-game test boots from blank SRAM and verifies that no revision or export is created from it.

A second native test starts sixteen owned emulator processes, advances them concurrently, terminates one, and verifies the remaining workers can continue, reject stale input, export, and reopen their own saves. This exercises process isolation on Windows. It does not establish sustained throughput, resource admission, distinct RNG attempts, or a parallel hunt scheduler.

The [Verify workflow](../.github/workflows/verify.yml) first checks formatting and runs pinned cargo-deny 0.20.2 against [deny.toml](../deny.toml) for advisories, licenses, duplicate/banned crates, and sources. The binary runs with the job's installed toolchain. It then builds the native bridge and runs synthetic tests (including the generated-ROM worker), Clippy with warnings denied, and desktop compilation/tests on Windows, Linux, and macOS. The Linux native leg runs on an organization runner labeled `pokebrute-native`, which is the machine that has CMake. Other `pueo-linux` runners are used for the format and supply-chain job. Cargo outputs and the native bridge build are cached. The native cache key includes the runner image, a hash of the work directory, and the bridge sources. A restored build tree whose recorded source or binary directory does not match the current directory is deleted before configure. A failed cache download is retried once, and an incomplete download is removed. CMake still verifies the pinned clean mGBA checkout. Superseded pull request runs are cancelled; main pushes always complete. The read-only [Freshness workflow](../.github/workflows/freshness.yml) runs `scripts/check-freshness.sh` weekly and reports newer Rust, crate, lockfile, action, cargo-deny, gh, and mGBA releases as warnings. It never commits or opens pull requests; updates are made and verified as ordinary commits. Run the script locally (it needs curl, gh, and cargo) before dependency work. The workflow installs pinned gh 2.103.3 when the runner does not already provide it. The workflow contains no private ROMs or paid model calls. Run `cargo deny check` locally before changing dependencies. Check its actual run result before claiming a target passed; compilation does not establish native GUI or game compatibility.

The [initial matrix run](https://github.com/pueo-labs/pokebrute/actions/runs/35550168207) passed all three hosts at commit `9ab0141` on Windows 2022, Ubuntu 24.04, and macOS 15. Subsequent changes have their own workflow results; do not treat this receipt as validation of future commits. Current Verify names windows-2025, ubuntu-26.04, and macos-26 and runs on the organization self-hosted runners.

Current Windows evidence includes nine passing unit/protocol tests, the separately passing private sixteen-session storage test, and a real native smoke run. An exported save was imported into a fresh session, booted again, and retained the checked party/DV values. Native UI automation verified that pause stopped frame advancement, resume restarted it, export produced a new save, and graceful close completed. The updated smoke verifies byte-identical saved revision/export reopen. The complete window was inspected at the laptop's 200% display scale. Original and fixture hashes remained unchanged.

Desktop audio, gamepad, and speed evidence from 2026-09-24 (Windows, release build, progress fixture):

- UI automation measured 59.3, 118.0, and 236.0 emulated frames per second at 1x, 2x, and 4x, then 59.0 after returning to 1x.
- The window opened a 48 kHz output stream and reported muting while fast. It closed gracefully with exit code 0.
- A native test measured 483,422 stereo frames for 600 emulated frames at 48 kHz, within 0.3% of nominal, with non-silent title music. Disabling audio stops capture.
- Two defects were found and fixed while building this. The first undrained implementation lost over 80% of samples. And the configuration isolation that stopped reading a user's mGBA configuration had left the master volume at 0, so the bridge now sets it explicitly.
- Screenshots must copy the presented window: `PrintWindow` captured partially updated software-rendered buffers, while the on-screen window was consistent.

Slint is pinned to 1.19.1. The `slint!` block sets edition 1.19, so `if` and `for` elements take the same size as other elements and a missing edition is not a warning. The pin still includes the 1.18.1 fix for a blank window at startup with winit and software rendering (slint-ui/slint#13500). Offscreen renders of the play, hand-over, search, and result panels on 2026-12-16 keep that structure. Glyph edges differ from 1.18.1 because 1.19 updates the text shaper. There are no `states` blocks, so the 1.19 default-size change for state-only geometry does not apply.

The full toolkit decision still needs keyboard/focus edge cases, screen-reader evaluation, complete save/progress round trips, declared performance budgets, packaging, and macOS/Linux gameplay runs. mGBA's build emits upstream MSVC warnings; they remain recorded integration work rather than application warnings being silently suppressed.

## Supported game builds

| Game | Identity | Implemented | Not yet |
| --- | --- | --- | --- |
| Pokemon Yellow (English) | SHA-256 `8cbaa499...` | Sessions, saves, checkpoints, observation, starter search, local co-play, desktop | Other versions |
| Pokemon Crystal 1.1 (USA, Europe Rev A) | SHA-256 `fdcc3c8c...` (pret `pokecrystal11.gbc`) | Sessions, save validation (check values, main checksum, party, Gen 2 shininess from DVs), checkpoints, deterministic clock, 32 KiB export, desktop manual play, memory-assisted observation (scene, map group and name, player, party with shininess, both battle sides, screen text, time of day, Repel steps, battle type, Bug-Catching Contest timer), ROM-backed map view and navigation, starter search and a shiny starter hunt in Elm's lab, and a played walk from a new game to a saved Route 29 tile with grass in view, and a grass hunt on that save that flees wild battles or stops on a species match and hands the battle back | Sealed wild keep, egg hunts, co-play routes |

Games are identified only by exact ROM hash (`game::Game`); unknown builds are refused. Imported MBC3 saves may carry the 48-byte clock footer that emulators append. The session keeps the exact file as `source.sav` and works with the 32 KiB cartridge SRAM; exports never include the footer. An export receipt (schema 2) names the game, the cartridge byte length, and whether that footer was left on `source.sav`. Schema 1 receipts named the session and the save summary only. The application does not write the file to a cartridge. The bridge pins every cartridge clock with mGBA's `RTC_FAKE_EPOCH`, starting at 2026-01-01T12:00:00Z and advancing with emulated frames. Host time is never read, so checkpoints replay identically. The in-game clock the player sets is stored in SRAM relative to this cartridge clock.

The private `native_checkpoints` Crystal test imports the Crystal save fixture (a pre-starter save with a clock footer) and keeps the exact file as the backup. It boots the game, captures a checkpoint, and replays the same schedule byte-identically in a new worker process. It exports a 32 KiB save that passes Crystal validation, and the original file is unchanged. `grind` and desktop co-play refuse non-Yellow sessions because their routes use Yellow's maps; `starter-search` supports both games (see [Crystal starter search and shiny hunt](#crystal-starter-search-and-shiny-hunt)).

Crystal observation (`src/game/observe_crystal.rs`, observation schema 4) decodes the pinned `pokecrystal11.sym` addresses. The worker reply names the session's game (since protocol 4), and routines decode with that game's reader. The bridge reads WRAM bank 1 explicitly for `D000`-`DFFF`, so Game Boy Color bank switching cannot change the snapshot layout. Crystal scenes separate battle, outside-map (title, menus, and the save summary, from `wMapStatus`), running scripts, and the overworld. Text boxes, menus, and scripted movement are not yet separated. The same reader reports `wTimeOfDay` at `0xd269` and `wRepelEffect` at `0xdca1` when two frames agree. Morning, day, and night are 0, 1, and 2. Darkness (3) and any other value stay unknown, and they are not called night. The Repel byte is remaining steps, and zero is off. The same reader reports `wBattleType` at `0xd230`. Normal (0) is grass or surf. Fish is 4, roaming is 5, contest is 6, and tree (a headbutt) is 8. The other named Crystal types are grouped as other. Any other byte stays unknown. Surfing is not a separate value: `wPlayerState` at `0xd95d` is only a bare byte in the pinned WRAM comments, so grass and surf are not split. `wBugContestMinsRemaining` at `0xd46c` and `wBugContestSecsRemaining` at `0xd46d` say whether the contest timer still has time. Two frames agree when both say time remains or both say it does not. A ticking countdown that stays nonzero is still in the contest. Yellow leaves the time, Repel, battle type, and contest flag empty and does not record that as a failed read.

The Crystal map view decodes collision the way the game does. Each visible step is a quadrant of a 4 by 4 tile block from `wOverworldMapBlocks`, which has a three-block border. The block's collision id comes from the tileset collision table in the ROM, at the bank and address held in WRAM. pret's `CollisionPermissionTable` then decides land, water, or wall, and long and tall grass are marked. Object structs mark NPCs, whose map coordinates carry an offset of 4. `WorkerDriver` reads the session's verified `game.gb` once for this; without it, the Crystal map view is reported unknown. The same `navigate_to` then walks Crystal maps. The native Crystal test walks from the save point in New Bark Town into Elm's lab, which triggers the professor's introduction.

Two navigation fixes came from Crystal and apply to both games. A tile is refused only after two consecutive attempts in the same direction fail from the same position, because the first press can merely turn the player. And a map change ends navigation whatever the scene, because entering a building can start a script at once. The native Crystal test continues the pre-starter save with the shared `continue_saved_game` routine. It observes New Bark Town (group 24), an empty party, and the player's name.

## Yellow starter search

`starter-search` searches Pikachu DVs through ordinary gameplay under the memory-assisted policy. On a new-game session it drives the title, intro, and naming screens (choosing preset names), walks through Red's house and Pallet Town, lets Oak's scene play, and stops in Oak's lab facing the Poke Ball with an empty party. It publishes that point as the `before starter` checkpoint. Pass `--checkpoint ID` to reuse an existing one.

Attempt `n` restores the checkpoint, waits `n` frames, and advances the dialogue until Pikachu joins the party. It then reads the exact DVs from two agreeing memory samples. Each new best candidate is published as a checkpoint before the next attempt. The search stops at the attempt budget or when all four `--target` minimums are met. The JSON report lists every attempt, exact DVs or the failure reason, distinct and duplicate DV outcomes, the best candidate, frames, and elapsed time. Every attempt uses a distinct input schedule; equal DVs are reported as duplicate outcomes, not as proof of a repeated RNG sequence. `--save best` restores the best candidate, saves through the in-game start menu, exports the SRAM, and verifies that the export contains that Pikachu.

No game memory, RNG state, or stat is written. Routines are observation-driven with frame budgets (`src/routine.rs`); a stall returns an error instead of looping. The route and dialogue handling are specific to this English Yellow build.

Windows evidence from 2026-09-24:

- The `native_starter` test passes. From blank SRAM it reaches the lab. It completes 32 of 32 attempts, all with distinct outcomes. Replaying the best delay reproduces the same DVs. It saves and exports that candidate, then boots the saved revision in a new worker and continues the game with the identical Pikachu in Oak's lab.
- A release `starter-search --attempts 200 --save best` run completed 200 of 200 attempts with 200 distinct DV outcomes. The best was Attack 15, Defense 14, Speed 14, Special 13 (attempt 140). The run took 480,700 frames in 277 s, about 1,700 emulated frames per second or 1.4 s per attempt, and the verified export contained that Pikachu.
- Search workers now run headless (below). Parallel search across workers is not implemented.

### Headless search workers

`starter-search` spawns its worker with `--video off`. The bridge then creates the core without a video buffer, so mGBA selects its dummy renderer. The emulated LCD registers, VRAM, and OAM still run; only pixel drawing is skipped. A headless worker refuses `Step` and any `Run` that requests video. The checkpoint test restores a checkpoint captured by a video worker in a headless worker and requires byte-identical memory after the same input schedule.

An interleaved A/B benchmark (`bench_throughput`) measured raw emulation on 2026-09-24 on the Windows laptop, over three rounds of 72,000 frames each: 2,064 to 2,637 frames per second with video and 2,931 to 3,466 headless, about 25 to 50% faster. Results vary with host load and frequency scaling. Starter-search attempts add observation, restores, and new-best publication; see [attempt cost](#attempt-cost).

### Parallel starter search

`starter-search --workers N` runs attempts across up to `N` isolated headless workers (see [worker admission](#worker-admission)). The command first creates or reuses the pre-starter checkpoint in the given session, then creates a branch session from it for each worker it starts. Each branch holds a verified copy of the checkpoint, the parent session and checkpoint identity, and the starting SRAM hash. Each worker takes the next untried delay from a shared counter when it finishes an attempt, so a slow worker holds nothing up, and preserves its own best candidates in its branch. A target match stops the others after their current attempt. A worker whose attempts fail three times in a row, or that cannot preserve a candidate, stops alone and is listed in the report's `worker_failures`; it takes no further delays, so none is skipped. The report (schema 2) merges attempts by delay, gives the stop reason (target met, stopped by request, attempt budget exhausted, or every worker failed), and names the branch session that holds the best candidate. `--save best` saves and exports from that branch. While a parallel search runs, a progress line goes to stderr every five seconds. The default is one worker.

The `native_starter` parallel test checks that four branch workers reproduce exactly the serial search's DVs for the same delays. It also checks recorded lineage, an unchanged parent manifest, refusal of a branch whose starting SRAM was altered, and early stop when a target is met.

Scaling on 2026-09-24 (Windows laptop, 16 logical CPUs, release build, one shared pre-starter checkpoint, 96 attempts per run, all outcomes distinct):

| Workers | Elapsed | Attempts per second | Emulated frames per second |
| --- | --- | --- | --- |
| 1 | 95.6 s | 1.00 | 2,360 |
| 2 | 64.7 s | 1.48 | 3,490 |
| 4 | 32.5 s | 2.95 | 6,942 |
| 8 | 26.6 s | 3.61 | 8,489 |
| 16 | 24.5 s | 3.92 | 9,213 |

These Yellow figures, with a user-selected count, predate worker admission and the attempt-cost changes below; throughput saturated near 8 workers. Graceful stop no longer fails when SRAM holds partial writes that are not a valid save: such SRAM has no progress to preserve, and export still refuses it. Previously this made a new game unclosable before its first save.

### Worker admission

With more than one worker, admission is measured by default. The search starts one worker and, after that worker's first attempt, measures throughput for at least 3 s and 20 attempts per running worker (at most 30 s). It then admits the next worker and measures again. Admission continues while each new worker adds at least half of the average worker's throughput before it joined. A worker that adds less is retired after its current attempt, and the count before it is reported as supported for that search on that host. Admission also stops at the requested count and at one fewer worker than the host's logical CPUs, so the foreground session keeps a CPU. After each measurement it reads host memory. The newest worker's resident size is the cost of another worker. Admission holds when available memory is below twice that size, leaving one worker of that size for the foreground session. The command line and the desktop search pass the same reader. The report's `admission` section records the mode, requested and admitted counts, the reason, the CPU limit, each measured step, and, when the read succeeds, the available bytes and that resident size. `--admission fixed` starts exactly the requested count and does not apply the memory budget, for benchmarks and tests. If the host does not report memory, the CPU and throughput limits still apply and those two fields stay empty.

On 2026-09-24 a measured Crystal search (8,000 attempts, up to 16 requested, CPU limit 15 on the 16-thread laptop) admitted workers at 5.7, 11.0, 15.0, 20.4, 23.1, 26.2, 28.9, 31.1, and 33.2 attempts per second for 1 to 9 workers. A tenth added 0.3 and was retired, leaving 9. Afterwards, sustained throughput fell to about 27.6 attempts per second (25.6 overall including the ramp), probably from the laptop's sustained power limits. Admission does not measure again after its ramp; periodic re-measurement is future work. All 8,000 attempts completed with no worker failures.

A headless worker used about 13 MB on the Windows laptop on 2026-09-24. That figure is a past measurement, not a limit; admission uses the resident size it reads for the newest worker. Delays are handed out as workers finish, so retiring a worker skips none. Unit tests cover the admission decision, retirement after repeated failures without consuming delays, cursor restarts, and best-candidate ranking with a scripted stand-in emulator. The native parallel test runs measured admission with up to three Yellow workers and checks that every delay is attempted once with the serial DVs.

### Attempt cost

Each worker keeps a transient mark: the pre-starter state advanced to its latest delay, held in worker memory through the `Mark` and `Rewind` commands (protocol 5). A mark is not a checkpoint. It is never written to disk, and it ends with the worker. The next attempt rewinds to the mark and idles only the gap to its own delay; a smaller delay starts again from the base checkpoint. With the shared delay counter, the gap is about the worker count.

After the decision press, the dialogue runs in bulk up to one press before the point where earlier attempts first saw the starter, then one observed press per request. The first attempt observes every press to learn that point. Observation points never change the inputs, so they cannot change an outcome; a unit test with a scripted driver checks that planned and learning runs send identical per-frame input.

Measured on 2026-09-24 (Windows laptop, Crystal at Elm's prompt, one base checkpoint):

| Run | Before | After |
| --- | --- | --- |
| 1 worker, 200 attempts | 4.23 attempts per second, 612 frames each | 5.68 attempts per second, 403 frames each |
| 8 workers, 3,000 attempts | 13.16 attempts per second, 1,017 frames each | 32.2 attempts per second, 410 frames each |

Crystal scaling with these changes (960 attempts per run, 953 distinct outcomes, no failures; every delay gave the same DVs in all six runs):

| Workers | Elapsed | Attempts per second | Emulated frames per second |
| --- | --- | --- | --- |
| 1 | 172.9 s | 5.55 | 2,238 |
| 2 | 82.5 s | 11.63 | 4,698 |
| 4 | 43.1 s | 22.3 | 9,051 |
| 8 | 27.4 s | 35.0 | 14,346 |
| 12 | 22.2 s | 43.3 | 17,932 |
| 16 | 20.8 s | 46.2 | 19,301 |

Scaling is nearly linear to 4 workers. Past 12, each added worker contributes about a fifth of an average worker's share. Short runs include each worker's startup.

All 3,200 delays gave the same DVs before and after. The replaced design restored delay-ladder checkpoints published every 1,000 frames, so attempts idled 500 frames on average and overshot the starter by up to 16 presses. Restoring a checkpoint costs about 0.7 ms, and a 16-frame press request about 6 ms, nearly all emulation. The starter appears about 400 frames after YES in Crystal and 1,840 frames after the Poke Ball in Yellow, which is now the floor for an attempt.

### Crystal starter search and shiny hunt

`starter-search` also accepts Crystal 1.1 sessions. A new game leaves the bedroom, lets Mom finish on the ground floor, and walks out to Elm's lab. A save already in New Bark Town or the lab continues from there. The introduction plays, then the route steps below the chosen Poke Ball (`--starter cyndaquil|totodile|chikorita`, default Cyndaquil) and stops at the "take this Pokemon?" YES/NO prompt with an empty party. That point is the `before starter` checkpoint. The route uses the shared routines and the ROM-backed Crystal map view.

On 2026-12-17 a release build ran `starter-search --attempts 1 --admission fixed` on a blank-SRAM English Crystal 1.1 session. The attempt recorded a level 5 Cyndaquil with Attack 9, Defense 3, Speed 4, and Special 11. The pre-starter engine checkpoint does not contain those DVs. The attempt checkpoint's saved state does, with species 155. `--save best` was not used, and the cartridge SRAM still has no save check values. A scripted driver checks the stairs, Mom, the front door, and the step into the lab. That driver is not the commercial-ROM run. This result is the gift starter, not a wild encounter.

`reach` continues past that prompt. With an empty party it takes the chosen starter (default Cyndaquil), lets Elm finish, accepts the aide's Potion, leaves the lab, and walks west out of New Bark Town. On Route 29 it steps along land and stops when grass is in the map view, then saves through the start menu. A scripted check covers that choice: grass in view stops the walk, and otherwise the next step is left onto land, or up or down onto land when the west tile is blocked. That check is not the commercial-ROM run. On 2026-12-17 a release build ran `reach --starter cyndaquil` on that same blank-SRAM session. It saved on Route 29 at (57, 8) with grass visible. The published revision passes Crystal's check values and main checksum and holds one level 5 Cyndaquil, Attack 9, Defense 3, Speed 4, Special 11, not shiny. The session's new-game `working.sav` stayed blank; the save is that revision. This is a saved position beside grass, not a wild encounter and not the two-revision seal.

Attempts in both games press A once for the decision (the Poke Ball in Yellow, YES in Crystal) and advance all later text with B. B declines the nickname prompt; mashing A had opened the naming screen and named the hunted starter "AAAAAAAAAA". A and B close text on the same frame, and a replay with B reproduced the hunted DVs exactly.

`--target shiny` stops at the first candidate that meets the Gen 2 rule: Defense, Speed, and Special DVs of 10 and an Attack DV with bit 1 set, one in 8,192 combinations. Shininess ranks first, then the DV total. Yellow refuses this target. Crystal outcomes keep changing far past Yellow's attempt range, and up to 200,000 attempts are accepted; each worker advances from its previous delay instead of waiting the whole delay (see [attempt cost](#attempt-cost)). `--checkpoint ID --delay N` replays one attempt, for example a hunt report's best, and `--save best` then saves and exports it. Reports name the searched game; reports made before this fix said `yellow-en-canonical` for Crystal.

Evidence on 2026-09-24 (Windows laptop, release build):

- A hunt with 8 workers found a shiny Cyndaquil at delay 16,090, with DVs 10/10/10/10. It completed 16,023 attempts with 14,115 distinct DV outcomes, 1,908 duplicates, and no failures in 1,105 s. That is 16.3 million emulated frames, about 14.5 attempts per second across the workers. A single hit after 16,023 attempts is ordinary variance for one in 8,192, not a measured rate.
- Replaying delay 16,090 with `--delay` from the parent session's pre-starter checkpoint reproduced the same DVs in a new process, both with the delay ladder the hunt used and with the in-memory marks that replaced it. `--save best` saved in game; the verified export holds a shiny level 5 Cyndaquil named CYNDAQUIL.
- The `native_starter` Crystal test routes to Totodile, runs 12 attempts with more than six distinct outcomes, and repeats one ladder delay after another rung was built and used in between; both give the same DVs. It saves in game and verifies the export's DVs and shininess and the default nickname. The shiny test imports the hunted save into a fresh session, boots it, and observes the shiny Cyndaquil, with its name, in Elm's lab.
- A one-off frame-by-frame experiment (not a kept test) found that restoring a rung replays identical memory regardless of what the worker ran before.

This is one method with a commercial-ROM result: a gift starter with a checkpoint before generation. The pre-starter save is a private fixture. Wild grass has a step machine in `src/hunt.rs`. On 2026-12-17 a release `hunt --map ROUTE_29 --frames 20000` on the saved Route 29 session counted 17 flees, every one on Route 29, with no failed reads, and stopped because the frame budget ended. The first was morning at (53, 13). The screen on that battle was a level 2 Sentret, and the battle struct before the player was sent out had Attack 15, Defense 7, Speed 10, and Special 7, which is not shiny. The other 16 were during the day. Repel was off on every trial. The session still has the one save revision from `reach`. This is not a sealed keep. On 2026-12-17 a release `hunt --map ROUTE_29 --target species:161 --frames 8000` on that same session stopped on the first battle. The trial was a keep: morning at (53, 13), species 161 (Sentret), Attack 15, Defense 7, Speed 10, Special 7, held item 0. That spread is not shiny. The report named `save_revision` 1, the reach save, and `sealed` stayed false. No later revision was written, and `working.sav` stayed blank. The match leaves the wild battle open. A seal still needs a newer in-game save after that battle ends. `play` admits the call only for English Crystal 1.1, and it stops before any button when the observation's game id is anything else. It walks toward visible grass on the named map, waits through a short redraw when the map view is blank, and waits out a Crystal script that is still moving. A location that changed between the two sampled frames is waited out, up to eight times: a step can commit its tile on one of those frames, and that unread place is not another map. A place that still has no location stops as unreadable. A stable reading of a different map stops as wrong map. A battle scene whose monster record is not ready is waited out, up to forty times. Crystal reports the battle mode before the player is sent out, and the wild text still waits on a button, so that text is dismissed with B. Until the lead is copied into the battle struct, the party lead stands in for the player side, and the opponent is read as soon as its own record passes the checks. A record that never passes the species, level, and HP checks stops as unreadable. After a flee, the fade leaves the map engine. That is waited out, up to twenty times. If the named map does not return, the hunt stops as outside map. A scene that changed between the two sampled frames is waited out, up to eight times. A scene that stays unknown stops as unreadable. A text box that is waiting for a button is dismissed with B. A YES/NO prompt stops the hunt. In a wild battle it reads the opponent once. A match, an unreadable field, a trainer, a faint, or text that says the player cannot escape presses nothing in the battle menu. A flee is counted only after RUN is confirmed and the battle ends. A perfect 15/15/15/15 spread is fled when the target is shiny. The stop `match` is the decision to hand the encounter back. It is not the sealed keep, which still needs the newer save revision. Each counted trial names the map, the coordinates, the morning, day, or night, the Repel count, the battle type, and whether the contest timer was running. When the species is on pret's flee list, the trial also names how readily it leaves: some species sometimes flee, some often flee, and Raikou and Entei always flee. Suicune is not on that list. The name is not a catch and it is not a sealed keep. A species target stops as unreadable unless the map is named, the time was read, the battle type is normal, and the contest timer is off. A shiny target still uses the DV rule when the time was not read, and the trial says the time was unknown. Repel is the remaining step count. Zero is off. A missing read is not treated as off. When the count is above zero, the odds line says wild Pokemon below the level of the first conscious party Pokemon do not appear. The caller does not pass a Repel flag. The odds line is the counter on the last wild battle, and each trial keeps its own count. A fish, headbutt, roaming, contest, or other named battle type stops the grass hunt before a button when a battle is up or a script is running, and it does not become a grass trial. On the overworld, with no battle, a leftover battle type does not block the next step. A failed encounter check in the game writes that byte back to normal. A contest timer that still has time stops before the next step. If the battle type or the contest timer was not read, a DV match is handed back and any other reading stops as unreadable. Nothing is pressed in either case. Surfing is still unread, because a normal battle type is also how surf starts. Swarm flags and the radio are still unnamed. Those three remain [issue 90](https://github.com/pueo-labs/pokebrute/issues/90). A scripted driver covers these reads. It is not the commercial-ROM hunt above. `pokebrute hunt --session DIRECTORY --map NAME` continues a Crystal session that is already on that map, walks visible grass, and prints the trial log. A match stops before another button. The command names that published revision as `save_revision` and does not save, so it does not seal the two revisions. Failed captures, full storage, and eggs are not implemented. The next methods after a real grass encounter are fishing, headbutt, gifts, and the Odd Egg. That plan is recorded in the roadmap under Played hunts and proof. Only English Yellow and English Crystal 1.1 are admitted games. Gold, Silver, Red, Blue, and the five Game Boy Advance games are the later queue, each as its own adapter.

### Battle observation

The `native_starter` rival test obtains Pikachu, walks toward the lab exit until the rival challenges, and checks the battle observation. The player side must be Pikachu with the party DVs and stats; the opponent must be Eevee at level 5 in a trainer battle. The fight routine then plays the battle to its end. With delay 1 the naive first-move strategy lost. The game restores the party after this battle, which is why outcomes are judged inside the battle. Menu and battle observation has been exercised on the screens these routes reach; wild battles, switching, items, and move-learning prompts are not yet covered.

### Desktop window and starter search

The window follows the [screen plan](../DESIGN.md#what-is-on-screen). A one-line header shows the game, player, and location read from memory, the in-game save status (the time and place of the last save seen in this window), a controller badge (You, Co-player, Paused, Stopped), Pause, speed, and More (export, details, controls help). Night and Light paint the Co-player badge in blue, with the words still naming who has the controller. Progress meters use a neutral fill. Green Screen keeps its phosphor colors. The game is the largest element. A companion panel shows the team (species, level, HP bar, shininess) and one activity: playing, the Hand over task sheet, the starter search form, a running task, or a result. Frame counters, revision numbers, audio, and gamepads moved to the details card, and the controls text became a hint until the first key press plus a help overlay. Manual play observes memory on two consecutive frames every 30 frames to keep the team and location current. The view lives in `src/desktop/view.rs`, the tasks in `src/desktop/tasks.rs`, and the window and supervisor in `src/desktop.rs`.

Hand over lists the tasks this game and moment allow and says why others are unavailable (grinding needs Yellow and a Pokemon; starter search needs a game before the starter). Find a starter takes a goal (best stats, or a shiny in Crystal), the Crystal starter, an attempt budget (500 to 200,000), and the most background copies (1 to 16, admitted by measurement). The co-player walks to the starter live. The starter routes now continue from the title, Red's house, Pallet Town, or Oak's lab in Yellow, and from the player's house, New Bark Town, or Elm's lab in Crystal, and refuse a game that already has a Pokemon. Branch workers then search while the panel shows attempts, rate, running copies, the best DVs as bars, and for shiny goals the per-attempt odds and the chance a shiny would have appeared by now. The result card offers Keep it in my game, Search more (continuing from the next timing), and Discard. Only Keep changes the player's game: it replays the found timing in the player's own session from the same checkpoint, checks the DVs match, and saves in game. Discard leaves the game just before the starter, with the candidate preserved in its branch. Any key, gamepad input, Pause, or closing stops the search.

Evidence on 2026-09-25 (Windows, release build, Crystal pre-starter fixture; the laptop screen was locked, so the checks used UI Automation and offscreen renders):

- A UI Automation run opened the window, set 4x, opened Hand over (grinding correctly unavailable for Crystal), chose Find a starter with the defaults, and started. The route took 20.2 s, the search ramped to 4 or more background copies at about 23 attempts per second, and after 5,000 attempts the result card showed DVs 15/15/15/14 at timing 1,869. Keep replayed it and saved in game. The newest save revision holds that Cyndaquil with those DVs, the window closed with exit code 0, and no background workers remained.
- A second run pressed a game key 25 s into the search (706 attempts, 6 copies running). The panel reported "You took the controller" 697 ms later, including the automation's polling; the background copies exited, and the window closed with exit code 0.
- The same automation found a real bug on its first run: the window's driver decoded observations without the ROM, so the Crystal map view was unknown and navigation stalled. The supervisor now reads the verified session ROM once for window routines.
- An ignored test (`render_panels_offscreen`) renders the play, task sheet, search form, running search, and result panels with Slint's software renderer into `.local/renders` without a display. It was used to check layout, and forcing the dark color scheme fixed light standard widgets.

Co-play has its own panel. `grind` now reports each event as it happens (battles with the opponent when it is known, levels, and trips home to heal), and the panel shows the goal and limits, the current sentence (walking to Route 1, grinding, walking home to heal), battles won and lost, heals, a timeline, and a progress bar to the lead's next level. The bar uses the lead's experience and its species' growth curve (a table generated from the same pinned pret commit, with the curve formulas unit-tested against known values). Every panel action returns keyboard focus to the game, so a key takes over after Hand over as well. Title screens no longer update the header or team, and grinding stays available while the team is unknown because the task checks the party itself.

Evidence on 2026-09-25 (Windows, release build, a Yellow Route 1 save, screen locked):

- UI Automation handed over "Grind a level on Route 1" at 4x. The first battle came after about 9 s; the panel then showed "Pikachu is 11% of the way to Lv 10", "Battles won 1, lost 0", and the timeline. Runs left alone finished at Lv 10 after 10 to 12 wins with no heals. Take control stopped the co-player in 285 ms and the window closed with exit code 0.
- Battle events read "Won a battle" in these runs: the opponent is not yet decoded when the battle scene is first seen. Naming it needs the fight routine to report the opponent it observed.
- With the display locked, synthetic key presses did not reliably reach the window, so keyboard takeover was checked earlier with an unlocked display (39 to 210 ms) and with the button tonight.
- One run's window exited during co-play without any error output; three later runs of the same flow did not reproduce it. It remains an open issue.

Still open: naming opponents in battle events, the Library, Saves, and Sessions screens, screen-reader and text-scaling checks, and rendered screenshots at 200% scale with an unlocked display.

### Desktop co-play and takeover

Co-play now starts from Hand over as "Grind a level on Route 1". Before the redesign it was a "Co-play: grind one level" button. From the title screen it continues the saved game, walks to Route 1 (fighting the rival when leaving Oak's lab), and grinds the lead one level with the same local routines. The game stays live in the window with audio, paced to real time or the selected speed. A `UiDriver` in `src/desktop.rs` splits every routine schedule into chunks of the speed setting and checks ownership before each one. Pressing any key, using the gamepad, pausing, or clicking "Take control" stops the task at the next chunk. The supervisor then issues the new owner, so the worker's epoch check rejects anything the co-player had planned. The status line shows the lead's level and HP while it plays, and the task's result or the takeover afterward.

Evidence on 2026-09-24 (Windows, release build, a Route 1 save produced by the CLI flow below):

- UI automation measured 58.5 to 61 frames per second while the co-player played and 58.5 to 59.5 after takeover. The rendered window showed a live battle with the policy's move chosen, and the window closed with exit code 0.
- Keyboard takeover took 39 to 210 ms from key press to the co-player's stop message, including the automation's own status polling.

### Handback on the generated ROM

`tests/handoff.rs` boots the generated probe ROM, which latches the worker's key mask into WRAM `0xC002` once per frame. Correctness uses a fixed test clock. On one paired checkpoint, a scripted press and the same press beside a shadow recommendation produce the same frames and the same latch; the shadow's keys are not sent. Takeover during an outstanding decision, and again while a late decision is being discarded, admits manual control on that clock tick. The old epoch is rejected when it arrives, and a fresh manual key is what the next frames latch. Decision quality, deadline fallbacks, and handback ticks are recorded separately. A candidate with a higher score and a slower handback does not earn default control.

The same test then times a foreground takeover while two other probe workers are in `Run`. That number is a host receipt printed by the test. It is not a pass/fail budget, and it is not a measurement of commercial-ROM search workers: those need a real session, which this test does not open. On 2026-12-16, host BLACKBOX recorded 215 microseconds to admit manual ownership and 2.1 milliseconds until the manual key's frames returned. The Route 1 timings above are unchanged by this check.
- Activating the button through UI Automation Invoke sometimes took about 2 s. That path is used by assistive technology and remains an open accessibility issue.

### Local scripted co-play

`grind` continues a session's saved game and walks to Route 1 from Red's house, Oak's lab, or Pallet Town, fighting any battle on the way. It then raises the party lead to `--target-level` (`src/grind.rs`). It paces through grass visible in the map view. Each encounter is fought with a local policy: the usable move with the best expected damage, computed from power, accuracy, a same-type bonus, and type effectiveness (`game::move_score`, with moves, types, and matchups generated from pinned pret data). It declines to replace moves on level-up. When the lead falls below `--heal-below` percent HP, it walks home and talks to Mom, which heals the party in these games, then returns.

The task stops at the target level, `--max-battles`, its frame budget, a blackout, or when no grass is visible for eight readings. Stops that need the user are counted as interventions. The JSON report lists battles won, lost, and ended, heals, levels, frames, elapsed time, and a timeline of battle, level, heal, and stop events. `--save true` saves in game and exports afterward. No model, account, or network is involved.

Revisions now ignore the game's scratch memory. Gen 1 decompresses Pokemon pictures into three sprite buffers at the start of SRAM bank 0 during battles, and the main save stays checksum-valid, so autosave had published a new revision whenever battle graphics changed: one Route 1 session reached 103 revisions alternating between two scratch states, and the new window would have reported each as "Saved in game". `Game::same_progress` compares SRAM outside the scratch range (Yellow 0x000 to 0x597, Crystal `sScratch` 0x000 to 0x5FF), the store publishes only real progress, and a unit test covers it. The native recovery tests now create progress with a real in-game save (the play time advances) instead of relying on title-screen scratch writes, and a live co-play run left the revision count unchanged.

A lost battle counts as a blackout only when the game moves the player to heal. Yellow's first rival battle continues in Oak's lab after a loss; treating that loss as a blackout had failed the grind test once a route timing change produced a weaker Pikachu. `start_new_game` now also stops at once if the title continued a save that already has a Pokemon.

Navigation remembers tiles the game refused, such as furniture the tileset table marks as floor, and plans around them. Moving between maps goes through `grind::travel` and `grind::leave_map`, which fight battles on the way and are bounded; an earlier unbounded step loop could hang when a battle started mid-trip.

Evidence on 2026-09-24 (Windows):

- The `native_starter` grind test goes from a new game, through the rival, onto Route 1. It grinded two levels (14 battles won) and then one more with forced healing (5 battles, 1 heal trip), with no interventions.
- A CLI run chained `starter-search --workers 4 --save best` and `grind --target-level 9 --save true` on the resulting branch session. It won 19 battles, made 1 heal trip, and took level 6 to 9 in about 17.5 s. The final export holds the searched Pikachu (DVs 13/8/12/15) at level 9.

### Navigation

The starter route now uses map-view navigation instead of hand-placed waypoints. It walks from the bedroom to the stairs, out of the house door, through Pallet Town to Oak's trigger, and to the Poke Ball in the lab. The rival test walks to the lab exit the same way. The native starter suite (end-to-end search, parallel search, rival battle) passes with it. Because the new path changes frame timing, the pre-starter state and its DV outcomes differ from the waypoint route. Tests assert properties, not specific DVs.

A concurrency flake in the native tests was traced to scratch directories and session identifiers named only by process id and a nanosecond timestamp. Tests in one process could start within the same clock tick and collide. Sessions now use the store's unique names, which include a per-process counter, and test scratch names include a counter.

## Dependency baseline

Measured from Cargo.lock for `x86_64-pc-windows-msvc`, excluding the root package and deduplicating package/version pairs:

| Cargo feature set | Direct dependencies | Packages reachable through normal edges | Including build edges |
| --- | --- | --- | --- |
| Default/headless | 4 | 22 | 22 |
| `desktop` | 7 | 245 | 250 |

These are dependency-graph counts, not separate installed services or DLLs. Normal edges also reach procedural-macro dependencies; the columns are not a count of code necessarily linked into the final executable. Cargo.lock also contains optional/other-platform packages outside the active Windows build. Keep feature and platform scope with every future count.

| Direct library | Purpose | Selection |
| --- | --- | --- |
| `serde` | Typed session and protocol contracts | Derive support; standard library has no equivalent serialization contract |
| `serde_json` | Session manifests and bounded worker metadata | One JSON implementation shared by CLI and worker |
| `sha2` | Exact ROM/save fingerprints | Maintained SHA-256 implementation |
| `libloading` | Versioned native bridge with retained library lifetime | Small portable wrapper around OS library loading |
| `slint` | Native desktop UI | Optional; defaults disabled; winit, software rendering, accessibility, std, and required compatibility features |
| `cpal` | Audio output | Optional with `desktop`; default features (WASAPI, CoreAudio, ALSA). Adds cpal and dasp_sample on Windows; the `windows` crates were already present |
| `gilrs` | Gamepad input | Optional with `desktop`; default features. Adds gilrs, gilrs-core, fnv, and vec_map on Windows; Slint and winit have no gamepad events |

The observed Windows GUI executable plus native bridge is approximately 12.2 MiB before notices or packaging (12,485,120 plus 295,936 bytes on 2026-09-24). This is a development artifact measurement, not an installer-size or startup guarantee. The GUI graph is substantial despite seven direct dependencies, so Slint remains subject to the toolkit evaluation. The headless/core workflow does not require it. There is no application HTTP client, async runtime, model runner, database, or server in the current stack.

Reproduce counts with `cargo tree --target x86_64-pc-windows-msvc --features desktop -e normal,build --prefix none --format '{p}'`, removing repeated `(*)` markers and deduplicating package/version pairs. Compare with `--no-default-features`. Review features with `cargo tree -e features`; a source download alone does not mean that crate is compiled for the active target.

## Implemented boundaries

- `src/game.rs`: exact ROM identity, bounded file reading, and limited Yellow save/DV decoding.
- `src/session.rs` and `src/session/store.rs`: session schema 3 (schema 1 and 2 sessions still open; schema 3 adds branch lineage), revision schema 1, isolated copies, new-game sessions from blank SRAM, writer locks, append-only revisions, recovery acknowledgment, and staged multi-file directory publication.
- `src/session/checkpoint.rs`: checkpoint schema 1 with state/SRAM hashes, engine build, state format, hardware model, frame, and parent save revision. Identifiers are validated before any path is formed.
- `src/game/observe.rs` and `src/observation.rs`: pinned pret/pokeyellow symbol addresses, Gen 1 text decoding including menu cursors, observation schema 4 (stored stats, the visible menu cursor, and the walkable map view), <!-- current:observation_schema --> and two-sample stability checks. Title, intro, naming, and save-summary screens are `outside_map`. They are identified from loaded map dimensions and sprite updates, and their stale map coordinates are reported as unknown. This matters in practice: the save-summary screen already holds the loaded save in WRAM, and an earlier fixed input sequence stopped there while a weaker heuristic reported the overworld. Other scene classification is a heuristic validated on the screens the starter route exercises.
- `src/game.rs` stat rules: Gen 1 `CalcStat` and a consistency check. Stored stats must lie between the values for no stat experience and for the current stat experience, using base stats generated from the pinned pret sources. Observation refuses party records that fit it. All six party members in the private progress and early fixtures pass, and a unit test anchors the formula to Chansey's maximum of 703 HP.
- Map view (observation `map_view`): the visible 10 by 9 grid of 2 by 2 tile steps, with the player at column 4, row 4. Each step's bottom-left screen tile is tested against the current tileset's passable tiles, the same tile the game checks (pret `_GetTileAndCoordsInFrontOfPlayer`). Grass tiles and other visible sprites are marked. Passable and grass tables come from `data/tilesets` at the pinned pret commit. Ledges, water, and cave elevation are treated as blocked.
- `src/routine.rs`: budgeted routines for new-game setup, map-view navigation (`navigate_to`: breadth-first planning over walkable steps, re-planned after every step because sprites move, pressing toward doors, warps, and off-view targets when nothing visible is closer), battles (FIGHT with the move under the cursor, with the outcome judged from the last in-battle observation because some scripted battles restore the party afterward), dialogue, settling after warps, tile walking with sidesteps, and continuing a saved game, driven through the worker protocol as the agent owner.
- `src/search.rs`: the Yellow starter route, serial and parallel search, candidate preservation, and in-game save.
- Session branching (`session::branch`): verified checkpoint copies into new sessions with recorded lineage (session schema 3, checkpoint receipt schema 2).
- `src/control.rs`: owner transitions and monotonic control epochs.
- `native/bridge.c`: ABI version 4 <!-- current:abi --> with owned C handles, 1 or 2 MiB ROMs, a cartridge clock pinned to a frame-driven epoch, SRAM returned without the clock footer, an optional headless mode that selects mGBA's dummy renderer, memory-backed ROM/SRAM, per-frame key schedules up to 7200 frames, optional pixel conversion, side-effect-free WRAM/HRAM reads through `rawRead8`, SRAM cloning, raw engine state save/restore with the previous state and SRAM reinstated on failure, audio capture resampled by blip_buf, and the verified engine revision. It maps only explicit mGBA defaults because `mCoreLoadConfig` would read a user's installed mGBA configuration (BIOS, model, buffers) and change emulation. The Named state API is avoided because loading its embedded SRAM silently masks live save data. No C pointers cross into game-rule code.
- `src/runtime.rs`: reviewed unsafe calls with library/handle lifetime and thread ownership.
- `src/protocol.rs`: protocol version 5 <!-- current:protocol --> (replies name the session game), bounded typed commands/metadata, input schedules (at most 128 segments and 7200 frames), checkpoint/restore under control authority, and fixed-size frame, memory, and audio payloads.
- `src/client.rs`: child-process ownership, a narrow OS/locale/temp environment allowlist, five-second watchdog, graceful stop, and forced termination fallback. Provider credentials are not inherited as environment variables; the process is still not a filesystem sandbox.
- `src/worker.rs`: controller checks, schedule execution, observation sampling, checkpoint capture/restore, stable-save sampling, persistence, and failed-save pause.
- `src/desktop.rs`: native rendering, manual input, latest-frame delivery, and a background supervisor. No UI mutex is held during a worker request.

The current IPC implements session ownership through a dedicated process and its writer lock. Checkpoints and observations are implemented as described above; checkpoint lineage, discovery guards, and objective history remain separate work.

Keep `.local/`, `target/`, and `build/` out of Git. Preserve the [third-party notices](../THIRD_PARTY_NOTICES.md) and complete the dependency license/package audit before distribution. No upstream engine source is copied into the tracked application tree.

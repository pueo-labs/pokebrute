# Development and current integration

Updated: 2026-09-20. This is a development build, not a packaged release. Source is hosted in the [private repository](https://github.com/blisspixel/pokebrute). The active checkout is under `C:\github\pokebrute`; the earlier OneDrive project is a retained backup.

## What works now

The Rust integration identifies the exact English Yellow ROM by SHA-256, checks the main save checksum and party structure, and creates a separate session directory. A native mGBA worker boots that game from memory-backed copies, accepts bounded input, returns real 160x144 RGBA frames, and exposes a known ROM byte for the integration check. The experimental Slint window displays those frames and provides keyboard/on-screen controls, pause/resume, and explicit export.

Each session has an OS-level exclusive writer lock. The controller rejects stale epochs and input while paused. A five-second request watchdog terminates an unresponsive worker; a failed worker leaves a stopped interface rather than enabling imaginary control. This is crash containment, not a filesystem sandbox or verified checkpoint recovery.

Save inspection covers the main checksum and party records, including exact DVs and derived HP. It does not validate all box records, flags, or game progress. Export clones SRAM, validates that limited structure, writes a new file, flushes it, and reads it back. Save inside the game first. Closing the viewer does not automatically export or advance the session's starting save; reopening the same session begins from `working.sav`. To continue from an export, import that exported save into a new session.

Audio, gamepads, speed controls, checkpoint recovery, automatic resume, full progress equivalence, Jev, local inference, starter search, shiny hunting, and the parallel scheduler are not implemented. The current UI owns one session. The planned hunt interface targets 1-16 simultaneous sessions, with higher counts subject to measured resource limits.

## Windows build

Verified development tools: Rust 1.97.1, Visual Studio 2022 Build Tools with the C++/Windows SDK components, CMake 4.3.2, and Git. Cargo uses the pinned toolchain and lockfile. The first build downloads source dependencies; ordinary game execution requires no model service or API account.

The 2026-09-20 upstream check found [Rust 1.98.1](https://blog.rust-lang.org/2026/09/03/Rust-1.98.1/) as the current stable release, [Slint 1.18.0](https://docs.rs/slint/1.18.0/slint/) matching the UI pin, and [mGBA 0.10.5](https://github.com/mgba-emu/mgba/releases/tag/0.10.5) matching the native pin. The tested Rust 1.97.1 toolchain remains pinned; a future upgrade requires the same build and runtime checks. Standing commands were checked against the manifests, scripts, and local execution, including Clippy with warnings denied.

From the project root:

```powershell
.\scripts\build.ps1
.\scripts\run-yellow.ps1 -Rom .local\fixtures\yellow\yellow.gb -Save .local\fixtures\yellow\progress.sav
```

Those fixture paths refer to private, user-owned files. They are not included in Git. `run-yellow.ps1` accepts any explicitly supplied paths whose contents pass the current Yellow identity checks. Each ROM/save launch creates a fresh isolated session and prints its directory. Use `-Session DIRECTORY` to reopen that session's starting save.

The script builds `target/release/pokebrute.exe` and `build/native/Release/pokebrute_runtime.dll`. It uses the cached pinned mGBA checkout if available; otherwise CMake fetches the pinned upstream commit. `build.ps1 -Headless` omits the GUI feature and builds the integration commands only.

## Portable build path

The following is the intended macOS/Linux build path; it has not been executed on those hosts. Install the platform's C/C++ toolchain, Git, CMake, Rust, and the [native Slint prerequisites](https://docs.slint.dev/latest/docs/slint/guide/platforms/desktop/general/) for the chosen host. Platform verification remains a roadmap gate.

```sh
cmake -S native -B build/native -DCMAKE_BUILD_TYPE=Release
cmake --build build/native --parallel
cargo build --locked --release --features desktop
```

Use `build/native/libpokebrute_runtime.so` on Linux or `build/native/libpokebrute_runtime.dylib` on macOS as the backend path for the commands below. The C bridge is pinned to mGBA 0.10.5, commit `26b7884bc25a5933960f3cdcd98bac1ae14d42e2`. It currently enables the GB core and disables the GBA core, GUI frontends, external optional engine dependencies, and scripting. Its own C ABI exposes only the operations used by this integration.

## Commands and verification

```text
pokebrute inspect --rom FILE --save FILE
pokebrute prepare --rom FILE --save FILE --sessions DIRECTORY
pokebrute smoke --session DIRECTORY --backend LIBRARY
pokebrute play --session DIRECTORY --backend LIBRARY
```

`inspect` reads files and emits JSON. `prepare` writes new session copies. `smoke` boots a child worker, exercises bounded title/menu input, verifies ROM/frame output, rejects stale/paused actions, and writes a checked export plus a PPM frame into that private session. It does not prove full gameplay or hardware compatibility. `play` requires the `desktop` Cargo feature. `worker` is an internal child-process mode and is not an interactive entry point.

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
cargo test --locked --no-default-features --test private_fixtures -- --ignored
```

The ordinary suite uses synthetic data. The last command requires the private Yellow fixtures and separately tests sixteen session directories, concurrent writer ownership, export preservation, lock release, and unchanged input files. It is intentionally ignored in the ordinary suite. It does not run sixteen emulators or establish hunt throughput.

Current Windows evidence includes six passing unit/protocol tests, the separately passing private sixteen-session storage test, and a real native smoke run. An exported save was imported into a fresh session, booted again, and retained the checked party/DV values. Native UI automation verified that pause stopped frame advancement, resume restarted it, and the export button produced a new save. The complete window was inspected at the laptop's 200% display scale. Original and fixture hashes remained unchanged.

The full toolkit decision still needs keyboard/focus edge cases, screen-reader evaluation, complete save/progress round trips, declared performance budgets, packaging, and macOS/Linux runs. mGBA's build emits upstream MSVC warnings; they remain recorded integration work rather than application warnings being silently suppressed.

## Dependency baseline

Measured from Cargo.lock for `x86_64-pc-windows-msvc`, excluding the root package and deduplicating package/version pairs:

| Cargo feature set | Direct dependencies | Packages reachable through normal edges | Including build edges |
| --- | --- | --- | --- |
| Default/headless | 4 | 22 | 22 |
| `desktop` | 5 | 239 | 244 |

These are dependency-graph counts, not separate installed services or DLLs. Normal edges also reach procedural-macro dependencies; the columns are not a count of code necessarily linked into the final executable. Cargo.lock also contains optional/other-platform packages outside the active Windows build. Keep feature and platform scope with every future count.

| Direct library | Purpose | Selection |
| --- | --- | --- |
| `serde` | Typed session and protocol contracts | Derive support; standard library has no equivalent serialization contract |
| `serde_json` | Session manifests and bounded worker metadata | One JSON implementation shared by CLI and worker |
| `sha2` | Exact ROM/save fingerprints | Maintained SHA-256 implementation |
| `libloading` | Versioned native bridge with retained library lifetime | Small portable wrapper around OS library loading |
| `slint` | Native desktop UI | Optional; defaults disabled; winit, software rendering, accessibility, std, and required compatibility features |

The observed Windows GUI executable plus native bridge is approximately 11.3 MiB before notices or packaging. This is a development artifact measurement, not an installer-size or startup guarantee. The GUI graph is substantial despite five direct dependencies, so Slint remains subject to the toolkit evaluation. The headless/core workflow does not require it. There is no application HTTP client, async runtime, model runner, database, or server in the current stack.

Reproduce counts with `cargo tree --target x86_64-pc-windows-msvc --features desktop -e normal,build --prefix none --format '{p}'`, removing repeated `(*)` markers and deduplicating package/version pairs. Compare with `--no-default-features`. Review features with `cargo tree -e features`; a source download alone does not mean that crate is compiled for the active target.

## Implemented boundaries

- `src/game.rs`: exact ROM identity, bounded file reading, and limited Yellow save/DV decoding.
- `src/session.rs`: manifest version 1, isolated copies, OS writer locks, and new-file exports.
- `src/control.rs`: owner transitions and monotonic control epochs.
- `native/bridge.c`: ABI version 1 with owned C handles, memory-backed ROM/SRAM, bounded frame execution, reads, and save cloning. No C pointers cross into game-rule code.
- `src/runtime.rs`: reviewed unsafe calls with library/handle lifetime and thread ownership.
- `src/worker.rs`: one owned process per client, bounded JSON commands, length-prefixed metadata and fixed-size raw frames, protocol version 1, and request watchdog.
- `src/desktop.rs`: native rendering, manual input, latest-frame delivery, and a background supervisor. No UI mutex is held during a worker request.

The current IPC implements session ownership through a dedicated process and its writer lock. Full branch/revision validation, resumable checkpoints, objective history, and normalized live game observations remain separate work; the architecture's example observation is not this transport's implemented schema.

Keep `.local/`, `target/`, and `build/` out of Git. Preserve the [third-party notices](../THIRD_PARTY_NOTICES.md) and complete the dependency license/package audit before distribution. No upstream engine source is copied into the tracked application tree.

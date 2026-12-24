# Language and stack decision

Reviewed: 2026-09-24. Status: Rust is implemented in the initial Windows integration, with a pinned mGBA C bridge and an experimental Slint software-rendered view. The production runtime/UI decision and wider platform checks remain open. See the [development guide](development.md) for current evidence.

## Implementation direction

Use Rust for the PokéBrute core and game workers, with Slint as the leading native desktop UI candidate. Reuse an established emulator (the selected pinned mGBA) through a narrow native boundary; a Lua adapter inside Gen1Recomp applies only if that deferred track resumes. Keep local inference behind a replaceable service interface.

The product requirement is an installed, natively rendered application on Windows, macOS, and Linux, with no embedded browser or web frontend. Native UI and game-view verification are part of milestone 0.

Python is not a required runtime for the planned application. Existing Python scripts and reference projects remain research material. Choosing a compiled language does not require rewriting working emulator or inference engines.

This direction prioritizes resource ownership, correctness, native integration, maintainability, and a deliberate dependency set. Language difficulty is not a quality measure. Rust is the stronger fit for the boundaries PokéBrute needs to own, but does not inherently produce fewer dependencies than Go. See the [product design](../DESIGN.md) and [acceptance specification](specification.md).

## Dependency policy

Optimize maintenance burden, native build requirements, shipped size, and required services as well as package count. A short list of direct crates can conceal a large transitive graph. Cargo.toml and Cargo.lock now define the experimental stack: five direct dependencies for headless operation and eight with the desktop feature (adding Slint, cpal for audio, and gilrs for gamepads). The [Windows audit](development.md#dependency-baseline) records 23 dependency packages for headless operation and 253 including normal/build edges for the desktop. Final package and startup acceptance checks remain open.

- Select one native UI toolkit for the product. Slint, Qt, Iced, and egui are evaluation alternatives, not a bundle to ship together.
- Start with standard-library threads, bounded channels, files, and synchronization where adequate. Add an async runtime only when the selected transport or measured workload warrants it. Do not introduce a web server, plugin framework, or extra service solely to separate internal modules.
- Use one justified JSON implementation and one HTTP/TLS transport for provider integrations. Reuse maintained libraries for TLS, hashing, save formats, and native engines where appropriate; reducing dependencies must not mean inventing fragile replacements.
- Select the UI backend and rendering features explicitly. Preserve accessibility and declared Linux display support; omit unused tray integration, codecs, development tooling, and alternative renderers. Add a renderer fallback when platform evidence requires it.
- Keep model weights, training frameworks, and inference runners outside the base install. Connect to an existing compatible Ollama service when the user enables visual inference. Manual play and deterministic search must not require that service or an API account.
- Start with versioned local files for session metadata. Add an embedded database only when transaction/query requirements justify it; no database server or container runtime is needed for the base product.
- Keep game integrations optional by capability. An original-ROM emulator workflow does not require the Gen1Recomp/LÖVE engine; a native-game workflow must declare its engine and conversion/verification requirements.

Slint's v1.18.0 manifest (the pin is now 1.19.1) enables a default backend, multiple rendering features, accessibility, and system-tray integration. PokéBrute disables its defaults and currently selects winit, software rendering, accessibility, std, and required compatibility features. Disabling defaults on one declaration does not prevent another dependency from re-enabling them through feature unification. Audit each target; the current selection has Windows evidence only. [Slint manifest](https://github.com/slint-ui/slint/blob/v1.18.0/api/rs/slint/Cargo.toml), [Slint features](https://docs.slint.dev/latest/docs/rust/slint/docs/cargo_features/), [Cargo features](https://doc.rust-lang.org/cargo/reference/features.html)

Before locking the toolkit/runtime choice, complete the per-dependency purpose, feature, license, and maintenance record begun in the development guide. Inspect `cargo tree -e features` and target-specific normal/build/development graphs. Record native toolchains/libraries, user-installed prerequisites, clean package size, and startup measurements. Set and justify budgets from that baseline; do not claim an arbitrary dependency ceiling has already been met. [Dependency graph inspection](https://doc.rust-lang.org/cargo/commands/cargo-tree.html)

Keep the chosen toolchain and dependencies reproducible, then review upgrades regularly. Pinning supports controlled updates rather than indefinite freezing. A dependency change must keep [DEP-01](specification.md#dep-01-deliberate-dependencies) and the release checks satisfied.

## Rust and Go against this project

| Concern | Rust | Go | Implication |
| --- | --- | --- | --- |
| Session resources | Compile-time ownership and explicit destruction | Explicit application resource management alongside garbage collection | Favor Rust for buffers, native handles, and controller/save ownership. |
| Native emulator integration | C ABI bindings with a small audited unsafe boundary | cgo with pointer-lifetime and toolchain rules | Both work; native integration makes Rust's strengths more relevant. |
| HTTP and concurrent supervision | Mature async and standard-thread approaches | Strong standard networking and goroutine support | Both are suitable; HTTP throughput does not decide the language. |
| Per-frame work | No tracing garbage collector in the Rust core | Concurrent GC with allocation, CPU, and latency tradeoffs | Rust gives more direct control; measure the complete application rather than assuming a speedup. |
| Cross-platform distribution | Native builds plus platform dependencies | Straightforward pure-Go builds; cgo adds native build requirements | Neither removes the emulator or graphics build work. |

Rust's ownership rules are compiler-checked. They help implement single-owner APIs and safe buffer lifetimes, but do not automatically prevent incorrect game logic, deadlocks, or damaged saves. Foreign code is outside those guarantees. [Ownership](https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html), [native interfaces](https://doc.rust-lang.org/nomicon/ffi.html)

Go's collector does most work concurrently and is designed to limit pauses. It is not reasonable to conclude that Go cannot keep a game responsive. Its native interface nevertheless introduces pointer-pinning rules and C cross-compiler requirements. A mostly networked coordinator would make Go more attractive; a coordinator plus native game integration and binary save handling favors Rust here. This is a design judgment, not a benchmark result. [GC guide](https://go.dev/doc/gc-guide), [cgo](https://pkg.go.dev/cmd/cgo)

C++ is viable for a native desktop/game application and remains useful inside reused engines. For new PokéBrute control and persistence code, prefer Rust's checked ownership over expanding the amount of memory management that requires manual review.

## Component boundaries

| Component | Proposed implementation | Owns |
| --- | --- | --- |
| Shared core | Rust library | Game identities, rules, typed state, targets, controller ownership, and save validation |
| Session supervisor | Rust | Worker lifecycle, budgets, checkpoints, recovery, and local API clients |
| Emulator worker | Rust plus a narrow C interface to pinned mGBA | Native core lifetime, frames, audio, bounded input, and save extraction |
| Gen1Recomp adapter (deferred) | Small Lua mod/bridge plus Rust client, if revisited | Native observations and supported ordinary gameplay actions |
| Desktop interface | Rust with compiled Slint UI definitions, subject to rendering tests | Native live view, controls, objectives, event history, and settings |
| Optional local inference | Existing runner through a versioned local interface | Model execution and hardware-specific acceleration when enabled |

These are logical ownership boundaries, not a requirement for a separate package or service per row. Keep the core independent of the UI framework and a specific decision provider. The same library should support a small command-line test runner and the desktop product. Avoid introducing a Go service alongside Rust without a concrete capability that warrants another runtime.

For mGBA, wrap only the C core operations the application needs. Hide native pointers behind opaque handles and document ownership, callback lifetimes, thread affinity, and error handling. Pin headers and library together; inspect generated bindings instead of treating them as proof of correctness. The mGBA core interface is evidence of an integration surface, not a ready-made verified Rust adapter. [Core header](https://github.com/mgba-emu/mgba/blob/master/include/mgba/core/core.h)

Gen1Recomp remains its own Lua/LÖVE process. Its supported mod hooks provide the initial integration surface. Rust does not replace that engine or make its RNG identical to a cartridge. Keep the bridge protocol narrow, versioned, and explicit about supported observations/actions. [Mod interface](https://github.com/bryanthaboi/gen1recomp/blob/v0.2.67/docs/modding.md)

## Responsive execution

Give an active emulator one owning worker and run bounded frame steps on its dedicated execution thread. Keep provider I/O and supervision off the UI thread, starting with standard threads and bounded channels where they meet the requirements. An async runtime is a conditional transport choice, not a mandatory foundation. Never depend on cancelling a request/task to stop an arbitrary native call. If Tokio is selected, follow its guidance on separating synchronous and asynchronous work; worker ownership and cancellation correctness remain application responsibilities. [Async/synchronous integration](https://tokio.rs/tokio/topics/bridging)

Prefer a separate worker process for a native emulator session so a core crash can be contained and the supervisor can retain the last verified save. A worker mode of the same executable is a candidate packaging approach; process isolation does not require an additional service framework. Process separation is not a substitute for save validation. Use bounded queues, reject old control epochs, drop obsolete viewing frames, and enforce a watchdog for unresponsive workers. One failed hunt must not take control of another session's files or inputs.

Rust eliminates tracing GC from its own core, not from every participating component. The Lua engine, inference runner, operating system, and drivers still have their own scheduling and memory behavior. No hard-real-time guarantee follows from the language choice.

## Native interface and game display

Slint is the leading UI candidate because it integrates directly with Rust and compiles declarative `.slint` definitions into Rust components. These describe layout, styling, and interactions without HTML, JavaScript, or a WebView. The desktop documentation covers Windows, macOS, and Linux. This supplies a plausible native implementation path, not a completed PokéBrute platform certification. [Rust integration](https://docs.slint.dev/latest/docs/rust/slint/), [desktop targets](https://docs.slint.dev/latest/docs/slint/guide/platforms/desktop/general/)

Use a native window/backend with a tested renderer. Slint offers GPU and software rendering choices; select and package those deliberately for the supported machines. UI rendering acceleration and model inference acceleration are separate capabilities. A software UI fallback does not imply that a 3D game mod can run without its own graphics requirements. [Backends and renderers](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backends_and_renderers/)

The native alternatives are worth distinguishing:

| UI option | Relevant strength | Decision |
| --- | --- | --- |
| Slint with Rust | Compiled declarative UI and a direct Rust integration | First candidate for the consumer application; verify actual viewing, input, accessibility, and packaging. |
| Qt 6 with Rust through CXX-Qt | Established desktop framework with documented platform configurations and graphics integration | Strong alternative if Slint fails required desktop behavior; adds Qt/QML and a Rust/C++ boundary. |
| Iced | Rust UI with a reactive state/message model and custom rendering support | Credible alternative; evaluate the exact release and required desktop capabilities. |
| egui/eframe | Direct graphics integration and useful tooling interfaces | Suitable for a diagnostic viewer; consumer UX and upgrade behavior still require evaluation. |

Qt Quick renders a native scene graph; using QML does not require a web application. CXX-Qt provides Rust/Qt integration. Iced and egui also support native desktop targets. The recommendation to start with Slint is an engineering judgment about fit and integration scope. [Qt platforms](https://doc.qt.io/qt-6/supported-platforms.html), [Qt scene graph](https://doc.qt.io/qt-6/qtquick-visualcanvas-scenegraph.html), [CXX-Qt](https://kdab.github.io/cxx-qt/book/), [Iced](https://github.com/iced-rs/iced), [egui](https://github.com/emilk/egui)

Select the applicable UI-toolkit license before distributing the application, and preserve required notices. Slint offers royalty-free desktop, GPL, and commercial routes with different conditions. A compiled native toolkit should not be assumed to have the same terms as an MIT-licensed crate. This is a dependency-selection task, not a reason to defer the runtime experiment. [Slint licensing](https://slint.dev/pricing)

The game display needs a bounded frame transport separate from state messages. Start with a straightforward pixel-buffer path for the low-resolution original games and measure its copy cost. Evaluate texture sharing only when there is a measured need and a supported graphics/process boundary. An external Gen1Recomp window cannot be assumed to embed portably or share its GPU textures with PokéBrute.

Before committing to the UI toolkit, run the same Yellow input/save workflow through a minimal native live view on each target platform. Measure frame age, audio underruns, input-to-action latency, takeover during model calls, keyboard/gamepad focus, screen-reader access, text scaling, and behavior under GPU/memory pressure. On Linux include the targeted Wayland and X11 configurations. Start with fixed performance budgets, then publish measured results. Core correctness and performance tests must run without a UI as well.

## Local inference and hardware

When evaluating optional visual inference, start with the user's existing Ollama installation through its local API. Keep runner/model compatibility and AMD/NVIDIA/Apple acceleration outside the game-rule code. A later llama.cpp service is an alternative where its supported models and backends fit, not an additional required runtime. Do not rewrite model execution in Rust solely to keep one language. [Ollama API](https://docs.ollama.com/api/introduction), [llama.cpp backends](https://github.com/ggml-org/llama.cpp)

Direct memory/native-state readers already provide exact game data without a model. Any shipped OCR or visual-model route must satisfy the application's no-required-Python-runtime direction; Python-oriented research examples do not become application dependencies automatically. Evaluate model accuracy and resource use separately from language selection.

## Durability beyond this release

Use stable Rust with a pinned toolchain and dependency lockfile. Keep application data formats and worker protocols versioned, with migrations and explicit compatibility refusals. Rust's platform support does not prove that bundled native libraries work on every target. Build and run on actual Windows, Linux, and macOS systems. [Platform support](https://doc.rust-lang.org/rustc/platform-support.html)

Quality gates include fixture-based stat checks, malformed-save rejection, export/reload equivalence, crash/interruption recovery, takeover races, and measured resource budgets. Restrict unsafe code to reviewed integration modules and test those modules against the actual pinned core. PokéBrute is open source and distributed as source: document and test the build on each platform, and optionally publish unsigned archives that bundle the native bridge and required notices. Code signing, notarization, installers, and store packaging are not planned, and no paid service is used. Preserve rollback paths for save-format updates. Keep the toolchain, crates, actions, and native sources current through verified ordinary commits.

The lasting investment is a tested Rust core with replaceable game, UI, and model integrations. Revisit a dependency when maintenance or measured behavior changes, rather than claiming that today's GUI framework or model runner is permanently the best choice.

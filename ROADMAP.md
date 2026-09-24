# PokéBrute roadmap

Updated: 2026-09-20.

This is an implementation plan. Documentation, prototype assessment, and local fixture intake are complete. Milestone 0 is in progress: Rust, a pinned mGBA bridge, and an experimental Slint viewer now boot and control Yellow on Windows. Later milestones remain incomplete, even where this integration provides initial building blocks. Priority describes intended order; dependencies identify what must actually be available. There are no calendar estimates.

The product must deliver three modes: watching an agent play your game with controller handoff, selecting strong starters, and shiny hunting. The planned foundation is Rust with a natively rendered desktop interface on Windows, macOS, and Linux. Keep dependencies deliberate and model services optional by capability. Slint is the first UI candidate; UI/runtime selection remains pending. Fan-game support is planned per build and capability. The [product design](DESIGN.md) defines the experience and the [specification](docs/specification.md) defines acceptance requirements.

## Priority and dependencies

| Order | Milestone | Requires | Observable result |
| --- | --- | --- | --- |
| 0 | Game contract and portable integration | Identified Yellow ROM and baseline fixtures | A tested integration, native UI/runtime decision, dependency audit, and state contract |
| 1 | Playable session and save preservation | 0 | Play, pause, resume, and reopen an exported working save |
| 2 | Trustworthy local observation | 1 | Game state becomes validated JSON; uncertain fields remain unknown |
| 3 | Jev co-player for a bounded task | 2 | Watch it grind, interrupt it, and hand the controller back |
| 4 | Starter search | 2 and save guarantees from 1 | Distinct attempts, preserved candidates, and a verified selected starter |
| 5 | Second game and first fan-game adapter | 2; reuse control/search contracts from 3 or 4 as available | Reuse the shared engine without inheriting incorrect rules |
| 6 | One complete shiny hunt | 4's search/preservation routines and a shiny-capable adapter from 5 | Verify detection, acquisition, and a saved result |
| 7 | Broader gameplay and watch experience | 3; adapters for each advertised game | Complete specific routes and story segments with persistent objectives |
| 8 | Multiple independent hunts | 6 and per-session isolation from 1 | Scale measured encounter throughput while keeping control responsive |
| 9 | Standalone fan games and expanded perception | 2, 3, and a supported game-state or visual reader | One selected PC fan game with clearly stated platform and mode coverage |

Milestones 3 and 4 can proceed independently after 2. Yellow starter search is useful before native shiny hunting exists; milestone 5 targets Crystal as the next official rules family for milestone 6. Emerald or LeafGreen are later Gen 3 candidates from the available library. Broader story coverage depends on bounded co-play, not hunting. Model training is conditional on measured perception failures. Packaging, dependency review, and platform checks accompany every milestone rather than being postponed until the end.

## 0. Establish the first game and integration contract

Requirements: [PLAT-01](docs/specification.md#plat-01-native-desktop-application), [DEP-01](docs/specification.md#dep-01-deliberate-dependencies), [GAME-01](docs/specification.md#game-01-exact-game-identity-and-capabilities), [REL-01](docs/specification.md#rel-01-reproducible-native-releases).

**Current evidence:** the Windows Rust build identifies the exact Yellow ROM, creates isolated sessions, boots mGBA 0.10.5 in a child process, reads a known ROM byte, transports real frames to Slint, rejects stale/paused actions, and exports SRAM that passes checksum/party checks. The native view and on-screen controls have been exercised. The dependency graph is recorded. See [development](docs/development.md) for reproducible commands and limits. Gen1Recomp integration, full save/progress equivalence, audio, gamepad/focus coverage, performance budgets, packaging, and macOS/Linux runtime evidence remain open.

- Use the identified Yellow ROM and isolated save fixtures described in the local input status below. Keep their original files unchanged.
- Evaluate a pinned Gen1Recomp mod/bridge for the co-player experience alongside an original-ROM emulator baseline. Verify structured observations, bounded inputs, takeover, and save conversion before selecting the first production runtime. Keep optional 3D presentation outside this integration gate.
- Use the [Rust core and dependency policy](docs/stack-decision.md) for the implementation design. Compare a narrow native `libmgba` interface in a Rust worker with an mGBA Lua bridge. PyBoy remains research material; the application must not require Python.
- Evaluate Slint with Rust as the native UI candidate using an actual game-view and takeover test; Qt/CXX-Qt and Iced are alternatives if required capabilities fail. Check Windows, macOS, and Linux installation, frame/audio behavior, keyboard/gamepad focus, accessibility, save export, and cancellation before selecting the toolkit.
- Audit the actual per-target dependency/feature graph, native build/runtime requirements, licenses, package size, and startup behavior. Select one UI toolkit and justified renderer configuration. Start with standard threads/channels; add service or async infrastructure only for demonstrated requirements. Preserve accessibility and targeted Linux display support when trimming features.
- Define interfaces for the emulator, game adapter, observation provider, decision provider, and controller ownership.
- Keep the shared Rust library independent of the UI, with a small command-line integration runner. Separate native game workers from UI/model execution and define bounded, versioned worker messages.
- Define the adapter manifest: ROM hash, patch/build identity, rules revision, state layout, save format, and separately enabled capabilities.
- Establish repository structure, reproducible dependencies, private runtime-data locations, and the license obligations of anything actually reused.
- Keep backend continuity explicit: retain pinned sources, verify offline rebuilds before release, and evaluate an independent GB/GBC engine after the primary workflow works. See [backend continuity](docs/backend-continuity.md); no alternate engine is currently integrated.

**Done when:** the chosen integration can boot the selected game, send a bounded input, capture its frame in a native viewer, and read a known value. Record the UI/runtime choice, dependency audit, measurement budgets/results, and any fallback. Publish the tested platform matrix, including untested entries; release support requires the checks for that target. If Gen1Recomp is selected, record its release/commit, ruleset, mod set, and converter version separately from the imported ROM. Use the existing prototype only as a reference until its behavior is reimplemented and verified.

## 1. Deliver a playable session with recoverable saves

Requirements: [VIEW-01](docs/specification.md#view-01-live-game-and-understandable-controls), [CTRL-01](docs/specification.md#ctrl-01-single-controller-owner), [SAVE-01](docs/specification.md#save-01-source-protection-and-recovery), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

**Current evidence:** immutable SRAM revisions, checked directory publication, latest-valid reopen, explicit recovery acknowledgment, and graceful worker shutdown are implemented. Rust tests exercise write failure, abrupt worker termination, and corrupt-latest recovery with private Yellow inputs on Windows. Native UI checks cover pause/resume, export, and graceful close. See [save preservation](docs/save-safety.md). Complete unsaved checkpoints, protected discoveries, audio, gamepads, full progress equivalence, and physical restore remain open.

- Provide a live game window, audio, keyboard/controller input, pause, and speed control.
- Establish explicit manual, agent, paused, and stopped states; use a scripted controller to test ownership before live Jev integration. Manual control must work without any model service, API account, or network connection.
- Copy the imported save into a session workspace. Keep the original unchanged and prevent two processes from writing the same working save.
- Separate emulator checkpoints from cartridge-format saves. Record game/build identity and parent branch on both.
- Preserve append-only validated save revisions and explicit recovery evidence. Never automatically prune protected discoveries or their checkpoints; halt destructive hunt actions until preservation succeeds, including after worker restart.
- Save through supported game/emulator behavior, flush storage, and reopen the exported result to verify progress.
- Document the GB Operator import/export workflow and destination compatibility checks.
- For Gen1Recomp, keep native saves and converted cartridge saves separate. Test both a new game and an imported cartridge save; verify exported DVs, party, boxes, event flags, and continued play in the matching original-ROM emulator.

**Done when:** gameplay survives stop/restart; a newly exported save reopens with the expected party and progress; an interrupted export preserves the last good copy; invalid save/game combinations are rejected. A real cartridge restore and boot is a separate gate before labeling that transfer combination verified. Emulator development can continue while hardware verification is pending.

## 2. Produce reliable local state

Requirements: [OBS-01](docs/specification.md#obs-01-trustworthy-local-state), [DEP-01](docs/specification.md#dep-01-deliberate-dependencies).

- Read location, menu state, party, battle, and text using the selected game's decoder or native engine snapshots. Verify separately whether a native API exposes the hidden stats required by starter search.
- Introduce the normalized observation schema, field evidence, unknown values, state revision, and observation policy.
- Implement a screen-reading baseline with font/tile decoding or templates for selected screens. Evaluate OCR or a small local vision model through Ollama when simpler extraction leaves a meaningful gap. These are optional readers, not base-install requirements.
- Build a labeled evaluation set containing normal play, text transitions, menus, battles, low health, and known positive/negative shiny cases. Use recorded fixtures for rare events.
- Compare correctness and latency on CPU first, then supported GPU backends if evaluating inference. Treat current AMD Windows hardware as the first measured environment; no inference GPU is required for the original-game decoder path.

**Done when:** release-critical fields pass the curated fixtures without silent misclassification, invalid observations cannot issue actions, and reported performance includes uncertainty and unsupported cases. Memory-assisted and screen-only results are evaluated separately. A visual model is optional if simpler extraction already meets the requirements.

## 3. Hand a bounded task to Jev

Requirements: [AI-01](docs/specification.md#ai-01-bounded-provider-decisions), [TASK-01](docs/specification.md#task-01-persistent-objectives-and-measured-coverage), [CTRL-01](docs/specification.md#ctrl-01-single-controller-owner), [VIEW-01](docs/specification.md#view-01-live-game-and-understandable-controls).

- Add the OpenRouter Decisions integration with a pinned model ID, finite deadlines, cancellation, retry limits, and a shared spending limit.
- Supply only the current objective, relevant observations, recent outcomes, and allowed actions.
- Start with one task such as training in a specified area to a target level, including healing and a clear stopping condition.
- Execute choices through local navigation and battle routines. Validate outcomes and detect loops.
- Admit takeover without waiting for a model response, cancel queued actions, release held buttons, and reject delayed responses from before the handoff. Measure takeover latency against a declared responsiveness budget.
- Show the live game, objective, control owner, progress, and observed events. Labels must distinguish actual actions from suggested actions.

**Done when:** the task finishes across multiple starting fixtures, a takeover works during movement and an API wait, and handing back resumes from the new state. Network failure, exhausted budget, and an uncertain observation lead to a recoverable pause. Measure task completion and interventions against a scripted baseline.

## 4. Search and preserve better starters

Requirements: [START-01](docs/specification.md#start-01-correct-starter-search), [SAVE-01](docs/specification.md#save-01-source-protection-and-recovery), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

**Current evidence (Windows, memory-assisted):** `starter-search` drives a new game to a pre-starter checkpoint in Oak's lab. Each attempt varies the frame delay and records exact Pikachu DVs, and each new best is preserved as a checkpoint. The chosen candidate is saved in the game and exported. A 200-attempt run produced 200 distinct DV outcomes with a best of 15/14/14/13. An automated test reproduces the best by replay and verifies that the exported save boots and continues with the same Pikachu. See [development](docs/development.md#yellow-starter-search). Still open: a screen-only range evaluator, throughput work, parallel search, a physical-cartridge restore, and UI integration.

- Begin with Yellow's Pikachu acquisition path in a separate fresh-game branch or a verified checkpoint before generation. Preserve the imported progress fixtures. This deterministic mode does not require Jev, a vision model, or native shinies.
- Define target constraints using the game's DVs/IVs, applicable natures/abilities, and a stat preference. Validate any requested shiny/stat combination against the game rules before search.
- Validate the four 0-15 Gen 1 DVs, derived HP DV, and stat experience. Screen-only evaluation must retain ambiguous DV ranges caused by level/stat rounding.
- Reject known impossible combinations. Label reachability that has not been established instead of promising a perfect result.
- Generate candidates through gameplay. Vary input timing or gameplay paths and track repeated outcomes/RNG states where supported.
- Preserve the best candidate and its compatible checkpoint before another attempt. Stop on a target match or the user's attempt/spending limit.
- Complete the starter acquisition, preservation, and compatible save export. An all-max-DV Gen 1 target cannot also meet the Gen 2 shiny DV constraint.

**Done when:** positive/negative fixtures verify the selected game's stat rules, retries cannot overwrite a preserved candidate, and the selected starter survives a fresh game boot. Report exact DVs separately from inferred ranges. Record attempt count, observable repeated RNG sequences, and duplicate stat outcomes separately; matching stats alone do not prove a repeated attempt sequence.

## 5. Prove the adapter design on another game and a ROM hack

Requirements: [GAME-01](docs/specification.md#game-01-exact-game-identity-and-capabilities), [OBS-01](docs/specification.md#obs-01-trustworthy-local-state), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

- Target Crystal after Yellow as the second official rules family. Establish its stat and shiny rule fixtures for milestone 6. Emerald or LeafGreen are subsequent Gen 3 candidates.
- If the first runtime was Gen1Recomp, establish the emulator-backed adapter needed for original-ROM and ROM-hack coverage. A native remake mod is a separate target from a patched Game Boy ROM.
- Select one fan game with accessible source and a reproducible build, such as Crystal Legacy or Emerald Legacy.
- Pin the exact build, rules, symbols/addresses, patch inputs where applicable, and save schema.
- Reuse shared session and controller code while replacing game-specific maps, rules, text, and structures.
- Publish a capability matrix for playing manually, state reading, bounded tasks, starter search, shiny hunting, and save export.

**Done when:** the original game's checks still pass; the new adapters pass their advertised capabilities; unknown revisions do not silently use a nearby adapter; and fan-game saves cannot be exported as compatible with the retail base game without evidence. This milestone establishes the path to more fan builds without promising universal support.

## 6. Complete one shiny-hunting method

Requirements: [SHINY-01](docs/specification.md#shiny-01-detection-through-acquisition), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

- Choose a shiny-capable game/build and one encounter, starter, or egg method supported by its adapter.
- Reuse bounded deterministic search, candidate preservation, and duplicate-attempt tracking from milestone 4. A verified local hunt must not require an API account or model service.
- Implement the full method through acquisition or capture, preservation, and compatible cartridge-save export.
- Prevent flee, reset, release, and knockout actions that would discard a confirmed discovery. Enforce protection locally.
- Treat native shininess, Gen1Recomp's Gen 2 DV-based indicator, and any mod-defined shininess as separate capabilities. Do not count a visual mod effect as cartridge shininess.

**Done when:** the adapter passes detection and protection fixtures; failed captures and full-party/storage cases have defined handling; and an acquired result survives a fresh game boot. Unknown detection is never counted as a failed encounter. Report attempt count, observed repeated sequences, duplicate outcomes, and any limits on deduplication.

## 7. Expand gameplay and the viewing experience

Requirements: [TASK-01](docs/specification.md#task-01-persistent-objectives-and-measured-coverage), [VIEW-01](docs/specification.md#view-01-live-game-and-understandable-controls).

- Add routes, trainers, inventory management, healing, move-learning policies, and named story milestones incrementally.
- Persist objectives and completed steps outside the model context. Reconcile them after manual play or checkpoint loading.
- Test recovery from losing battles, blocked paths, depleted items, and interrupted dialogue.
- Add a readable event timeline, checkpoints, highlights, and optional narration driven by actual game events.
- Consider a separate planning model only if tests show that longer reasoning improves completion enough to justify latency and cost.

**Done when:** each advertised story segment has repeatable success evidence and intervention statistics. A full-game claim requires a full-game run on the advertised build. The watch interface remains responsive while the agent works and while the user plays.

## 8. Scale verified hunts

**Foundation evidence:** a private Rust integration test starts sixteen native Yellow workers, advances them concurrently, terminates one, and verifies continued control/save isolation in the other fifteen. Sustained resource budgets, RNG diversity, the scheduler, and actual hunting remain unimplemented.

Requirements: [SCALE-01](docs/specification.md#scale-01-independent-sessions-and-honest-throughput), [CTRL-01](docs/specification.md#ctrl-01-single-controller-owner), [SAVE-01](docs/specification.md#save-01-source-protection-and-recovery).

- Give each worker its own save, checkpoints, event stream, RNG history, and input ownership.
- Provide a configurable session count targeting 1-16 concurrent hunts. Allow counts above 16 when resource limits and measured responsiveness permit them; do not hard-code sixteen as the engine ceiling. Default to one until the user increases it.
- Add scheduling, memory limits, model concurrency limits, and a global request/spending budget.
- Render the selected session smoothly; throttle or disable rendering for background sessions where supported.
- Track observed RNG states/sequences and duplicate outcomes separately across workers. Equal stats alone do not prove a repeated RNG sequence. Do not treat duplicated deterministic sequences as independent trials; report when state visibility prevents reliable deduplication.
- Preserve a discovery immediately and route it into the acquisition workflow. Other workers cannot overwrite it.
- Keep separate save branches visible. Combining their Pokémon is a future explicit trading workflow.

**Done when:** benchmark 1, 2, 4, 8, and 16 sessions on a declared configuration, plus higher counts where resources permit. Increasing workers must improve measured encounter throughput without breaking takeover, persistence, or budgets. Report throughput after removing confirmed repeated sequences where observable, with remaining independence uncertainty. Publish the measured saturation point and supported count per configuration. Validate restart recovery and multiple simultaneous discoveries; file-isolation tests alone do not verify parallel hunting.

## 9. Add standalone fan games and richer perception selectively

Requirements: [GAME-01](docs/specification.md#game-01-exact-game-identity-and-capabilities), [OBS-01](docs/specification.md#obs-01-trustworthy-local-state), [TASK-01](docs/specification.md#task-01-persistent-objectives-and-measured-coverage), [DEP-01](docs/specification.md#dep-01-deliberate-dependencies).

- Choose a specific standalone game and release, such as Infinite Fusion, with a tested host platform.
- Evaluate a supported game-state hook where available, otherwise a window capture/input adapter with local visual extraction.
- Use the existing JSON and controller contracts. Treat the game's own save format separately from GB/GBC/GBA cartridge saves.
- If OCR/templates and existing vision models fail important cases, collect labeled examples and evaluate a small trained classifier or detector.

**Done when:** one identified build has repeatable task evidence, uncertainty handling, and a supported save workflow. A model improvement must win on held-out sessions and resource use before adoption. PokéBrute's platform support does not imply that every fan game runs natively on every platform.

## Inputs for implementation

### Local input status

Read-only intake on 2026-09-20 identified the Yellow ROM with SHA-1 `cc7d03262ebfaf2f06772c1a480c7d9d5f4a38e1`, matching the [Gen1Recomp input list](https://github.com/bryanthaboi/gen1recomp/blob/v0.2.67/README.md). Fifteen Yellow save files were inspected: thirteen passed the main checksum and basic party-structure checks; two failed those checks. One pair of passing files is byte-identical. These checks do not establish that every saved field or box is valid.

The private intake manifest and isolated ROM/save fixtures live under ignored `.local/fixtures/yellow/`. Use the later save with 1:56:19 recorded play time and a level-12 Pikachu as the initial progress fixture. An earlier save with a level-6 Pikachu provides a second DV profile. These are post-starter saves; a fresh game or a checkpoint before starter generation is still needed to test starter rerolls. The fixture copies are baselines; create separate writable session copies when implementing the runtime.

The broader library also contains Red, Blue, Crystal, Emerald, and LeafGreen inputs for later evaluation. Local paths and save hashes stay in the private manifest. Intake itself did not boot or modify a game. Subsequent Windows integration runs provide the boot/control/frame evidence listed above; native conversion and physical uploads remain untested.

Remaining choices for implementation:

1. The desired initial observation policy. Memory-assisted is recommended for exact state and starter evaluation; screen-only must retain unknown/ranged hidden stats.
2. One initial task or target. The existing Yellow progress fixture supports evaluating a bounded co-player task; starter search uses a separate fresh-game branch.
3. Any desired Gen1Recomp presentation mod, after the base runtime checks pass.

Needed when the relevant milestone begins:

- A working local Ollama endpoint and a model to benchmark, if using visual inference. This does not block direct state-reader work.
- An OpenRouter key configured locally and an agreed spending cap before live Jev evaluation. Do not put the key in documentation, logs, or source control.
- A specific fan game and release for the first fan adapter, plus the physical destination if cartridge play is wanted.
- Access to macOS/Linux and additional GPU configurations before marking them verified. Core portability work does not wait for all test hardware.

# PokéBrute product design

Updated: 2026-09-24. Status: product design with an experimental Rust/Slint/mGBA integration on Windows. Headless starter search (Yellow and Crystal), a Crystal shiny starter hunt, and a local scripted Yellow co-player work end to end; broader co-play and encounter hunts remain planned. The Crystal scripts are historical prototypes. See the [development evidence](docs/development.md).

PokéBrute lets you hand your own Pokémon game to a co-player, watch it make progress, and take the controller back. Starter selection and shiny hunting use the same session, viewing, control, and save system.

## Shared design decisions

| Area | Direction |
| --- | --- |
| Application | Installed, natively rendered desktop application for Windows, macOS, and Linux |
| Implementation | Rust core, supervisor, and game workers; narrow bindings to existing native engines |
| Dependencies | Small, deliberate set of libraries and runtime requirements; optional services enabled only for capabilities that need them |
| Interface | Slint with Rust is the first candidate; toolkit and rendering path remain subject to milestone 0 evidence |
| First game | Yellow, using the identified ROM and isolated progress/early-save fixtures |
| Runtime | mGBA through isolated native workers for original ROMs (decided 2026-09-24); Gen1Recomp is a later optional presentation track |
| State | Memory-assisted game readers by default, with explicit unknown values; screen-only and visual extraction evaluated separately |
| Decisions | Local routines own control and exact rules; a scripted policy or an optional user-run local model chooses bounded actions; no paid services |
| Hardware | CPU baseline for the core and original-game workflow; optional inference acceleration and separately declared game graphics requirements |
| Cartridge | Checked save export for the documented GB Operator/Playback workflow; physical compatibility verified separately |

The [specification](docs/specification.md) defines acceptance requirements. The [stack decision](docs/stack-decision.md) records implementation rationale and dependency policy. The development guide distinguishes the implemented experimental stack from other candidates and verified release support.

## Main experience

The live game is the primary view. Keep the current objective, control owner, pause/takeover controls, progress, and stopping limits visible beside it. An event timeline records observed actions and results. Detailed diagnostics belong in an inspection view, while the main view explains what the game is doing and why it paused.

You can start by playing manually. An agent task asks for an objective and applicable limits, then shows whether the selected game and observation policy support it. Taking control must release agent-held buttons and accept manual input without waiting for a model response. Giving control back refreshes the observation and reconciles the objective with whatever changed during manual play.

The initial watch experience is a local live game view with audio. Public broadcasting, chat integration, and a generated narrator are not prerequisites. Later highlights or narration must follow recorded game events. Never present generated commentary as the model's private reasoning.

## Session and save flow

1. Select a game and, optionally, a save. Identify the exact build and show the available capabilities.
2. Create a session with an unchanged source backup and a separate working save. Importing does not replace another session's progress.
3. Play manually or choose an available task. Show its objective, observation policy, and stopping conditions.
4. Pause, take over, resume, or finish. Preserve recoverable progress and useful candidates across interruptions.
5. Select a result and destination. Export the matching save format, verify it, and show the documented transfer steps if using a cartridge.

A runtime checkpoint resumes a compatible engine state; a cartridge save contains in-game progress. Gen1Recomp's native save requires validated conversion before cartridge use. The interface must keep these artifacts distinguishable and identify which result will replace a destination save.

## Three task modes

| Mode | Initial useful workflow | What the result means |
| --- | --- | --- |
| Co-play | Grind in a specified area to a target level, with healing and intervention handling | Progress verified from the actual session; broader story coverage is added per tested segment |
| Starter search | Generate Yellow starter candidates in a separate fresh-game branch and compare DVs | Best observed candidate or a verified target match, with exact values distinguished from inferred ranges |
| Shiny hunt | Complete one tested method in a shiny-capable game such as Crystal | A confirmed result acquired, preserved, and verified after saving and reloading |

The existing Yellow saves are post-starter. Searching for a new starter must use a fresh branch or a verified checkpoint before generation. Red, Blue, and Yellow have hidden DVs but no native shiny presentation. Native recreation indicators and mod-defined rules must be labeled separately. The [research](docs/research.md#shiny-and-starter-correctness) records the rule evidence.

All searches obtain candidates through gameplay. A target can be impossible, unproven reachable, or simply not found within the budget. Explain that outcome and retain the best valid candidate; do not promise a perfect starter or a fixed time to shiny.

## Optional capabilities and failures

Manual play, game decoding, and deterministic search must work without Ollama or a downloaded model. Co-play works with a scripted policy; a local model is an optional enhancement on the user's own hardware. No feature requires a paid service or account. Visual inference is an optional reader for cases where it improves observation. Models, service processes, extra game engines, and presentation mods are selected capabilities, not unconditional startup requirements.

When an active task loses reliable state or its decision provider, pause it with a concrete explanation and preserve the session. Manual controls remain available. Unknown builds may offer manual play if the runtime can handle them, but exact stat claims and compatible export require evidence.

Later parallel hunts offer a session count from 1 through 16, with higher counts permitted when tested CPU, memory, responsiveness, and request budgets allow. Start at one and let the user increase the count; sixteen is a target to validate, not a hard architectural ceiling or a promise for every computer. Each hunt has independent saves and results. Selecting a session for the main view does not give other workers its controller. Combining Pokémon across branches requires a future supported trading workflow.

## Document ownership

| Document | Maintains |
| --- | --- |
| [README](README.md) | Product summary, current status, and navigation |
| This design | User experience, scope, and shared product decisions |
| [Specification](docs/specification.md) | Normative requirements and verification criteria |
| [Roadmap](ROADMAP.md) | Dependency order, milestone gates, and completed evidence |
| [Development guide](docs/development.md) | Reproducible commands, implemented interfaces, measured dependencies, and current limitations |
| [Architecture](docs/architecture.md) | Proposed component contracts and data flow |
| [Stack decision](docs/stack-decision.md) | Language, UI evaluation, packaging, and dependency policy |
| [Compatibility](docs/compatibility.md) | Per-build and per-platform capability claims |
| [Research](docs/research.md) and [Gen1Recomp assessment](docs/gen1recomp.md) | Dated source evidence and untested integration hypotheses |

Requirements describe what must be delivered; roadmap status records what has actually passed. Research establishes candidates without promoting them to verified support. When a decision changes, update its requirement, implementation rationale, milestone gate, and README summary together. Keep historical notes as pointers rather than competing specifications.

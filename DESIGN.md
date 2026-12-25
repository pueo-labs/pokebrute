# PokéBrute product design

Updated: 2026-12-23. Status: product design with an experimental Rust/Slint/mGBA integration. English Red, Blue, Yellow, and Crystal 1.1 are supported builds, and English LeafGreen 1.0 and Emerald open for manual play. Starter hunts for perfect stats or a shiny run in the first four, and a command line starter hunt for a shiny, a nature, or an IV total runs in LeafGreen; Crystal also has grass, fishing, headbutt, and Odd Egg hunts; a local scripted co-player plays Route 1 and Viridian in Gen 1 and plays a new Crystal game to the Day Care; and the command line reads and writes cartridges through a GB Operator. A model-driven co-player, gifts other than the starter and the Odd Egg, and breeding remain planned. The Crystal scripts are historical prototypes. See the [development evidence](docs/development.md).

PokéBrute lets you hand your own Pokémon game to a co-player, watch it make progress, and take the controller back. Starter selection and shiny hunting use the same session, viewing, control, and save system.

## The hunting principle

Every hunt, in every game, is the player's own loop run faster: save before the moment that decides the result, play it, read what the game produced, and go back and repeat until the target appears. PokéBrute never edits save data to create a result, never injects values into memory to change an outcome, and never steers the random number generator. Reading memory to check a result is allowed; writing it to make one is not. A kept result is replayed through ordinary input and saved through the in-game menu, so the save holds what the game itself made. When a game cannot produce a target through play, the hunt says so. For a new game, the work is finding the save-and-retry point and the check, not a shortcut around them.

## Shared design decisions

| Area | Direction |
| --- | --- |
| Application | Installed, natively rendered desktop application for Windows, macOS, and Linux |
| Implementation | Rust core, supervisor, and game workers; narrow bindings to existing native engines |
| Dependencies | Small, deliberate set of libraries and runtime requirements; optional services enabled only for capabilities that need them |
| Interface | Slint with Rust is the first candidate; toolkit and rendering path remain subject to milestone 0 evidence |
| First game | Yellow, using the identified ROM and isolated progress/early-save fixtures |
| Runtime | mGBA through isolated native workers for original ROMs (decided 2026-09-24); Gen1Recomp is a planned optional 3D picture, and a game of its own (decided 2026-12-25) |
| State | Memory-assisted game readers by default, with explicit unknown values; screen-only and visual extraction evaluated separately |
| Decisions | Local routines own control and exact rules; a scripted policy or an optional user-run local model chooses bounded actions; no paid services |
| Hardware | CPU baseline for the core and original-game workflow; optional inference acceleration and separately declared game graphics requirements |
| Cartridge | Direct GB Operator dump, and a save write from the command line after a backup, with read-back; Playback remains an alternative for the checked export; physical compatibility verified separately |

The [specification](docs/specification.md) defines acceptance requirements. The [stack decision](docs/stack-decision.md) records implementation rationale and dependency policy. The development guide distinguishes the implemented experimental stack from other candidates and verified release support.

## Main experience

The live game is the primary view. Keep the current objective, control owner, pause/takeover controls, progress, and stopping limits visible beside it. An event timeline records observed actions and results. Detailed diagnostics belong in an inspection view, while the main view explains what the game is doing and why it paused.

## What is on screen

At any moment a player wants answers to a few questions. Every screen is judged by how directly it answers them, in the game's own terms rather than the engine's:

| Question | Answered by |
| --- | --- |
| What is happening right now? | One plain sentence: "Walking to tall grass on Route 1", "Battling a wild Pidgey", "Searching: attempt 4,210" |
| Who has the controller, and how do I take it? | An always-visible owner badge (You, Co-player, Paused) and one Take control action; any key or button also takes over |
| Is my progress safe? | In-game save status: "Saved in game 3 min ago on Route 1", or a warning that recent progress is unsaved |
| How far along is it, and when will it stop? | Progress against the objective and its limits, with measured rates; no invented time estimates for random events |
| Is the result any good? | Values in context: stat bars against the maximum, rank among attempts, shininess with its rule |
| What happened while I looked away? | An event timeline of battles, level ups, heals, candidates, and stops |
| What went wrong, and what now? | A plain explanation with the next step, never a raw error code |

### Layout

- **Header strip** (one line): game and player name, location, the owner badge, save status, and speed. The product logo and tagline do not take space from the game.
- **Game view**: the largest element, at the game's own aspect ratio, pixel-exact where the window allows integer scaling. It always shows the session that owns the controller.
- **Companion panel** beside the game: its content follows the current activity (below) and it has one primary action at a time instead of a stack of equal buttons.
- **Details drawer**, closed by default: frame counter, save revision numbers, audio device and underruns, gamepads, worker health, and admission measurements. These are for diagnosis, not play.
- **Help overlay** on first run and on request: keyboard and gamepad mappings. Controls help is not permanent screen text.
- **Menus** for rarer actions: export, saves, sessions, and details.

At narrow widths the companion panel moves below the game or into a drawer; the game view never shrinks below 2x scale while the window allows it.

### Companion panel by activity

| Activity | What the player cares about | Shown |
| --- | --- | --- |
| Playing yourself | Your team and where you are; what the co-player could do from here | Team cards (species, level, HP bar, status); location; Hand over, which opens the task sheet |
| Choosing a task | What each task will do to this game, what it needs, what it costs | Task sheet listing only tasks this game and moment support, with the reason others are unavailable; a short setup (goal, limits) with defaults; the plan in one sentence and the resources it uses |
| Co-play | Progress toward the goal; what it is doing and why; when it will stop | Objective with a progress bar (for example Lv 9 to 12, experience to next level); the current sentence; battles won and lost, heals, elapsed time; limits; recent timeline; Take control |
| Starter search | How good the best is; how much has been searched; whether to keep going | Goal and budget; attempts, rate, and admitted workers; the best candidate with stat bars and its rank among attempts; for shiny goals, the odds per attempt and the chance a shiny would have appeared by now (not a countdown); Stop |
| Result | What was found, and what happens if I keep it | Result card: species, DVs as bars with the maximum, shininess, attempt and rank; actions Keep it in my game (replay and save in game), Keep searching, and Discard. Nothing changes the player's save until they keep a result, and the candidate stays preserved either way |
| Shiny hunt (encounters) | Encounter count, rate, the odds of this method, sessions running; the moment of discovery | Counter per session, distinct spreads, encounters per hour, this method's chance, session tiles; on discovery a banner and sound, the view switches to that session, protection is shown active (no running, knockout, or release), then catching and saving. A perfect DV spread is a different stop from shiny. The record is the two SRAM revisions and the four DVs |
| Paused or failed | Why it stopped, whether anything was lost, what to do | The reason in a sentence, the last in-game save, and the next step (resume, take over, recover) |

### Other screens

- **Library** (start screen): recent sessions as cards with game, player, location, team, and last played; Add a game identifies the build and lists what it supports (play, co-play, starter search, shiny hunt, export), with reasons for anything unavailable. A living dex and a shiny dex count species only from published revisions of identified builds. An unknown field is not counted as uncaught or as not shiny. The library does not edit a party, a DV, an item, or a box. Built: `pokebrute play` without a session opens on these cards, with Add a game beside them. A game can come from files or, read only, from a cartridge in a GB Operator, and is identified before anything is created. A game with an interrupted save explains what was passed over and waits for the player to accept it. Copies that a search left are folded away. The dex counts are still on the Library screen inside a session window.
- **Saves**: in-game save history with time, location, and team; which save is current; export to a labeled file that names its length and clock handling; recovery notices. The steps for a cartridge name the destination and say that the upload replaces it. The window does not write a cartridge; `pokebrute cart-write` on the command line does, for Game Boy saves only, after a backup and a confirm code, and it reads the result back.
- **Sessions** (hunting 1 to 16+): a grid of session tiles with state (running, paused, found, failed), counts, and rate. Background search workers without video show status only; selecting a tile makes it the main view without moving the controller.

### Principles

- One primary action per activity, placed consistently; Take control is always reachable.
- Plain language and the game's own terms; show what a number means (a DV of 15 is the maximum).
- Honest numbers: measured rates, attempt counts, and probabilities rather than promises. Unknown values say they are unknown.
- The player's save changes only through an in-game save the player chose, or a task the player started that says it will save.
- Diagnostics are available but out of the way; nothing developer-facing is permanent screen text.
- Keyboard and screen-reader access for every action; text scales without clipping.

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
| Starter search | Generate starter candidates (Red, Blue, Yellow, Crystal) in a separate fresh-game branch and compare DVs | Best observed candidate or a verified target match, with exact values distinguished from inferred ranges |
| Shiny hunt | Complete one tested method on an admitted game | A confirmed result acquired, preserved, and verified after saving and reloading. The same session also carries co-play and the read-only collection. Another game needs its own adapter |

The existing Yellow saves are post-starter. Searching for a new starter must use a fresh branch or a verified checkpoint before generation. Red, Blue, and Yellow have hidden DVs but no native shiny presentation. Native recreation indicators and mod-defined rules must be labeled separately. The [research](docs/research.md#shiny-and-starter-correctness) records the rule evidence.

All searches obtain candidates through gameplay. A target can be impossible, unproven reachable, or simply not found within the budget. Explain that outcome and retain the best valid candidate; do not promise a perfect starter or a fixed time to shiny.

## Optional capabilities and failures

Manual play, game decoding, and deterministic search must work without Ollama or a downloaded model. Co-play works with a scripted policy; a local model is an optional enhancement on the user's own hardware. No feature requires a paid service or account. Visual inference is an optional reader for cases where it improves observation. Models, service processes, extra game engines, and presentation mods are selected capabilities, not unconditional startup requirements.

When an active task loses reliable state or its decision provider, pause it with a concrete explanation and preserve the session. Manual controls remain available. Unknown builds may offer manual play if the runtime can handle them, but exact stat claims and compatible export require evidence.

Later parallel hunts offer a session count from 1 through 16, with higher counts permitted when tested CPU, memory, responsiveness, and request budgets allow. Start at one and let the user increase the count; sixteen is a target to validate, not a hard architectural ceiling or a promise for every computer. Each hunt has independent saves and results. The command line's wild hunts already take 1 to 64 workers for one hunt on copies of one save, and admission starts only as many as pay; the numbers above are for separate hunts side by side. A find of a hunt is undecided until the player catches it, which a published save then holds, or sets it aside. No other hunt starts in the session before that. Catching one sets the others of its hunt aside, says so, and deletes none, and the player can go back for one of them. Selecting a session for the main view does not give other workers its controller. Combining Pokémon across branches requires a future supported trading workflow.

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

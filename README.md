# PokéBrute

PokéBrute is a planned Pokémon co-player for your own game and save. Hand over the controller to make progress, search for a better starter, or hunt a shiny. Watch the game live and take control whenever you want.

**Status: version 0.4.0 is a source-only development preview.** <!-- current:version --> The Linux build and the synthetic suite, including `pokebrute doctor` and a generated test ROM, passed on Omarchy 4.0.4 (Arch Linux, Ryzen 7 7840U) in October 2026. Headless gameplay on Linux was verified on 2026-12-23: the private native fixture suite (17 tests, Crystal and Yellow) passed on Omarchy (Ryzen 7 7840U) with cartridge dumps read by `cart-dump`. The desktop window on Linux has not been inspected. Windows gameplay evidence is recorded in the [development guide](docs/development.md). Build it from that guide; there are no binary packages. It includes a native game view with audio, isolated emulator workers, keyboard and gamepad controls, 1x/2x/4x speed, pause/resume, save inspection, checked SRAM export, deterministic runtime checkpoints, and memory-assisted game-state observation. A headless Yellow starter search runs through ordinary gameplay: it finds Pikachu candidates by exact DVs, keeps the best one, saves it in the game, and exports a verified save. A local scripted co-player (no model or network) can grind the party lead to a target level on Route 1, walk into Viridian City, heal with Mom or at the Viridian Pokemon Center, and save the result. It states whether it will fight, flee, or catch wild Pokemon, and it gives the controller back when the lead faints or a move is offered. Crystal 1.1 sessions, save validation (including Gen 2 shininess), deterministic checkpoints, memory-assisted observation, and navigation also work. A parallel Crystal shiny starter hunt found a shiny Cyndaquil, saved it in the game, and verified it after a fresh boot. The desktop window now runs the starter search too: the co-player walks to the starter, background copies search, and you keep, extend, or discard the result, which is saved in your game only if you keep it. A scripted Crystal grass walker chooses flee or hold from an observation and records the time of day and the Repel counter. A Crystal wild hunt now runs end to end on the commercial ROM: from a blank cartridge the co-player fetches the game's first Poke Balls, catches a matched Route 29 Pokemon, saves in the game, and seals a keep record that names the save before the encounter, the save after, and the four DVs. That record says what was preserved. It does not say the Pokemon is legitimate. The co-player can also play a blank Crystal cartridge through the first badge to the Old Rod, on through the second badge to Headbutt in Ilex Forest, and on to the Day Care on Route 34. A fishing hunt, a headbutt hunt, and an Odd Egg hunt have each been played and sealed on the commercial ROM from those stops. The Odd Egg is 14 in 100 shiny and is hunted like the starter, from a checkpoint in front of the Day-Care Man. Other stationary gifts and breeding are still ahead. The same session is the shiny-hunting platform, the co-player, and a read-only collection. A further game needs its own adapter. The pinned runtime can host Game Boy, Game Boy Color, and Game Boy Advance; the queue is in the [roadmap](ROADMAP.md#played-hunts-and-proof-recorded-2026-12-16). Broader co-play and a supported application release are still ahead. The historical Crystal scripts have known problems documented in the [prototype review](docs/legacy-review.md).

See the [development guide](docs/development.md) to build and run the current integration. `pokebrute library` and the Library screen list what each session's saved revisions hold, read only. An agent can use the same bounded commands through `pokebrute mcp`, a local server over standard input and output, with the skill and plugin in `agent/`; it has no tool that edits a save. Valid in-game saves are preserved as immutable revisions and reopened automatically; recovery from damaged newer revisions requires acknowledgment. [Save protection](docs/save-safety.md) describes the limits: checkpoint lineage, shiny discovery protection, complete progress round trips, and model integration remain unfinished.

## Earned by play, never edited

PokéBrute does what a patient player does, thousands of times faster: save, try, check, and repeat until the game gives what you want. It never writes a Pokémon, its stats, or any other value into a save, and it does not manipulate the random number generator. Every Pokémon it keeps is one the game itself produced in ordinary play, saved through the game's own menu. It is the same thing you could do by hand, only quicker. This applies to every game it supports. A target the game cannot produce through play is reported as not found, never filled in. See [how a shiny hunt works](docs/shiny-hunting.md) and the [analysis of every hunt so far](docs/hunt-analysis.md), with charts.

Your cartridge's data is protected the same way: every write is backed up first, checked before and after, and refused when anything looks wrong.

## Three ways to play

| Mode | Your objective | Intended behavior |
| --- | --- | --- |
| Play together | Train a team, finish a route, or work toward the next badge | Play the actual game, show progress, and let you take over without waiting for a model response. Begin with bounded grinding tasks before expanding story coverage. |
| Find a starter | Meet stat requirements or keep the best candidate within an attempt budget | Generate candidates through gameplay, evaluate the game's actual rules, and preserve promising results. |
| Shiny hunt | Find a specified encounter, starter, or hatched Pokémon | Run a verified hunt, recognize the result, protect a discovery, and save after obtaining it. |

All three planned modes share game sessions, controller handoff, save backups, and a live view. Shiny hunting targets a configurable 1-16 simultaneous sessions, with higher counts available when tested resource budgets permit them. The main view follows a selected session. The current interface runs one session; the parallel hunt scheduler is a later milestone.

Starter optimization includes Red, Blue, and Yellow. They use hidden DVs for Attack, Defense, Speed, and Special, with HP derived from those values. Better candidates can have greater stat potential even when their low-level summary screens look identical. See [game-rule findings](docs/research.md#shiny-and-starter-correctness).

## How it will work

1. Import a game and a working copy of its save.
2. Choose an objective and its stopping conditions.
3. Watch or play while the local session manages game state and controls.
4. Hand control to the agent and take it back at any point.
5. Preserve the result and export a compatible save for the intended cartridge or game.

The foundation combines a game runtime, game-specific state readers, local routines, and local decision making. The runtime for original games is mGBA in isolated worker processes. Co-play decisions come from a scripted policy, optionally assisted by a model you run on your own hardware; PokéBrute prepares structured state and a short list of allowed actions for it. Exact stat calculations and shiny checks belong in game-specific code. Nothing requires a paid service or account.

Local state extraction comes first: use tested game readers and text decoding, then compare OCR and small vision models where they add useful information. Ollama is an optional inference runtime. Manual play, deterministic starter/hunt routines, and scripted co-play work without any model service or account. See the [architecture](docs/architecture.md) and [research](docs/research.md) for the proposed evaluation.

## Games and computers

The application targets native desktop operation on Windows, macOS, and Linux, with a natively rendered interface and no embedded browser. CPU execution is the baseline for the core and original-game workflow; NVIDIA, AMD, and Apple inference acceleration are optional. Native games and 3D mods retain their own graphics requirements. Targeted support must be distinguished from configurations actually tested.

The implementation uses a Rust core and workers with a narrow native bridge to a pinned mGBA. The experimental Slint interface uses a native winit backend and software rendering; final toolkit selection still requires the remaining platform and interaction checks. Keep dependencies deliberate, with optional model services and game backends. The base application requires no Python, Node, Docker, or database server. Initial Windows dependency counts are recorded in the [development guide](docs/development.md#dependency-baseline) and [stack policy](docs/stack-decision.md).

Yellow is the first target: its local ROM matches the canonical input hash, and early-game and later-progress save copies are available for testing. The original game runs on mGBA, which provides cartridge-faithful behavior, deterministic checkpoints, and save verification. The supported builds are English Yellow and Crystal 1.1. Crystal 1.1 checks saves, observes from memory, and has a verified shiny starter hunt. Further games need their own adapters. Fixture inspection does not establish runtime compatibility. See the [local intake status](ROADMAP.md#local-input-status).

Fan-made games are included in the roadmap:

- Gen1Recomp, a native recreation with presentation mods, is deferred to an optional later track. Its Gen 1/2 RNG is not the cartridge's, and it has no external control interface. See the [Gen1Recomp assessment](docs/gen1recomp.md).
- ROM hacks such as Crystal Legacy, Emerald Legacy, Polished Crystal, Emerald Seaglass, Radical Red, and Unbound need adapters for the exact build and rules.
- Standalone games such as Infinite Fusion need a separate game-control and observation integration.
- Running a game, automating it, detecting shinies, and exporting its save are separate compatibility claims.

These are research candidates, not a supported-game list. See the [compatibility plan](docs/compatibility.md) for project sources, platform targets, and admission requirements.

## Returning to a cartridge

The GB Operator can back up and upload saves through Epilogue's Playback application. The planned first integration exports a checked save for that documented workflow. A physical transfer replaces the destination save, so the original backup and selected result must remain identifiable. [Epilogue save transfers](https://www.epilogue.co/support/playing-games/transfer-saves)

A cartridge save and an emulator save state serve different purposes. Fan-game saves also need the matching game build. A save from a ROM hack does not turn a retail cartridge into that hack. Separate hunts produce separate save branches; exporting one does not merge their collections.

## Development order

The [roadmap](ROADMAP.md) is ordered by dependencies and observable completion criteria, without calendar estimates. The first Windows integration has boot/control/frame evidence. The runtime is decided (mGBA); milestone 0 remains open for the UI toolkit decision, performance budgets, and platform checks. The roadmap's [next steps](ROADMAP.md#next-steps) list the current priorities. Reliable saves and controller behavior precede autonomous actions.

| Document | Purpose |
| --- | --- |
| [Product design](DESIGN.md) | User experience, shared decisions, and document ownership |
| [Specification](docs/specification.md) | Stable acceptance requirements for the planned application |
| [Development guide](docs/development.md) | Build/run commands, current behavior, evidence, and limitations |
| [Shiny hunting](docs/shiny-hunting.md) | How a hunt works, the odds, measured hunts, and DV fairness checks |
| [Roadmap](ROADMAP.md) | Priorities, dependencies, and acceptance gates |
| [Architecture](docs/architecture.md) | State extraction, local decisions and models, controls, and saves |
| [Language and stack](docs/stack-decision.md) | Rust/Go tradeoffs, native UI, dependency policy, and quality gates |
| [Compatibility](docs/compatibility.md) | Operating systems, hardware, official games, and fan games |
| [Gen1Recomp](docs/gen1recomp.md) | Deferred native recreation track, its limits, and revisit conditions |
| [Research](docs/research.md) | Dated findings, primary sources, and open experiments |
| [Prototype review](docs/legacy-review.md) | What exists and why it cannot yet deliver the product |
| [Historical files](WIP/README.md) | Earlier experiments and superseded notes |

The legacy `requirements.txt` and Python launch scripts are historical inputs. Use Cargo and the native build instructions for the current application. Development is hosted in the [private repository](https://github.com/pueo-labs/pokebrute). Game files and private evidence stay outside version control. [AGENTS.md](AGENTS.md) contains the shared engineering instructions.

## License and project scope

PokéBrute's original code and documentation are licensed under [Apache 2.0](LICENSE) (private now, open source when published). Dependencies retain their own licenses and obligations; see [third-party notices](THIRD_PARTY_NOTICES.md). The project is unofficial and is not affiliated with, endorsed by, or sponsored by Nintendo, The Pokémon Company, Game Freak, or Creatures. Pokémon and related names belong to their respective rights holders.

No commercial ROMs, firmware, game assets, or keys are included. Supply game files you are authorized to use and comply with applicable law and license terms. Owning a cartridge does not establish permission for every copying, modification, or distribution activity. The software is provided as-is under its license, without a warranty of save recovery, cartridge compatibility, or particular gameplay results. Keep independent backups before importing, experimenting, or transferring to a cartridge.

The emulator runs locally and does not need its upstream website during play. The current backend is pinned mGBA; a retained source checkout can build it without fetching that engine again. [Backend continuity](docs/backend-continuity.md) tracks independent alternatives and offline rebuild requirements. Alternative engines must pass their own save and gameplay checks before use.

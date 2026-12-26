# Architecture proposal

Updated: 2026-12-23. Status: target architecture with an implemented Rust worker, session, checkpoint, observation, and routine layer for Red, Blue, Yellow, and Crystal 1.1. The [development guide](development.md) describes the implemented C ABI, worker protocol, and evidence; remaining interfaces below are proposals.

The design supports a live co-player, starter selection, and shiny hunting through the same session engine. The user owns the controller; automation operates within an objective and can be interrupted. Yellow is the first game, running on the selected mGBA original-ROM runtime. Gen1Recomp is a planned optional picture beside it. The [product design](../DESIGN.md) defines the experience and the [specification](specification.md) defines required behavior.

## Components

```mermaid
flowchart LR
    G[Game runtime] --> O[Local observation]
    O --> V[Validated game state]
    V --> D[Decision provider]
    D --> C[Action checks and controller]
    U[User controls] --> C
    C --> G
    G --> W[Live view and events]
    G --> S[Session saves and checkpoints]
```

| Component | Responsibility |
| --- | --- |
| Game runtime | Emulator core (mGBA today) or a later standalone-game integration; frames, audio, inputs, and persistence |
| Game adapter | Identify the build, decode state, supply game rules, and expose supported capabilities |
| Observation provider | Read memory/text or interpret captured game pixels locally |
| Decision provider | Select from allowed actions using a scripted policy or an optional local model |
| Controller | Own inputs, validate action preconditions, cancel work, and execute bounded routines |
| Session store | Preserve source saves, working saves, checkpoints, candidates, and lineage |
| User interface | Show the game, objective, control owner, stopping controls, and results |

Keep these boundaries independent of OS-specific input APIs and model runtimes. Rust is the planned language for the shared core, session supervisor, and workers. Slint with Rust is the natively rendered desktop interface candidate. The application must run on Windows, macOS, and Linux without a web frontend, embedded browser, or required Python/Node runtime. The native binding is implemented; the UI toolkit decision remains open in milestone 0. See the [stack decision](stack-decision.md).

These components are logical modules, not mandatory services or dependencies. Prefer standard threads and bounded channels, one chosen UI toolkit, and only the game backend needed by the workflow. Keep local metadata in versioned files initially. Provider transport and visual inference are optional capabilities; no database server, container runtime, or model service is required for manual play or deterministic search. Audit the actual build graph and package footprint under the [dependency policy](stack-decision.md#dependency-policy).

## Game runtime boundary

The implemented runtime is a Rust worker with a narrow C interface to pinned `libmgba` (ABI 7). <!-- current:abi --> It exposes per-frame input schedules (including GBA L and R buttons), side-effect-free `rawRead8` memory snapshots, raw engine state paired with SRAM, and audio capture. Gen1Recomp is planned as an optional separate process, reached through a small mod (see the [assessment](gen1recomp.md)). Keep API credentials in the Rust supervisor, outside any game bridge. PyBoy remains reference material, not an application dependency.

The wrapper should expose capabilities equivalent to:

- Start a specific game/build with a session-owned save.
- Read a coherent state/frame at a known game update.
- Apply/release a button set for a bounded number of frames.
- Pause, reset, and stop the owned runtime.
- Create/restore a supported checkpoint; native engine checkpoints have different capabilities from emulator states.
- Flush and export the cartridge save through the chosen core or validated converter.

These are interface requirements, not promises that each backend implements identical native methods. In particular, a screenshot or save-state API is not evidence of cartridge-save export. Verify that operation separately.

Bind a worker to the runtime it created. Avoid window-title matching and global desktop screenshots. A headless worker and a visible worker must share the same game logic.

Keep native engine execution, provider waits, and UI rendering separate. Prefer a worker process to contain native-core crashes; a worker mode of the same executable is a candidate that avoids an additional service stack. Bound execution and queues, discard obsolete viewing frames, and supervise unresponsive workers. Request cancellation alone cannot stop an arbitrary native call. A separate Gen1Recomp window cannot be assumed to embed portably; frame transport, audio, focus, and takeover are part of runtime/UI selection.

A native recreation has its own timing, RNG, rulesets, and save representation. Do not reuse cartridge RAM addresses, reset timing assumptions, or an emulator save-state decoder for it. Record engine version, ruleset, enabled mods, and converter identity in addition to ROM identity. Native presentation mods can change the view while the bridge still supplies game state, subject to per-mod compatibility checks.

## Local observation and JSON

Use a layered reader:

1. **Game decoder:** translate tested memory structures, native engine snapshots, and game text/tile encodings into named fields.
2. **Visual baseline:** recognize known menus, cursors, and text using templates/font decoding or OCR.
3. **Optional vision model:** interpret selected frames when simpler readers cannot resolve the scene.
4. **Validator:** enforce types, ranges, build identity, freshness, and consistency before exposing state to a controller.

The adapter decides which data is available. Memory reads still need correct addresses, bank selection, decoding, and game-state preconditions. A model producing syntactically valid JSON can still describe the wrong scene.

Observation schema 4 is implemented for Yellow, for Red and Blue through the Yellow reader, and for Crystal (`src/observation.rs`, decoded in `src/game/observe.rs` and `src/game/observe_crystal.rs`). <!-- current:observation_schema --> An abbreviated example of its shape:

```json
{
  "schema_version": 4,
  "game_id": "yellow-en-canonical",
  "policy": "memory_assisted",
  "frame": 10420,
  "scene": "overworld",
  "location": {"map_id": 40, "map": "OAKS_LAB", "x": 5, "y": 3},
  "player": {"name": "YELLOW", "trainer_id": 21663, "money": 3000, "badges": 0},
  "party": [{"species_index": 84, "species": "Pikachu", "level": 5, "hp": 19, "max_hp": 19,
             "dvs": {"attack": 15, "defense": 14, "speed": 14, "special": 13, "hp": 9}}],
  "battle": null,
  "screen_text": null,
  "unknown": {}
}
```

Party entries also carry nickname, status, moves with PP, and experience. Schema 4 also carries optional `time_of_day`, `repel_steps`, `encounter_kind`, `bug_contest`, `travel`, `grass_swarm`, and `rate_music`. Absence means the adapter did not establish them. Crystal fills the first two from `wTimeOfDay` and `wRepelEffect` when two frames agree, the battle type from `wBattleType`, and the contest flag from the two contest countdown bytes. The contest flag is whether time remains, so a ticking nonzero countdown still agrees. `travel` is `wPlayerState`, `grass_swarm` is the swarm flags compared with the swarm maps and the current map, and `rate_music` is what `wMapMusic` does to the encounter rate. Yellow leaves all seven empty and does not list that as unknown. A Repel value of zero means the effect is off. A field is reported only when two samples from consecutive frames agree and pass structural checks. Otherwise it is absent and `unknown` records the reason. Session, branch, control epoch, and a state revision are carried by the worker protocol and control layer rather than this schema. Adapter version, capture time, and per-field evidence sources are planned additions. A model's self-reported confidence is not a substitute for measured extraction accuracy.

`state_revision` changes when action-relevant state changes. Frame numbers can advance during harmless animation and can move backward after a checkpoint restore. Branch identity and a monotonic control epoch prevent an old response from applying after reset or handoff.

### Observation policy

| Policy | What decisions may use | Consequence |
| --- | --- | --- |
| Memory-assisted | Tested memory or native engine fields, including hidden stats where the selected mode permits them | Exact starter evaluation and deterministic shiny detection can be supported. |
| Screen-only | Information obtained from displayed frames and remembered observations | Hidden IVs/DVs remain unknown or calculated ranges unless legitimately revealed by the game. |

Reading state does not itself modify the game. The initial gameplay policy should obtain Pokémon through ordinary game actions and use the selected game rules. RNG editing, stat editing, and item creation are outside the initial implementation. For fan games with in-game stat editors, their use would need an explicit task policy.

Game memory may label a private evaluation dataset even when testing screen-only inference, but it must not leak into that policy's runtime decision inputs.

### Generation-specific targets

The adapter supplies stat ranges, derived values, generation rules, and supported objectives. Red/Blue/Yellow starter selection uses four DVs from 0 to 15 with HP derived from their low bits; keep stat experience distinct from these fixed individual values. The original games have no native shiny presentation. Crystal's shiny DV requirements and Gen 3's IV/nature rules require separate target validators. An engine/mod that adds a Gen 1 shiny indicator declares that behavior explicitly. [Rule evidence](research.md#shiny-and-starter-correctness)

## Local model choice and evaluation

Trustworthy local state extraction is required for automation. A tested game decoder can provide it without OCR or a vision model. The following are evaluation candidates, not packages to ship together; adopt a visual reader only when it fills a measured capability gap.

| Candidate | Proposed experiment | Limit to verify |
| --- | --- | --- |
| Font/tile decoder and image templates | Stable game text and menus | Build-specific layouts and transition frames |
| PaddleOCR | Read cropped dialogue and numeric UI text | Pixel fonts, cursors, animations, and scaling |
| SmolVLM2-500M-Video-Instruct | Small-model baseline for scene labels and visible objects | Accuracy on the selected game's sprites and text |
| Qwen3-VL-4B-Instruct | Richer image interpretation through a supported local runtime | End-to-end latency, memory use, and extraction errors |

PaddleOCR supports local deployment. The two vision-model candidates have public weights under Apache 2.0. Ollama documents schema-constrained outputs for vision models and publishes a Qwen3-VL 4B package. These facts establish candidates, not Pokémon benchmark results. [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR), [SmolVLM2](https://huggingface.co/HuggingFaceTB/SmolVLM2-500M-Video-Instruct), [Qwen3-VL](https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct), [Ollama structured outputs](https://docs.ollama.com/capabilities/structured-outputs), [Ollama package](https://ollama.com/library/qwen3-vl:4b)

Capture the game's framebuffer, crop relevant regions, and wait for a stable observation when text is appearing. Call visual inference on meaningful changes or unresolved scenes. Keep rendering independent of inference. Benchmark the visual encoder and prompt processing as well as text generation; tokens per second alone do not describe screen-reading latency.

Measure field accuracy, unknown/abstention rate, false shiny detections, menu-state mistakes, median/tail latency, RAM/VRAM, and downstream task completion. Split evaluation by play session, area, and build where relevant; adjacent frames from the same sequence must not appear in both training and held-out sets. Preserve errors for replay.

If existing readers fail repeatedly, a small supervised classifier/detector becomes a candidate. Training follows evidence and a labeled dataset. Do not assume a model trained on one palette or menu layout generalizes to a fan remake.

## Local decision provider

Use a decision-provider interface so the game engine runs the same task with a scripted policy or an optional local model. The project incurs no paid cloud spend, so no provider may require an account, credential, or paid API. A local model runs behind a user-operated Ollama or llama.cpp endpoint; the supervisor talks to it over the local network only, and the base install never requires it. The earlier Jev/OpenRouter evaluation is withdrawn; its findings remain in [research](research.md) as history.

Ask event-driven questions: when a battle menu opens, a battle ends, an HP threshold is crossed, or a routine finishes, never per frame. For mutually exclusive actions, offer one typed choice over the currently legal macro actions, including wait or pause-for-user. Each option carries a description of its locally computed consequence (for example type effectiveness, PP remaining, likely knockout). Menu cursors and button sequences stay in deterministic routines (`src/routine.rs`); never offer raw buttons, which public harnesses found unreliable. Constrain a local model's output to the allowed choices (for example with a JSON schema) and route low confidence, a timeout, or an invalid answer to the scripted policy or a pause. Supply recent outcomes and the current objective because the application owns persistent memory. Do not let a model write persistent notes; public long-running agents propagated errors through them.

Perform damage estimates, pathfinding, stat comparisons, and shiny formulas in code. A provider selects among meaningful options; neither a constrained answer nor a high self-reported confidence guarantees a correct action, so evaluate thresholds on representative tasks against the scripted baseline.

The decision call must have finite deadlines (measure a local model's latency on the target hardware and budget from it), cancellation, and at most one retry before any action executes. It must never retry a completed game action. Validate the current state before executing any returned choice. Decision logs record provider, model, action, result, and latency. Manual play and deterministic starter/hunt routines never depend on a model.

## Controller handoff and gameplay routines

Exactly one owner may issue inputs to a session: the user or the agent. Taking over cancels the current routine, releases held buttons, invalidates pending decisions, and admits manual input without waiting for inference or network completion. Measure latency against the agreed control budget. Handing back creates a fresh observation and checks whether the prior objective still makes sense.

Initial routines are implemented for Yellow (new-game setup, dialogue, settling after warps, tile walking, continuing a saved game, and saving through the start menu); see [development](development.md#yellow-starter-search). Pathfinding over a decoded collision map (`src/walk.rs`), healing, and battle actions (`src/grind.rs`, `src/hunt.rs`) followed. Each routine has preconditions, a maximum frame/action budget, observable completion, and a recovery outcome. Replace fixed sleep sequences with state checks. Pause instead of endlessly repeating failed navigation.

Keep local controls responsive during model inference. Show actual observed outcomes in the event timeline. Any generated narration must be based on that timeline and must not claim to expose a model's internal reasoning.

## Starter and shiny workflows

Define targets as constraints plus a preference function: species, minimum stats, applicable nature/ability, shininess, and stopping conditions. Distinguish the best possible under proven rules from the best observed within a search budget.

Yellow starter search begins on a fresh branch or a validated checkpoint before Pikachu generation. The identified local saves are post-starter progress fixtures and must not be reset in place. Crystal is the next official rules family for native shiny hunting; Gen 3 and fan builds get their own validated adapters.

The game adapter supplies generation rules, stat decoding, shiny detection, encounter timing, and any restrictions. Check only after the candidate exists and is stable. Gen 2 and Gen 3 do not share a universal perfect-shiny formula. [Crystal check](https://github.com/pret/pokecrystal/blob/master/engine/gfx/color.asm), [Emerald generation and stats](https://github.com/pret/pokeemerald/blob/master/src/pokemon.c)

Preserve a promising candidate's complete checkpoint and identity before continuing. A checkpoint taken during a wild encounter protects an opportunity; it is not a cartridge save containing a caught Pokémon. The acquisition workflow must finish the capture or gift event, save in-game, flush storage, and verify the result after reload.

Use a local guard to protect confirmed discoveries from reset/flee/knockout actions. Unknown observations pause or trigger another observation instead of counting as a non-shiny. Budget expiration should retain the best valid result already found.

## Saves and parallel sessions

Keep three distinct artifacts:

- **Source backup:** the imported cartridge/game save, preserved unchanged.
- **Working save and export:** progress belonging to a specific session, game build, and branch.
- **Runtime checkpoint:** emulator state or a native engine's supported semantic checkpoint, tied to backend/version and resumable-state limits.

Write new exports to a temporary file, validate them, then publish atomically where the filesystem supports it. Maintain a manifest with hashes, game/build identity, parent, and intended destination. Handle RTC metadata explicitly. Playback can append RTC data, which its documentation says can affect compatibility with other emulators. [RTC behavior](https://www.epilogue.co/support/playing-games/real-time-clock)

The implemented store uses complete staged directories for both revisions and exports. See [save preservation](save-safety.md) for exact publication, recovery, and shutdown behavior. `src/session.rs` and its store module are the canonical persistence path. Starter and encounter hunts are enabled and save a match through the game's menu, with a sealed keep for a caught wild match; a durable discovery guard is still open (see [save preservation](save-safety.md)).

Workers must have independent paths and writer locks even if they start from the same backup. Diversify attempts through gameplay/input timing and audit repeated sequences. Global scheduling includes CPU load, available memory, rendering cost, and local model capacity. Protect the foreground session's responsiveness.

The scheduler targets a user-selected 1-16 hunt sessions and may admit more when measured budgets permit. Use dynamic worker/session collections rather than a fixed sixteen-slot engine. Start with one session; validate increasing counts and resource admission before enabling the multi-session interface. The current viewer owns one process-isolated session and is not a parallel hunt scheduler.

Record attempts, observed distinct RNG states/sequences, repeated sequences, and duplicate outcomes separately where visible. Equal candidate stats do not prove an identical RNG sequence; different process IDs or checkpoints do not prove independence. State when visibility limits reliable deduplication. Separate branches remain separate collections until a supported trading workflow explicitly combines Pokémon.

## Portability and release evidence

The planned core must contain no unconditional Win32 imports, desktop key injection, CUDA requirement, or hard-coded user paths. Provide CPU execution for the core and original-game workflow; optional model runtimes report the backend actually used. Native game graphics and 3D mods retain their own requirements. The [compatibility matrix](compatibility.md) specifies platform targets and hardware evidence.

Use deterministic fixtures for rules, parser contracts, handoff races, budget limits, and save integrity. Use native-runtime and emulator integration runs for actual game transitions. Rare-event fixtures make shiny protection testable without waiting for a random shiny. Physical cartridge checks and GPU inference benchmarks are separate recorded tests; neither is implied by a passing unit suite.

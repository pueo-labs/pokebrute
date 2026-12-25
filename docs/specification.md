# PokéBrute specification

Updated: 2026-12-16. Status: acceptance requirements for the application. An experimental Windows integration implements parts of this contract; no full requirement is marked complete merely by that prototype. See the [development evidence](development.md) and [roadmap status](../ROADMAP.md).

This is the canonical acceptance contract. The [product design](../DESIGN.md) explains the experience, the [architecture](architecture.md) proposes implementation, and the [roadmap](../ROADMAP.md) orders delivery. “Must” defines a requirement; a candidate or experiment remains undecided until its gate passes. Requirement IDs remain stable when wording is refined.

## Platform and dependencies

### PLAT-01 Native desktop application

The application must use a Rust core with a natively rendered desktop interface on Windows, macOS, and Linux. It must not require an embedded browser, a web frontend, or a Python/Node runtime. The original-game workflow must have a CPU execution path without requiring an inference GPU. Game graphics requirements and optional inference acceleration must be reported separately.

Verify native build, launch, game display/audio, input, and saves on each advertised OS/architecture. Include targeted Linux Wayland and X11 configurations. Untested configurations remain labeled untested. Slint and the final rendering/backend selection remain milestone 0 candidates.

### DEP-01 Deliberate dependencies

The base application must support manual play and implemented deterministic workflows without a model service, network account, database server, or container runtime. Use one selected UI toolkit and the game backend needed by the selected workflow. Optional models, engines, and services must declare their requirements without becoming universal startup dependencies.

Before stack selection, record direct and transitive libraries, selected features, native build/runtime requirements, licenses, installed size, and startup measurements per target. Separate normal, build, and development dependencies. Every direct dependency needs a concrete purpose; standard-library facilities are preferred where adequate. Do not sacrifice tested save handling, TLS, accessibility, or platform coverage to reduce counts. See the [dependency policy](stack-decision.md#dependency-policy).

### GAME-01 Exact game identity and capabilities

Each automated session must bind to a verified adapter identity including the exact game/build, rules, save schema, and runtime version. Native engines additionally require ruleset, mod, and converter identities. Filename/header similarity must not silently select an adapter.

Manual launch, observation, each task, starter search, each hunt method, save export, and physical transfer must have separate evidence/status. Test rejection of unknown revisions and incompatible saves. Yellow is the first target; the initial Windows boot/control experiment does not establish other game, task, platform, or cartridge capabilities.

The same session is the shiny-hunting platform and the co-player. A new supported game is its own adapter, not a flag on an existing one. mGBA covers Game Boy, Game Boy Color, and Game Boy Advance only. A hunt method on that game uses the played-encounter, per-method odds, per-worker log, and two-revision proof in [SHINY-01](#shiny-01-detection-through-acquisition). An unknown build may be opened for manual play. Exact stats, shininess, and automated export stay disabled. Fan-game rules are not inherited from the retail base.

## Results come from play

A hunt or search must produce its result through the game's own play: retry from a saved or checkpointed point, observe the outcome, and repeat. No path may write a Pokémon, its stats, or other game values into SRAM or emulator memory to create or improve a result, or seed or steer the game's random number generator. Memory may be read to observe. A kept result must be reproduced through ordinary input from the recorded starting point and saved through the in-game save menu, and the exported save must be checked to contain it. A target the game does not produce within the search must be reported as not met, with the best found. This applies to every supported game and to every new adapter.

## Sessions, viewing, and saves

### VIEW-01 Live game and understandable controls

The native interface must show the actual game, audio, objective, control owner, progress, limits, and pause/takeover controls. It must state the current activity in plain language and the in-game save status (time and place of the last in-game save, or unsaved progress). Search and hunt results must show values in context (range maxima, rank among attempts, the rule behind shininess), and the player's save must not change until the player keeps a result or starts a task that says it will save. Diagnostics (frame counters, revision numbers, device rates, worker health) belong in a separate inspection view. Manual play must work without a decision provider. Observed events and suggested actions must remain distinguishable. Later narration/highlights must derive from recorded events.

Verify keyboard/gamepad focus, text scaling, screen-reader access, frame age, audio underruns, and responsiveness while background work runs. Establish numerical budgets before measuring; report results under stated hardware conditions rather than promising zero latency.

### CTRL-01 Single controller owner

Exactly one owner may issue inputs per session. A takeover must revoke agent authority, release held buttons, invalidate queued actions/decisions, and admit manual control without waiting for network or inference completion. Handing back must re-observe and reconcile the task.

Actions must have preconditions, bounded execution, and an outcome. Validate session, branch, control epoch, and relevant state before execution. Exercise takeover during movement, an API wait, a reset/checkpoint restore, and a delayed response. An unresponsive worker must enter a recoverable failure state without affecting other sessions.

### SAVE-01 Source protection and recovery

Imported sources and baseline fixtures must stay unchanged. Each writable session must have independent files, one writer, and recorded branch lineage. Checkpoints, working saves, and preserved candidates must carry compatible game/runtime identities.

Publishing a new export must not destroy the last good copy if interrupted. Verify writer exclusion, malformed-file rejection, stop/restart recovery, and interruption during export. Store private game data outside public repository content; preserve hashes and provenance in the private session manifest.

Recovery from rejected newer data must be visible and require acknowledgment before play. Failed preservation must pause dependent actions. Never automatically prune protected discoveries; persist their guard and compatible runtime checkpoint before allowing actions that could discard them. Multiple revisions on one disk do not constitute an independent backup. State the tested interruption and power-loss limits.

### SAVE-02 Verified export and cartridge route

An exported game save must reopen in its intended runtime with the expected party, individual stats, storage, and progress. Runtime checkpoints and native-engine saves must not be offered as cartridge saves. Native conversion must validate representable content and reject unsupported conversions.

For Gen1Recomp, test new-game and imported-save round trips in the matching original-ROM emulator. GB Operator transfer uses either Epilogue Playback's documented workflow or `pokebrute cart-write`, with a destination backup either way. Mark physical compatibility verified only after restoration and boot on the exact game/build and hardware combination. Emulator progress may continue while that physical check remains pending.

The export receipt names the game, the byte length, and the clock handling. Crystal cartridge SRAM is 32,768 bytes; LeafGreen and Emerald cartridge flash is 131,072 bytes. An imported clock footer stays on the source backup and is not written into the cartridge file. The application never autosaves onto a cartridge. A cartridge write happens only through the explicit `cart-write` command: it requires an identified ROM and a valid save for it, refuses a cartridge that has moved past the save the file was made from unless told otherwise, prints a plan and a confirm code before writing anything, backs up the current cartridge save, and reads the result back twice. Otherwise the owner applies the labeled file with their own tool, after their own backup. The on-screen steps say that an upload replaces the cartridge.

### SAVE-03 Read-only library

The library view and `pokebrute library` must take no session lock, write no file, and offer no action that changes a save or a Pokemon. A session is counted only when its ROM hashes to an identified build, and a revision only when its receipt and save fingerprint agree. Counts come from one session's newest readable revision and name that revision. Sessions are not added together. A box that fails its structure or checksum check is reported as unread and makes the count incomplete; it is never counted as empty. A game without a shiny rule reports shininess as not read, never as zero. The JSON carries `schema_version` 1 with `sessions`, each with `revisions`, `capabilities`, `created_unix`, `imported` (what the save it was created from holds, never counted), `recovery` (what opening it would pass over and nobody has accepted), and `dex` (`revision`, `held`, `shiny`, `shiny_read`, `owned`, `eggs`, `boxes_unread`, `complete`, `unnamed`, `newer_unread`). A count taken from a revision older than an unreadable newer one must say so (`newer_unread`), and with a box unread the shiny count is as partial as the held count. A sessions folder that does not exist is an error, not an empty library.

The start screen lists games under the same rules, except that the default sessions folder may not exist yet and then holds no games. Its other actions must each be one the player pressed:

- Open checks the session by taking its writer lock and releasing it, and shows a refusal there instead of opening a window that stops.
- Add a game must identify the files and show what the build supports, with the reason for what it does not, before anything is created. It copies files and never changes them.
- Read the cartridge must only read, must refuse before the long read a cartridge whose platform and sizes no supported game has, must refuse any other unsupported game after it, and must show what was found before a session is made from it.
- Accepting a recovery must first name what was passed over and where the game would continue. It must accept exactly the entries shown, or nothing when the session has changed since. It writes only the record of that acceptance, never a save.

### AGENT-01 Local agent surface

Folders an agent names as `session` or `sessions` must resolve, after symlinks, inside the sessions directory. The native bridge must never be loaded from a path relative to the working directory. `pokebrute mcp` must speak the Model Context Protocol revision named in `docs/development.md` over standard input and output only, refuse any other revision with the supported list, open no socket, make no network call, start no model, and collect nothing. Its tools must be the bounded commands the command line has. No tool may write a stat, a DV, an item, RNG, memory, a save file, or a cartridge, take a button stream, or choose the native bridge. A played tool must require an explicit budget, take the session writer lock as its command does, and be refused on a session another controller owns. A cancelled or timed out tool must stop its command, nothing may be sent for a cancelled request afterwards, and a process that outlives the stop must be reported, never hidden. `export` must refuse when the newest revision could not be read. Results carry the command's JSON, hashes, and paths, never ROM or save bytes. An unknown or unread value must stay unknown in a result. The skill file and the tool descriptions must state the refusals: no save editor, no savestate frame search, no cartridge upload, and no claim that a kept Pokemon is legitimate.

## Observation and tasks

### OBS-01 Trustworthy local state

Automation must consume typed observations with game/session/branch identity, capture freshness, state revision, observation policy, and field evidence. Decode exact game rules locally. Unsupported, stale, conflicting, or uncertain values must remain unknown and prevent dependent actions.

Evaluate memory-assisted and screen-only policies separately. Hidden stats inferred from visible values must retain valid ranges; a visual model's confidence is not proof. Test normal play, transitions, menus, battles, and rare-event fixtures. Optional OCR/vision must improve measured task-relevant results before adoption, without introducing a required Python runtime.

### AI-01 Bounded provider decisions

Decision providers run locally: a scripted policy, or an optional model the user runs on their own hardware (for example through Ollama or llama.cpp). No paid service, account, or credential may be required. A provider must use a versioned decision contract, finite deadlines, cancellation, and only the currently allowed actions. Send only relevant structured state. Deterministic rule calculations and control checks remain local.

Test valid/invalid responses, stale replies, timeouts, cancellation, and an unavailable provider against the scripted baseline. Route low-confidence or unavailable decisions to the scripted policy or a recoverable pause. A retried or delayed decision must never replay an already completed game action.

### TASK-01 Persistent objectives and measured coverage

Each task must specify an objective, stopping conditions, resource limits, and recovery behavior. Persist progress outside model context and reconcile it after manual play or checkpoint loading. Initial co-play targets one bounded grinding task; story support is added per tested segment.

Verify completion across multiple starting fixtures and record interventions/failures. A full-game claim requires a full-game run on the advertised build. Neither a reference project nor a successful introductory sequence establishes broader coverage.

### START-01 Correct starter search

Targets must follow the selected game's rules and distinguish a proven ceiling, a known impossible combination, an unproven reachable target, and the best observed candidate. Gen 1 uses four 0-15 DVs and derived HP; screen-only evaluation must preserve ambiguity. Gen 2 shiny constraints and Gen 3 IV/nature rules require separate validators.

Generate candidates through gameplay without stat/RNG editing. Yellow starter rerolls require a fresh branch or a verified checkpoint before generation. Preserve the best candidate before another attempt, vary attempts through supported gameplay, and record repeated sequences where observable. A Gen 3 outcome includes the trainer's ids, because shininess depends on them; a search over several new games must not count a game whose ids repeat an earlier one's. A target is refused only with the reason the game cannot give it or the search cannot reach it, and no random number table or prediction chooses a wait. Verify rule fixtures, candidate protection, stopping limits, and fresh-boot persistence of the selected starter.

### SHINY-01 Detection through acquisition

Each hunt must name an exact shiny-capable build and method. Original Gen 1 games, native-engine indicators, and mod-defined shininess must have distinct capability labels. Confirmed discoveries must be protected locally from automated flee/reset/release/knockout actions. A shiny met while hunting something else is a discovery: it stops the hunt unless the player asked to pass shinies.

Unknown detection must trigger observation or a pause and must never count as a non-shiny. Test positive/negative/unknown cases, failed captures, and full storage. Complete capture or acquisition and verify the saved result after a fresh boot; preserving an encounter checkpoint alone does not complete a hunt.

A hunt samples encounters by playing the named method. Reloading a savestate to try another frame is not that method. The hunt does not write DVs, stats, personality, or RNG.

A match hands the encounter back, after the encounter is kept as a checkpoint. Catching is a separate, explicit action. An automated catch uses only the bag: it never attacks and never runs. A keep is sealed only when a published save newer than the one from before the encounter holds one more Pokemon with the species and the four DVs that were read in the battle. The record stores both saves by revision and hash, the DVs, the place, and that worker's own counts. A Pokemon that breaks out of every ball, flees, or was already in the earlier save is not a keep. A full party stops the catch before a ball is thrown, because boxes are not read yet. The record says what was preserved. It does not say the Pokemon is legitimate, legal, or allowed in a tournament.

A match, and a shiny that stops a hunt, is a find. It is on disk in the player's session and read back, with its checkpoint and its inputs from power-on, before any other worker is told to stop and before a ball is thrown. A find is undecided, caught in a named published revision, or set aside; an unreadable state is undecided, and so is a catch whose revision no longer reads back. One revision settles at most one find, the one the catch was started for; when that is not known, equal finds stay undecided. While a find is undecided, no other hunt starts in that session, before any worker, and the refusal lists the finds best first with the commands that decide them. A hunt that was cut short or lost an encounter stays named with the command that meets it again until that was played or the player lets it go, and until then nothing is caught from the save it played from. A state that means the player was told something is written only after the report that says it was. Setting aside is the player's explicit command and deletes nothing. A catch is recorded only after its published save was read back; it sets the other finds of the same hunt aside and names them, and a failed one changes no state and moves on to no other find. Catching a find from before the newest save must say what the new save will lack and needs an explicit confirmation that names the save it leaves behind. That save stays as it was and can be exported, and two finds of one save are never merged. The finds are ranked by the target, then shininess, then the DV total, then the worker's number.

Each method publishes its own denominator. Gen 2 wild, gift, and event shinies are one in 8,192 only when every DV spread is equally likely: Defense, Speed, and Special are 10, and Attack is 2, 3, 6, 7, 10, 11, 14, or 15. A spread of 15 in every stat fails that rule and is a separate target. The international Crystal Odd Egg is 14 percent shiny and shiny only at 2/10/10/10. Shiny-parent breeding is one in 64. The Shiny Charm does not apply. Repel changes the grass species table. Fishing and the headbutt script do not check Repel in the pinned build. A fishing trial is one bite, and a cast gets a bite half the time whatever the rod. The rod, the time of day, and that day's fish swarm pick the species table, so a fishing species target is unreadable when any of them was not read. A headbutt trial is one tree battle. A tree gives a battle 1, 5, or 8 times in 10 and uses the common or the rare table of its map's tree set, by its position and the trainer ID. The trial names both tables and, when the place, the facing, and the trainer ID were read, the tree's score, its battles in ten, and the table it uses. Without them it says the score was not read. The rod is the one registered on SELECT and Headbutt must be in a party that was read: an unread rod or party presses nothing. The tile in front of the player is read before the button: a cast needs water there and a headbutt needs a headbutt tree, and an unread place, facing, or map presses nothing. An Egg's moves do not count toward Headbutt. The only question a hunt answers is the game's own headbutt question, and any other waiting text or prompt stops it with that text still up. A battle from another table stops a fishing or headbutt hunt and is not its trial. The Odd Egg is hunted from a save that faces the Day-Care Man with one to five in the party: each attempt restores one checkpoint, waits its own number of frames, talks, and reads the egg, which has to be one of the fourteen in the table or the attempt is unreadable. An egg that does not match is discarded with the checkpoint and is never in a saved party. A match is saved and sealed only when the keep was asked for. A Crystal grass trial records the step counter from the game. Zero is off, and a missing read is not recorded as off. When the counter is above zero, wild Pokemon below the level of the first conscious party Pokemon do not appear. A species target is unreadable when the time of day was not read, the map is unnamed, the battle type is not the normal grass or surf value, or the contest timer is not off. A shiny target still uses the DV rule when the time was not read, and the trial records that the time was unknown. Fish, headbutt, roaming, contest, and the other named battle types stop a grass hunt before a button when a battle is up or a script is running, and they are not grass trials. A leftover battle type on the overworld does not block the next step. A contest timer that still has time stops before that step. When the battle type or the contest timer was not read, a DV match is handed back and any other reading is unreadable, and neither one presses a button. Surfing is read from how the player is moving, which stands in for the game's own water-tile check, not from the battle type: a surfing player stops a grass hunt before a step, and a battle met on water is not a grass trial. A trial names whether a swarm replaced the map's grass table and whether the music doubled or halved the encounter rate. The music does not change a species slot. A species target is unreadable when the swarm was not read. A trial records how it ended: matched, fled by us, fled by the Pokemon, fainted, or unreadable. A trial finishes only on an ending that was read, and the Pokemon's own flee needs the game's text for it. A match that then flees or faints is not a keep.

A run from a start that was played before must not report a replay as a new attempt. Attempts are kept per session in an append-only ledger named by the ROM, engine, bridge, starting state, method, and input schedule; ledgers of different starts are never merged. A search resumes after the delays already played, a report names new, repeated, and cumulative attempts, and any statement about luck uses distinct cumulative attempts only. The ledger holds played outcomes and is never used to predict one. Stopping a run by a signal or a crash may lose only the outcomes of about the last two seconds.

A saved starter and a matched wild encounter get a proof when their inputs from power-on are known: the starting save, every input, and hashes of memory at the find and of the final save. `pokebrute verify` replays it from power-on, never from an engine checkpoint, and succeeds only when the ROM, starting save, memory, species, DVs, and final save all match. An engine that differs must be reported as unable to check, not as a failed proof. A proof states only that these inputs on this ROM and engine from this save give this Pokemon. It must not be described as evidence of where the save came from, who or what played it, how many attempts were made, or legitimacy, and its text must warn that the starting save can hold the player's name.

Each worker reports its own attempts, distinct spreads, and repeats. A combined odds multiplier across workers is not a result. Any ROM other than the named build stops the hunt before input. A kept result records the SRAM revision before the encounter, the revision after the in-game save, and the four DVs. That record is what was preserved. It is not a claim that the Pokemon is legitimate, legal, or allowed in a tournament. A screenshot may sit beside the revisions. It does not replace them.

### SCALE-01 Independent sessions and honest throughput

Parallel workers must have isolated saves, checkpoints, input ownership, events, and attempt histories. Apply global CPU, memory, and local model limits while protecting the foreground session. Separate branches must remain separate collections unless an explicit supported trading workflow combines them.

Expose a configurable count targeting 1-16 simultaneous hunt sessions, defaulting to one. Permit larger counts where measured budgets allow; sixteen must not be a hard architectural maximum. Benchmark 1, 2, 4, 8, and 16 sessions and report a supported count per tested configuration, with additional measurements for higher counts. Resource saturation must limit admission rather than silently degrade foreground control.

Measure attempted encounters, observed distinct RNG states/sequences, repeated sequences, and duplicate outcomes separately where available. Equal stats alone do not establish an identical RNG sequence; distinct process IDs do not establish independent trials. Verify recovery, simultaneous discoveries, and takeover under load before advertising throughput gains.

Parallel wild hunts vary only how long each worker waits before its first step. The waits are published with the starting revision and the budget before any worker plays, and are never chosen or changed because of an outcome. A trial counts once across all workers: a worker stops when the memory a trial starts from was seen before, or when three encounters in a row equal another worker's, and it is not started again with another wait. The report says that the divider register, which also feeds the game's random numbers, was not read. A worker's branch is removed only after everything it found was read back from the player's session, with the branch's writer lock held from the first look to the removal. A session settles only branches that its own plans name and that started from the named save. A planned worker whose branch is gone without being settled is reported, and no hunt starts while a branch that may hold a find is unsettled. A later hunt from the same save takes the lowest free waits in a row, and refuses when none are left, and trials an earlier hunt played are not counted as distinct. An encounter that cannot be written is told of at the first failure, with the command that meets it again.

## Release evidence

### REL-01 Reproducible native releases

Use a pinned, current stable toolchain, dependency lockfile, versioned data/protocols, and reviewed native boundaries. PokéBrute is distributed as open source: every advertised target must build from source with documented steps. Optional release archives are unsigned, include the required native libraries, and preserve applicable legal notices. Document migrations and rollback behavior. Optional capabilities must report their actual backend and prerequisite versions.

Release evidence must combine rules/parser fixtures, real runtime transitions, save reloads, interruption/handoff tests, per-platform source build checks, and measured resource use. Hardware transfers and model acceleration need their own evidence. Documentation must state tested versions and limits; passing static or unit checks alone cannot establish runtime support.

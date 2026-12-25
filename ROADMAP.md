# PokéBrute roadmap

Updated: 2026-12-25.

This is an implementation plan. Priority describes intended order; dependencies identify what must actually be available. There are no calendar estimates.

Implemented so far (Windows gameplay evidence from 2026, and Linux headless gameplay evidence from 2026-12-23):
- The Rust core, process-isolated mGBA workers, and an experimental Slint viewer boot and control Yellow.
- Saves are published as immutable revisions with recovery.
- Deterministic runtime checkpoints and memory-assisted observation are in place.
- New-game sessions are supported.
- A headless Yellow starter search runs end to end through an in-game save and a verified export.
- Crystal 1.1 is observed from memory and navigated, and a parallel shiny starter hunt found, saved, and verified a shiny Cyndaquil.
- A Crystal wild grass hunt plays from a blank cartridge to a caught, saved, and sealed keep over two save revisions. It was a species match, not a shiny.
- English Red and Blue are admitted through the Yellow reader, with starter searches for all three Kanto starters and the Route 1 co-player.
- Starter searches default to the game's best result (Crystal 15/10/10/10 shiny; Red, Blue, and Yellow 15/15/15/15), search up to 5,000,000 delays, and resume where the last run from the same start stopped, after Ctrl-C or a crash too. Each session keeps a ledger of what was played, so a replay is counted as a replay. Nine real hunts are analysed by `hunt-stats` and `hunt-charts` in the [hunt analysis](docs/hunt-analysis.md). The [mathematics](docs/mathematics.md) says how even the dice are, from 2,097,152 new Crystal rolls fixed in advance, and what would win the early fights.
- A saved starter and a matched wild encounter or Odd Egg get a proof that `pokebrute verify` replays from power-on. Tested on the commercial ROMs on Linux only. The desktop window's search writes none yet.
- The GB Operator commands `cart-info`, `cart-dump`, `cart-verify`, and `cart-write` read cartridges and write a Game Boy save back after a backup, with read-back, on Linux.
- `pokebrute mcp` serves the bounded commands to a local agent, confined to the sessions directory.
- Measured worker admission is shared by the command line and the desktop search. It keeps one CPU for the foreground and, when the host reports memory, one worker-sized reserve measured from the newest worker.

CI checks formatting, supply-chain policy, tests, and lints on Windows, Linux, and macOS. No milestone is complete. Version 0.5.0 is a source-only development preview. <!-- current:version --> On 2026-10-12 the Linux build and synthetic tests, including `pokebrute doctor`, passed on Omarchy 4.0.4 (Ryzen 7 7840U). Headless gameplay on Linux was verified on 2026-12-23: the private native fixture suite (Crystal, Yellow, Blue, and Red) passed on Omarchy (Ryzen 7 7840U) with cartridge dumps read by `cart-dump`. The same day the Linux desktop window was rendered in a headless Wayland compositor and played Crystal from a save with keyboard input; pointer clicks and audio output were not checked there. No supported release exists. [Development](docs/development.md) records the evidence and limits.

The product must deliver three modes: watching an agent play your game with controller handoff, selecting strong starters, and shiny hunting. The planned foundation is Rust with a natively rendered desktop interface on Windows, macOS, and Linux. Keep dependencies deliberate and model services optional by capability. The original-ROM runtime is decided (see [runtime decision](#runtime-decision)); Slint is the first UI candidate and the toolkit decision remains pending. Fan-game support is planned per build and capability. The [product design](DESIGN.md) defines the experience and the [specification](docs/specification.md) defines acceptance requirements.

## Decisions recorded 2026-09-24

### Runtime decision

mGBA 0.11.0, embedded through the pinned native bridge in isolated worker processes, is the production runtime for original ROMs. It already boots, plays, checkpoints, observes, and saves Yellow with deterministic replay.

Gen1Recomp leaves the milestone 0 gate and becomes an optional later presentation track, for these reasons:
- Its Gen 1/2 stats use `love.math.random`, not cartridge RNG, so it cannot produce original-game DVs or shinies.
- Its mod API is sandboxed, with no external IPC or headless mode for a supervisor to attach to.
- Its license is GPLv3 with Section 7 additional terms, and its launcher is proprietary. Both need a separate distribution decision.
- It releases several times a day, which makes pinning and regression checks costly.

Changed on 2026-12-25: the owner wants full support for it, above all as a better picture for a stream. Its mods can now be reached from outside. The plan is an optional 3D picture of the real game first, and then the recreation as a game of its own ([#187](https://github.com/pueo-labs/pokebrute/issues/187) to [#192](https://github.com/pueo-labs/pokebrute/issues/192)). mGBA stays the runtime for original games, hunts, and proof, for the first and third reasons above. See the [Gen1Recomp assessment](docs/gen1recomp.md).

### Observation policy

Memory-assisted observation is the default for starter search and the first agent task. It reads exact values without writing memory, RNG, or stats. Screen-only observation remains a separately evaluated policy; hidden values stay unknown or ranged under it.

### Local decisions and no paid services

PokéBrute incurs no paid cloud spend: no paid APIs or model providers, no code-signing services, and no paid CI. Decisions come from local scripted policies first and optionally from a model the user runs on their own hardware through Ollama or llama.cpp. The earlier plan to call Jev through OpenRouter is withdrawn; its dated findings stay in [research](docs/research.md) as history.

### Open-source distribution

PokéBrute is developed in a public open-source repository, not a published store application. Distribution means building from source on each platform, with optional unsigned release archives later. Code signing, notarization, and installer-store work are out of scope. Dependencies stay current through ordinary commits informed by the read-only Freshness workflow; no bot authors commits or pull requests.

### Played hunts and proof, recorded 2026-12-16

PokéBrute is one platform: a shiny hunt, a starter or DV target, a co-player that can hand the controller back, and a read-only collection, on the same session. Shiny hunting is the long job. The other three are the rest of that platform, not a second product. A game joins by an adapter (`Game` identity, save check, observation reader, and one or more played methods). Verifying one capability does not verify the others. The pinned mGBA runtime supports Game Boy, Game Boy Color, and Game Boy Advance, but the bridge is built with only the Game Boy core, so Game Boy Advance play needs a bridge change first; GBA cartridges can already be dumped. Nintendo DS and later stay out until a runtime for them is chosen. The admission queue is English Crystal 1.1, English Yellow, English Gold and Silver, English Red and Blue, then Ruby, Sapphire, Emerald, FireRed, and LeafGreen. English Red and Blue joined on 2026-12-23, from the owner's cartridges, with a starter search for all three Kanto starters and the Route 1 co-player. Fan games wait until the retail game they are based on has one played hunt method. [Issue 87](https://github.com/pueo-labs/pokebrute/issues/87) is that queue. Closing it does not implement the later games.

The next build keeps the current contract and extends it. Hunts play the encounter. A kept result is the SRAM revision from before that encounter, the revision after the in-game save, and the values the rule needs (four DVs, or the Gen 3 personality and trainer IDs). That record says what was preserved. It does not say the Pokemon is legitimate, legal, or allowed in a tournament. Unknown reads are failures, never non-shinies. Each worker reports its own attempts, distinct spreads, and repeats. A combined odds multiplier across workers is not a result. Emerald's boot seed is always 0, so repeating one soft reset is not a new trial.

Adopt, in this order:

1. A Crystal 1.1 wild grass hunt on one identified map. [Issue 82](https://github.com/pueo-labs/pokebrute/issues/82). Sealed on the commercial ROM on 2026-12-18. Each trial now also names surfing, a swarm, the radio's effect on the rate, and how the trial ended ([issue 90](https://github.com/pueo-labs/pokebrute/issues/90)). Surfing, a swarm, and the radio are tested with synthetic observations only.
2. Fishing, headbutt, stationary gifts, and the international Odd Egg, each with its own odds. [Issue 83](https://github.com/pueo-labs/pokebrute/issues/83). Built on 2026-12-18 as `hunt --method fish`, `--method headbutt`, and `--method odd-egg`, with the fish groups, tree sets, and Odd Egg table generated from pret. Fishing was then played on the commercial ROM: `reach --until old-rod` plays a blank cartridge through Falkner's badge to the Old Rod on Route 32 in about a minute, a fishing hunt there counted 20 bites in 43 casts, and a fished Magikarp was caught and sealed. The hunt reads the tile in front of the player and does not cast unless it is water. Headbutt was then played too: `reach --until headbutt` plays on through Union Cave, Kurt and the Slowpoke Well, Bugsy's badge, the rival, the Farfetch'd, HM01, and TM02 to a stop in Ilex Forest facing a tree, about two minutes from a blank cartridge. A headbutt hunt there counted 19 battles in 34 shakes, and a Hoothoot from the tree was caught and sealed. Each headbutt trial now names the faced tree's score, worked out from its tile and the trainer ID as the game does, with its battles in ten and its table. Playing that far showed that the battle policy had been scoring Crystal moves with Yellow's tables, which is fixed with Crystal's own. The Odd Egg is played too: `reach --until day-care` walks on to the Day-Care Man, and `hunt --method odd-egg` restores a checkpoint in front of him, waits a different number of frames each time, and reads the egg, as the starter search does. On the commercial ROM the sixth egg was a shiny Smoochum, and it was saved and sealed. Stationary gifts beyond the starter and the Odd Egg are not built, and breeding stays out of scope. The issue stays open for those gifts.
3. Yellow co-play from Route 1 into Viridian City, healing at the Pokemon Center and handing the controller back. [Issue 84](https://github.com/pueo-labs/pokebrute/issues/84). Played on the commercial ROM on 2026-12-18. A thrown ball, a fainted lead, and a move offer have scripted tests only.
4. A read-only living dex and shiny dex over published revisions, and an export receipt that names length and clock handling. [Issue 85](https://github.com/pueo-labs/pokebrute/issues/85). Built on 2026-12-18 as `pokebrute library` and the Library screen: sessions, revisions, held and shiny species per session with the revision they came from, the build's capabilities, and the cartridge steps. It read saves written by both commercial ROMs. Boxed Pokemon and eggs have synthetic tests only. A start screen with Add a game is not built. The Green Screen badge contrast in [issue 94](https://github.com/pueo-labs/pokebrute/issues/94) went with it.
5. A surface for agents: a skill file, a local protocol server over standard input and output, and a plugin manifest that bundles them. It adds no game capability, opens no socket, and offers no tool that edits a save. [Issue 98](https://github.com/pueo-labs/pokebrute/issues/98). Built on 2026-12-18 as `pokebrute mcp` (protocol revision 2026-07-28, with the earlier handshake still answered), `pokebrute export`, and the plugin in `agent/`. A release build was driven over pipes through a Crystal hunt, a Yellow walk, a cancelled grind, and a timed out grind on sessions from the commercial ROMs. It has not been run from an agent client, and the plugin has not been installed in one.
6. Version 0.3.0, a source-only development preview, cut on 2026-12-18 with items 1 to 5 on a passing main. It ships no binary. Item 2 is in it with scripted tests only, and its played runs remain open in issue 83.
7. Version 0.4.0, a source-only development preview, cut on 2026-12-18. It adds the played runs of item 2 on the commercial ROM: the roads to the Old Rod, to Headbutt, and to the Day Care, a fishing hunt, a headbutt hunt with the tree's score, and the Odd Egg hunt, each sealed once. It ships no binary. Stationary gifts beyond the starter and the Odd Egg remain open in issue 83.
8. Version 0.5.0, a source-only development preview, cut on 2026-12-25. It adds wild hunts in Crystal with many workers that keep every find until the player decides ([issue 113](https://github.com/pueo-labs/pokebrute/issues/113)), much faster starter searches with a ledger, proofs that replay from power-on, LeafGreen's starter search, manual play of LeafGreen and Emerald, the cartridge reader on Linux, a bug hunt and two security reviews, and the [mathematics](docs/mathematics.md). It ships no binary. The Let's Play show is planned and not in it.

Odds stay separate. Gen 2 wild, gift, and event shinies are one in 8,192 only when every DV spread is equally likely: Defense, Speed, and Special are 10, and Attack is 2, 3, 6, 7, 10, 11, 14, or 15. A spread of 15 in every stat fails that rule and is a different stop. The international Crystal Odd Egg is 14 percent shiny, and only 2/10/10/10 is shiny. Japanese Crystal is not a supported build. Shiny-parent breeding is one in 64 and is not a wild hunt. The Shiny Charm does not exist in these games. Repel changes which grass encounters appear. Neither fishing nor the headbutt script checks Repel in the pinned build, which corrects an earlier line here. On a Crystal grass trial the log uses the step counter from the game. Zero is off, and a missing read is not recorded as off. A grass hunt stops before a button on a fish, headbutt, roaming, contest, or other named battle type, and when the contest timer still has time. A fishing or headbutt hunt stops the same way on a battle from any other table.

The product does not write stats, personality, or RNG, and it does not include a save editor, including one behind a toggle. Hunts are the player's own loop run faster: save before the deciding moment, play it, check what the game produced, and go back and repeat. Going back to a checkpoint and waiting a different number of frames before the deciding press is that loop, the same as soft-resetting and pressing a moment later; it is how every starter search works, in every game. It does not add retail seed calendars or seed tables. Emerald's boot seed is constant, so on Emerald, as on Crystal, the same delay is the same Pokemon, and the delay is what a hunt varies. Fan-game adapters waited on the played wild method in issue 82, which was sealed on 2026-12-18. None has been chosen. Polished Crystal does not use the retail DV shiny rule, so that test must not be reused on it. The application writes a cartridge only through the explicit `cart-write` command, with a backup, a confirm code, a progress guard, and a read-back, and it never autosaves onto one. Link-cable co-op and a shared story between two players are out of scope. The scripted policy remains the default co-player. A local model that watches the game and plays it through, gyms included, is a goal: it stays optional and local, runs through the same bounded decisions with the code's vetoes, and stays shadowed until it beats the scripted policy on paired replays.

## The goal: Let's Play

Set by the owner on 2026-12-24. The app's main screen becomes a show: choose a game, press one button, and watch it brute-force the best starter, play on, fan out into parallel games at the hard parts, keep the best few, and go on to the credits, with one replayable recording from power-on at the end. The single tools move into a menu. The show UI itself is not merged yet (PR #206 is in review).

Progress merged on `main` (`2e98124`) as of 2026-12-25 (details and exact caveats in [development](docs/development.md#wave-1-and-2-additions-2026-12-25)):
- **Public CI and repo hygiene (#198):** `pueo-labs/pokebrute` is public on GitHub-hosted runners only (`ubuntu-latest`, `windows-2025`, `macos-latest`), with Private Vulnerability Reporting enabled, CYA docs/templates, `PokéBrute` prose spelling, legacy Python/`WIP/` removed, and the macOS `client::tests` race fixed.
- **Session lock reliability (#201):** raised `LOCK_RETRY_BUDGET` to 250 ms and replaced the timed sleep in `lock_retries_brief_holder_and_refuses_active_owner` with channel synchronization.
- **Show building blocks (#196 / #153, #197 / #152):** `src/wall.rs` composes up to 64 screens (1080p p95 `1.55 ms`, 4K p95 `6.72 ms` on Linux) and `src/replay.rs` + `src/desktop/replay.rs` replay proofs in a window (Crystal 1.1 starter proof matched all 11 checks at 5,440 to 5,806 fps on Linux).
- **Episode 1 core (#199 / #140, #141; #202 / #149; #204 / #183):** typed skills, precondition-checked legal-option menu, and deterministic chooser (`poke_balls` and `old_rod_ready` smoke passed on real Crystal ROM; full road matrix and side-copy sweep open); Gen 1/2 split-stat/KO/PP/Smokescreen-2 battle policy (Azalea rival paired arena `0/36 -> 7/36 -> 18/36`; Bugsy arena open); Ilex Forest worn-lead east-gate fix (211-wait Chikorita reproducer passed on real ROM; 30-wait sweep open).
- **Crystal-to-credits foundations (#200 / #161; #203 / #160, #162; #205 / #164):** Crystal 1.1 ROM world graph (`388` maps, `1,312` warps, `142` connections; not yet wired into live roads); game-neutral story facts/four pockets and fail-closed prompt rules (20/20 live Pack readings with 0 disagreements; `progress.sav` is empty-bag and live prompt runs remain open); shopping/gym-readiness/team-care/fixed-encounter contracts (9 synthetic unit tests only; live mart/swap/TM-HM/Gyarados runs remain open).
- Earlier foundation (2026-12-24): Crystal's roads stop after each hop, count every loss, take their training level and healing limit as settings, go on from a checkpoint in another worker with what they remembered, and record from power-on ([issue 139](https://github.com/pueo-labs/pokebrute/issues/139), [development](docs/development.md#roads-in-pieces)).

The [Let's Play plan](docs/lets-play.md) holds the design, the tests that could prove it wrong, the order of work, and the questions the owner still has to answer. The [roads](docs/roads.md) list every milestone from the second badge to the end of Crystal, LeafGreen, and Emerald. The work is filed under five GitHub milestones:

| Milestone | Issues | Reached when |
| --- | --- | --- |
| Episode 1: Crystal to badge 2 | [138 to 150](https://github.com/pueo-labs/pokebrute/issues/138) | One run found by brute force replays from power-on and verifies |
| The Let's Play screen | [151 to 159](https://github.com/pueo-labs/pokebrute/issues/151) | The app opens on the show, and Episode 1 can be watched in it |
| Crystal to the credits | [160 to 167](https://github.com/pueo-labs/pokebrute/issues/160) | One verified recording to the Hall of Fame, then to Red |
| A local model that plans | [168 to 171](https://github.com/pueo-labs/pokebrute/issues/168) | A model's plans beat random ones in play, or the model is dropped |
| LeafGreen and Emerald | [172 to 174](https://github.com/pueo-labs/pokebrute/issues/172) | One verified recording to the credits in each |

It draws on milestones 3, 5, 7, and 8 below, whose rules and acceptance checks still hold. Where the order differs, the plan's order counts for this goal.

## Next steps

Ordered by value and dependency. Each item names why it comes now.

Completed on 2026-09-24: search workers run headless with mGBA's dummy renderer (about 25 to 50% faster raw emulation), and starter search runs in parallel across isolated branch sessions (3.9 attempts per second at 16 workers versus 1.0 in one worker). See [development](docs/development.md#parallel-starter-search).

1. **Desktop screens that answer the player's questions.** Progress 2026-09-25: the shell (header with owner badge and save status, game view, team card, companion panel, details card, help overlay), the Hand over task sheet, the co-play panel (live events, counts, and progress to the next level), and the starter search panel with its keep, extend, or set aside result card are implemented and checked with UI Automation and offscreen renders (see [development](docs/development.md#desktop-window-and-starter-search)). Next: Library and Saves as the read-only collection in [issue 85](https://github.com/pueo-labs/pokebrute/issues/85). The export receipt now names the game, the 32768-byte cartridge length, and clock handling. The living dex and the library screen are still open. Then screen-reader and 200% scale checks on an unlocked display. Why: the headless modes worked before the window could explain them. The shell, Hand over sheet, co-play panel, and starter search panel now do that. Library and Saves, screen-reader names, and a 200% check on an unlocked display are still open. The collection counts species only from published revisions and does not edit them. The [screen plan](DESIGN.md#what-is-on-screen) defines the target. Build it in stages, each verified by rendered screenshots at 100% and 200% scale, a keyboard-only walkthrough, screen-reader names, and responsiveness while background work runs:
   - Shell: a one-line header (game, player, location, owner badge, in-game save status, speed), the game view as the largest element, a companion panel with one primary action, a details drawer for diagnostics, and a first-run help overlay replacing permanent controls text.
   - Task sheet and co-play panel: Hand over lists tasks this game and moment support, with reasons for the rest; co-play shows its objective, progress bar, current sentence, counts, limits, and a recent timeline.
   - Starter search panel and result card: goal, budget, attempts, rate, admitted workers, best candidate with stat bars and rank, shiny odds; the player keeps, continues, or discards a result, and only keeping it replays and saves it in their game.
   - Library and saves: recent sessions and Add a game with identified capabilities; a read-only living dex and shiny dex; in-game save history, a labeled export, and recovery. See [issue 85](https://github.com/pueo-labs/pokebrute/issues/85). Progress 2026-12-18: the Library screen opens from More inside a session window and lists the folder's sessions, this game's counts with their revision, the build's capabilities, and the cartridge steps. Progress 2026-12-23: `pokebrute play` without a session opens a start screen with session cards, Add a game from files or a read-only cartridge dump, and accepting an interrupted save. Still to build: the full save history on screen.
   - Sessions grid and discovery flow with milestone 8.
2. **Worker admission and per-attempt overhead.** Progress 2026-09-24: attempts advance from an in-memory mark instead of restoring and idling from checkpoints, dialogue runs in bulk to a learned point, and workers take delays from a shared counter. Crystal throughput at 8 workers rose from 13.2 to 32.2 attempts per second with identical outcomes (see [attempt cost](docs/development.md#attempt-cost)). Parallel searches now admit workers one at a time while measured throughput keeps rising, keep a CPU for the foreground, and isolate failed workers (see [worker admission](docs/development.md#worker-admission)). Progress 2026-11-10: the command line and the desktop search share that admission, and a measured search also holds when available memory is below twice the newest worker's resident size, leaving one worker of that size for the foreground. `--admission fixed` does not apply the memory budget. An unreadable memory figure does not invent a byte limit. Progress 2026-12-23: searches start at the last press before the roll, found on the running game, and an attempt costs 5 to 21 frames instead of 400 to 1,840. Crystal at 12 workers went from 59 to 1,542 attempts per second on the Linux laptop. Progress 2026-12-24: `hunt --workers N` plays wild hunts in several workers from one save and keeps every find until the player decides (see [wild hunts with several workers](docs/development.md#wild-hunts-with-several-workers)). Next: stop each worker from waiting through the delays the others take, and record the admitted count per host. Why: parallel starter search now works, and on the development laptop (16 logical CPUs) it saturates near 8 workers. Measured admission is the default (`--admission measured|fixed`). The foreground session, the CPU budget, the measured memory reserve, and the user maximum are the limits [SCALE-01](docs/specification.md#scale-01-independent-sessions-and-honest-throughput) requires of one search. Record results per host configuration.
3. **Observation hardening.** Progress on 2026-09-24: observation schema 2 adds stored stats and menu cursors, party records must fit the Gen 1 stat formula, and a real rival-battle test checks both sides of the battle. Why: routines and future agent decisions are only as reliable as the scene and field readers. Build a labeled set of real screens (title, intro, naming, overworld, text, menus, battles, save summary, transitions) with expected observations. Add battle and menu fields (whose turn, the menu and cursor, move PP). Add a validator that recomputes stats from base stats, DVs, stat experience, and level. Keep unknown-over-guess behavior.
4. **Milestone 3 local co-play: scripted baseline first, then an optional local model.** Progress 2026-09-24: map-view navigation with local planning, a type-aware battle policy, and a scripted grinding task with healing and reports work end to end on Route 1 (see milestone 3 evidence). Progress 2026-12-18: the co-player walks from Route 1 into Viridian City, heals at the Pokemon Center, returns to Route 1 grass, states a wild policy (fight, flee, or catch), and hands the controller back on a faint, a move offer, or a catch it cannot make ([issue 84](https://github.com/pueo-labs/pokebrute/issues/84)). Progress 2026-12-25: `grind --save` saves nothing after a handback, and its report always prints. Next: Oak's Parcel, which is how Yellow starts selling Poke Balls. Why: it is the product's primary mode, the research shows what works, and it must run without paid services. The model stays behind the scripted policy.
   - State comes from RAM, with pathfinding done locally. Decisions are event-driven, typed choices over macro actions such as a battle move, healing, or continuing to grind. No decision provider chooses raw buttons.
   - First a scripted grinding policy built on the existing routines and battle routine, with local A* over a RAM-decoded collision map and safety rules in code (heal floor, no 0-PP battles, stop at target). The current naive battle routine loses the first rival battle, so move choice is the first gap to close.
   - Then an optional local model through a user-run Ollama, llama.cpp, or Laya endpoint, behind the same decision contract: code enumerates the legal options, the model returns probabilities over them (option scoring, not free text), and a per-type calibrated threshold, a margin over the scripted choice, and a code veto decide whether it is used. Finite deadlines, the scripted fallback, and no network beyond the local endpoint. It runs in shadow mode first and must beat the scripted policy in paired replays from recorded checkpoints before users see it; see [local fast decision models](docs/research.md#local-fast-decision-models-2026-09-25).
   - Autopilot is the goal of this milestone: hand over the controller like passing it to a friend and get strong play back, not a demo. The player configures the task and its limits (level the team to N, reach a place, earn the next badge, play on until a stop), what to do with wild Pokemon, and when to hand back. Quality is measured, not claimed: completion and time on recorded routes, and interventions per hour.
   - The same decision contract is offered to any agent: the local server gains a play loop (observe the game as structured state and optionally the screen, list the legal options the code enumerates, take one option, see the outcome), and the skill gains per-game play guidance, so the built-in autopilot, a local model, and an outside agent play through one interface with the same vetoes, handbacks, and takeover, and none of them can write a save or memory.
   - Metrics align with the PokeAgent benchmark (completion, time, actions), plus interventions, fallbacks, and local inference latency.
5. **Crystal beyond the starter.** Progress 2026-09-24: Crystal 1.1 is identified by hash, its saves validate, and the cartridge clock is pinned so checkpoints replay identically. Observation reads the pinned symbols, the map view decodes collision from the ROM, and the shared routines walk into Elm's lab. A parallel shiny starter hunt with delay-ladder checkpoints found a shiny Cyndaquil at attempt 16,090, and the saved result survives a fresh boot (see [development](docs/development.md#crystal-starter-search-and-shiny-hunt)). Progress 2026-12-16: `play` walks toward visible grass and chooses flee or hold from the observation. A scripted driver covers that path. Each counted trial names the map, the coordinates, and the time of day read from the game, and the odds line uses the Repel step counter. A species target stops when that time was not read. Progress 2026-12-17: a fish, headbutt, roaming, contest, or other named battle type stops that walk before a button when a battle or a script is up, and a contest timer that still has time stops before the next step. A leftover battle type on the overworld does not block the walk. Those stops are not grass trials. A species target also needs a normal battle type and the contest timer off. An unread battle type or contest timer does not flee: a DV match is handed back, and any other reading stops as unreadable. A match names flee-list species, and Raikou and Entei always flee. A surfing player stops the grass hunt, and each trial names a swarm, the radio's effect on the rate, and how it ended ([issue 90](https://github.com/pueo-labs/pokebrute/issues/90)); those three states have synthetic tests only. A commercial-ROM grass hunt on the saved Route 29 position counted 17 flees in 20000 frames, with no failed reads, and did not seal a keep. A release `hunt --target species:161` on that save stopped on the first wild battle, a morning Sentret at (53, 13) with Attack 15, Defense 7, Speed 10, and Special 7, named published revision 1, and handed the battle back. The two-revision seal remains open. A blank-SRAM new game now leaves the player's house and reaches Elm's starter prompt. One release attempt on 2026-12-17 recorded a level 5 Cyndaquil (Attack 9, Defense 3, Speed 4, Special 11) in the attempt's engine checkpoint and did not write an in-game save. `pokebrute reach` plays that new game on through Elm's lab and New Bark Town, stops on Route 29 where grass is visible, and saves in the game. The same day's release run saved at (57, 8); the published revision holds that level 5 Cyndaquil and is not a wild encounter. `pokebrute hunt` prints the trial log for one Crystal session already on the named map. Without `--catch` it does not save and does not seal. Progress 2026-12-18: `reach --until poke-balls` plays the Mystery Egg errand, which is how the game hands over its first five Poke Balls, with a whole-map planner. `hunt --catch` follows a match with balls from the bag, never FIGHT or RUN, saves in the game, and seals a keep record over the save before and the save after. A release run from blank SRAM caught a level 3 Pidgey (Attack 2, Defense 8, Speed 5, Special 4) with two balls, sealed revisions 1 and 2, and found it in the party after a fresh boot. It was a species match and not a shiny. Surfing, swarms, the radio, and trial outcomes are named on each trial ([issue 90](https://github.com/pueo-labs/pokebrute/issues/90)). Next: fishing, headbutt, gifts, and the Odd Egg in [issue 83](https://github.com/pueo-labs/pokebrute/issues/83). Crystal text boxes, menus, and scripted movement in observation remain open and block a Crystal co-player, not the hunt. Why: the starter is a gift with a checkpoint before generation; a played encounter adds detection before capture, protection, and failed-capture handling, which milestone 6 requires. Reloading a savestate to sample frames is not that hunt.
6. **Source distribution prerequisites.** Why: every milestone must stay buildable by anyone from source. The native backend is now found relative to the executable (`--backend` is optional). Still needed: tested source build instructions per platform, generated third-party notices (cargo-about) for any binary archive, and optionally unsigned release archives. No signing, notarization, or installer-store work is planned.
7. **Second backend candidate.** Why: continuity without depending on one upstream. Evaluate SameBoy (Expat license, library build, BESS state to buffers) behind the same worker ABI once the primary workflow is stable. gambatte-core and GSE serve only as external cross-checks of Pokemon RNG timing; they are GPL and are not bundled.

## Priority and dependencies

| Order | Milestone | Requires | Observable result |
| --- | --- | --- | --- |
| 0 | Game contract and portable integration | Identified Yellow ROM and baseline fixtures | A tested integration, native UI decision, dependency audit, and state contract (runtime decided: mGBA) |
| 1 | Playable session and save preservation | 0 | Play, pause, resume, and reopen an exported working save |
| 2 | Trustworthy local observation | 1 | Game state becomes validated JSON; uncertain fields remain unknown |
| 3 | Local co-player for a bounded task | 2 | Watch it grind, interrupt it, and hand the controller back |
| 4 | Starter search | 2 and save guarantees from 1 | Distinct attempts, preserved candidates, and a verified selected starter |
| 5 | Second game and first fan-game adapter | 2; reuse control/search contracts from 3 or 4 as available | Reuse the shared engine without inheriting incorrect rules |
| 6 | One complete shiny hunt | 4's search/preservation routines and a shiny-capable adapter from 5 | Verify detection, acquisition, and a saved result |
| 7 | Broader gameplay and watch experience | 3; adapters for each advertised game | Complete specific routes and story segments with persistent objectives |
| 8 | Multiple independent hunts | 6 and per-session isolation from 1 | Scale measured encounter throughput while keeping control responsive |
| 9 | Standalone fan games and expanded perception | 2, 3, and a supported game-state or visual reader | One selected PC fan game with clearly stated platform and mode coverage |

Milestones 3 and 4 can proceed independently after 2. Yellow starter search is useful before native shiny hunting exists; milestone 5 targets Crystal as the next official rules family for milestone 6. Emerald or LeafGreen are later Gen 3 candidates from the available library. Broader story coverage depends on bounded co-play, not hunting. Model training is conditional on measured perception failures. Packaging, dependency review, and platform checks accompany every milestone rather than being postponed until the end.

## 0. Establish the first game and integration contract

Requirements: [PLAT-01](docs/specification.md#plat-01-native-desktop-application), [DEP-01](docs/specification.md#dep-01-deliberate-dependencies), [GAME-01](docs/specification.md#game-01-exact-game-identity-and-capabilities), [REL-01](docs/specification.md#rel-01-reproducible-native-releases).

**Current evidence:**
- The Windows Rust build identifies the exact Yellow ROM, creates isolated sessions, and boots mGBA 0.10.5 in a child process.
- Native bridge ABI 6 provides input schedules, side-effect-free memory reads, raw state checkpoints, and audio capture. It maps only explicit mGBA defaults, so a user's installed mGBA configuration cannot change emulation. <!-- current:abi -->
- Worker protocol 7 carries schedules, checkpoints, and memory and audio payloads. <!-- current:protocol -->
- Real frames reach Slint, stale and paused actions are rejected, and exported SRAM passes checksum and party checks.
- The dependency graph is recorded, and CI enforces cargo-deny.
- The runtime is decided (see [runtime decision](#runtime-decision)).

Still open: the UI toolkit decision, keyboard/gamepad focus and accessibility checks, declared performance budgets, packaging, and macOS/Linux runtime evidence. See [development](docs/development.md).

- Use the identified Yellow ROM and isolated save fixtures described in the local input status below. Keep their original files unchanged.
- The production original-ROM runtime is the pinned native `libmgba` bridge in a Rust worker. Gen1Recomp is a planned optional picture and a game of its own, not a milestone 0 gate. PyBoy remains research material; the application must not require Python.
- Use the [Rust core and dependency policy](docs/stack-decision.md) for the implementation design.
- Evaluate Slint with Rust as the native UI candidate using an actual game-view and takeover test; Qt/CXX-Qt and Iced are alternatives if required capabilities fail. Check Windows, macOS, and Linux installation, frame/audio behavior, keyboard/gamepad focus, accessibility, save export, and cancellation before selecting the toolkit.
- Audit the actual per-target dependency/feature graph, native build/runtime requirements, licenses, package size, and startup behavior. Select one UI toolkit and justified renderer configuration. Start with standard threads/channels; add service or async infrastructure only for demonstrated requirements. Preserve accessibility and targeted Linux display support when trimming features.
- Define interfaces for the emulator, game adapter, observation provider, decision provider, and controller ownership.
- Keep the shared Rust library independent of the UI, with a small command-line integration runner. Separate native game workers from UI/model execution and define bounded, versioned worker messages.
- Define the adapter manifest: ROM hash, patch/build identity, rules revision, state layout, save format, and separately enabled capabilities.
- Establish repository structure, reproducible dependencies, private runtime-data locations, and the license obligations of anything actually reused.
- Keep backend continuity explicit: retain pinned sources, verify offline rebuilds before release, and evaluate an independent GB/GBC engine after the primary workflow works. See [backend continuity](docs/backend-continuity.md); no alternate engine is currently integrated.

**Done when:** the chosen integration can boot the selected game, send a bounded input, capture its frame in a native viewer, and read a known value (met on Windows). Record the UI choice, dependency audit, measurement budgets/results, and any fallback. Publish the tested platform matrix, including untested entries; release support requires the checks for that target. Use the existing prototype only as a reference until its behavior is reimplemented and verified.

## 1. Deliver a playable session with recoverable saves

Requirements: [VIEW-01](docs/specification.md#view-01-live-game-and-understandable-controls), [CTRL-01](docs/specification.md#ctrl-01-single-controller-owner), [SAVE-01](docs/specification.md#save-01-source-protection-and-recovery), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

**Current evidence:**
- Implemented: immutable SRAM revisions, checked directory publication, latest-valid reopen, explicit recovery acknowledgment in the window or with `pokebrute recover`, and graceful worker shutdown.
- A test replays every disk state POSIX allows after a power cut during the store's writes. It is a model; no real filesystem or drive has been cut off, and Windows is not covered (see [power loss](docs/save-safety.md#power-loss)).
- New-game sessions start from blank SRAM, which is never published.
- Runtime checkpoints pair the engine state with SRAM, are bound to the session, ROM, and engine build, and replay byte-identically after a restore in a new worker. A restore advances the control epoch.
- Rust tests exercise write failure, abrupt worker termination, and corrupt-latest recovery with private Yellow inputs on Windows. Native UI checks cover pause/resume, export, and graceful close.
- A starter search result survives an in-game save, export, and a fresh boot.

See [save preservation](docs/save-safety.md). The desktop plays game audio at the device rate, accepts gamepads, and offers 1x/2x/4x speed. UI automation measured the expected frame rates, and a native test confirmed audio sample timing. Still open: checkpoint lineage and UI, protected discoveries, full progress equivalence, a physical gamepad check, and a physical restore.

- Provide a live game window, audio, keyboard/controller input, pause, and speed control.
- Establish explicit manual, agent, paused, and stopped states; use a scripted controller to test ownership before any model-driven decisions. Manual control must work without any model service, API account, or network connection.
- Copy the imported save into a session workspace. Keep the original unchanged and prevent two processes from writing the same working save.
- Separate emulator checkpoints from cartridge-format saves. Record game/build identity and parent branch on both.
- Preserve append-only validated save revisions and explicit recovery evidence. Never automatically prune protected discoveries or their checkpoints; halt destructive hunt actions until preservation succeeds, including after worker restart.
- Save through supported game/emulator behavior, flush storage, and reopen the exported result to verify progress.
- Document the GB Operator import/export workflow and destination compatibility checks.
- Read a cartridge directly from a GB Operator (`cart-info`, `cart-dump`, read only). `cart-write` writes a Game Boy save back with a backup, a confirm code, a progress guard, and a read-back, and `cart-verify` compares a cartridge with a file.

**Done when:** gameplay survives stop/restart; a newly exported save reopens with the expected party and progress; an interrupted export preserves the last good copy; invalid save/game combinations are rejected. A real cartridge restore and boot is a separate gate before labeling that transfer combination verified. Emulator development can continue while hardware verification is pending.

## 2. Produce reliable local state

Requirements: [OBS-01](docs/specification.md#obs-01-trustworthy-local-state), [DEP-01](docs/specification.md#dep-01-deliberate-dependencies).

**Current evidence:**
- Observation schema 4 decodes Yellow location, player, party (including exact DVs), battle participants, scene, and screen text from two agreeing side-effect-free WRAM/HRAM samples. It reports disagreeing, malformed, and stale fields as unknown. <!-- current:observation_schema -->
- Title, intro, naming, and save-summary screens are classified as outside the map. A weaker heuristic had misreported the save summary as the overworld.
- The starter route exercises these readers on real screens.

Still open: a labeled evaluation set, battle and menu state fields, a stat recomputation validator, and the screen-only policy. The default policy is memory-assisted (see [observation policy](#observation-policy)).

- Read location, menu state, party, battle, and text using the selected game's decoder.
- Introduce the normalized observation schema, field evidence, unknown values, state revision, and observation policy.
- Implement a screen-reading baseline with font/tile decoding or templates for selected screens. Evaluate OCR or a small local vision model through Ollama when simpler extraction leaves a meaningful gap. These are optional readers, not base-install requirements.
- Build a labeled evaluation set containing normal play, text transitions, menus, battles, low health, and known positive/negative shiny cases. Use recorded fixtures for rare events.
- Compare correctness and latency on CPU first, then supported GPU backends if evaluating inference. Treat current AMD Windows hardware as the first measured environment; no inference GPU is required for the original-game decoder path.

**Done when:** release-critical fields pass the curated fixtures without silent misclassification, invalid observations cannot issue actions, and reported performance includes uncertainty and unsupported cases. Memory-assisted and screen-only results are evaluated separately. A visual model is optional if simpler extraction already meets the requirements.

## 3. Hand a bounded task to a local co-player

Requirements: [AI-01](docs/specification.md#ai-01-bounded-provider-decisions), [TASK-01](docs/specification.md#task-01-persistent-objectives-and-measured-coverage), [CTRL-01](docs/specification.md#ctrl-01-single-controller-owner), [VIEW-01](docs/specification.md#view-01-live-game-and-understandable-controls).

**Current evidence (Windows, no model, no network):** a local scripted co-player grinds the party lead to a target level on Route 1. It walks in visible grass using map-view navigation and fights each encounter with a type-aware move policy that keeps current moves on level-up. It heals below an HP threshold, with Mom or at the Viridian Pokemon Center once the save has been to the city, and stops at the target, a battle budget, a fainted lead, or a move offer (the last two count as needing the user). On 2026-12-18 it walked the commercial ROM from Route 1 into Viridian City, healed at the Center inside a grind task, ran from wild battles under the flee policy, and handed back a wild battle under the catch policy with no Poke Ball. A CLI run continued a starter-search save out of Oak's lab: it fought the rival, grinded from level 6 to 9 over 19 won battles with one heal trip, and saved in game. The exported save holds the same Pikachu at level 9. The desktop window runs the same task live, with audio. Keyboard takeover stops it within 39 to 210 ms (as measured, including test polling), and the worker rejects anything it planned. A generated-ROM evaluation now separates decision quality, deadline fallbacks, and handback: takeover does not wait on a delayed policy, shadow advice does not press buttons, and a higher score does not earn default control when handback is worse. That evaluation does not steer Route 1 and does not time a commercial-ROM search. Still open: a commercial-ROM catch, faint, and move offer, which have scripted tests only ([issue 84](https://github.com/pueo-labs/pokebrute/issues/84)); Oak's Parcel and buying Poke Balls; trainer battles, other items, and switching; a slow UI Automation Invoke path (about 2 s at times); and an optional local model behind the same decision interface. The model is not the next route.

- Start with one task such as training in a specified area to a target level, including healing and a clear stopping condition.
- Implement a scripted policy first. Plan movement with local A* over a RAM-decoded collision map and live warps. Choose battle moves from locally computed consequences (type effectiveness, PP, expected damage). Enforce safety rules in code regardless of the choice. Detect loops locally (no progress, repeated position, repeated failure) and pause.
- Define the decision contract so an optional local model can replace the scripted choice: one typed choice per decision point over currently legal macro actions (for example a battle move, going to heal, or continuing to grind), each described with locally computed consequences. Menu cursors and buttons stay in deterministic routines; do not offer raw buttons.
- Evaluate a local model only through a user-run Ollama or llama.cpp endpoint on the same machine or network. Apply finite deadlines, cancellation, and confidence routing to the scripted fallback. No paid provider, account, or credential is required.
- Supply only the current objective, relevant observations, recent outcomes, and allowed actions.
- Execute choices through local navigation and battle routines. Validate outcomes and never replay a completed action.
- Admit takeover without waiting for a decision, cancel queued actions, release held buttons, and reject delayed decisions from before the handoff. Measure takeover latency against a declared responsiveness budget.
- Show the live game, objective, control owner, progress, and observed events. Labels must distinguish actual actions from suggested actions.
- Report completion, wall-clock time, and actions (aligned with the PokeAgent benchmark), plus interventions, fallbacks, low-confidence and stale discards, and decision latency percentiles, against the scripted baseline.

**Done when:** the task finishes across multiple starting fixtures, a takeover works during movement and during a pending local-model decision, and handing back resumes from the new state. An unavailable local model and an uncertain observation lead to a recoverable pause or the scripted fallback. Measure task completion and interventions against the scripted baseline.

## 4. Search and preserve better starters

Requirements: [START-01](docs/specification.md#start-01-correct-starter-search), [SAVE-01](docs/specification.md#save-01-source-protection-and-recovery), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

**Current evidence (Windows, memory-assisted):** `starter-search` drives a new game to a pre-starter checkpoint in Oak's lab. Each attempt varies the frame delay and records exact Pikachu DVs, and each new best is preserved as a checkpoint. The chosen candidate is saved in the game and exported. A 200-attempt run produced 200 distinct DV outcomes with a best of 15/14/14/13. An automated test reproduces the best by replay and verifies that the exported save boots and continues with the same Pikachu. See [development](docs/development.md#yellow-starter-search). Search workers run headless. `--workers N` splits attempts across isolated sessions branched from the pre-starter checkpoint; each branch reproduces the serial outcome for the same delay. Crystal starters use the same search from a new game in the player's house, or from a save already in New Bark Town or Elm's lab, with delay-ladder checkpoints for long searches. Red and Blue use the same search from a new game (see [Red and Blue](docs/development.md#red-and-blue)). Still open: a screen-only range evaluator. A cartridge restore from a `cart-write` backup was done on 2026-12-23. Measured admission and the desktop search panel are implemented.

- Begin with Yellow's Pikachu acquisition path in a separate fresh-game branch or a verified checkpoint before generation. Preserve the imported progress fixtures. This deterministic mode does not require a decision model, a vision model, or native shinies.
- Define target constraints using the game's DVs/IVs, applicable natures/abilities, and a stat preference. Validate any requested shiny/stat combination against the game rules before search.
- Validate the four 0-15 Gen 1 DVs, derived HP DV, and stat experience. Screen-only evaluation must retain ambiguous DV ranges caused by level/stat rounding.
- Reject known impossible combinations. Label reachability that has not been established instead of promising a perfect result.
- Generate candidates through gameplay. Vary input timing or gameplay paths and track repeated outcomes/RNG states where supported.
- Preserve the best candidate and its compatible checkpoint before another attempt. Stop on a target match or the user's attempt limit.
- Complete the starter acquisition, preservation, and compatible save export. An all-max-DV Gen 1 target cannot also meet the Gen 2 shiny DV constraint.

**Done when:** positive/negative fixtures verify the selected game's stat rules, retries cannot overwrite a preserved candidate, and the selected starter survives a fresh game boot. Report exact DVs separately from inferred ranges. Record attempt count, observable repeated RNG sequences, and duplicate stat outcomes separately; matching stats alone do not prove a repeated attempt sequence.

## 5. Prove the adapter design on another game and a ROM hack

Requirements: [GAME-01](docs/specification.md#game-01-exact-game-identity-and-capabilities), [OBS-01](docs/specification.md#obs-01-trustworthy-local-state), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

**Current evidence:** sessions, save validation, checkpoints with a pinned clock, exports, memory-assisted observation, ROM-backed navigation, and starter search work for Crystal 1.1 on Windows with a private pre-starter save; see [supported game builds](docs/development.md#supported-game-builds). Yellow's checks still pass. No fan game has been selected. The played wild method in [issue 82](https://github.com/pueo-labs/pokebrute/issues/82) was sealed on 2026-12-18, so a fan adapter may now be chosen; none has been. Polished Crystal does not use the retail DV shiny rule, so a Crystal shiny test must not be reused on it.

- Target Crystal after Yellow as the second official rules family. Establish its stat and shiny rule fixtures for milestone 6. English LeafGreen 1.0 and Emerald followed on 2026-12-23 with sessions, save validation, checkpoints, and export; see [Game Boy Advance sessions](docs/development.md#game-boy-advance-sessions). LeafGreen's starter search also runs, from the command line; see [LeafGreen starter search](docs/development.md#leafgreen-starter-search). Observation of either game, wild hunts, Emerald's starter, and the search in the desktop window are not built.
- Crystal needs pinned pokecrystal symbols for the exact revision (1.0 and 1.1 differ), the shiny DV rule, and explicit MBC3 clock handling: pin the clock in workers and strip the 48-byte clock footer so the export is exactly 32,768 bytes.
- Polished Crystal publishes symbol files with releases. Crystal Legacy and Emerald Legacy publish patches only; rebuild from the tagged source and confirm the output matches the released patch before trusting symbols.
- Select one fan game with accessible source and a reproducible build, such as Crystal Legacy or Emerald Legacy.
- Pin the exact build, rules, symbols/addresses, patch inputs where applicable, and save schema.
- Reuse shared session and controller code while replacing game-specific maps, rules, text, and structures.
- Publish a capability matrix for playing manually, state reading, bounded tasks, starter search, shiny hunting, and save export.

**Done when:** the original game's checks still pass; the new adapters pass their advertised capabilities; unknown revisions do not silently use a nearby adapter; and fan-game saves cannot be exported as compatible with the retail base game without evidence. This milestone establishes the path to more fan builds without promising universal support.

## 6. Complete one shiny-hunting method

Requirements: [SHINY-01](docs/specification.md#shiny-01-detection-through-acquisition), [SAVE-02](docs/specification.md#save-02-verified-export-and-cartridge-route).

**Current evidence (Windows, memory-assisted):** the Crystal 1.1 starter method works end to end. `starter-search --target shiny` checks the Gen 2 DV rule (unit-tested on positive and negative cases), preserves each new best as a checkpoint before the next attempt, and stops every worker on a match. An 8-worker hunt found a shiny Cyndaquil after 16,023 attempts (14,115 distinct outcomes, no failures). The result was replayed exactly from its delay, saved in game, exported, and observed shiny with its default name after a fresh boot. Attempts without a stable reading are failures, never non-shinies. A scripted grass walker covers flee and hold, records the time of day, the Repel counter, and the battle type, and stops before a button when the battle is not a normal type or the contest timer is running. A 20000-frame commercial-ROM hunt on the saved Route 29 tile counted 17 wild flees and stopped on the frame budget. A species target on that save stopped on the first battle, named published revision 1, and handed the battle back. On 2026-12-18 the wild method was completed once ([issue 82](https://github.com/pueo-labs/pokebrute/issues/82)): a blank Crystal session was played to Route 29 with five Poke Balls, a matched level 3 Pidgey was caught with the second ball, the game was saved, and the keep was sealed against revisions 1 and 2 and observed after a fresh boot. The catch never chooses FIGHT or RUN, a break-out throws again, and a full party or an empty Balls pocket stops before a button. That keep is a species match, not a shiny. Still open: a commercial-ROM run with a swarm, the radio, or a surfing player, which need a save further into the game; fishing, headbutt, gifts, and the Odd Egg ([issue 83](https://github.com/pueo-labs/pokebrute/issues/83)); a catch into a box; the hunt panel; and a physical-cartridge restore. The odds and the proof a kept result must store are in [Played hunts and proof](#played-hunts-and-proof-recorded-2026-12-16). See [development](docs/development.md#crystal-starter-search-and-shiny-hunt).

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
- Consider a larger local planning model only if tests show that longer reasoning improves completion enough to justify its latency and hardware requirements.

**Done when:** each advertised story segment has repeatable success evidence and intervention statistics. A full-game claim requires a full-game run on the advertised build. The watch interface remains responsive while the agent works and while the user plays.

## 8. Scale verified hunts

**Foundation evidence:** a private Rust integration test starts sixteen native Yellow workers, advances them concurrently, terminates one, and verifies continued control/save isolation in the other fifteen. Parallel starter search runs isolated headless workers, each owning a session branched from one checkpoint with recorded lineage. With 96 attempts per run, measured throughput was 1.00, 1.48, 2.95, 3.61, and 3.92 attempts per second at 1, 2, 4, 8, and 16 workers on the development laptop, all outcomes distinct. Throughput saturated near 8 workers there. Since then, attempts advance from in-memory marks (Crystal: 5.55 to 46.2 attempts per second from 1 to 16 workers), workers are admitted by measured throughput with a CPU kept for the foreground, and an 8-worker Crystal hunt found and saved a shiny starter. A measured search holds one worker-sized memory reserve for the foreground. Since 2026-12-24 `hunt --workers N` plays Crystal grass, fishing, and headbutt hunts in parallel, counts each trial once, and keeps every find in the player's session before another worker stops; two finds at the same moment, killed hunts, and killed catches were tested on the commercial ROM. A hunt that was cut short or could not write an encounter stays named with the command that meets it again until that was played or the player lets it go (see [the development guide](docs/development.md#wild-hunts-with-several-workers)). Different hunts at once under one scheduler, and any of this in the desktop window, remain unimplemented.

Requirements: [SCALE-01](docs/specification.md#scale-01-independent-sessions-and-honest-throughput), [CTRL-01](docs/specification.md#ctrl-01-single-controller-owner), [SAVE-01](docs/specification.md#save-01-source-protection-and-recovery).

- Give each worker its own save, checkpoints, event stream, RNG history, and input ownership.
- Provide a configurable session count targeting 1-16 concurrent hunts. Allow counts above 16 when resource limits and measured responsiveness permit them; do not hard-code sixteen as the engine ceiling. Default to one until the user increases it.
- Add scheduling, memory limits, and local model concurrency limits.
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

Decided on 2026-09-24: mGBA is the runtime, and memory-assisted observation is the default policy.

Remaining choices for implementation:

1. The first bounded co-player task and its target (for example grinding in a named area to a target level). The Yellow progress fixture supports evaluating it.

Needed when the relevant milestone begins:

- A working local Ollama endpoint and a model to benchmark, if using visual inference. This does not block direct state-reader work.
- A working local Ollama or llama.cpp endpoint and a model, if evaluating model-driven co-play decisions. The scripted policy does not need one.
- A specific fan game and release for the first fan adapter, plus the physical destination if cartridge play is wanted.
- Access to macOS/Linux and additional GPU configurations before marking them verified. Core portability work does not wait for all test hardware.

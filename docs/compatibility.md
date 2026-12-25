# Compatibility and fan-game plan

Updated: 2026-12-23. Status: research candidates and admission rules. English Red, Blue, Yellow, and Crystal 1.1 run through mGBA; Yellow and Crystal were exercised on Windows x64 with the experimental Slint window, and all four passed the private headless fixture suite on Linux x64 on 2026-12-23. mGBA is the selected original-ROM runtime. No complete game/platform combination is certified for a release. See [development evidence](development.md).

The [design](../DESIGN.md) defines product scope, the [specification](specification.md) defines acceptance requirements, and the [roadmap](../ROADMAP.md) orders the checks below.

## Host operating systems and compute

The application requires a native desktop UI on each target, without a WebView or web frontend. Rust is the planned implementation language; Slint remains the first UI candidate. Packaging, rendering, accessibility, controller behavior, and dependency footprint remain release gates. See the [stack decision](stack-decision.md).

| Host target | Baseline | Optional local inference acceleration | Required evidence |
| --- | --- | --- | --- |
| Windows x64 | CPU execution for the core/original-game workflow; native display and portable controls | Supported NVIDIA CUDA, AMD ROCm/HIP or Vulkan configurations | Install, game boot, input, saves, takeover; backend checks if inference is enabled |
| Linux x64 | Same core interfaces and CPU baseline; targeted Wayland and X11 support | Supported NVIDIA CUDA, AMD ROCm or Vulkan configurations | Distribution/dependency record plus equivalent runtime checks |
| macOS Apple Silicon | Native compatible emulator integration and CPU execution | Metal through a compatible runtime | ARM64 package, controls, saves; model execution if enabled |
| macOS Intel | CPU baseline where dependencies remain available | Backend-dependent; no acceleration promise | Separate build and runtime verification before release support |

Ollama documents NVIDIA, AMD, Metal, and Vulkan paths. Hardware support is specific to the runtime, OS, driver, and device; an AMD label alone is insufficient. The Radeon 780M is not listed in its current Windows ROCm table, while Vulkan offers another path to evaluate. [Ollama hardware support](https://docs.ollama.com/gpu)

No local model service or inference GPU is required for manual play, game decoding, or deterministic search. Native games and 3D mods retain their own graphics requirements; the CPU baseline is not a promise that every renderer or mod works without a suitable graphics backend. When optional inference is enabled, query its runner and measure the actual backend. Record application, model, and game support separately.

Publish required native libraries and optional prerequisites per package and capability. A Gen1Recomp workflow needs its selected engine; an original-ROM workflow does not inherit that requirement. Slint is present in the experimental desktop feature; Qt/Iced, OCR packages, and model runners remain alternatives, not an installation list. Initial Windows dependency counts and artifact sizes are in the [development guide](development.md#dependency-baseline).

Parallel hunt support targets a configurable 1-16 sessions, with higher counts evaluated where resources permit. Record supported counts per machine/runtime/game, using 1, 2, 4, 8, and 16 as the initial measurement points. Neither sixteen isolated save directories nor a fast single game establishes sixteen simultaneous hunts.

### Current development observation

The [initial portable CI run](https://github.com/pueo-labs/pokebrute/actions/runs/35550168207) passed Rust tests, formatting, Clippy with warnings denied, native bridge compilation, and desktop compilation/tests on Windows 2022, Ubuntu 24.04, and macOS 15 runners. This is build and synthetic-contract evidence. Current Verify names windows-2025, ubuntu-26.04, and macos-26 and runs on the organization self-hosted runners; the Linux native leg also requires the `pokebrute-native` label. Interactive game, audio, accessibility, packaging, and private-fixture runs on macOS/Linux remain unverified; Windows fixture and native UI checks are recorded in [development](development.md).

Read-only system inspection on 2026-09-20 reported Windows, a Ryzen 7 7840U with 8 cores/16 logical processors, Radeon 780M graphics, and approximately 62 GiB usable system RAM. The Ollama CLI reported version 0.34.2; attempts to query it timed out waiting for the local server, and the default endpoint was unavailable. Installed models and local inference performance were not established. These are environment observations, not performance claims or minimum requirements.

## Official games

| Family | Initial scope | Runtime candidate | Cartridge route |
| --- | --- | --- | --- |
| Red / Blue / Yellow | English Yellow is identified and exercised on Windows: sessions, saves, checkpoints, observation, starter search, Route 1 co-play, and the desktop window. English Red and Blue (2026-12-23) are read through the Yellow reader, with starter searches for all three Kanto starters, Route 1 co-play, and export. Original games have no native shiny presentation; hunts target DVs that are shiny once traded to Gen 2 | mGBA through the Rust worker bridge (selected); Gen1Recomp deferred | Matching cartridge/save workflow; dumps of the owner's Red, Blue, and Yellow cartridges were read by `cart-dump`; a write to a Gen 1 cartridge is untested |
| Gold / Silver / Crystal | Crystal 1.1 is the second official rules family. On Windows, sessions, saves, checkpoints, observation, navigation, starter search, and a shiny starter hunt in Elm's lab are verified. Grass, fishing, headbutt, and Odd Egg hunts were each played and sealed on the commercial ROM. Gold and Silver have no adapter | mGBA through the Rust worker bridge, with the MBC3 clock pinned in workers | Matching GB/GBC cartridge and checked 32,768-byte save (clock footer stripped) |
| Ruby / Sapphire / Emerald | English Emerald (2026-12-23) has sessions, save validation, checkpoints, and export, checked headless on Linux. No observation, co-play, or hunt; Ruby and Sapphire have no adapter | mGBA-backed integration | Matching GBA cartridge and checked save |
| FireRed / LeafGreen | English LeafGreen 1.0 (2026-12-23) has sessions, save validation, checkpoints, export, and a command line starter search with a cold-booted save, checked headless on Linux. No observation, co-play, or wild hunt; FireRed and LeafGreen 1.1 have no adapter | mGBA-backed integration | Matching GBA cartridge and checked save |
| Later console families | Deferred to separate integrations | Emulator/runtime to be researched per family | Separate hardware/save tooling required |

mGBA supports GB, GBC, and GBA. Existing PokéBot Gen3 code covers the five official GBA titles, providing implementation evidence to study. It does not establish support in this project. [mGBA](https://github.com/mgba-emu/mgba), [PokéBot Gen3](https://github.com/40Cakes/pokebot-gen3)

Gen 1 starter DVs vary and can be optimized independently of shiny hunting. A Gen 2 DV-based indicator added by a native engine/mod is a separate capability from the original game's presentation. See [stat and shiny rules](research.md#shiny-and-starter-correctness).

## Fan games researched

These examples cover different engineering requirements. The priority is integration feasibility and useful coverage, not a ranking of game quality. Pin a release/commit and the user's resulting ROM hash before implementation; do not use an unqualified latest release as an adapter identity.

| Candidate and primary source | Kind | Implication for PokéBrute |
| --- | --- | --- |
| [Gen1Recomp](https://github.com/bryanthaboi/gen1recomp) | Native Lua/LÖVE recreation with its own mod system | Planned optional 3D picture and separate game, nothing built: non-cartridge Gen 1/2 RNG, control through a mod, GPLv3 plus additional terms. See the [assessment](gen1recomp.md). |
| [Crystal Legacy](https://github.com/cRz-Shadows/Pokemon_Crystal_Legacy) | Crystal ROM hack with public source | Candidate for the first GBC fan adapter. Build-specific symbols and rules can be investigated. |
| [Emerald Legacy](https://github.com/cRz-Shadows/Pokemon_Emerald_Legacy) | Emerald ROM hack with public source | Candidate for the first GBA fan adapter. Verify changed data, encounters, and save structures. |
| [Polished Crystal](https://github.com/rangi42/polishedcrystal) | Expanded Crystal ROM project | Test substantially changed mechanics and structures with a separate adapter. |
| [Emerald Seaglass](https://ko-fi.com/U6U1114YCJ/shop) | ROM hack distributed by its creator as patches | Candidate for altered visual presentation. Confirm the exact patch, documentation, and supported runtime before claiming automation. |
| [Radical Red](https://www.pokecommunity.com/threads/pok%C3%A9mon-radical-red-version-4-1-released-gen-9-dlc-pokemon-character-customization-now-available.437688/) | FireRed-based hack with expanded mechanics | Difficulty/settings may affect objectives and rules. Base FireRed automation must not be assumed compatible. |
| [Unbound](https://www.pokecommunity.com/threads/pok%C3%A9mon-unbound-completed.382178/) | FireRed-based game with a new campaign and expanded systems | Separate navigation, tasks, mechanics, and persistence validation. |
| [Infinite Fusion](https://github.com/infinitefusion/infinitefusion-hoenn-public/blob/main/README.md) | Standalone PC game | Needs a game-process or screen/input integration and its own save format. Its documented native target is Windows; other hosts require independent testing. |

[pokeemerald-expansion](https://github.com/rh-hideout/pokeemerald-expansion) is a useful source-backed engine family to investigate. Sharing that base does not mean two derived games share an identical memory layout, configuration, or shiny formula. An exported adapter manifest from an exact source build would be more reliable than guessing compatibility from its title.

Source availability helps implementation but does not prove runtime behavior. A patch-only release may need documented structures, observed fixtures, or a visual-only capability with reduced functionality.

## Capabilities, not a single support badge

Each game/build records independent status for:

1. Manual launch, controls, video, and audio.
2. State extraction under each observation policy.
3. Specific grinding and story tasks.
4. Starter evaluation and individual hunting methods.
5. Checkpoint persistence and in-game save export.
6. A particular physical destination and transfer route.

Use statuses such as planned, experimental, verified, unsupported, or unknown. Record the test date and evidence behind verified. A ROM that boots has passed only a launch check.

## Adapter identity and admission

Identify a supported build by a manifest containing:

- Game ID, console/engine family, region/language, and exact revision.
- ROM SHA-256 or standalone build fingerprint, including relevant modules/data.
- Base-ROM and patch hashes when applicable, plus a source commit if available.
- Emulator/core version and checkpoint format compatibility.
- For native recreations: engine release/commit, ruleset, mod versions/options, input ROM identity, and cartridge converter version.
- Memory decoder/symbol-map version, text encoding, and game rules version.
- Save type/size/schema, RTC policy, and migration compatibility.
- Enabled modes, known limits, task fixtures, and destination compatibility.

Do not select a stock-game adapter based solely on the ROM header or filename. Hacks can keep the base game's identifiers. Unknown builds can use manual play or explicitly experimental observation, but exact stat claims and automated exports stay disabled until validated.

New patches invalidate the prior compatibility claim until regression checks pass. Difficulty modes, randomizer configuration/seeds, and optional rule changes belong in the session identity when they change behavior. Read moves/types/items from the chosen build's rules rather than assuming current main-series mechanics.

## Cartridge destinations

| Destination | Expected workflow | Boundary |
| --- | --- | --- |
| Matching retail GB/GBC/GBA game | Export a validated `.sav`, then write it with `pokebrute cart-write` (Game Boy, Linux) or upload it through Playback | Preserve the destination backup and verify actual game progress after boot. |
| Compatible rewritable cartridge containing the same hack build | Separately validate game flashing, save type, hardware features, and save upload | A retail game cartridge's writable save does not make its game ROM rewritable. |
| SD-based game loader | Copy the matching ROM/save using that device's own supported storage workflow | GB Operator does not support playing or rewriting loaders such as Everdrive or EZ Flash Omega. |
| Gen1Recomp result intended for matching retail game | Convert native state to cartridge `.sav`, validate in the original-ROM emulator, then use Playback | Conversion exists upstream; mod content and the physical round trip require separate evidence. See [native save assessment](gen1recomp.md#cartridge-save-route). |
| Standalone PC fan game | Export/back up its native save | No direct GB/GBA cartridge destination. |

Epilogue documents both ordinary save transfer and rewriting compatible flashcarts, with explicit limitations for SD game loaders. A cartridge save and an emulator save state serve different purposes, and only the save goes to a cartridge. A fan game's save needs the matching game build, and a save from a ROM hack does not turn a retail cartridge into that hack. Separate hunts produce separate save branches: exporting one does not merge their collections.

Epilogue publishes no headless GB Operator control API. PokéBrute's `cart-info`, `cart-dump`, `cart-verify`, and `cart-write` speak the reader's serial protocol directly, read statically from Playback 1.10.0 for Linux; see the [cartridge reader guide](development.md#gb-operator-cartridge-reader). [Save transfers](https://www.epilogue.co/support/playing-games/transfer-saves), [flashcart support](https://www.epilogue.co/support/hardware/flashcart-support)

A hack save cannot be assumed compatible with its retail base or another hack. A concrete example is Emerald Legacy Enhanced: its project documents one-way compatibility for newer saves, with only an older release supporting reverse transfer. The export validator must allow directional compatibility rules. [Project release notes](https://github.com/Exclsior/Pokemon_Emerald_Legacy_Enhanced/releases)

RTC metadata, flash/save hardware, ROM capacity, and real-hardware behavior require checks for the selected destination. Do not infer physical compatibility from successful emulation. Physical write support is recorded only after the exact game/build and hardware combination is tested.

## Suggested expansion order

The product is one platform. Shiny hunting, starter and DV search, co-play, handback, and the read-only collection share a session. A game joins as an adapter: a `Game` identity, a save check, an observation reader, and at least one played method. Capabilities stay independent. Crystal's shiny starter does not mean a Crystal wild hunt, and Yellow's Route 1 grind does not mean a Yellow shiny hunt.

mGBA can run Game Boy, Game Boy Color, and Game Boy Advance. Those are the games this platform can host; the bridge is built with both the Game Boy and the Game Boy Advance core. English LeafGreen 1.0 and Emerald can be played by hand, and LeafGreen has a starter search that reads its memory. No observation is decoded for either yet, so no co-play or wild hunt runs on them. Nintendo DS and later are out of scope until a runtime for them is chosen. The admission queue is English Crystal 1.1, then English Yellow for what it already does, then English Gold and Silver, English Red and Blue (admitted 2026-12-23), then Ruby, Sapphire, Emerald, FireRed, and LeafGreen (LeafGreen 1.0 and Emerald admitted for manual play only on 2026-12-23). Emerald repeats one boot seed, so a repeated soft reset is not a new trial. Fan games stay off this queue until the retail game they are based on has one played hunt method, and they need their own rules. Gen1Recomp stays on its deferred track. The queue and the shared contract are [issue 87](https://github.com/pueo-labs/pokebrute/issues/87).

For each new target, confirm the desired capability first. A watchable bounded task can be useful before a full-story agent or exact starter optimizer is available.

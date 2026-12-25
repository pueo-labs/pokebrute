# Gen1Recomp integration assessment

Reviewed: 2026-09-24, and again on 2026-12-25. Status: planned as an optional picture for Let's Play and as a game of its own ([decision of 2026-12-25](#decision-2026-12-25)). Nothing is built or tested yet. Releases inspected: [v0.2.67](https://github.com/bryanthaboi/gen1recomp/releases/tag/v0.2.67) (commit `b9d2f97f4c9fc7e1ff059965f80b2282862bf93b`) and [v0.3.7](https://github.com/bryanthaboi/gen1recomp/releases/tag/v0.3.7) (commit `381f5bfa5d0c311446a500b5ddbbc32d271b5727`, 2026-09-24).

## Decision (2026-12-25)

The owner wants full support, above all because it looks better on a stream. Version [v0.4.20](https://github.com/bryanthaboi/gen1recomp/releases/tag/v0.4.20) was read, not run. What changed since September:

| Reason to wait in September | At v0.4.20 |
| --- | --- |
| No control from outside | A mod with the `network` permission may open a socket. `input.step` lets a mod press buttons once per game tick, battles can be read and answered, and a mod can take and restore save points. [Mod API](https://github.com/bryanthaboi/gen1recomp/blob/dev/docs/modding.md) |
| No stable mod API | API 3 is one interface for all three generations. Mods for API 1 and 2 keep working |
| Only Red, Blue, Yellow, and an early Gen 2 | Eleven games. Gen 2 is still called under construction, and FireRed, LeafGreen, Ruby, Sapphire, and Emerald are in beta |
| Dice that are not the cartridge's | Still so for Gen 1 and Gen 2 |
| GPLv3 with extra terms, and a proprietary launcher | Unchanged |
| No way to run without a window | None was found |
| Releases every few days | Unchanged: six between 2026-12-16 and 2026-12-21 |

So there are two uses, and they must not be confused:

1. **A better picture of the real game.** The original ROM goes on playing in mGBA, with its own dice, saves, and proof. A small mod draws the same walk in the 3D world. Nothing the app claims depends on it. This comes first. Battles are the hard part: no way was found to hand in the result of a hit, so at first they show the real game's own screen.
2. **A game of its own.** The co-player plays the recreation through the mod. Its results carry its own label, its odds are for even dice, and it has no replay proof. Hunting and the tree of runs stay on mGBA.

The 3D look comes from a mod by others, with its own licence, which has not been read. True recompilations, such as [GB Recompiled](https://github.com/arcanite24/gb-recompiled) (MIT), run the original code and should show the original picture, so they add nothing for a stream.

The app never bundles or downloads any of it. The player installs it, and without it the original screen is shown. The owner decides on the licence before a mod of ours ships. The work is [#187](https://github.com/pueo-labs/pokebrute/issues/187) to [#192](https://github.com/pueo-labs/pokebrute/issues/192), and the last of these compares it with a 3D view of our own.

## Decision (2026-09-24)

Replaced in part by the decision above.

Gen1Recomp is removed from the milestone 0 runtime gate. mGBA is the production original-ROM runtime (see the [roadmap decision](../ROADMAP.md#runtime-decision)). The reasons:

- **RNG.** Gen 1/2 DVs still default to `love.math.random` on the development branch ([Stats.lua](https://github.com/bryanthaboi/gen1recomp/blob/dev/src/pokemon/Stats.lua)). Only Gen 3 has a pret-faithful RNG. Starter and shiny results would not be cartridge results.
- **No external control.** The mod sandbox excludes `io`, `ffi`, threads, sockets, IPC, and process creation; network access is limited to declared fetches. There is no headless game mode. An external supervisor would need a patched sandbox or a GPL-covered in-engine bridge. [Mod API](https://github.com/bryanthaboi/gen1recomp/blob/dev/docs/modding.md), [architecture](https://github.com/bryanthaboi/gen1recomp/blob/v0.3.7/docs/architecture.md)
- **License.** GPLv3 with Section 7 additional terms (required attribution on forks), plus a proprietary launcher. This needs a separate distribution decision. [License](https://github.com/bryanthaboi/gen1recomp/blob/v0.3.7/LICENSE.MD)
- **Cadence.** Twenty tags and 152 commits between v0.2.67 (2026-09-20) and v0.3.7. v0.3.7 fixed a save-import regression (#2444).

Revisit when there is a stable mod-API version, an external control or headless interface, and cartridge-faithful Gen 1/2 RNG. The assessment below remains accurate for that later evaluation.

## Source and scope

Use [gen1re.com](https://gen1re.com/) and the [project repository](https://github.com/bryanthaboi/gen1recomp). The maintainers explicitly identify `gen1recomp.com` as unaffiliated and advise against downloading from it. This assessment follows the project sources.

Gen1Recomp recreates Pokémon in Lua/LÖVE using data imported from identified user-supplied ROMs. Its optional presentation mods are a promising fit for watching a co-player. Desktop packages cover Windows, macOS, and Linux, but PokéBrute still needs its own platform tests. [Project overview](https://gen1re.com/)

Yellow is the first PokéBrute evaluation target, using the identified ROM and isolated save fixtures. Red and Blue are expansion candidates. Upstream descriptions of Gen 2 maturity differ: the homepage says all six games are completable, while the repository README still labels Gen 2 as Phase 1. Neither statement establishes PokéBrute task coverage. Pin the release and prove the particular game workflow. [Repository scope](https://github.com/bryanthaboi/gen1recomp#readme)

## Why it matters for the co-player

The engine has a native mod platform. Its documented surfaces include map information, copied battle observations, validated battle menu choices, storage, and checkpoints at supported game states. These are useful integration points. Their existence does not establish complete access to hidden stats or a ready-made external bot service. [Mod API](https://github.com/bryanthaboi/gen1recomp/blob/v0.2.67/docs/modding.md)

Proposed integration:

1. A small local bridge reads supported native state and normalizes it into PokéBrute JSON.
2. A local deterministic policy or optional local model selects among permitted actions for the current objective.
3. Local routines apply ordinary game inputs or equivalent validated native actions.
4. Controller ownership, cancellation, and observation freshness stay in PokéBrute.
5. The game renders normally, including a separately tested visual mod if desired.

This is an engineering proposal. The external bridge, transport, hidden-stat reader, and manual takeover behavior still need implementation and evaluation. Where public hooks are insufficient, document the missing field or operation before relying on version-sensitive engine internals.

The planned application uses Rust with a small Lua bridge inside the existing engine. Slint is the first native UI candidate; no portable embedding or frame-sharing implementation has been established. Account for the engine's runtime and graphics requirements in this capability's dependency audit. Other game backends must not require Gen1Recomp merely to launch PokéBrute. See the [stack decision](stack-decision.md#dependency-policy).

Screen recognition remains useful for unsupported UI and screen-only play. It need not become the sole source of truth for a native engine that already exposes structured state. Do not require a vision model or a 3D mod to pass the first control-and-save milestone.

## Starter stats and shininess

The inspected stat code generates four DVs in the range 0-15 and derives HP. Its default random source is `love.math.random`, so a compatible stat representation does not establish the same generation sequence as the original cartridge. It also contains a Gen 2 DV-based shiny predicate intended for Gen 1 indicators. [Stat implementation](https://github.com/bryanthaboi/gen1recomp/blob/v0.2.67/src/pokemon/Stats.lua)

PokéBrute must label the active rules and provenance: original-ROM gameplay, native recreation, or a particular mod. A virtual shiny indicator in Red does not add shiny graphics to a Red cartridge. Native Gen 2 shininess and any eventual cross-generation trade require their own workflow checks. A maximum-stat target and a shiny-compatible DV target can be different objectives.

## Cartridge save route

The project implements cartridge `.sav` conversion. The Gen 1 path reads and writes 32,768-byte SRAM images, uses game-specific conversion tables, and can retain unmodeled data from an imported template. Its native save is a different representation. [Converter](https://github.com/bryanthaboi/gen1recomp/blob/v0.2.67/src/save_convert/SaveConvert.lua)

The Gen 1 codec packs Attack, Defense, Speed, and Special DVs and recalculates cartridge checksums. This is evidence of a plausible route for preserving a selected starter, not proof of an end-to-end hardware transfer. [Gen 1 codec](https://github.com/bryanthaboi/gen1recomp/blob/v0.2.67/src/save_convert/GenSave.lua)

Proposed verified route:

`GB Operator backup -> private working copy -> native import/play -> cartridge .sav export -> matching original-ROM emulator check -> Playback upload -> real cartridge boot`

Epilogue documents the backup/upload stages. The native conversion and original-ROM checks between them remain PokéBrute acceptance gates. Verify trainer identity, party/box contents, DVs, progress flags, location, and continued play. Test Yellow's additional state separately. [Playback save transfer](https://www.epilogue.co/support/playing-games/transfer-saves)

Original cartridges cannot represent arbitrary extra species, items, maps, or mod state. Conversion must reject unsupported content or keep the result native-only. Visual presentation is a better initial mod candidate, but even a visual-only mod needs regression checks. Never upload a native Lua save or an engine checkpoint as a cartridge save.

## Roadmap placement

Gen1Recomp is an optional part of [Let's Play](lets-play.md#a-better-looking-picture). As a picture it needs no save conversion, because the real game keeps the save. As a game of its own it first needs session ownership and validated save conversion (milestone 1 contracts). Original-ROM behavior, starter search, ROM hacks, and cartridge verification stay on the emulator-backed runtime. Measure local 3D rendering and inference together before combining them with workers.

No Pokémon game depends on its engine. Its implementation must satisfy the shared [design](../DESIGN.md) and [specification](specification.md), with progress recorded in the [roadmap](../ROADMAP.md) and [compatibility rules](compatibility.md).

# Backend continuity

Updated: 2026-12-23. The integrated and selected production engine is mGBA
0.11.0, the latest stable release, adopted the day it was published. Alternatives
below are research candidates, not interchangeable or tested backends.

The native worker boundary keeps engine-specific calls out of the controller,
save store, and UI. Installed game execution is local; it does not depend on
an upstream download site, model service, or account. Preserve an engine's exact
version and license before changing it. Do not silently switch engines in a
running session or load one engine's checkpoint into another.

| Option | Current evidence | Admission work |
| --- | --- | --- |
| [mGBA](https://github.com/mgba-emu/mgba/releases/tag/0.11.0) | Selected. Pinned bridge (ABI 7) <!-- current:abi --> runs Yellow with deterministic checkpoints, memory reads, and audio on Windows. It also runs the Game Boy Advance core for LeafGreen and Emerald sessions (including L and R buttons), checked on Linux only | Remaining platform/save gates. The upgrade from 0.10.5 passed the replay checks in [development](development.md#engine-upgrade-to-mgba-0110) |
| [SameBoy](https://github.com/LIJI32/SameBoy) v1.0.3 | First second-backend candidate: independent portable C GB/GBC core, `make lib`, `GB_run_frame`, battery saves and BESS states to buffers, selectable RTC mode; Expat license except iOS/HexFiend | Worker ABI implementation, check whether startup state is seeded (`Core/random.c`), deterministic replay, Yellow/Crystal round trips, notices, platform measurements |
| [gambatte-core](https://github.com/pokemon-speedrunning/gambatte-core) / [GSE](https://github.com/CasualPokePlayer/GSE) | Speedrun-community reference for Pokemon RNG and console-verified timing; GPL-2.0 | External cross-check of RNG/timing results only; not bundled or linked |
| [Gen1Recomp](gen1recomp.md) | Planned optional picture and separate game; not cartridge RNG | See its [decision](gen1recomp.md#decision-2026-12-25) |

Start with the tested backend and one independent GB/GBC fallback. Additional
GBA engines need their own research; mGBA is the only one tried here. More bundled
engines are not automatically more reliable or a smaller dependency footprint.

## Rebuild and outage policy

- Keep the pinned source checkout and legal notices available locally. CMake's
  `MGBA_SOURCE_DIR` accepts that checkout and verifies its commit identity.
- An engine source cache alone is not a fully offline build: Rust crates,
  toolchains, platform SDKs, and build tools must also be available. A future
  release needs a verified source/dependency archive and offline rebuild test.
- Record source hashes, provenance, patches, license texts, and build recipes
  with release artifacts. A mirror or redistributed archive must satisfy its
  license; a link to a disappearing website is not a preservation strategy.
- If an upstream disappears, keep an installed verified engine usable. Stop
  installation with a clear error if its trusted source is unavailable. Never
  download executable code from an arbitrary substitute or skip hash checks.
- Move cartridge saves between engines only after identity and round-trip
  checks. Preserve the old branch and engine checkpoints until verified.

This reduces reliance on a single upstream. It does not guarantee that any
project, distribution route, or legal status will remain available.

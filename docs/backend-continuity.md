# Backend continuity

Updated: 2026-09-20. The integrated engine is mGBA 0.10.5. Alternatives below
are research candidates, not interchangeable or tested backends.

The native worker boundary keeps engine-specific calls out of the controller,
save store, and UI. Installed game execution is local; it does not depend on
an upstream download site, model service, or account. Preserve an engine's exact
version and license before changing it. Do not silently switch engines in a
running session or load one engine's checkpoint into another.

| Option | Current evidence | Admission work |
| --- | --- | --- |
| [mGBA](https://github.com/mgba-emu/mgba/releases/tag/0.10.5) | Pinned Windows GB bridge runs Yellow; upstream also has GBA support | Remaining platform/save gates; current build disables GBA |
| [SameBoy](https://github.com/LIJI32/SameBoy) | Independent portable C GB/GBC core with library builds, battery saves, and checkpoints; Expat license with stated exceptions | Build/library integration, deterministic input and state readers, Yellow/Crystal round trips, notices, platform measurements |
| [Gen1Recomp](gen1recomp.md) | Separate native recreation candidate | Different rules/timing/state representation; validated cartridge conversion and mod identity |

Start with the tested backend and one independent GB/GBC fallback. Additional
GBA engines need their own research when that family begins. More bundled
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

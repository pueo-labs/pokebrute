# Contributing to PokéBrute

Thank you for contributing. Please follow these rules so the repository stays
safe to host publicly, honest about its evidence, and clean to maintain.

## License

Contributions to PokéBrute's original code and documentation are submitted
under the [Apache License 2.0](LICENSE). Third-party components retain their
own licenses as recorded in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
Do not copy GPL or unlicensed source code into the repository.

## No ROMs, saves, or copyrighted assets

PokéBrute is an unofficial, non-commercial hobby project with no monetization.
Never commit, attach, or paste any of the following in commits, issues, pull
requests, or comments (no ROM requests or links to ROM sites are tolerated, and
offending posts will be removed):

- ROMs, BIOSes, firmware, or decryption keys.
- Personal save files, cartridge dumps, or session directories.
- Copyrighted game assets, sprites, audio, game screenshots, or disassembly dumps.
- Links to ROM sites, pirated files, or DRM circumvention instructions.
- Credentials, tokens, or local evidence under `.local/`.

Tests that require real games must be marked `#[ignore]` and read from local
paths that are never committed. All public or committed screenshots must omit
copyrighted game frames and use synthetic or sample data only (such as
`render_panels_offscreen`).

## Clean-room factual references only

Game memory addresses, event flag numbers, ROM hashes, and gameplay tables
may be verified against public documentation such as the pret disassembly
repositories. Use factual values only. Do not copy upstream disassembly source
code, comments, macros, or prose text into this repository.

## Pull request and writing rules

- **No bot PRs or commits.** Do not use bots or automated services (such as
  Dependabot) to author commits or pull requests. Make dependency updates as
  ordinary commits under a normal git identity.
- **No AI or tool attribution.** Do not include `Co-authored-by` trailers
  naming tools, models, or bots, "Generated with" lines, or tool names as
  credit in commits, pull requests, issues, release notes, comments, or docs.
- **Plain punctuation and no emoji.** Do not use em dashes, en dashes, or
  emoji in anything written to the repository or forge.
- **Keep unsafe isolated.** Keep game rules and UI code in safe Rust. Isolate
  `unsafe` code to `src/runtime.rs` and `native/bridge.c` with documented
  safety contracts. Never hold a UI mutex during IPC, native execution,
  inference, or network waits.
- **Privacy and zero spend.** Do not add telemetry, analytics, phone-home
  code, or paid service calls. Add dependencies only with a stated need and
  check `cargo deny check`.
- **Honest status and tests.** Never weaken, skip, or delete a check, test, or
  lint rule to make CI pass. Never cancel CI runs. Distinguish planned,
  implemented, tested, and released behavior in docs.
- **Documentation markers.** Update `docs/development.md` and `ROADMAP.md`
  when behavior changes, and `DESIGN.md` and `docs/specification.md` when
  contracts change. Keep `<!-- current:... -->` markers matching the source
  constants.

## Local verification

Build the native bridge first (see [docs/development.md](docs/development.md)),
then run the checks that apply to your change:

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
cargo test --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --no-default-features -- -D warnings
bash scripts/check-versions.sh
```

Before updating dependencies, pins, or workflow actions, also run:

```sh
bash scripts/check-freshness.sh
```

Real-game verification tests are marked `#[ignore]` and run locally against
user-owned fixtures under `.local/fixtures/` as listed in
[docs/development.md](docs/development.md).

## Security

Do not open public issues for security vulnerabilities. Follow
[SECURITY.md](SECURITY.md) to report them privately.

## Summary

Describe what changed and why. Keep claims honest about what was implemented,
tested, and verified.

## Verification

List the exact commands run and what they showed.

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo test --locked --all-targets --features desktop`
- [ ] `cargo clippy --locked --all-targets --features desktop -- -D warnings`
- [ ] `cargo test --locked --all-targets --no-default-features` (if shared code changed)
- [ ] `cargo clippy --locked --all-targets --no-default-features -- -D warnings` (if shared code changed)
- [ ] `bash scripts/check-versions.sh`

## Public repository checklist

Submissions containing prohibited materials or links will be removed.

- [ ] This PR and its comments contain NO ROMs, BIOSes, firmware, keys, personal save files, cartridge dumps, game screenshots, sprites, audio, disassembly dumps, or links to pirated files or ROM sites.
- [ ] Any attached or committed screenshots omit copyrighted game frames and use synthetic or sample data only.
- [ ] Original contributions are submitted under Apache-2.0 with no copied GPL or unlicensed source code (game tables/addresses are factual references only).
- [ ] No bot-authored commits, no AI or tool attribution, and no em dashes, en dashes, or emoji.
- [ ] No checks, tests, or lint rules were weakened, skipped, or deleted.

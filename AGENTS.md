# Repository instructions

The only permitted author and public attribution identity is Nick Seal
<32712898+blisspixel@users.noreply.github.com>, GitHub username blisspixel.
Do not add assistant, model, vendor, tool, or coauthor credits to repository
content, commits, pull requests, releases, or UI. Do not add attribution
trailers or negative attribution disclaimers. Do not use bots or services that
author commits or pull requests (such as Dependabot); make updates as ordinary
commits under the identity above. Preserve third-party copyright,
license, NOTICE, and other required legal attribution.

Do not use emojis, em dashes, or en dashes. Keep writing concise and technical.
Future GitHub hosting must be private unless the user changes that instruction.
Keep ROMs, saves, credentials, private fixtures, and local evidence out of Git.
Original project code uses Apache-2.0; retain separate dependency terms and the
release obligations in THIRD_PARTY_NOTICES.md. Do not promise legal immunity.

The current working project is this checkout; the earlier OneDrive folder is
a retained backup. Do not modify the user's original game library.

## Orient before changing code

Read README.md and DESIGN.md for the native co-player vision, ROADMAP.md for
dependency order, docs/specification.md for acceptance requirements, and
docs/development.md for implemented behavior and evidence. Inspect relevant
source, tests, manifests, lockfile, and git diff/history before editing. Code
and reproducible evidence outrank stale prose. No supported release exists yet.
The Crystal Python scripts and WIP/ are historical references, not the app.

Keep the established Rust core, process-isolated game workers, and experimental
Slint/mGBA integration. Windows has the recorded gameplay runs. The Linux build
and synthetic suite, including doctor and the generated test ROM, passed on
Arch Linux in October 2026. Real gameplay on Linux is unverified. macOS remains a CI target without a local gameplay run. CPU/manual play must work without model services. Exact
Yellow identity and save checks do not establish compatibility with other builds.

### Start tidy, stop tidy

Work in this repository may come from several agent tools, and sessions can end partway through a task.

- **Check first.** Before starting new work, run `git fetch --prune` and check `git worktree list`, local and remote branches, and open PRs. Finish, merge, or park leftover work instead of starting a parallel attempt. Squash merges hide merged work from ancestry, so check PR state, not only `git branch --merged`.
- **Checkpoint and hand off.** Commit and push at meaningful checkpoints. Before stopping, leave a short handoff note (in the PR or commit message) saying what is done and what is next.
- **Keep the tree clean.** Test fixtures, scratch scripts, logs, and generated output go only in the designated test or temp locations or a gitignored scratch directory (for example `.agents/`, added to `.gitignore`). Never leave throwaway test files elsewhere in the tree, and remove scratch artifacts before finishing.
- **Keep branches short-lived.** Merge promptly and delete branches after merge. Keep GitHub current: push finished work, update or close PRs, and close finished issues.
- **Goal state.** One `main` with CI passing. Never leave `main` red or work stranded on side branches.
- **Remove only with evidence.** Remove a worktree or branch only once its work is merged, contained in `main`, or pushed to the remote. Never use `--force` to remove one; report anything uncertain instead of deleting it. Run `git worktree prune` for entries whose directories are gone.
- **Ask when unclear.** If it is unclear whether leftover work should be finished, kept, or removed, or what the intended state is, stop and ask instead of guessing.

## Canonical implementation boundaries

- src/game.rs owns build identification and game-specific save/stat validation.
- src/session.rs owns session files, writer locks, save publication, and recovery.
- src/control.rs owns controller authority and monotonic epochs.
- native/bridge.c and src/runtime.rs own the versioned native ABI and unsafe
  lifetime contracts. Keep game rules and UI code safe Rust.
- src/protocol.rs owns bounded, versioned IPC contracts; src/client.rs owns
  process supervision and watchdogs; src/worker.rs executes owned game sessions.
- src/desktop.rs owns native presentation and the background supervisor. Never
  hold a UI mutex during IPC, native execution, inference, or network waits.

Extend these seams before adding parallel persistence, serialization, transport,
or controller paths. Preserve source backups and prior valid results. Unknown or
stale state must not authorize actions. Saves and engine checkpoints are different
artifacts; separate sessions do not merge collections. Future 1-16+ hunting needs
dynamic isolated workers and measured admission limits, not a fixed slot array.
The project incurs no paid cloud spend: no paid APIs or model providers, code
signing services, or paid CI. Decision and inference providers run locally.
Cartridge writes require an identified destination and backup.

## Verification and current dependencies

Use the pinned toolchain and Cargo.lock, and keep them current: the Rust
toolchain, crates, lockfile, GitHub Actions, runner images, and pinned native
sources move to their latest stable releases once verified. Run
`scripts/check-freshness.sh` (also a weekly read-only workflow) to find updates.
Before changing a dependency, native ABI, or platform API, check current primary
documentation/release notes. Prefer stable versions, minimal features, and
standard-library support; record justified additions and per-target footprint
in docs/development.md. An upgrade that breaks verification is fixed at the
root cause, not skipped.

Run from the repository root for Rust changes:

```text
cargo fmt --all -- --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
```

Also verify the headless feature set when changing shared code. Use portable
Cargo/CMake commands from docs/development.md; PowerShell scripts are optional
Windows conveniences, never the shared implementation or verification path.
Native/save changes require the private fixture
tests and real smoke workflow in docs/development.md; GUI changes require rendered
inspection and relevant input/failure checks. Never describe synthetic tests or
sixteen storage locks as real gameplay or sixteen concurrent hunts.

Fix root causes instead of weakening checks, assertions, schemas, or lint rules.
Test meaningful invariants and failure paths, especially interrupted saves,
ownership changes, malformed files/messages, and recovery. Review the final diff
and report exact verification limits; passing compilation is not runtime evidence.

## Leave useful project state

Keep shared guidance here; avoid duplicate instruction files. Use the existing
gitignored .local/ for disposable plans, diagnostics, evidence, and caches, never
credentials. Promote durable conclusions into the canonical docs or tests.
Update development evidence and roadmap status when behavior changes; update
design/specification only when the contract changes. Distinguish planned,
implemented, tested, and released behavior. Preserve third-party legal notices.
Before an authorized commit/push, review staged files for private data and confirm
the author identity above and private remote. Instructions alone authorize no
publishing, spending, destructive data changes, or physical cartridge writes.

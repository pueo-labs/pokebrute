# Repository instructions

Pokebrute is a native Rust co-player and automated starter-hunting desktop app
with process-isolated game workers and experimental Slint/mGBA integration.
Start with `README.md` and `DESIGN.md` for the product vision, `ROADMAP.md` for
dependency order, `docs/specification.md` for acceptance requirements, and
`docs/development.md` for implemented behavior and evidence.

## Layout and seams

- `src/game.rs`: build identification and game-specific save/stat validation.
- `src/session.rs`: session files, writer locks, save publication, and recovery.
- `src/control.rs`: controller authority and monotonic epochs.
- `native/bridge.c` and `src/runtime.rs`: versioned native ABI and unsafe
  lifetime contracts. Keep game rules and UI code safe Rust.
- `src/protocol.rs`: bounded, versioned IPC contracts; `src/client.rs`: process
  supervision and watchdogs; `src/worker.rs`: owned game sessions.
- `src/mcp.rs` and `agent/`: the local agent server, skill file, and plugin.
  Tools are the bounded commands only: no save, memory, or button writes.
- `src/desktop.rs` and `src/desktop/tasks.rs`: native presentation and
  background supervisor. Never hold a UI mutex during IPC, native execution,
  inference, or network waits.
- Sources of truth: `src/`, tests, manifests, lockfiles, and git history outrank
  prose. `docs/legacy-review.md` is a historical reference, not the app (no
  legacy Python scripts remain in the tree).
- Agent scratch directory: `.local/` (gitignored; never store credentials).

<!-- agent-baseline v1. Shared across repositories. Edit the canonical copy, not this block. -->
## Working agreements

### Start tidy, stop tidy
Work here may come from several agent tools, and sessions can end partway through a task.
- **Check first.** Before new work, run `git fetch --prune`, then check `git worktree list`, local and remote branches, and open PRs. Finish, merge or park leftover work instead of starting a parallel attempt. Squash merges hide merged work from ancestry, so check PR state, not only `git branch --merged`.
- **Checkpoint and hand off.** Commit and push at meaningful checkpoints. Before stopping, leave a short handoff note in the PR or commit message saying what is done and what is next.
- **Keep the tree clean.** Fixtures, scratch scripts, logs and generated output go only in the designated test or temp locations or this repository's gitignored agent scratch directory. Remove scratch artifacts before finishing.
- **Leave no orphans.** Merge promptly, delete merged branches, and close finished PRs and issues. Remove a worktree or branch only once its work is merged or pushed, never with `--force`. Run `git worktree prune` for entries whose directories are gone.
- **Goal state.** One `main` with CI passing. Never leave `main` red or work stranded on a side branch.
- **Ask when unclear.** If it is unclear whether leftover work should be finished, kept or removed, stop and ask instead of guessing.

### Evidence over assertion
- Done means the repository's own checks pass on the exact revision and the evidence matches the claim: a test, a smoke run, a measurement. Say which commands ran and what they showed.
- The author of a change never certifies its own work. Tests you wrote or changed are judged by CI or an independent reviewer, not by your summary.
- Never weaken, skip or delete a check, test or lint rule to get green. Fix the root cause, or stop and report.

### Stay current
- Use the latest stable release of dependencies, toolchains, actions and base images. Pins and lockfiles exist for reproducibility and are bumped by automation; they are never a reason to stay on an old version.
- Never downgrade or pin back to make CI pass. A hold needs a reason, a linked upstream issue and an expiry date, and is tracked as debt.
- Fix security advisories by updating.

### Privacy, spend and CI
- Privacy first: no telemetry, analytics or phone-home code. Network calls only for the product's stated purpose.
- No paid service calls, cloud resources or new spend without the owner's explicit approval. Add a dependency only with a stated need.
- Private repositories run CI only on the self-hosted runners, with no hosted fallback. Public repositories never use self-hosted runners.
- Never cancel CI runs, and never set `cancel-in-progress: true`.

### Writing and attribution
- No AI or tool attribution anywhere: no `Co-authored-by` trailer naming a tool, model or bot, no "Generated with" lines, and no tool names as credit in commits, PRs, issues, release notes, comments or docs.
- No em dashes, en dashes or emoji in anything written to the repository or forge.
- Instruction files name no individuals. Say "the owner" or "the maintainer".
<!-- end agent-baseline v1 -->

## Verify

Toolchain: pinned in `rust-toolchain.toml` (do not restate the version here).
Run `scripts/check-freshness.sh` to check for newer releases. For Rust changes:

```text
cargo fmt --all -- --check
cargo test --locked --all-targets --features desktop
cargo clippy --locked --all-targets --features desktop -- -D warnings
```

Also verify the headless feature set (`cargo test --locked --all-targets`,
`cargo clippy --locked --all-targets -- -D warnings`) when changing shared code.
Use portable Cargo/CMake commands from `docs/development.md`; PowerShell scripts
are optional Windows conveniences. Native/save changes require the private
fixture tests and real smoke workflow in `docs/development.md`; GUI changes
require rendered inspection and input/failure checks. Never describe synthetic
tests or storage locks as real gameplay or concurrent hunts.

## Repository gates

- **Hosting and privacy:** GitHub hosting is public as of 2026-12-25. CI runs
  only on GitHub-hosted runners and never on self-hosted runners. Keep ROMs,
  saves, credentials, private fixtures, and local evidence out of Git, issues,
  and pull requests. Never modify the owner's original game library.
- **No bots authoring commits:** Do not use bots or services that author commits
  or pull requests (such as Dependabot); make dependency updates as ordinary
  commits under the repository's configured git identity.
- **Licensing:** Original code is Apache-2.0; retain separate dependency terms
  and release obligations in `THIRD_PARTY_NOTICES.md`. Do not promise legal
  immunity.
- **Platform honesty:** Windows has recorded gameplay runs; Linux build and
  synthetic tests are verified, headless gameplay on Linux passed the private
  fixture suite on 2026-12-23, the Linux desktop window rendered and took
  keyboard input in a headless compositor that day (pointer input and audio
  unchecked), and all real gameplay on macOS remains unverified. CPU/manual play must work without model services. Exact Yellow
  identity and save checks do not establish compatibility with other builds.
- **Safety and ownership:** Preserve source backups and prior valid results.
  Unknown or stale state must not authorize actions. Saves and engine
  checkpoints are distinct artifacts; separate sessions do not merge
  collections. Decision and inference providers run locally ($0 cloud spend).
  Cartridge writes require an identified destination and backup.
- **Documentation:** Update `docs/development.md` and `ROADMAP.md` when behavior
  changes; update `DESIGN.md` and `docs/specification.md` when contracts change.
  Distinguish planned, implemented, tested, and released behavior.

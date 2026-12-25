# Real-ROM measurements (#142, #143, #144)

Recorded on 2026-12-25 on Linux against a user-supplied English Crystal 1.1 ROM (SHA-256 verified) with the built native mGBA bridge (`--release`, `--no-default-features`). No ROMs, saves, or game frames are stored in this repository.

## 1. Branch checkpoint adoption (#142)

Implemented `Session::adopt_checkpoint(&self, branch, checkpoint_id, engine)` in `src/session.rs` so a parent run session adopts a verified checkpoint created in a direct child branch without changing the protocol version.

Checks enforced before writing the adopted checkpoint into the parent session:
- No pending recovery notice on the parent session.
- Branch directory and `game.gb` / `checkpoints/` contain no symlinks and are not the parent session itself.
- Branch manifest has a supported schema, matches the parent game and `rom_sha256`, and records `parent.session_id == self.manifest.session_id`.
- Branch `game.gb` bytes match the parent `game.gb` SHA-256.
- Parent checkpoint exists in the parent session for `engine` and its `save_sha256` matches the branch manifest. Revision-based branches are refused.
- Branch checkpoint passes `checkpoint::load` (id, session, ROM, engine build, file hashes, sizes, state header).
- Branch checkpoint has `save_revision == 0` (no in-game save occurred inside the branch).
- Parent session has not moved past `parent_checkpoint.receipt.save_revision` with a newer in-game save (`moved_past`).

The adopted copy records `save_revision: parent_checkpoint.receipt.save_revision` and `origin: Some(Origin { session_id: branch_session_id, checkpoint: branch_checkpoint_id })`.

Real-ROM evidence (`tests/native_adoption.rs::adopted_branch_checkpoints_replay_from_power_on_20_of_20`):
- Command: `cargo test --release --locked --no-default-features --test native_adoption -- --ignored --nocapture`
- Result: **20 of 20 runs passed, 60 of 60 joints matched byte for byte** (`state.bin` and `save.sav`) when replayed from power-on in fresh blank-cartridge workers.
- Frame range: `72,665` to `185,432` frames (all three starters: Cyndaquil, Totodile, Chikorita).
- Replay IPC chunk cap: `600` frames per request to stay below the 5-second worker watchdog under heavy shared CPU load.
- Wall time: `647.83 s` (3 concurrent run threads, 1 worker process per piece, 3 distinct worker PIDs per run).

Caveats: single Linux machine, single engine build, no in-game saves inside the pieces (by design for #142).

## 2. Bugsy 96-copy divergence (#143)

Measured 96 copies starting from one healed checkpoint inside `AZALEA_GYM` (before Bugsy, reached from a blank cartridge with default road settings), with fixed waits `0..96` frames written down before play.

Command: `cargo test --release --locked --no-default-features --test native_measurements bugsy_96_copies_divergence -- --ignored --nocapture`

Results (`Cyndaquil`, lead Lv 19, 55 HP at checkpoint frame `280,237`, `4` workers, `282.5 s` wall time):
- Copies played: `96`
- Distinct by `(HP story, frame length)`: **`96 / 96`**
- Distinct by HP story alone: **`96 / 96`**
- Distinct by frame length alone: `69 / 96`
- Outcome: `96` wins, `0` losses
- Winning HP left (min / median / max): `36 / 58 / 61`
- Game time in gym (min / median / max, at `59.7275` Hz): `256.3 s / 272.9 s / 375.4 s`

Note: Bugsy on a Lv 19 Quilava is longer than Falkner and produced `96 / 96` distinct battles even by HP story alone (whereas Falkner on a Lv 14 Quilava previously gave `92 / 96` by HP story and `96 / 96` by `(HP story, frame length)`). This run tested one starter and one checkpoint on one Linux machine. Chikorita/Totodile gym divergence and LeafGreen/Emerald RNG behavior remain separate measurements.

## 3. Crystal starter 256 x 256 arrival and wait split (#144)

Measured `256` bedroom arrivals (`0..256` idle frames in `PLAYERS_HOUSE_2F`) crossed with `256` pre-roll waits (`0..256` idle frames after `search::approach_roll`) for `65,536` total `Cyndaquil` starters from a blank cartridge.

Command: `cargo test --release --locked --no-default-features --test native_measurements crystal_starter_256x256_arrival_wait_split -- --ignored --nocapture`

Results (`6` workers, `553.5 s` wall time, `0` worker respawns):

| Split | Total tries | Distinct DVs | Fair-dice expected | Equal pairs | Expected pairs | Max total wait |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `64 x 64` subset | `4,096` | **`3,969`** | `3,970.7` | `127` | `128.0` | `126` frames (`2.11 s`) |
| `256 x 256` full | `65,536` | **`41,157`** | `41,426.8` | `33,414` | `32,767.5` | `510` frames (`8.54 s`) |

Additional `256 x 256` observations:
- Ratio of distinct spreads to fair-dice expectation: `41,157 / 41,426.8 = 99.35%`.
- Shinies observed: `9` (fair-dice expectation for `65,536` draws at `1/8,192` is `8.0`).
- Perfect shinies (`15/10/10/10`) observed: `2` (fair-dice expectation at `1/65,536` is `1.0`).
- The `64 x 64` subset reproduced `3,969` distinct spreads and `127` equal pairs (passing the `>= 3,770` bar in #144).

Caveats: one starter (`Cyndaquil`), one starting save (blank cartridge), one Linux machine. Wiring multi-arrival scheduling directly into `pokebrute search` remains separate work.

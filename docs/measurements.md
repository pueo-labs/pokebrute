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

## 4. Azalea Bugsy paired arenas (#149)

Added `azalea_bugsy_paired_arena` (`Cyndaquil`) and `azalea_bugsy_chikorita_paired_arena` (`Chikorita`) to `tests/native_arena.rs`, staging one full-HP checkpoint right beside Bugsy at `(5, 7)` inside `AZALEA_GYM` (past any intercepting gym trainers, healed if hurt) from a blank cartridge, then playing `36` fixed waits (stride `19`) per policy (`LEGACY` vs `DAMAGE_ONLY` vs `SMOKESCREEN`) with exact PP-drop move counting.

Commands (`--release`, `--no-default-features`, `4` workers):
- `cargo test --release --locked --no-default-features --test native_arena azalea_bugsy_paired_arena -- --ignored --nocapture`
- `cargo test --release --locked --no-default-features --test native_arena azalea_bugsy_chikorita_paired_arena -- --ignored --nocapture`

Results (`Cyndaquil`, checkpoint frame `291,795`, `99.87 s` wall time; lead Quilava Lv 19 HP `55/55` Atk `32` Def `33` Spd `40` SpA `37` SpD `31`, moves `[33, 43, 108, 52]`; foe Scyther Lv 16 HP `50/50` Atk `43` Def `33` Spd `41` SpA `25` SpD `33`):

| Policy | Wins | HP left (min / med / max) | Avg frames | Max Scyther Smokescreen | Moves (PP drops) |
| --- | ---: | --- | ---: | ---: | --- |
| `legacy_type_only` | `36/36 (100.0%)` | `41 / 51 / 58` | `5,674` | `0` | Ember (`52`): `142` |
| `expected_damage` | `36/36 (100.0%)` | `41 / 51 / 58` | `5,674` | `0` | Ember (`52`): `142` |
| `expected_damage_smokescreen_2` | `36/36 (100.0%)` | `41 / 51 / 58` | `5,674` | `0` | Ember (`52`): `142` |

Paired comparison: `both_win=36, other_only=0, base_only=0, both_lose=0` across all three pairs. Against Bugsy with Lv 19 Quilava, 2x-effective Ember already dominates under `legacy_type_only`, so all three policies play identically.

Results (`Chikorita`, checkpoint frame `452,319`, `139.51 s` wall time; lead Bayleef Lv 24 HP `71/71` Atk `42` Def `53` Spd `41` SpA `42` SpD `51`, moves `[33, 45, 75, 115]`; foe Scyther Lv 16 HP `50/50` Atk `43` Def `33` Spd `41` SpA `25` SpD `33`):

| Policy | Wins | HP left (min / med / max) | Avg frames | Max Scyther Smokescreen | Moves (PP drops) |
| --- | ---: | --- | ---: | ---: | --- |
| `legacy_type_only` | `7/36 (19.4%)` | `6 / 14 / 47` | `7,400` | `0` | Tackle (`33`): `231`, Razor Leaf (`75`): `65` |
| `expected_damage` | `4/36 (11.1%)` | `7 / 10 / 21` | `7,485` | `0` | Tackle (`33`): `204`, Razor Leaf (`75`): `85` |
| `expected_damage_smokescreen_2` | `4/36 (11.1%)` | `7 / 10 / 21` | `7,485` | `0` | Tackle (`33`): `204`, Razor Leaf (`75`): `85` |

Paired comparison (`expected_damage` and `expected_damage_smokescreen_2` vs `legacy_type_only`): `both_win=2, other_only=2, base_only=5, both_lose=27`. Bayleef has no Smokescreen, so `expected_damage` and `expected_damage_smokescreen_2` are identical (`both_win=4, both_lose=32`). `expected_damage` chose Razor Leaf more often (`85` vs `65`) against Bug/Poison Metapod and Kakuna where Special vs lower SpDef favors Razor Leaf over Tackle; at `n=36`, the `7/36` vs `4/36` gap is small and within sampling noise, and neither policy uses Reflect (`115`).

Caveats: one Linux machine, `n=36` fixed waits per policy.

Results (`Totodile`, checkpoint frame `365,001`, `145.43 s` wall time; lead Croconaw Lv 23 HP `70/70` Atk `49` Def `52` Spd `39` SpA `38` SpD `40`, moves `[10, 43, 99, 55]` with Scratch at `0` PP; foe Scyther Lv 16 HP `50/50` Atk `43` Def `33` Spd `41` SpA `25` SpD `33`):

| Policy | Wins | HP left (min / med / max) | Avg frames | Max Scyther Smokescreen | Moves (PP drops) |
| --- | ---: | --- | ---: | ---: | --- |
| `legacy_type_only` | `35/36 (97.2%)` | `5 / 40 / 59` | `7,727` | `0` | Water Gun (`55`): `268` |
| `expected_damage` | `35/36 (97.2%)` | `5 / 40 / 59` | `7,727` | `0` | Water Gun (`55`): `268` |
| `expected_damage_smokescreen_2` | `35/36 (97.2%)` | `5 / 40 / 59` | `7,727` | `0` | Water Gun (`55`): `268` |

Paired comparison: `both_win=35, other_only=0, base_only=0, both_lose=1` across all three pairs. With Scratch out of PP and STAB Water Gun available, all three policies play identically.

Results (`Chikorita` + Azalea Mart Potions, `azalea_bugsy_chikorita_potions_paired_arena`, checkpoint frame `378,425`, `182.84 s` wall time; `WorldGraph` routed `AZALEA_TOWN (21, 5) -> AZALEA_MART (3, 7)` and `care::shop_at_mart` bought `4` Potions for `1,200` yen, raising stock `1 -> 5` with `money_after=3,913` and zero shortfall; an intercepting gym trainer chipped Bayleef to Lv 22 HP `21/66` before Bugsy; foe Scyther Lv 16 HP `50/50`):

| Policy | Wins | HP left (min / med / max) | Avg frames | Potions used | Moves (PP drops) |
| --- | ---: | --- | ---: | ---: | --- |
| `legacy_type_only` | `0/36 (0.0%)` | `none` | `4,134` | `0` | Tackle (`33`): `63`, Razor Leaf (`75`): `70` |
| `expected_damage_smokescreen_2` | `0/36 (0.0%)` | `none` | `4,314` | `0` | Tackle (`33`): `37`, Razor Leaf (`75`): `96` |
| `with_heals` | `0/36 (0.0%)` | `none` | `6,971` | `56` | Tackle (`33`): `72`, Razor Leaf (`75`): `108` |

Paired comparison: `both_lose=36` across all three pairs. Live Potion shopping and in-battle Potion usage both worked (`56` Potions consumed across `36` fights, `+2,657` frames survival and `+47` attacks vs `expected_damage_smokescreen_2`), but starting at `21/66` HP meant `+20` HP Potions could not overcome Scyther's damage ramp.

## 5. Real Crystal 1.1 decision-table pilot (#168)

Ran `tests/native_decision_table.rs::pilot_decision_table_scores_deterministically` (`4` parallel workers) from blank cartridges across all three starters, capturing one Azalea Town decision after `cleared_slowpoke_well` (`3` decisions total: `1` Open [`chikorita`], `2` Sealed [`cyndaquil`, `totodile`]), playing all `7` legal offered `skill::Skill` options across `12` fixed waits (`0, 17, 34, ..., 187`, `252` total playouts, `120,000`-frame cap per playout, kept outside playable recordings).

Command: `cargo test --release --locked --no-default-features --test native_decision_table -- --ignored --nocapture`

Result (`811.08 s` wall time, deterministic repeated scoring verified, JSON round-trip verified):
- Summary: `decisions=3`, `sealed=2`, `script_regret=29.16`, `random_regret=50.00`, `inert=0`

| Starter (split) | `opt=0` `story_to` | `opt=1` `beat_gym` (script) | `opt=2` `travel` | `opt=3` `travel` | `opt=4` `travel` | `opt=5` `save` | `opt=6` `hand_back` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `chikorita` (Open) | `0/12`, `2` losses, `119,999f` | `0/12`, `1` loss, `22,438f` | `12/12`, `0` losses, `1,028f` | `12/12`, `0` losses, `354f` | `12/12`, `0` losses, `550f` | `0/12`, `0` losses, `698f` | `0/12`, `0` losses, `0f` |
| `cyndaquil` (Sealed) | `4/12`, `1` loss, `104,419f` | `12/12`, `0` losses, `20,562f` | `12/12`, `0` losses, `1,017f` | `12/12`, `0` losses, `354f` | `12/12`, `0` losses, `522f` | `0/12`, `0` losses, `698f` | `0/12`, `0` losses, `0f` |
| `totodile` (Sealed) | `0/12`, `1` loss, `119,999f` | `5/12`, `1` loss, `21,913f` | `12/12`, `0` losses, `1,029f` | `12/12`, `0` losses, `354f` | `12/12`, `0` losses, `530f` | `0/12`, `0` losses, `698f` | `0/12`, `0` losses, `0f` |

Honest scope and methodological note:
- Sample size is **`3` decisions x `12` waits (`252` playouts)**, far below #168's `300`-decision / `30`-run / `100`-playout target (`200` sealed).
- `script_regret = 29.16` vs `random_regret = 50.00` confirms deterministic scoring and strict separation from random on this pilot, **but** scoring heterogeneous options by raw `SkillOutcome::Done` rewards short `travel` options (`12/12` in `354..1,029` frames) over `beat_gym` (`0/12` Chikorita, `5/12` Totodile, `12/12` Cyndaquil in `20,562..22,438` frames) and penalizes `save`/`hand_back` (`0/12`). The full 300-decision table must score every option against a common downstream milestone/horizon (for example, reaching `TmHeadbutt` cleanly without a blackout) rather than per-skill completion.

## 6. Common-horizon Crystal 1.1 decision-table pilot (#168)

Upgraded `src/eval.rs` (`HorizonScore`, `HorizonTrial`, `OptionOutcome::from_horizon`, `DecisionTable::require_common_horizon`) and `tests/native_decision_table.rs` so every legal option continues via the scripted road toward one shared downstream milestone (`hive_badge`) within one shared frame budget (`HORIZON_FRAMES = 60,000`). Efficiency score in basis points awards `8,000 + 2,000 * remaining / horizon` for clean milestone wins and `0` for failures.

Command (`--release`, `--no-default-features`, `4` workers):
`cargo test --release --locked --no-default-features --test native_decision_table -- --ignored --nocapture`

Result (`1,385.30 s` wall time, `require_common_horizon` verified, JSON round-trip verified, repeated scoring deterministic):
- `open=1`: `open_script_regret=7.68`, `open_random_regret=0.00` (seed `1` happened to pick `travel opt=2`, the only Chikorita option with `1/12` clean)
- `sealed=2`: **`script_regret=0.19`**, **`random_regret=30.20`** (`30.01`-point separation), `inert=0`

| Starter (split) | `opt=0` `story_to` | `opt=1` `beat_gym` (script) | `opt=2` `travel` | `opt=3` `travel` | `opt=4` `travel` | `opt=5` `save` | `opt=6` `hand_back` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `chikorita` (Open) | `0/12`, `80,228f`, `0` | `0/12`, `81,172f`, `0` | `1/12`, `78,836f`, `768` | `0/12`, `81,189f`, `0` | `0/12`, `87,903f`, `0` | `0/12`, `80,946f`, `0` | `0/12`, `78,368f`, `0` |
| `cyndaquil` (Sealed) | `12/12`, `19,413f`, `9,352` | `12/12`, `20,563f`, `9,314` | `12/12`, `21,860f`, `9,271` | `12/12`, `20,107f`, `9,329` | `12/12`, `19,742f`, `9,342` | `12/12`, `20,438f`, `9,318` | `12/12`, `20,888f`, `9,303` |
| `totodile` (Sealed) | `3/12`, `67,893f`, `2,311` | `11/12`, `28,887f`, `8,270` | `2/12`, `74,242f`, `1,546` | `4/12`, `62,647f`, `3,065` | `5/12`, `49,939f`, `3,856` | `4/12`, `67,139f`, `3,079` | `3/12`, `63,671f`, `2,309` |

Notes:
- Common-horizon scoring eliminated section 5's `travel` distortion (`totodile beat_gym` `11/12`, `8,270 bps` vs `travel` `2/12..5/12`, `1,546..3,856 bps`; `sealed script_regret` dropped from `29.16` to `0.19` while `random_regret` stayed `30.20`).
- Failing `chikorita` / `totodile` continuations checked `elapsed >= 60,000` at hop boundaries, so mean frames on failing options reflect overshoot up to `87,903` frames; `reached_milestone_clean` strictly required `elapsed <= 60,000` and `0` blackouts.
- Sample size remains `3` decisions x `12` waits (`252` playouts), far below #168's `300`-decision / `30`-run / `100`-playout target (`200` sealed).

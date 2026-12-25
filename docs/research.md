# Research and decisions

Reviewed: 2026-09-24 (see [findings from 2026-09-24](#findings-from-2026-09-24)); earlier sections reviewed 2026-09-20. This records public documentation, source inspection, and local environment observations. Subsequent Windows implementation evidence is maintained in [development](development.md). Model-performance and cartridge-transfer benchmarks remain unperformed.

## Findings that shape the design

| Finding | Design consequence | Evidence |
| --- | --- | --- |
| Jev takes text/structured state and emits typed decisions; it does not see images or generate narration. | Build local observation first. Keep optional narration in a separate component. | [TypeSafe System One](https://docs.typesafe.ai/concepts/system-one) |
| Jev has documented weaknesses with numerical precision, indirect reasoning, and irrelevant context. | Calculate exact game mechanics locally and send concise choices tied to an objective. | [Jev 1.13 limitations](https://docs.typesafe.ai/model-jaggedness/jev-1.13) |
| The existing Jev Pokémon Red project builds text from RAM/tilemaps and uses local navigation. Its author reports opening-sequence success but unreliable battles and no save/reload support. | The architecture has a relevant example, but full-game autonomy still needs incremental evidence. | [Jev Pokémon project](https://github.com/milanboers/jev-plays-pokemon) |
| PokéBot Gen3 uses `libmgba` and Python bindings for the five official GBA titles. | Study working emulator/game interfaces before extending desktop automation. | [PokéBot Gen3](https://github.com/40Cakes/pokebot-gen3) |
| mGBA supports GB/GBC/GBA, Lua scripting, local linking, and configurable controls. | One emulator family can cover several initial games; validate each feature through the selected integration. | [mGBA project](https://github.com/mgba-emu/mgba) |
| Emulator APIs expose game data and frames. | Screen-to-JSON does not require a vision model for every field. | [mGBA API](https://mgba.io/docs/scripting.html), [PyBoy API](https://docs.pyboy.dk/) |
| Gen1Recomp provides a native recreation with mod APIs and cartridge-save conversion code, and since v0.4.20 a control path through mods, but not cartridge Gen 1/2 RNG. | Planned as an optional picture and a separate game (2026-12-25); mGBA is the runtime. | [Source assessment](gen1recomp.md) |

The recommendation to combine game decoders, OCR, optional local vision, and Jev is an engineering inference from these capabilities. No source establishes that this exact combined system already completes the intended PokéBrute tasks.

The [design](../DESIGN.md) and [specification](specification.md) adopt a Rust core, a native desktop interface across Windows/macOS/Linux, and a deliberate dependency set. The [stack decision](stack-decision.md) keeps Slint as the first UI candidate, subject to measured display, input, accessibility, packaging, and dependency checks. Referenced Python projects demonstrate techniques without becoming required application runtimes.

Minimal dependencies does not mean that a Rust GUI has a small resolved graph automatically. Slint exposes optional backend/rendering features; the actual feature graph and package footprint must be audited before adoption. Models, OCR frameworks, and alternative UI libraries in this research are candidates rather than a combined dependency list. Manual play and deterministic workflows must run without Jev or Ollama. [Dependency policy and source evidence](stack-decision.md#dependency-policy)

## Local fast decision models (2026-09-25)

"System one" models return a typed choice with a probability per option instead of generated text. The hosted original, Jev by TypeSafe, is paid (early access from 2026-09-15, $0.042 per million input tokens, no weights) and stays excluded. Video summaries describe an open "Leia" built on Qwen3.5; checked against primary sources, that conflates two free projects:

| Project | What it is | Runs where | Notes |
| --- | --- | --- | --- |
| [Laya](https://huggingface.co/convaiinnovations/laya) ([code](https://github.com/NandhaKishorM/laya)) | Apache-2.0 encoders: 421M on ModernBERT-large (512 tokens), 322M multilingual on mmBERT-base | `pip install laya`, `laya-serve` HTTP at `POST /v1/systemone` with Jev's request shape; optional ONNX | Publisher reports 33 to 40 ms per question on a T4 GPU and 193 to 464 ms on an unstated CPU; 0.766 on its own benchmark after tuning |
| [Kev](https://github.com/jaredpalmer/kev) | Apache-2.0 LoRA plus a scoring head on frozen Qwen3.5 0.8B, 4B, and 9B | transformers with CUDA or Apple MLX; its card calls the 9B impractical on CPU | Out-of-domain accuracy 0.697 (0.8B) to 0.852 (9B); the 0.8B card warns against tool routing |

The widely shared Snake demo ([laya-mlx](https://github.com/mizorewww/laya-mlx/blob/main/docs/SNAKE_DEMO.md)) ran the 322M Laya on an M3 Max at 7.4 ms median and under 1 GB. Its input was text written by a deterministic planner (legal moves, safe-cycle progress, reachability), and a code-level shield executed only the most likely allowed move. That is the pattern that transfers: code perceives, enumerates legal options, and enforces safety; the model only ranks options.

Any small local model can rank options the same way. The llama.cpp server returns token log-probabilities from `POST /completion` (`n_predict: 1`, `n_probs`, and a `grammar` or `json_schema` that restricts output to option labels). Ollama 0.12.11 and later returns `logprobs` and up to 20 `top_logprobs`. Qwen3.5 0.8B to 9B (Apache-2.0) have GGUF builds. Known pitfalls: position and label bias, overconfident raw probabilities, and multi-token labels. Use single-token labels, average over shuffled option orders, calibrate per decision type, and include a defer option. On a laptop CPU a 0.8B model is estimated at 0.3 to 1 s per 300 to 500 token decision (not measured here). For later Rust-native use, llama-cpp-2 bindings fit the existing CMake build; candle does not yet support Qwen3.5.

What this means for PokéBrute:

- Exact rules stay in code: damage and type math, turn order, PP and HP thresholds, catch math, pathfinding, menus, and shiny, stat, and save checks. Trying each legal battle option from an engine checkpoint in an isolated worker gives an exact, free baseline that any model must beat.
- A local model may help with close calls the scripted policy rates as near ties (switch or stay, heal now or continue, which unexplored exit), sorting unrecognized dialog or menus into typed intents, and flagging an unusual state for a pause.
- Contract: the background supervisor sends a localhost server the user runs a decision type, build id, state digest, a 200 to 400 token summary of relevant RAM facts, the legal options with stable ids (made only by code), the scripted choice and score, and a deadline of 1 to 2 s. It accepts probabilities over those ids, a model and weights hash, and latency. Stale digests, unknown ids, non-finite or unnormalized probabilities, and late replies are rejected. The model's choice is used only above a per-type calibrated threshold (initially about 0.8), with a margin over the scripted choice and the scripted veto passing; otherwise the scripted choice runs. Repeated failures turn the provider off.
- Evaluation before any user-facing use: log every decision to `.local/`, run in shadow mode, and replay each disagreement from its checkpoint across several frame offsets. Compare faints, whiteouts, turns, and HP/PP spent with confidence intervals, plus calibration (Brier, ECE), order-shuffle stability, and median and 95th percentile latency on the Windows laptop. None of these models has been tested on Pokemon; real gains likely need a local fine-tune on these labels.

Claims in the summaries that primary sources did not support: the name "Leia", a Qwen-based Laya, 39 ms on Apple Silicon, and Jev's simulator and drawing demos. The quoted link-building cost ($21 for 586 pages) is inconsistent with the list price.

## Jev through OpenRouter

> Decision 2026-09-24: PokéBrute uses no paid services, so Jev through OpenRouter is not planned. These findings are kept as history.

OpenRouter lists `typesafe/jev-1.13` with a 32K context window and a price of $0.042 per million input tokens, with no output-token charge. On 2026-09-24 its public API listing showed endpoint `typesafe/jev-1.13-20260917`, while the model web page returned 404; recheck before relying on either. [Model listing](https://openrouter.ai/typesafe/jev-1.13)

The official SDK implementation confirms a separate `POST https://openrouter.ai/api/alpha/decisions` route. Its request contains `model`, `state`, and a map of typed questions; a Choice supplies named criteria and instructions. Use that schema rather than assuming a chat-completions client accepts the same payload. [Transport](https://github.com/OpenRouterTeam/typescript-sdk/blob/main/src/funcs/alphaDecisionsCreate.ts), [request](https://github.com/OpenRouterTeam/typescript-sdk/blob/main/src/models/decisionsrequest.ts), [Choice](https://github.com/OpenRouterTeam/typescript-sdk/blob/main/src/models/decisionschoicequestion.ts)

TypeSafe's direct service documents a different total request budget from OpenRouter's displayed context limit. Do not copy direct-service quotas, model aliases, or context accounting into an OpenRouter adapter without checking the gateway contract. Pin the supported version and record actual usage. [Direct-service model documentation](https://docs.typesafe.ai/models)

Illustrative cost calculation at the listed input price, assuming 2,000 billable input tokens per call:

| Workload | Input tokens | Jev inference cost |
| --- | --- | --- |
| 10,000 calls | 20 million | $0.84 |
| One call/second for one hour | 7.2 million | $0.3024 |
| 32 sessions each making one call/second for one hour | 230.4 million | $9.6768 |

These are arithmetic examples, not measured usage or achievable request rates. They exclude additional attempts/retries, other models, local compute, and account charges outside the listed inference price. Larger contexts increase cost. Constant per-frame requests would also add unnecessary network work; ask for decisions when a routine finishes or relevant state changes.

The Alpha endpoint and young model require contract checks, explicit request deadlines, finite retry limits, and cancellation. The official SDK has broad default retry behavior; the game integration must impose its own task-appropriate limits. An available key does not establish balance, account limits, or live endpoint success. No paid inference was performed during this research.

## Findings from 2026-09-24

Primary-source research for the next milestones. Local results are marked as observed; everything else is source inspection.

### mGBA embedding

- On 2026-09-24, 0.10.5 (2025-03-09) was the latest stable release. 0.11.0 followed on 2026-12-23 and is what the application now uses; the notes in this section were made on 0.10.5 and remain true unless they say otherwise. 0.11 replaces the audio API and no longer uses blip_buf: the core hands out samples at its own rate and the bridge resamples them. [Releases](https://github.com/mgba-emu/mgba/releases)
- Raw GB state (`stateSize`/`saveState`/`loadState`) is fixed at 0x11800 bytes with a version 3 header and excludes SRAM. `mCoreLoadStateNamed` always applies embedded SRAM, masking live save data without writing it back. PokéBrute therefore stores raw state and SRAM as a pair and restores SRAM with write-back. [serialize.c](https://github.com/mgba-emu/mgba/blob/0.10.5/src/core/serialize.c), [gb/core.c](https://github.com/mgba-emu/mgba/blob/0.10.5/src/gb/core.c)
- `busRead8` runs IO read handlers and returns 0xFF during OAM DMA. `rawRead8` reads backing arrays without side effects and is used for observation.
- blip_buf accepts samples only while fewer than the configured buffer are pending, so audio must be drained every frame. Observed: an undrained version lost over 80% of samples.
- `mCoreLoadConfig` reads a user's installed mGBA configuration (BIOS, model, buffers). Observed: after mapping only explicit defaults, the master volume was 0 until set explicitly.
- Without `setSync`, `runFrame` runs unthrottled. Creating a core without a video buffer before reset selects the dummy renderer; this is untested for search workers.

### Yellow rules and memory

- pret/pokeyellow targets SHA-1 `cc7d03262ebfaf2f06772c1a480c7d9d5f4a38e1`, the identified ROM. Addresses are pinned to the symbols branch at `573535d742a347c6b20ab74f962df4c9820a0bbb`, generated from master `e89ead154b9968aa50eed9328ff2b38b6c194382`. [Symbols](https://github.com/pret/pokeyellow/tree/symbols)
- VBlank calls `Random` every frame. `Random` adds and subtracts the DIV register into `hRandomAdd`/`hRandomSub`, so frame timing and sub-frame DIV phase both matter. [random.asm](https://github.com/pret/pokeyellow/blob/e89ead154b9968aa50eed9328ff2b38b6c194382/engine/math/random.asm), [vblank.asm](https://github.com/pret/pokeyellow/blob/e89ead154b9968aa50eed9328ff2b38b6c194382/home/vblank.asm)
- AddPartyMon takes two consecutive `Random` results for the starter's DV bytes, after the final prompt in Oak's lab. The two bytes are not independent: they differ by the clock reading and a carry ([the mathematics](mathematics.md)). [add_mon.asm](https://github.com/pret/pokeyellow/blob/e89ead154b9968aa50eed9328ff2b38b6c194382/engine/pokemon/add_mon.asm), [OaksLab.asm](https://github.com/pret/pokeyellow/blob/e89ead154b9968aa50eed9328ff2b38b6c194382/scripts/OaksLab.asm)
- Observed: varying the delay before the dialogue by one frame per attempt produced 200 distinct DV outcomes in 200 attempts. The reachable outcome count is unmeasured.
- Crystal's shiny rule is Defense, Speed, and Special DV 10 with Attack bit 1 set. Crystal 1.0 and 1.1 are different builds with separate symbol pins. [color.asm](https://github.com/pret/pokecrystal/blob/master/engine/gfx/color.asm)

### Jev, OpenRouter, and public Pokemon agents

> Decision 2026-09-24: PokéBrute uses no paid services, so Jev through OpenRouter is not planned. These findings are kept as history.

- Jev answers typed Choice, Score, and yes/no questions over supplied state; it produces no free text. Questions in one request are answered in parallel. [API](https://docs.typesafe.ai/api), [limitations](https://docs.typesafe.ai/model-jaggedness/jev-1.13)
- OpenRouter routes: `/api/alpha/decisions` (SDKs) and `/api/v1/systemone` (TypeSafe SDK). The Decisions request has no timeout field and there is no idempotency key. Cancelling a non-streaming request still bills it. Per-key credit limits and `GET /api/v1/key` report remaining budget; 402 and 429 responses need distinct handling. [Jev guide](https://openrouter.ai/docs/guides/community/jev), [limits](https://openrouter.ai/docs/api_reference/limits), [streaming](https://openrouter.ai/docs/api_reference/streaming)
- Public harnesses (Gemini, Claude, and GPT Plays Pokemon; jev-plays-pokemon) converge on a few lessons:
  - RAM-derived state plus local pathfinding outperforms raw vision.
  - Long runs loop without harness-level loop breaking.
  - Model-written notes propagate errors.
  - Live HP and PP must be restated each turn.
  - Raw-button battle choices were unreliable.

  [jev-plays-pokemon](https://github.com/milanboers/jev-plays-pokemon), [Gemini harness](https://blog.jcz.dev/the-making-of-gemini-plays-pokemon), [Claude observations](https://www.lesswrong.com/posts/u6Lacc7wx4yYkBQ3r/insights-into-claude-opus-4-5-from-pokemon)
- The PokeAgent benchmark reports milestone completion, wall-clock time, actions, tokens, and cost. It has no intervention metric, which PokéBrute adds. [PokeAgent](https://arxiv.org/abs/2603.15563)

### Delivery, CI, and supply chain

- `windows-2022` remains supported (the latest Windows images moved to VS 2026). `macos-26` and `ubuntu-26.04` are generally available. CI moved to windows-2025, ubuntu-26.04, and macos-26 on 2026-09-24 to stay current.
- cargo-deny now gates advisories, licenses, bans, and sources. Slint crates declare `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0`; the distribution route is chosen before release.
- Artifact attestations on private repositories require GitHub Enterprise Cloud. [Docs](https://docs.github.com/en/actions/concepts/security/artifact-attestations)
- cargo-packager could build Windows installers, macOS app bundles, and Linux AppImage and deb packages. Decision 2026-09-24: PokéBrute is open source and distributed as source builds with optional unsigned archives, so installers, code signing (Azure Artifact Signing is paid), and notarization are not planned.
- Dependency updates are found by the read-only Freshness workflow and made as ordinary commits; bot-authored update tools are not used.
- Slint 1.18.1 fixes a blank window at startup with winit and software rendering. [Changelog](https://github.com/slint-ui/slint/blob/v1.18.1/CHANGELOG.md)

### Runtimes, clocks, and cartridges

- Gen1Recomp v0.3.7 (2026-09-24): GPLv3 with Section 7 terms plus a proprietary launcher, non-cartridge Gen 1/2 RNG, and a sandboxed mod API without external IPC. See the [assessment](gen1recomp.md).
- SameBoy v1.0.3 (Expat) is the second-backend candidate. gambatte-core and GSE (GPL-2.0) are the speedrun community's RNG reference and are suitable only as external cross-checks. See [backend continuity](backend-continuity.md).
- mGBA stores the MBC3 clock as a 48-byte footer after 32 KiB of SRAM and supports fixed clock overrides. Crystal's `Random` uses DIV, not the clock; the clock affects time-of-day content. Export must strip the footer and avoid leaving clock-reset flags set. [rtc.asm](https://github.com/pret/pokecrystal/blob/master/engine/rtc/rtc.asm)
- Epilogue Playback v1.10.0 (2026-05-25) still uses a manual backup/upload workflow with no documented CLI or API. The cartridge gate remains export, backup, hash, upload, and read-back comparison. On 2026-12-23 `pokebrute cart-write` began doing the backup, the write, and the read-back itself over the reader's serial protocol. [Changelog](https://www.epilogue.co/changelog/playback), [transfers](https://www.epilogue.co/support/playing-games/transfer-saves)
- Polished Crystal v3.2.3 publishes symbol files. Crystal Legacy V1.3.1 and Emerald Legacy V1.1.4 publish patches only.

## Free local screen interpretation

There are three distinct problems: extracting visible text, recognizing scene/layout, and recovering exact game state. A visual model can help the first two. Pixels cannot reveal information the game has not displayed; a starter's low-level summary values may correspond to several hidden stat combinations. Emerald's stat calculation combines base stats, IVs, EVs, level, and nature with integer rounding. [Emerald stat implementation](https://github.com/pret/pokeemerald/blob/master/src/pokemon.c)

For recognized builds, tested game readers provide a useful reference. For screen-only play, unknown values must remain unknown. Do not infer perfect IVs from a model confidently naming a species or reading a summary screen.

| Option | Documented capability | Proposed role |
| --- | --- | --- |
| Game font/tile decoder | Existing Pokémon agent decodes tilemap text and memory | Baseline for supported game text/state |
| [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) | Local OCR with CPU/GPU deployment options | Cropped text extraction benchmark |
| [SmolVLM2-500M-Video-Instruct](https://huggingface.co/HuggingFaceTB/SmolVLM2-500M-Video-Instruct) | Small public multimodal model with Apache 2.0 weights | Low-resource visual baseline; benchmark pixel-art accuracy |
| [Qwen3-VL-4B-Instruct](https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct) | Public vision/language model with OCR and spatial capabilities, Apache 2.0 | Candidate for more complex visual observations |
| [Ollama structured outputs](https://docs.ollama.com/capabilities/structured-outputs) | JSON-schema output for vision requests | Constrain response shape and validate it locally |

Qwen3-VL 4B is also listed in [Ollama's model library](https://ollama.com/library/qwen3-vl:4b). That makes it a convenient experiment, but runtime/model compatibility still needs checking on the installed version. SmolVLM2 need not share the same serving route; confirm a supported backend before downloading it.

Local inference avoids a metered remote inference call after the required software and model are installed. It still uses RAM, processor time, energy, and potentially GPU memory shared with emulation. Compare these costs against a decoder/OCR baseline. No training job is justified until a measured error set shows what a trained model would improve.

## Hardware and portability

Ollama documents CPU-capable local operation alongside NVIDIA, AMD, Metal, and Vulkan backend support. The project's portable core should depend on the runner's interface and report the backend actually used. OS support and GPU support are separate. [Windows runtime](https://docs.ollama.com/windows), [hardware support](https://docs.ollama.com/gpu)

The inspected laptop has substantial system RAM but an integrated AMD GPU. Usable system RAM is not an equivalent amount of dedicated GPU memory. No inference throughput or reliable parallel worker count follows from the specification alone. The current inspection and platform targets are recorded in [compatibility](compatibility.md).

Validate CPU first, then available acceleration. A different GPU should change capability selection and resource budgets, not the game logic. Linux and macOS must receive real runtime evidence before being advertised as verified, even if shared code passes static checks.

## Shiny and starter correctness

Red, Blue, and Yellow do have hidden starter stat differences. Gen 1 stores Attack, Defense, Speed, and Special DVs as four 4-bit values, each 0-15; the HP DV is derived from their least-significant bits. The game computes displayed stats from base stats, DVs, level, and stat experience with integer rounding. Consequently, equal level-5 summary values do not prove equal DVs. [Original stat calculation](https://github.com/pret/pokered/blob/master/home/move_mon.asm)

The player-party creation path generates random DV bytes for a newly received Pokémon. Starter optimization can therefore evaluate naturally generated candidates, including Yellow's starter, rather than editing values. The point at which the starter is generated and the repeated-attempt method must be verified separately for each game. [Red/Blue creation](https://github.com/pret/pokered/blob/master/engine/pokemon/add_mon.asm), [Yellow creation](https://github.com/pret/pokeyellow/blob/master/engine/pokemon/add_mon.asm)

For a maximum-DV target, the four stored DVs are 15 and derived HP is also 15. That is a stat ceiling, not proof that a particular reset method samples every combination uniformly. Keep best-observed results when a target is not reached. Do not apply Gen 3's 0-31 IVs, natures, or abilities to original Gen 1 games.

Crystal's shiny routine requires Defense, Speed, and Special DVs of 10 plus a particular Attack bit. This invalidates the prototype's universal `10/15/15/15` perfect-shiny target. [Crystal implementation](https://github.com/pret/pokecrystal/blob/master/engine/gfx/color.asm)

Original Red/Blue/Yellow have no native shiny presentation. Gen1Recomp includes a helper applying Gen 2 shiny DV rules to Gen 1 records; any such indicator or mod must be identified separately. All-max DVs and Gen 2 shiny DVs are incompatible targets. The native engine also uses its own random source, so cartridge RNG methods and probabilities cannot be assumed to transfer. [Native stat and indicator code](https://github.com/bryanthaboi/gen1recomp/blob/v0.2.67/src/pokemon/Stats.lua)

An automated search needs both a correct target and new attempts. PokéBot Gen3 explicitly tracks RNG history and has a path that waits for a new RNG value through normal emulation. Its optional RNG-writing path is a separate behavior and is not part of the proposed initial policy. [Reset source](https://github.com/40Cakes/pokebot-gen3/blob/main/modules/modes/util/soft_reset.py)

For a known per-attempt probability `p` and truly independent attempts, the probability of at least one success after `n` attempts is `1 - (1 - p)^n`; expected attempts are `1 / p`. These formulas do not establish independence or the correct `p` for a particular method. A hack may change generation, encounter tables, or shiny rules. Report measured throughput and supported assumptions; remove fixed time-to-shiny promises.

## Cartridge and fan-game findings

The GB Operator's documented Playback workflow backs up a `.sav` and uploads a selected save, replacing the destination's prior save. Playback also documents RTC metadata that can change file size and emulator compatibility. Keep original backups and separate checkpoint handling. [Transfers](https://www.epilogue.co/support/playing-games/transfer-saves), [RTC](https://www.epilogue.co/support/playing-games/real-time-clock)

ROM hacks, native recreations, and standalone fan games need different integrations. Gen1Recomp is now an early evaluation candidate because it directly matches the intended co-player experience. Its [dedicated assessment](gen1recomp.md) covers authoritative sources, native state access, optional visual mods, and save conversion. Source-available Legacy projects remain practical early ROM-hack adapter candidates; larger FireRed hacks add more mechanics; Infinite Fusion has a standalone runtime. Their primary project sources and capability requirements are in the [fan-game matrix](compatibility.md).

A hacked game and its save must match the destination runtime. Epilogue separately supports certain rewritable cartridges and explicitly excludes SD game loaders from its playing/rewriting workflow. No generic automatic hardware transfer API was established in this research. [Flashcart support](https://www.epilogue.co/support/hardware/flashcart-support)

## Experiments still required

1. Complete UI measurements (focus, accessibility, performance budgets) and runtime evidence on macOS and Linux. The runtime itself is selected.
2. Measured worker admission for parallel search (the dummy renderer and parallel starter search are done).
3. Compare game decoding, OCR, and local vision on the same labeled frames.
4. Build a scripted grinding baseline, then compare an optional local model (Ollama or llama.cpp) against it on a bounded game task.
5. Measure controller takeover while local inference is in flight.
6. Target Crystal as the second official rules family, then test one exact fan build for adapter isolation.
7. Measure duplicate attempts, CPU/memory saturation, and encounter throughput at 1, 2, 4, 8, and 16 sessions, then higher counts where resources allow.
8. Verify a physical cartridge round trip using the exact intended destination.

The original research copied no upstream implementation code or model weights. The subsequent native build fetches a pinned mGBA source tree into an ignored build/source cache and Cargo downloads its resolved dependencies. Preserve their notices and complete the distribution audit; see [third-party notices](../THIRD_PARTY_NOTICES.md). Model weights have not been downloaded for this application.

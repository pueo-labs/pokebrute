# Research and decisions

Reviewed: 2026-09-20. This records public documentation, source inspection, and local environment observations. Subsequent Windows implementation evidence is maintained in [development](development.md). Model-performance and cartridge-transfer benchmarks remain unperformed.

## Findings that shape the design

| Finding | Design consequence | Evidence |
| --- | --- | --- |
| Jev takes text/structured state and emits typed decisions; it does not see images or generate narration. | Build local observation first. Keep optional narration in a separate component. | [TypeSafe System One](https://docs.typesafe.ai/concepts/system-one) |
| Jev has documented weaknesses with numerical precision, indirect reasoning, and irrelevant context. | Calculate exact game mechanics locally and send concise choices tied to an objective. | [Jev 1.13 limitations](https://docs.typesafe.ai/model-jaggedness/jev-1.13) |
| The existing Jev Pokémon Red project builds text from RAM/tilemaps and uses local navigation. Its author reports opening-sequence success but unreliable battles and no save/reload support. | The architecture has a relevant example, but full-game autonomy still needs incremental evidence. | [Jev Pokémon project](https://github.com/milanboers/jev-plays-pokemon) |
| PokéBot Gen3 uses `libmgba` and Python bindings for the five official GBA titles. | Study working emulator/game interfaces before extending desktop automation. | [PokéBot Gen3](https://github.com/40Cakes/pokebot-gen3) |
| mGBA supports GB/GBC/GBA, Lua scripting, local linking, and configurable controls. | One emulator family can cover several initial games; validate each feature through the selected integration. | [mGBA project](https://github.com/mgba-emu/mgba) |
| Emulator APIs expose game data and frames. | Screen-to-JSON does not require a vision model for every field. | [mGBA API](https://mgba.io/docs/scripting.html), [PyBoy API](https://docs.pyboy.dk/) |
| Gen1Recomp provides a native recreation with mod APIs and cartridge-save conversion code. | Evaluate it early for the co-player experience while retaining an original-ROM emulator baseline. | [Source assessment](gen1recomp.md) |

The recommendation to combine game decoders, OCR, optional local vision, and Jev is an engineering inference from these capabilities. No source establishes that this exact combined system already completes the intended PokéBrute tasks.

The [design](../DESIGN.md) and [specification](specification.md) adopt a Rust core, a native desktop interface across Windows/macOS/Linux, and a deliberate dependency set. The [stack decision](stack-decision.md) keeps Slint as the first UI candidate, subject to measured display, input, accessibility, packaging, and dependency checks. Referenced Python projects demonstrate techniques without becoming required application runtimes.

Minimal dependencies does not mean that a Rust GUI has a small resolved graph automatically. Slint exposes optional backend/rendering features; the actual feature graph and package footprint must be audited before adoption. Models, OCR frameworks, and alternative UI libraries in this research are candidates rather than a combined dependency list. Manual play and deterministic workflows must run without Jev or Ollama. [Dependency policy and source evidence](stack-decision.md#dependency-policy)

## Jev through OpenRouter

OpenRouter currently lists `typesafe/jev-1.13` with a 32K context window and a price of $0.042 per million input tokens, with no output-token charge. Its listing dates that model to September 18, 2026. [Model listing](https://openrouter.ai/typesafe/jev-1.13)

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

1. Extend the initial Yellow/mGBA/Slint Windows boot/control/frame evidence; compare Gen1Recomp and complete UI/runtime measurements on the remaining platforms. The working integration does not complete the full runtime-selection gate.
2. Prove working-save export and reload before any autonomous search.
3. Compare game decoding, OCR, and local vision on the same labeled frames.
4. Run a capped Jev evaluation against a scripted baseline, then a bounded game task.
5. Measure controller takeover while a request or local inference is in flight.
6. Target Crystal as the second official rules family, then test one exact fan build for adapter isolation.
7. Measure duplicate attempts, CPU/memory saturation, and encounter throughput at 1, 2, 4, 8, and 16 sessions, then higher counts where resources allow.
8. Verify a physical cartridge round trip using the exact intended destination.

The original research copied no upstream implementation code or model weights. The subsequent native build fetches a pinned mGBA source tree into an ignored build/source cache and Cargo downloads its resolved dependencies. Preserve their notices and complete the distribution audit; see [third-party notices](../THIRD_PARTY_NOTICES.md). Model weights have not been downloaded for this application.

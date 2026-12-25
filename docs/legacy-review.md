# Crystal prototype review

Reviewed: 2026-09-20. Scope: source, configuration, existing logs, and syntax/configuration consistency. The emulator was not run and no save was modified.

## What exists

The early root `crystal_brute.py` prototype (since removed from the tree and preserved in git history after being superseded by the Rust app) attempted to launch mGBA instances, execute a key sequence, inspect screenshots, log results, and stop after detecting a shiny. Configuration selected Totodile, perfect mode, and a single emulator in test mode. Earlier experiments under `WIP/` were likewise removed from the tree and preserved in git history.

The original intent matches two planned modes: starter selection and shiny hunting. It does not yet implement the proposed co-player, portable native application, local decision making, optional local inference, or reliable cartridge export.

## Findings

| Finding | Evidence in the current files | Consequence |
| --- | --- | --- |
| Missing runtime import | `pyautogui` is called in `run_emulator` and `save_game` but is never imported | The first screenshot raises an error if execution reaches it. |
| Broken key lookup | The saved key names contain `f1`/`f2`; lookup expects `F1`/`F2`; the step uses `f1` | Loading the initial state is skipped. Existing logs contain the warning. |
| Unreachable reset handler | `send_key` rejects names absent from `key_map` before handling `SoftReset` | The reset step is skipped; its internal lowercase `r` lookup is also inconsistent. |
| Wrong keyboard-message fields | Scan codes are passed as `WM_KEYDOWN`/`WM_KEYUP` virtual-key values | The intended controller keys are not represented correctly. |
| Reset before observation | The final entry in `crystal_steps.json` is `SoftReset`, before screenshot capture in the loop | Repairing reset alone would discard the candidate before inspection. |
| Brightness-based shiny check | Detection thresholds a grayscale image and counts bright pixels | White interface regions can be treated as shiny evidence. |
| Global capture and saving | Screenshots use the desktop; saving sends a global `s` key | Workers cannot reliably identify or save their own game state. |
| Unused save path | `SAVE_STATE_PATH` is assigned but never read | Validating the configured file does not cause the emulator to load it. |
| Perfect mode ignored/inconsistent | The loop ignores the detector's second return value; five extracted numbers are compared against a four-number target | Advertised perfect-mode filtering cannot work as described. |
| Wrong stat model | OCR expects a slash-separated hidden-stat display and a universal shiny target | The routine does not implement the game's actual DV mechanics. |
| Misleading configuration | Starter name is used for messages; dry-run is only printed; test mode changes worker count | These settings do not perform their advertised behavioral changes. |
| Duplicate function definition | `send_key` is defined twice; the later definition replaces the first | Edits to the first version have no runtime effect. |
| Incomplete dependency list | Win32 modules and `keyboard` are imported but `pywin32` and `keyboard` are absent from requirements | Installing the listed packages does not establish a working environment. |
| GPU selection has no processing implementation | GPU detection chooses a label; the image pipeline remains ordinary array operations | The label does not demonstrate accelerated detection. |
| Incorrect multi-process logging assumptions | Workers use a thread lock and process-local buffers; unfinished batches are not reliably flushed | Attempt totals can be incomplete and writes are not protected by a shared process lock. |
| Worker/runtime ownership mismatch | A launched process is not matched to its own window by PID | Existing or changing window lists can associate a worker with another emulator. |

Windows documents virtual-key values in the keyboard-message parameter, with scan codes in a different field. [Keyboard-message contract](https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-keydown)

The current Crystal shiny rules are directly inspectable in its disassembly and differ from the prototype target. [Crystal shiny check](https://github.com/pret/pokecrystal/blob/master/engine/gfx/color.asm)

The configured sequence contains 92 seconds of fixed delays before processing overhead. This is a configuration observation, not a completed-run benchmark. Syntax parsing succeeded; successful parsing does not validate emulator behavior.

## Migration decision

Preserve the scripts as historical experiments. Reuse the intended workflows and configuration concepts where useful, then implement them through tested emulator/state interfaces. Avoid extending the current Windows message/screenshot loop into a multi-game engine.

The current [design](../DESIGN.md), [specification](specification.md), and [stack decision](stack-decision.md) define a Rust native desktop application with deliberate dependencies, optional model services, and Yellow as the first game. The old README and benchmark notes are superseded by that contract, the [README](../README.md), [roadmap](../ROADMAP.md), and [research](research.md). They must not be used as installation or performance guidance for the planned application.

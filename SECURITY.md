# Security policy

## Reporting a vulnerability

Report suspected security vulnerabilities privately using GitHub private
vulnerability reporting for this repository:

<https://github.com/pueo-labs/pokebrute/security/advisories/new>

Do not open a public issue, pull request, or discussion for a suspected
vulnerability before a maintainer has reviewed it and a fix or mitigation is
available.

## What to attach (and what never to attach)

Never attach, paste, or upload any of the following in a security report:

- ROMs, BIOSes, firmware, or decryption keys.
- Personal save files, cartridge dumps, or session directories.
- Copyrighted game assets, sprites, audio, or disassembly dumps.
- Credentials or private machine paths.

Provide a minimal reproduction using synthetic data, generated test images
(such as `pokebrute doctor`), byte lengths, hashes, redacted logs, or steps
that do not depend on sharing game files.

## Scope

Security reports are most relevant for these boundaries:

- **Saves and session integrity** (`src/session.rs`, `src/session/`,
  `src/game/`): writer locks, immutable revision publication, backup handling,
  export validation, and recovery behavior that could corrupt or silently
  overwrite saved data.
- **Cartridge access** (`pokebrute cart-write`, GB Operator serial protocol):
  issues that could bypass backup creation, confirmation codes, progress
  guards, destination identification, or read-back verification.
- **IPC and worker isolation** (`src/protocol.rs`, `src/client.rs`,
  `src/worker.rs`): framing errors, unbounded allocations, panic or hang
  conditions, watchdog bypasses, or unintended filesystem access across worker
  processes.
- **Native bridge and memory safety** (`native/bridge.c`, `src/runtime.rs`):
  ABI mismatches, buffer overflows, lifetime bugs, use-after-free, or invalid
  memory access in the C bridge or unsafe Rust wrapper.
- **Local agent interface** (`src/mcp.rs`): issues that allow the local MCP
  server to escape the configured sessions directory, write saves or memory,
  or inject raw buttons.

Issues in upstream dependencies such as mGBA or Slint should generally be
reported upstream as well; report them here if PokéBrute's integration or
pinning exposes the risk.

Expected design behavior, such as read-only observation of the user's own
running game session, is not a vulnerability.

## Supported versions

PokéBrute is a source-only development preview (`main` branch and current
version tag). There are no binary releases or supported production packages.
Security fixes are applied to `main` as ordinary commits and noted in release
tags when cut.

## Disclaimer

This software is provided as is, without warranty of any kind, as set out in
[LICENSE](LICENSE), including no warranty of save recovery, cartridge
compatibility, data preservation, or any gameplay or legal outcome. Keep
independent backups of your saves before importing, experimenting, or writing
to any cartridge. This document is not legal advice.

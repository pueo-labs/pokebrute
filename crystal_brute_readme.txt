PokéBrute documentation
Updated: 2026-09-20

This note is superseded by README.md, DESIGN.md, docs/specification.md,
and ROADMAP.md.

The existing Crystal scripts are unfinished historical prototypes. Their
controls, stat/shiny detection, and save handling are not reliable enough for
unattended play. See docs/legacy-review.md for the source review.

Current design:
- Rust core and native desktop UI across Windows, macOS, and Linux.
- A deliberate dependency set, with model services optional by capability.
- Yellow first, then Crystal as the second official rules family.
- Watch a co-player make progress and take back the controller at any time.
- Evaluate hidden starter stats using each game's actual rules, including
  Red, Blue, and Yellow DVs.
- Hunt shinies through verified game-specific methods.
- Support portable runtimes, local observation, and bounded Jev decisions.
- Evaluate Gen1Recomp alongside original-ROM emulator integrations.
- Preserve backups and validate exports before GB Operator save upload.

See docs/architecture.md, docs/compatibility.md, docs/gen1recomp.md, and
docs/research.md for the design and primary sources.

No installation, performance, or working cartridge-transfer guarantee is
provided by the historical scripts. The roadmap records the pending checks.

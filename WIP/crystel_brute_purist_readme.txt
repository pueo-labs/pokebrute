Historical cartridge workflow note
Updated: 2026-09-20

This note is superseded by ../README.md, ../DESIGN.md,
../docs/specification.md, ../ROADMAP.md, and ../docs/compatibility.md.
The adjacent Python script is an experiment; its
file-copy operations do not implement GB Operator hardware control.

The planned workflow keeps an original backup, works on an isolated save,
exports the correct cartridge format, verifies it in the matching game,
and uses Epilogue Playback for the documented save upload. The physical
cartridge combination must be tested before it is marked verified.

Gen1Recomp uses a native save representation and requires cartridge-save
conversion. See ../docs/gen1recomp.md. An emulator checkpoint is also
separate from a cartridge save. Fan-game results need a compatible runtime
and destination; a retail cartridge does not acquire a hack from its save.

No automatic hardware integration or purist gameplay guarantee has been
established by this historical experiment.

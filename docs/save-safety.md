# Save preservation and recovery

Updated: 2026-12-23. This describes the implemented SRAM store and the
remaining protection work. A cartridge save records the last in-game save;
it does not preserve the current battle or every frame of unsaved play.

## Current session layout

| Artifact | Meaning |
| --- | --- |
| `game.gb`, `source.sav`, `working.sav` | Exact imported ROM (`game.gb` is its name for a Game Boy Advance game too), immutable source backup, and immutable starting save. New-game sessions have no `source.sav` and start from blank SRAM or erased flash, which is never published as a revision or export |
| `session.json` | Session identity (schema 3, or 4 for a branch that records an import): game, exact ROM fingerprint, source fingerprint, limited validation summary, and branch lineage |
| `writer.lock` | OS exclusive lock held for the session owner's lifetime |
| `revisions/revision-N/` | Published revision: `save.sav` plus `receipt.json`; N is a zero-padded 20-digit sequence |
| `revisions/.pending-*/` | Unfinished publication, never selected for play or automatically deleted |
| `recovery-acknowledged.json` | Entries in `revisions/` whose recovery was accepted with `pokebrute recover --acknowledge`. The entries themselves stay |
| `keeps/keep-N/` | Sealed keep: `keep.json` names the save before an encounter, the published revision N after the in-game save, and the four DVs. Published once and never rewritten |
| `exports/GAME-UNIQUE/` | Separate cartridge SRAM and receipt, named for the game (`red`, `blue`, `yellow`, `crystal`, `leafgreen`, or `emerald`) and a unique suffix; use its `save.sav` for the intended transfer workflow |
| `checkpoints/checkpoint-ID/` | Immutable runtime checkpoint: raw engine `state.bin`, the SRAM captured with it, and a receipt binding session, ROM, engine build, model, frame, and hashes (schema 2 adds the origin of a branched copy). Never exported as a cartridge save |
| `ledger/KEY.jsonl` | What hunts from one start have played: delays or frames with the DVs met. Append-only, and not a save: losing it costs only replays (see [the hunt ledger](development.md#the-hunt-ledger)) |
| `proofs/proof-ID/` | Immutable proof of a find: every input from power-on and the starting save, which can hold the player's name (see [proofs of a find](development.md#proofs-of-a-find)). A branch that holds one is not removed |
| `hunts/hunt-ID/plan.json` | What a wild hunt plays, with one worker or several: the save, the session's folder, and each worker's wait, budget, and branch folder. Written before anything is pressed, so that the same hunt can be played again |
| `hunts/hunt-ID/settled.json` | Which of the hunt's workers are accounted for, whether it was cut short, and the waits after which an encounter was read and never written. A missing or unreadable one counts as nothing settled |
| `finds/CHECKPOINT/` | A find of a wild or Odd Egg hunt: `find.json` says what it is and is never rewritten; `state.json` beside it says undecided, caught in revision N, or set aside, and is replaced as a whole. A missing or unreadable state is undecided |
| `catching.json` | Which find a catch is being made for, written before the first ball, so that a published save settles the find it was made from and no other |
| `older-matches.json` | Match checkpoints from before finds had a state that were already listed once |
| `routes/CHECKPOINT/` | How a checkpoint was reached from power-on: the starting save and the inputs, so that a find made from it later can be proven |
| `roads/CHECKPOINT.json` | What a Crystal road remembered at that checkpoint: its settings, the part it was on, the losses so far, and hashes of itself and of the route's inputs, which catch damage and not forgery. Written after the in-game save and the route, and a road goes on only from a checkpoint that has both undamaged (see [roads in pieces](development.md#roads-in-pieces)) |

A branch session (`GAME-branch-ID`) starts from another
session's checkpoint. Its manifest records the parent session, checkpoint, and
starting SRAM hash, and it holds a verified copy of that checkpoint. It also
records in `source_save` what the first session of its line imported, through
branches of branches. The starting SRAM cannot stand
in for that: the game has rewritten its scratch memory by the time a checkpoint
is taken, so its hash is one no cartridge has. A branch that records an import
is session schema 4, which an earlier build refuses as `Unsupported session
schema`. Every other session is still written as schema 3, which earlier builds
open. A branch from before the import was recorded asks the parents beside it,
and a parent counts only while its `source.sav` holds what its manifest says it
imported. The parent
is only read. Opening a branch refuses starting SRAM that differs from the
recorded lineage. Branches are separate collections with their own writer
locks, revisions, and exports.

A hunt worker's branch starts from a published revision instead of a
checkpoint: its manifest names `revision-N`, and the worker plays from power-on.

A search worker's mark (protocol 5) is engine state and SRAM held only in that
worker's memory so attempts can resume from their last delay. It is never
written to the session, cannot be exported, and ends with the worker. A
candidate worth keeping is published as a checkpoint before the next attempt.

A new revision is published only when saved progress changes. SRAM the game
uses as scratch memory (Gen 1's sprite buffers and Crystal's `sScratch` at the
start of bank 0) is ignored for that decision, because battles rewrite it
without saving.

Revision receipts bind schema, session, ROM, sequence, parent revision, and
SHA-256 of the entire save. Revision 0 means the starting save. Existing schema 1
sessions need no destructive migration: the revision store begins empty and
leaves the original files unchanged. Old standalone exports remain intact.

All writers use the session store. New revisions are staged in the same parent
directory, written with exclusive creation, flushed, and read back. The complete
directory is renamed into place only after both files match their inputs, and the
directory holding the new name is flushed before the save is reported. Prior
published directories are never rewritten. Unchanged saves create no new revision.
There is no automatic pruning or retention cap; disk exhaustion pauses progress
and requires intervention rather than deleting older copies.

A file the operating system leaves in a folder it showed (`.DS_Store`, `._*`,
`Thumbs.db`, `desktop.ini`) is passed over in `revisions/`, `keeps/`, `exports/`,
and `checkpoints/`. Anything else that does not belong there is still refused, and
the message names it. A `prepare` or a branch that fails, on a full disk for
example, removes the folder it made while that folder has no manifest.

The worker samples SRAM at intervals of at least 60 emulated frames and persists
two consecutive identical, checksum-valid samples. This avoids routine mid-write
autosaves; it is not proof of complete game-level consistency. Explicit export
and graceful close validate and persist current SRAM immediately. If SRAM holds
no checksum-valid save (a new game before its first save, or a save still being
written), close and flush publish nothing, succeed, and leave earlier revisions
intact; export refuses it. Save inside the game first. A failed persistence operation revokes controller authority and
pauses the worker. A failed close keeps the window open; the user can retry or
explicitly close using the last saved revision, losing unpreserved runtime progress.

## Finds of a hunt

A find is a match, or a shiny that stops a hunt. It is worth more than the time
it took, so everything about it is on disk before anything goes on:

1. The hunt's plan is published and flushed before a button is pressed, also
   with one worker.
2. A worker stays at the encounter. It writes a checkpoint in its branch, whose
   label alone says which Pokemon it is, then the way there and the record.
   All of it is copied into the player's session and read back there. Only then
   are other workers told to stop, and only then can a ball be thrown.
3. A write that fails is told of at once, with the Pokemon, the error, and the
   command that meets it again, and is tried again while the other workers play
   on. Saying so cannot end the hunt: a message that cannot be written, as on
   the same full disk or to a closed pipe, is dropped. A worker's thread that
   ends for any reason with an encounter read and not kept counts as a write
   that failed. If it still fails when nobody plays any more, the command exits
   with an error, repeats those commands in `play_again`, and names the branch
   folder if anything is left in it. They need the same save, so such a hunt
   catches nothing by itself, not even with `--catch`.
4. If the worker's process dies, another one plays the same inputs again and
   must arrive at the same memory.
5. Finds of the same moment are all kept. A branch is removed only after
   everything in it was read back from the player's session. That is done with
   the branch's own writer lock held from the first look to the deletion, so no
   worker can add a find in between: the finds are copied and read back, the
   folder is renamed to `removing-BRANCH`, looked through once more, and only
   then deleted. A removal that was cut short is finished by the next look. A
   branch that a worker still has open, or with a checkpoint that cannot be
   read, stays. (On Windows the lock is let go for the rename itself and taken
   again before the last look.)
6. The next `hunt`, or `hunt --finds`, first settles what a killed hunt left.
   A session touches only the branches that its own plans name and that were
   started from the save the plan names. Others, such as those of a copied
   session, are named and left alone. A plan also says where the session was
   then. That place is told in `folders_were_in` and never opened or looked at,
   because a plan can come from somebody else and name any place. So after
   moving a session, move the folders of its workers beside it as well, and
   their finds come home. A session of the recorded name beside this one that has
   the same hunt shows that this one is a copy; the branches are then the other
   one's.
   A plan is only a file, so it never leads to a deletion by itself. A folder
   is removed only from beside the session, under a name this program gives
   branches, and only when its own manifest ties it to the plan. Without a
   manifest it must have the `removing-` name and hold nothing but what a
   worker writes, with no link in it: that is what a removal, or the making of a
   branch, leaves when it is cut short. Anything else is named and stays.
7. A hunt that was cut short, or that lost an encounter, is named in
   `unfinished_hunts` with the command that plays it again. The next hunt says
   so on standard error before it plays, and every report after that has it,
   until each wait that is still open was played again to its end or to a find
   that is kept, or `hunt --set-aside hunt-ID` lets it go. Being told is not
   enough. If folders of its workers are not beside the session and were not
   settled, `folders_were_in` says where they were.
8. The way back to such an encounter is the save it was met on. While a hunt
   from the newest save is open like that, nothing is caught in the session,
   because a catch saves. The refusal names the hunt and the command that lets it
   go. When the save has moved on, the commands have `--from-revision N`: that
   hunt plays on copies of revision N, saves nothing in this session, and does
   not take `--catch`. A find it keeps is caught by going back, as below. When
   revision N does not read back as it was, `cannot_be_met_again` says so and
   there is no command. A save made in the window is not held back by any of
   this.

**No links inside a session.** A session that somebody else made can hold
links, and a write through one would land anywhere. So a session does not open,
and a branch is not settled or removed, when its `writer.lock`, a folder it
writes to (`checkpoints`, `exports`, `finds`, `hunts`, `keeps`, `ledger`,
`proofs`, `revisions`, `roads`, `routes`), or an entry of one is a symbolic link. On
Windows junctions and all other reparse points count as links. The session's own
folder may still be reached through a link. The search copy that a recorded
starter names is only used, and later removed, when it is a folder beside the
session with the name in its own manifest.

**Told means written out.** Two things are said once: that a catch set a find
aside (`set_aside_by_a_catch`), and that there are match checkpoints from before
finds had a state (`older_matches`). They count as told only after a report that
names them was written to standard output and flushed. A report that cannot be
written makes the command fail, and then they are named again. What a program
that reads the report does with it is not known here, so why a find was set
aside also stays in its entry in `--finds`.

No hunt starts while a branch that may hold a find is not settled. The refusal
says what is in the way and what to do. A stray file in `finds/` or `hunts/` is
named in `ignored_files` and stops nothing. A find with a damaged record is
rebuilt from its checkpoint, or listed with what is wrong in `trouble`. When its
checkpoint is damaged it is listed with the command that meets it again, and a
later hunt that meets it does not pass it. The same goes for a checkpoint of
another engine build, which a restore refuses. When the state of a find cannot
be written, as on a full disk, the list is right all the same and `not_written`
gives the error.

**A find waits for the player.** While one is undecided, no other hunt starts in
the session. Catching it (`hunt --checkpoint ID --catch`) or setting it aside
(`hunt --set-aside ID`) decides it. Setting aside deletes nothing, and the find
can still be caught. A catch counts once a published revision that holds the
Pokemon was read back, and only as long as that revision still reads back: if it
is damaged later, the find is undecided again. One catch settles one find. When
two finds are the same Pokemon and nothing on disk says which was caught, both
stay undecided. A catch also sets aside the other finds of the same hunt,
because they continue the same save and one save cannot hold two of them. Each
of them says which catch did that. After a failed catch or save everything stays
undecided. When a run ends between the published save and the record of it, the
next one reads the revisions and records the catch; the other finds then stay
undecided. The next hunt starts from the revision with the caught Pokemon, so
finds of later hunts add up in one save.

**Going back.** A find from before the newest save can be caught instead of what
was saved since, with `--instead-of N`, where N is the newest revision. The
command says what the newest save will then lack, and without the option it does
nothing. Nothing is published until the game itself saves, so a catch that
fails leaves revision N the newest. After it, the new revision continues the
find's own save (its `parent` says which), holds that find, and does not hold
what revision N has. Revision N is untouched, and
`pokebrute export --revision N` writes it out. Nothing is ever merged.

`src/session/crash_tests.rs` cuts the power at every point of such a hunt with
two finds, a decision, a catch, and going back. That is a model of the disk. The
tests in `tests/native_finds.rs` kill real hunts and catches on the real ROM.

## Recovery behavior

On reopen, check the ROM and original saves, then inspect revisions from newest
to oldest. Reject mismatched identities, unsupported schemas, truncated files,
invalid checksums/party records, and mismatching whole-save hashes. Load the newest
valid revision, or the validated starting save if none remain valid.

If newer revisions are invalid or unfinished publications exist, start paused
with a recovery message. `Resume recovered save` acknowledges the rollback before
enabling play. Damaged files stay available for inspection; future sequence
numbers skip them. The window's acknowledgment lasts for that opening, so the same
evidence asks again next time. Without the window, `pokebrute recover --session DIR`
prints the recovered revision and the entries behind the notice, and changes
nothing. With `--acknowledge` it records those entries as accepted, and they raise
no further notice; a new one still does. The start screen of `pokebrute play` shows
the same notice on the game's card and records the same acceptance, only for the
entries it showed. Never delete evidence merely to dismiss
the warning. Copy the complete session before attempting manual repair, and keep
independent backups outside this store.

The native helper is process-isolated, not sandboxed. Writer locks coordinate
PokéBrute processes; they do not defend against another program tampering with
the same files. File flushes and rename recovery have been exercised on Windows.
Hardware failure, filesystem faults, and malicious modification are not covered by
a guarantee of recovery. Power loss is covered only as far as the next section says.

## Power loss

On Linux and macOS, every write the session store reports as done has had its file
contents and each new directory entry flushed first: sessions, branches, revisions,
checkpoints, exports, keeps, and starter receipts. A test in the ordinary suite
(`src/session/crash_tests.rs`) records those writes and rebuilds each disk state that
POSIX allows after a power cut between any two of them. In all of them:

- everything acknowledged is present and correct;
- anything not yet acknowledged is absent, marked unfinished, or valid;
- every visible session opens, and can save again once any notice is accepted.

Removing a needed flush makes the test fail.

This is a model, not a pulled plug. It does not prove anything about:

- bugs in a real filesystem or kernel, or mount options that weaken flushes;
- drives and enclosures that report a flush they did not make;
- torn writes in general. Contents not yet flushed are tried whole, empty, as zeros,
  and cut in half, and data already flushed is assumed to stay intact;
- Windows, where file contents are flushed but directories are not.

Keep independent backups.

## Evidence and next gates

Synthetic tests cover changed-save reopen, invalid-update refusal, SHA corruption
outside the main checksum, interrupted publication, identity mismatches, recovery
acknowledgment, and preservation of earlier exports. Private fixtures cover sixteen
independent stores and writer locks. The portable Rust native recovery test covers
blocked publication, paused ownership, failed-close survival, successful retry,
process termination/reopen, corrupt-latest recovery, and unchanged source backups.
An additional native test exercises sixteen concurrent workers, terminates one,
and verifies the remaining fifteen keep their controls and exports isolated.
This is failure isolation evidence, not a sustained hunting benchmark.

The Windows GUI was exercised for pause, resume, export, and graceful close. The
native smoke verifies byte-identical export/session reopen. Those checks do not
prove all party, box, event, or progress fields in gameplay or physical hardware.

Before autonomous hunting, implement and test:

1. Runtime checkpoints with engine/build identity and SRAM captured together
   are implemented and replay deterministically in a new worker. Checkpoint
   lineage and automatic capture at discovery time remain to be added.
2. A durable discovery guard that blocks reset, flee, destructive actions, and
   pruning until protection succeeds. Restore the guard after restart.
3. Acquisition, in-game saving, export/reload verification, and an explicit
   distinction between a protected opportunity and an owned shiny.
4. Independently verifiable backup/restore and power-loss tests on every advertised
   filesystem/platform. The model above covers the store's own write order; no real
   filesystem has been cut off. Multiple local revisions do not replace external backups.
5. A kept discovery records the revision before the encounter, the revision after
   the in-game save, and the observed DVs. A cartridge is written only by
   `cart-write` (below). An export receipt names the byte length and whether a clock footer
   was left on the source backup.

Gen 1 has no shiny presentation; Red, Blue, and Yellow hunts target DVs that
are shiny once traded to Gen 2. Starter hunts and Crystal encounter hunts are
enabled: a match is saved in the game through its own menu, and a caught wild
match is sealed as a keep over two revisions. That is not yet the durable
discovery guard in item 2.

## Never losing a save

Every write path backs up, checks, writes, and reads back, and refuses rather
than guesses. Details and the review that drove them are in the
[development guide](development.md#never-losing-a-save). In short:

- A worker that loses its controller publishes its last save before it exits,
  and waits up to 60 seconds to do so. "Saved" is reported only after the
  revision is published and read back.
- `grind` and `travel` never save after they hand the controller back in a
  battle or a prompt. What follows, a blackout for example, is the player's to
  decide. The report then has `saved` false and `not_saved` says why. A run that
  stops where the player can move, for its budget for example, is saved. A battle
  or text that is open when `grind` is done is played to its end first. A save
  that could not be confirmed is still reported as saved when the worker
  published it as it stopped.
- A slow disk does not cut a save short: the worker says it is publishing, and
  then has 60 seconds.
- Restoring or rewinding to a checkpoint is refused when it would roll back a
  newer save, or discard an in-game save that is not published yet. Branch a
  new session from the checkpoint instead.
- A search copy is removed only after the kept save is confirmed to hold the
  kept Pokemon, and never while it holds revisions, exports, or keeps, or while
  a worker still has it open. The copy with the best of a search that missed
  its target is removed too, because the report's delay replays that starter from
  the searched session. It stays when the user stopped the search, and when the
  ledger found a repeated delay that came out differently or could not be written.

## Cartridges

`pokebrute cart-dump` reads a cartridge's save twice and requires the two reads
to agree, and reads the ROM until every packet agrees twice. `cart-write`
replaces a Game Boy save only after these steps:

1. The ROM is a supported build and the file is a valid save for it.
2. The cartridge still holds the save the file was made from, or
   `--replace-progress` is given. For a branch, that is the save its first
   session was imported from. When that cannot be told, the write is refused.
3. A run without `--confirm` writes nothing and prints a plan and a code
   derived from both saves, the ROM, and the cartridge.
4. With the code, the current cartridge save (and its clock) is written to a
   new backup directory, synced, and read back from disk.
5. The save is written, read back twice, and must equal the file.

Red, Blue, and Yellow lay their saves out alike, so a save of one reads as
valid for the others. `prepare`, `inspect`, and the start screen warn, and do not
refuse, when the starter the save records cannot come from the ROM's version:
only Yellow starts with Pikachu. A save from before the starter, and Red against
Blue, cannot be told apart.

Restore with `cart-write --save BACKUP/cart-before.sav`. The clock, the ROM,
and the reader's settings are never written. See the
[cartridge reader guide](development.md#gb-operator-cartridge-reader).

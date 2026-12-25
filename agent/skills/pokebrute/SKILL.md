---
name: pokebrute
description: Drive PokeBrute, a local co-player for the user's own Pokemon Red, Blue, Yellow, or Crystal 1.1 ROM (English). Use when the user asks to check a PokeBrute install, list sessions or what a save holds, walk to a route, hunt wild Pokemon, grind a level, search starter DVs, or export a save file for a cartridge.
---

# PokeBrute

PokeBrute plays a ROM the user owns in a local emulator worker. Everything
runs on the user's machine. It makes no network call and needs no model.

There are two ways in, and they run the same code:

- The `pokebrute mcp` server, when its tools are listed (`doctor`, `library`,
  `session`, `inspect`, `prepare`, `reach`, `hunt`, `finds`, `grind`, `travel`,
  `starter_search`, `export`).
- The `pokebrute` command line. The played commands and `library`,
  `inspect`, and `export` print JSON on standard output and messages on
  standard error. `doctor` prints JSON only with `--json`, and `prepare`
  prints the new session's path. `pokebrute <command> --help` lists the
  options.

The names below are the server's tool arguments. On the command line most
are the same word with dashes (`max_battles` is `--max-battles`), with
three differences: the tool `starter_search` is the command
`starter-search`, `keep_best: true` is `--save best`, and `max_seconds`
exists only on the server.

## Order of work

1. `doctor`. If `ok` is false, report the failed check and stop. Do not
   try to play.
2. `library` to see the sessions, or `prepare` with the user's ROM path
   (and a save path, if they have one) to create one. Ask the user for the
   paths. Never guess a ROM path and never download a ROM.
3. Read `capabilities` on the session. It says what this build supports
   and why not. Crystal has encounter hunts and shiny Pokemon. Red, Blue,
   and Yellow have co-play on Route 1 and no shiny Pokemon in the game; their
   shiny targets are DVs that become shiny once traded to Gen 2.
4. Run one bounded step, read the whole result, then decide the next one.
5. `export` when the user wants the save file.

## What each step does

- `reach` (Crystal): plays from a new game or the current save to Route 29
  and saves in the game. `until: "poke-balls"` first runs the errand that
  gives the first five Poke Balls. `until: "old-rod"` plays on through
  the first badge to the Old Rod and stops on Route 32 facing water with
  the rod on SELECT, ready for `hunt` with `method: "fish"`.
  `until: "headbutt"` plays on through the second badge and Ilex Forest
  and stops facing a tree, ready for `hunt` with `method: "headbutt"`.
  Tell the user first that it changes the lead's moves for good. For Cut
  and then for Headbutt the lead forgets a move: its first with no power,
  or else its weakest damaging move. The game does not let Cut be
  forgotten. The report's `losses` counts faints, lost battles, and
  blackouts since this power-on, not over the life of an older save: tell
  the user about them, and that null means the count is not known.
  `recording` names every input of the run, kept in the session.
  `replayed` is false: call it a recording, not a proof.
- `hunt` (Crystal): walks grass on the map the save is already on and
  returns one entry per encounter in `trials`. A match stops before any
  further button. `method: "fish"` casts the rod registered on SELECT at
  the water the player already faces, and `method: "headbutt"` uses
  Headbutt on the tree the player already faces. Neither walks: the hunt
  stops before any button unless the tile in front is water, or a
  headbutt tree. Both have been played on the commercial ROM. A headbutt
  trial names `tree_score` (bad, good, or rare), `battles_in_ten`, and the
  `table` that tree uses: tell the user when the tree they face is a bad
  one. Quote the `odds` line of the report, never one in 8192
  from memory: the Odd Egg, for one, is 14 in 100. `method: "odd-egg"` with
  `map: "DAY_CARE"` hunts it from a save that faces the Day-Care Man,
  where `reach` with `until: "day-care"` stops: each attempt restores a
  checkpoint there and reads the egg, and `eggs` lists every one. He gives
  the Odd Egg once, so a save that already took it reads none. With `catch: true` a match is followed by Poke Balls
  (for the Odd Egg, by the rest of the Day-Care Man's talk), an
  in-game save, and a keep record. Ask the user before setting `catch`:
  it spends their Poke Balls and saves their game.
  `workers` above 1 hunts that many copies of the save at once, in grass,
  water, or at a tree. `trials.distinct` counts each encounter once.
- `finds` (Crystal): lists what the session's hunts found, best first, and
  each one's state. A find is `undecided` until it is caught and saved or
  set aside, and until then `hunt` starts no other hunt in the session.
  Show the user the list and ask. To catch one, call `hunt` with what its
  `catch` line says. To set one aside, pass its checkpoint as `set_aside`:
  nothing is deleted. Never do either without the user's word. That is an
  instruction to you: the server cannot check it and does not stop you.
  `unfinished_hunts` names hunts that were cut short or lost an encounter:
  tell the user, and offer the `again` command. Nothing is caught from that
  save until it was played, or the user lets it go with its `set_aside`. `branches_left` names folders
  that may hold a find and stop the next hunt; read its `what_to_do` to the
  user and never delete one. A find with `trouble` may be damaged: say so.
- `grind` (Red, Blue, Yellow): battles on Route 1 until the lead reaches
  `target_level`, healing on the way.
- `travel` (Red, Blue, Yellow): walks between Route 1, Viridian City, and its Pokemon
  Center.
- `starter_search`: tries starter timings in isolated copies. The user's
  save changes only with `keep_best: true`. Ask first. Calling it again
  goes on where the last call stopped, and when the target was already met
  it gives that starter again. `another: true` looks for one more. In the result, `ledger.new` is what
  this call added and `ledger.cumulative.attempts` is every distinct
  attempt so far: quote that one for luck, and never add calls together.
  A `hunt` in grass, water, or a tree plays new trials when it is called
  again from the same save. Set `wait` only when an `again` or `play_again`
  line has it: that meets an earlier encounter again.
- `proof` in a `hunt` or `starter_search` result names a folder with
  every input from power-on. It shows that those inputs on that ROM and
  engine from that save give that Pokemon, and nothing about who played,
  how many tries it took, or whether it is legitimate. Do not call it
  verified until the user has run the printed `pokebrute verify` command.
  Its `start.sav` can hold the player's name: say so before it is shared.
- `export`: writes the newest saved revision, or the one in `revision`, as
  `save.sav` with a receipt.

Every played tool needs an explicit budget (`frames`, `max_battles`,
`attempts`, or `max_seconds`). On the command line `hunt`, `grind`, and
`starter-search` have default budgets, and `reach` and `travel` run until
they arrive or hand back, so always pass a budget there too where one
exists. Start small. A run that hits its budget is a normal result.

## Reading a stop

A stop is a handback, not an error to retry in a loop. Read it and tell
the user what happened.

- `grind` `report.stop_reason`: `target level reached` is success. `battle budget
  exhausted` and `frame budget exhausted` mean run again with a budget if
  the user wants more. `the lead fainted`, `a new move is offered`, `no
  Poke Balls for the catch policy`, `the party is full for the catch
  policy`, `the bag was not read for the catch policy`, and `the battle was
  not read` hand the game back: the user decides, in the window. `handback`
  then names the reason, and nothing is saved even with `save`:
  `saved` is false and `not_saved` says why. With `on_map` true the player
  stood free on the map, so `save` saved the run.
- `travel`: `arrived` true is success. Otherwise `handback` names the
  reason, with the same words.
- A `hunt` match, and a shiny that is not the target (`stop` is `other
  shiny`), is a find. Tell the user, and pass its checkpoint as
  `checkpoint` with `catch` when they want it caught. Never set
  `pass_shinies` unless the user asked for that.
- Finds of one hunt continue the same save, so one save cannot hold two of
  them. With `catch`, the best is caught and `others_set_aside` names the
  rest. A find with `goes_back` was met before the newest save: catching it
  gives a newest save without what was saved since. Read `goes_back` to the
  user, and set `instead_of` only when they agree. The report's
  `current_save` says what the newest save then lacks and how to export the
  other one.
- `hunt` trial outcomes: `matched`, `other_shiny`, `fled_by_us`, `fled_by_pokemon`,
  `fainted`, `unreadable`. With `catch`, the catch ends as `caught`, `no
  balls`, `party full`, `gone`, `fainted`, `unreadable`, or `frame budget`.
  `sealed` true is the only sign that a keep record was written.
- "Session is already owned by another worker" means a window or another
  command has the session. Do not work around it. Wait or ask the user.
- A result marked as an error with "time budget" means the command was
  stopped before it printed its result. A step that was saving may be
  incomplete, and a catch can be saved without a keep record. Read the
  session again before doing anything else. If the result says a process
  may still hold the session, tell the user and stop.
- `export` refuses when the newest revision could not be read. Do not look
  for another way to get the file. Tell the user.

## Unknown is not zero

- `problem` on a session or a revision means it was not read. Nothing is
  counted from it.
- `dex.complete` false means a box was not read. A species missing from
  `held` may still be held.
- `dex.shiny_read` false means shininess is unknown, not that there are no
  shiny Pokemon.
- `dex.newer_unread` above zero means the counts are older than the newest
  save.
- Never fill an unread value with a guess, and never act on one.

## What this does not do, and you must not offer

- No save editor. Nothing here writes a stat, a DV, an item, a box, RNG, or
  memory, and you must not edit a `.sav` file by other means either.
- No savestate frame search. A hunt plays real encounters from a saved
  game.
- No cartridge upload. `export` writes a file. The user carries it to
  the cartridge themselves: with `pokebrute cart-write` on their own
  command line, which backs up first, or with their dumper's software.
  Never run `cart-write` or any `cart-` command for them.
- No claim that a kept Pokemon is legitimate or tournament legal. A keep
  record says what was preserved and from which saves. Say only that.
- No button stream. If a step you want has no command, say so. Do not
  improvise one.
- The user's original ROM and save are never changed. Sessions hold
  copies. Never write into a session directory yourself.

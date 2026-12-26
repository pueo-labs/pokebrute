# PokéBrute

**Find the perfect starter or a shiny, in your own game, through play alone.** Pull the save off your cartridge, let PokéBrute play thousands of attempts for you in an emulator, and put the result back on your cartridge to keep playing.

![The desktop window's hunt panel: a starter search in progress with the best stats so far, and the shiny Cyndaquil it found, ready to keep](docs/images/hunt-panels.png)

*The desktop window's side panel during a starter search, and the result it offers. The game view is left out of these images. They are drawn by the app's own rendering test from sample data.*

> **Status: version 0.5.0 is a source-only development preview.** <!-- current:version --> There are no binary packages yet; build it from the [development guide](docs/development.md). Windows and Linux have gameplay evidence; macOS is built and tested in CI only. See [what works today](#what-works-today) and the [roadmap](ROADMAP.md).

> **Notice:** PokéBrute is an unofficial, non-commercial, open-source passion project (no monetization) and is not affiliated with, endorsed by, or sponsored by Nintendo, The Pokémon Company, Game Freak, or Creatures.
> It ships no ROMs, BIOSes, keys, sprites, audio, or copyrighted game assets, includes no DRM circumvention or links to ROM sites, and requires your own lawfully obtained files.
> ROMs, ROM requests, links to pirated files, saves, and copyrighted game frames are not tolerated in issues or pull requests; committed screenshots omit copyrighted game frames and use synthetic or sample data only.

## Earned by play, never edited

PokéBrute does what a patient player does, thousands of times faster: save, try, check, and repeat until the game gives you what you want. It never writes a Pokémon, its stats, or any other value into a save, and it does not manipulate the random number generator. Every Pokémon it keeps is one the game produced in ordinary play and saved through the game's own menu. A target the game cannot produce is reported as not found, never filled in. This applies to every game it supports. See [how a shiny hunt works](docs/shiny-hunting.md).

Your saves get the same care. Every write is backed up first, checked before and after, and refused when anything looks wrong. See [save protection](docs/save-safety.md).

## What works today

| | What it does | Games |
| --- | --- | --- |
| **Starter hunt** | Replays the moment you receive your starter until it has perfect stats or is shiny, then saves it in the game. It defaults to the best the game can give and runs as many parallel workers as your computer can handle. You can also ask for any shiny or for minimum stats. In LeafGreen it looks for a shiny, a nature, or an IV total. | Red, Blue, Yellow, Crystal, LeafGreen (command line) |
| **Wild hunt** | Walks grass, fishes, headbutts trees, or collects the Odd Egg until it finds the target, then catches the Pokémon and saves. It can hunt with several workers at once. Every find is kept, and it waits for your decision before it hunts on. | Crystal |
| **Co-player** | Plays for you: levels your lead Pokémon on Route 1, walks to Viridian and heals, or plays a new Crystal game through two badges to the Day Care. It gives the controller back whenever you want it. | Red, Blue, Yellow, Crystal |
| **Cartridge reader** | Dumps a cartridge's game, save, and clock through an Epilogue GB Operator. It writes a hunted save back only after a backup, and confirms it byte for byte. | Game Boy and Color (read and write), Game Boy Advance (read) |
| **Desktop window** | Shows the live game with sound, keyboard and gamepad controls, 1x to 4x speed, and a team panel. It can run a starter search in background copies and tells you when it finds one. | Yellow and Crystal (Red and Blue not yet inspected) |
| **Agent tools** | `pokebrute mcp` gives a local AI agent the same bounded commands. None of them edits a save. | Red, Blue, Yellow, Crystal, and LeafGreen's starter hunt |

![The start screen: your games with their teams, one with an interrupted save to review, and a new game being added](docs/images/start.png)

![The Library screen: what each saved game holds, read only, and the steps for taking a save to a cartridge](docs/images/library.png)

Supported builds are English Red, Blue, and Yellow, and Crystal 1.1, identified by exact ROM hash. English LeafGreen 1.0 and Emerald open for manual play, including L and R buttons (Q/E on keyboard, shoulder triggers on gamepads), with checked saves and export. LeafGreen also has a starter hunt from a new game; neither has wild hunts or a co-player. Other builds are refused. Details and evidence for each feature are in the [development guide](docs/development.md#what-works-now).

## Hunts so far

Every hunt below ran on one laptop, from the owner's own cartridges. Each perfect target has 1 in 65,536 odds and would take weeks of soft resets by hand.

![How long a hunt takes: the chance of a hit by each attempt, with each real hunt marked](docs/charts/time-to-target.svg)

| Hunt | Result | Attempts | Time | By hand (estimate) |
| --- | --- | --- | --- | --- |
| Crystal Cyndaquil | shiny | 9,741 | 3 min | 5 days |
| Crystal Totodile | perfect shiny, 15/10/10/10 | 16,648 | 4 min | 9 days |
| Crystal Cyndaquil | perfect shiny, 15/10/10/10 | 50,768 | 12 min | 26 days |
| Blue Charmander | perfect, 15/15/15/15 | 12,813 | 3 min | 7 days |
| Blue Squirtle | perfect, 15/15/15/15 | 82,927 | 20 min | 43 days |

The [hunt analysis](docs/hunt-analysis.md) has every hunt, the odds, luck, speed, and checks that the game's dice were fair.

## Quick start

If you do not already own these classics, please buy legitimate copies. A cartridge reader/writer such as an Epilogue GB Operator (or alternatives like a GBxCart RW or Joey Jr.) lets you back up your own physical cartridges, run PokéBrute on your real saves, and write earned-by-play progress back. PokéBrute is not affiliated with or sponsored by Epilogue or any hardware or game maker. Direct hardware support today is for the GB Operator; other dumpers work through exported `.sav` files. Always follow local copyright law.

You need Rust, CMake, and a C/C++ toolchain. The [development guide](docs/development.md#build-on-windows-macos-and-linux) lists everything for Windows, macOS, and Linux.

```sh
cmake -S native -B build/native -DCMAKE_BUILD_TYPE=Release
cmake --build build/native --config Release --parallel
cargo build --locked --release --features desktop
target/release/pokebrute doctor
```

`doctor` checks the build with a generated test ROM, so it needs no game files. Then open the window and add your own game there, from a file or from a cartridge in a GB Operator:

```sh
target/release/pokebrute play
```

The same from the command line:

```sh
# Copy your game and save into a new session. The originals are never changed.
pokebrute prepare --rom crystal.gbc --save crystal.sav --sessions sessions

# Play it in the desktop window. Without --session, choose from your games.
pokebrute play --session sessions/<session>

# Or hunt a perfect shiny starter with 12 workers, and save it in the game.
pokebrute starter-search --session sessions/<session> --starter cyndaquil --workers 12 --save best

# Or hunt a shiny in the grass with 8 workers, and catch the best one found.
pokebrute hunt --session sessions/<session> --map ROUTE_29 --target shiny --frames 2000000 --workers 8 --catch

# Write the newest save to a file for an emulator or a cartridge.
pokebrute export --session sessions/<session>
```

With a GB Operator, `pokebrute cart-dump` reads your cartridge and `cart-write` puts the result back. Run `pokebrute --help` for every command, and see the [cartridge reader guide](docs/development.md#gb-operator-cartridge-reader).

## Where it is going

- An autopilot that plays and beats games well, which you can also point at a goal such as levelling up: like passing the controller to a friend.
- An agent interface (skill, plugin, and MCP) that lets any AI play well, with the same play-only rule.
- More hunts (gifts, breeding, roaming Pokémon), more games, and wild hunts and co-play for LeafGreen and Emerald, each through its own tested adapter.
- Fan games and ROM hacks are research candidates, not supported games. See [compatibility](docs/compatibility.md).

The [roadmap](ROADMAP.md) has the order and the completion criteria.

## Documentation

| Document | What it covers |
| --- | --- |
| [Development guide](docs/development.md) | Building, every command, what works now, and the evidence for it |
| [Shiny hunting](docs/shiny-hunting.md) | How a hunt works, the odds, and why it is the same as hunting by hand |
| [Hunt analysis](docs/hunt-analysis.md) | Every hunt so far, with charts |
| [The mathematics](docs/mathematics.md) | How even the dice are, what a hunt proves, and what wins the early fights |
| [Save protection](docs/save-safety.md) | How saves and cartridges are kept safe, and the limits |
| [Product design](DESIGN.md) | The experience, the hunting principle, and who owns which decision |
| [Let's Play plan](docs/lets-play.md) and [roads](docs/roads.md) | The next big goal, not built yet: the app plays a whole game by brute force, and you watch |
| [Specification](docs/specification.md) | Acceptance requirements |
| [Roadmap](ROADMAP.md) | Priorities, dependencies, and acceptance gates |
| [Architecture](docs/architecture.md) | Game state, local decisions and models, controls, and saves |
| [Compatibility](docs/compatibility.md) | Operating systems, hardware, official games, and fan games |
| [Language and stack](docs/stack-decision.md) | Rust, the native interface, and dependency policy |
| [Research](docs/research.md) | Dated findings and primary sources |
| [Backend continuity](docs/backend-continuity.md) | The pinned mGBA engine and alternatives |
| [Gen1Recomp](docs/gen1recomp.md) and [prototype review](docs/legacy-review.md) | A planned 3D picture, and a historical track |

Engineering instructions for people and agents are in [AGENTS.md](AGENTS.md). Contribution rules are in [CONTRIBUTING.md](CONTRIBUTING.md), and vulnerability reporting is in [SECURITY.md](SECURITY.md). Development is hosted in the [public repository](https://github.com/pueo-labs/pokebrute).

## License and scope

PokéBrute's original code and documentation are licensed under [Apache 2.0](LICENSE). Dependencies keep their own licenses; see [third-party notices](THIRD_PARTY_NOTICES.md). PokéBrute is an unofficial, non-commercial hobby project with no monetization and is not affiliated with, endorsed by, or sponsored by Nintendo, The Pokémon Company, Game Freak, or Creatures. Pokémon and related names belong to their respective rights holders.

No ROMs, BIOSes, firmware, game assets, keys, or personal saves are included, and there is no DRM circumvention or linking to ROM sites. None of those materials, nor ROM requests, links to pirated files, or copyrighted game frames, are accepted in issues, pull requests, or security reports; offending posts will be removed (see [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md)). All public and committed screenshots omit copyrighted game frames and use synthetic or sample data only. This README is not legal advice and promises no legal immunity. Users are solely responsible for using game files they have lawfully obtained and are authorized to use, and for complying with the law and license terms where they live; owning a cartridge does not by itself permit every kind of copying or distribution. The software is provided as is, without a warranty of save recovery, cartridge compatibility, or any gameplay result. Keep your own backups before importing, experimenting, or writing to a cartridge.

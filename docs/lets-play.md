# The Let's Play plan

Written 2026-12-24. This is a plan. Nothing in it is built unless it says so. Numbers marked estimate were worked out on paper from earlier measurements.

## The goal

Choose a game, press one button, and watch the app brute-force its way through it: hunt the best starter, play on, fan out into parallel games at the hard parts, keep the best few, and go on to the credits. At the end there is one recording from power-on that anyone with the same ROM can replay.

The show is the app's main screen. The single tools (starter search, wild hunt, library, cartridge, export) sit in a menu. The player can take the controller at any time.

The first target is Episode 1: Crystal from the starter to the second badge. The scripted co-player already reaches it from the command line with all three starters.

## What stays fixed

- Earned by play. No stat, RNG, or save edits, no seed tables, and no wait chosen because its result is known.
- Saves never merge. The winner is one whole run, not the best parts of several.
- Nothing is paid for and nothing leaves the machine. A model is optional and runs on the player's own hardware.
- No find and no run worth keeping is ever lost.
- We build it ourselves where we can. The skills, run engine, battle plans, world map, replay, grid, and show are our own code on what the app already uses. A new dependency needs a reason written down and the owner's yes.
- The screen says what is true: replay or live, how many tries, and who chose.

## How it works

1. **Code plays, a chooser chooses.** Walking, menus, and battles are code. At perhaps 10 to 20 moments in Episode 1 (estimate), code offers two to eight options that are possible now, and a script, a player, or later a model picks one.
2. **Every ability is a skill.** It has typed inputs, a check that runs first, a success check on a fresh reading, and a cost. "Perfect", "shiny", and "no faints" are targets on ordinary skills.
3. **Fan out before the risk.** Copies start at the gym door, healed, not at the last badge. They start where this starter wins its first try less than about 80 percent of the time, not at every gym. In 30 recorded runs that is Falkner and Bugsy for Chikorita, the first rival and the rival in Azalea for Cyndaquil, and Bugsy and the rival in Azalea for Totodile ([the mathematics](mathematics.md#5-the-early-walls)). Each copy has its own wait and settings, written down before it plays.
4. **Compare at a safe point.** After a heal, standing still, at a fact the game records and does not take back: a badge, an event flag, a key item.
5. **Rank finished runs by** no losses, then rare finds, then strong stats, then time.
6. **Keep a mix, not only the top.** The proposal is eight places: three by rank, two best prepared for the next gym, the fastest without a loss, the best from another starting run, and one drawn by a number fixed in advance. Runs with a rare find are held outside the eight. Dropped means no more copies, not deleted.
7. **One recording.** Each piece stores its parent and its inputs. The winner's pieces join from power-on, and `verify` replays them with a check at every milestone.
8. **Work runs ahead, the screen replays.** An average perfect Crystal hunt takes about 43 seconds, and a run past badge 2 took about two and a half minutes for more than two hours of play. The screen plays labelled recordings, at normal speed unless the viewer picks another.

By estimate Episode 1 takes 20 to 30 minutes of work on the development laptop and gives a recording of about 90 minutes at normal speed.

## What the show is like

Decided by the owner on 2026-12-24 after trying the mockup. None of it is in the app yet.

- **The hunt has two views,** a map of dots and a wall of games, with a switch. The map comes first. The hunt itself runs as fast as the machine allows.
- **A perfect or shiny find is a celebration,** with effects and sound.
- **The name is asked before the hunt starts.** Left empty, the game's own name is used. It can be changed when the starter is found. After that only the Name Rater in Goldenrod can change it, as in the game.
- **The replay plays at 1x by default.** Other speeds are a choice. At any speed but 1x, and across any cut, the screen says so and shows the real game time.
- **The run looks after itself on screen:** it levels up, heals, and buys supplies, and the viewer sees why.
- **It should be fun to watch,** like a good stream: effects on hits, knockouts, levels, and badges, commentary, and a pick-your-winner moment when runs fan out. Effects and sound can be turned down.
- **Only T takes over the controller.**

## What could prove the plan wrong

These come first because each can change what is built.

| Question | Test | If it fails |
| --- | --- | --- |
| Does a run joined from pieces replay? | [#142](https://github.com/pueo-labs/pokebrute/issues/142) 20 of 20 replays match | Runs must be played in one piece, so no tree |
| Do copies really differ? | [#143](https://github.com/pueo-labs/pokebrute/issues/143) 95 of 96 battles differ at Falkner | Copies need more than a different wait |
| Can a perfect starter be found without a long wait? | [#144](https://github.com/pueo-labs/pokebrute/issues/144) 95 percent of fair variety from short waits | The recording starts with about 18 minutes of standing still, or skips it with a label |
| Is a tree better than whole runs? | [#145](https://github.com/pueo-labs/pokebrute/issues/145) Eight contests of one champion each, at equal cost, fixed in advance. The tree must win seven ([why not count clean runs](mathematics.md#4-the-best-of-many-runs)) | Episode 1 ships as the best of 48 whole runs |
| Does a better battle script help? | [#149](https://github.com/pueo-labs/pokebrute/issues/149) 25 points more wins, first against the rival in Azalea, where the model expects the most | Fix the move choice directly and train more |
| Does a model add anything? | [#168](https://github.com/pueo-labs/pokebrute/issues/168), [#170](https://github.com/pueo-labs/pokebrute/issues/170) It beats random plans by 10 points | No model in play. Commentary may stay |

### Measured so far

On 2026-12-24, with the real Crystal ROM on one laptop. The tests are not in the repository yet, so all three issues stay open.

- **Joined runs (#142): 20 of 20 match.** Each was played in three pieces by three processes, joined, and replayed from power-on. The engine state and save were equal byte for byte at all 60 joints. The runs were 24 to 33 minutes long. A run's session taking over a checkpoint from a branch is still to build.
- **Copies (#143): no two of 96 were the same, but the bar as written was missed.** 92 had a different order of hits, and the bar was 95. The four pairs that matched differed in length. The bar should compare both, and be tried again at Bugsy. All 96 won, with 9 to 38 HP left, which counts 2 HP gained from the last level. They are copies of one Quilava, so they say nothing about another starter.
- **Short waits (#144): passes when the wait is early.** Waits of up to about one second in the bedroom and up to one more before the roll gave 3,969 different starters out of 4,096. Fair dice give about 3,971. Waits near the roll alone gave 1,829 or fewer, because equal totals meet the same dice. A perfect starter takes about 65,000 tries, so its waits would be longer than two seconds. Up to 256 frames at each place would be 8.5 seconds in all (estimate), and the search does not do this yet.

## The work

S is one focused change, M a few, and L many with new tests. No dates are given.

### Episode 1: Crystal to badge 2

Prove the parts, then one episode.

| Issue | Work | Size | Needs |
| --- | --- | --- | --- |
| [#138](https://github.com/pueo-labs/pokebrute/issues/138) | Say that Crystal co-play exists (done) | S | nothing |
| [#139](https://github.com/pueo-labs/pokebrute/issues/139) | Let Crystal's roads stop at each step, count every loss, and record from power-on | M | nothing |
| [#140](https://github.com/pueo-labs/pokebrute/issues/140) | Give each ability a typed skill: what it needs, what it did, and what it cost | M | #139 |
| [#141](https://github.com/pueo-labs/pokebrute/issues/141) | Offer only what is possible now, and let a script choose | M | #140 |
| [#142](https://github.com/pueo-labs/pokebrute/issues/142) | Prove that a run joined from pieces replays from power-on | M | #139 |
| [#143](https://github.com/pueo-labs/pokebrute/issues/143) | Check that copies of a run really play differently | S | #139 |
| [#144](https://github.com/pueo-labs/pokebrute/issues/144) | Find a perfect starter without 18 minutes of standing still | S | nothing |
| [#145](https://github.com/pueo-labs/pokebrute/issues/145) | Compare 48 whole runs with a tree of runs, before building the tree | M | #142, #143, #144 |
| [#146](https://github.com/pueo-labs/pokebrute/issues/146) | Fan out, keep the best few, and never lose a run worth keeping | L | #145 |
| [#147](https://github.com/pueo-labs/pokebrute/issues/147) | Give a finished run one proof, checked at every milestone | M | #142 |
| [#148](https://github.com/pueo-labs/pokebrute/issues/148) | Hold a shiny met on the road instead of ending the run | M | #146 |
| [#149](https://github.com/pueo-labs/pokebrute/issues/149) | Teach the co-player to fight, and measure it against the rival in Azalea and Bugsy | M | #140, #143 |
| [#150](https://github.com/pueo-labs/pokebrute/issues/150) | Notice when a run is stuck, and get it out | M | #141 |

### The Let's Play screen

The mockup first. The starter hunt is worth shipping alone.

| Issue | Work | Size | Needs |
| --- | --- | --- | --- |
| [#151](https://github.com/pueo-labs/pokebrute/issues/151) | Make a clickable mockup of the Let's Play screen | S | nothing |
| [#152](https://github.com/pueo-labs/pokebrute/issues/152) | Play a recording in the window, with picture, sound, pause, and speed | M | nothing |
| [#153](https://github.com/pueo-labs/pokebrute/issues/153) | Draw many game screens as one image | S | nothing |
| [#154](https://github.com/pueo-labs/pokebrute/issues/154) | Make the starter hunt a show | M | #151, #152, #153 |
| [#155](https://github.com/pueo-labs/pokebrute/issues/155) | Play Crystal's story in the window | L | #140, #152, #151 |
| [#156](https://github.com/pueo-labs/pokebrute/issues/156) | Take over here: play on from the moment on screen | M | #152 |
| [#157](https://github.com/pueo-labs/pokebrute/issues/157) | Show the fan-out, the choice, and the family tree of runs | L | #145, #155, #153 |
| [#158](https://github.com/pueo-labs/pokebrute/issues/158) | Open on Let's Play, and move the tools into a menu | M | #155, #154 |
| [#159](https://github.com/pueo-labs/pokebrute/issues/159) | A clean window for recording, and a limit on flashing | M | #157 |

### Crystal to the credits

40 milestones: 25 to the Hall of Fame and 15 more to Red.

| Issue | Work | Size | Needs |
| --- | --- | --- | --- |
| [#160](https://github.com/pueo-labs/pokebrute/issues/160) | Read every Crystal story fact, badge, and pocket | S | nothing |
| [#161](https://github.com/pueo-labs/pokebrute/issues/161) | Walk anywhere: a map of the world read from the player's own ROM | L | #160 |
| [#162](https://github.com/pueo-labs/pokebrute/issues/162) | Answer the game's questions by name | M | #160 |
| [#163](https://github.com/pueo-labs/pokebrute/issues/163) | Fight with items, switches, cures, and new moves | L | #149, #160 |
| [#164](https://github.com/pueo-labs/pokebrute/issues/164) | Shop, look after the team, and meet the fixed encounters | M | #161, #162, #163 |
| [#165](https://github.com/pueo-labs/pokebrute/issues/165) | Surf, push boulders, slide on ice, and climb waterfalls | L | #161, #164 |
| [#166](https://github.com/pueo-labs/pokebrute/issues/166) | Reach the Hall of Fame: Episode 2 and on | L | #165, #146 |
| [#167](https://github.com/pueo-labs/pokebrute/issues/167) | Go on to Red | L | #166 |

### A local model that plans

Each step has to be earned by measurement.

| Issue | Work | Size | Needs |
| --- | --- | --- | --- |
| [#168](https://github.com/pueo-labs/pokebrute/issues/168) | Build a table of real decisions, each played out many times | M | #141, #149 |
| [#169](https://github.com/pueo-labs/pokebrute/issues/169) | Measure a local model beside twelve games | S | nothing |
| [#170](https://github.com/pueo-labs/pokebrute/issues/170) | Let a model write battle and team plans, and let play decide | M | #149, #169 |
| [#171](https://github.com/pueo-labs/pokebrute/issues/171) | Let a model choose, if it beats the script | S | #168, #169, #141 |

### LeafGreen and Emerald

After Crystal reaches the credits, so the shared skills are proven once.

| Issue | Work | Size | Needs |
| --- | --- | --- | --- |
| [#172](https://github.com/pueo-labs/pokebrute/issues/172) | Read LeafGreen while it plays, and fight its battles | L | #166 |
| [#173](https://github.com/pueo-labs/pokebrute/issues/173) | Play LeafGreen to the credits | L | #172 |
| [#174](https://github.com/pueo-labs/pokebrute/issues/174) | Play Emerald to the credits | L | #173 |

### A better-looking picture

[Gen1Recomp](gen1recomp.md) recreates these games and can show them in 3D. The real game still plays in mGBA, with its own dice and saves: only the picture changes. It is optional, and the player installs it.

| Issue | Work | Size | Needs |
| --- | --- | --- | --- |
| [#187](https://github.com/pueo-labs/pokebrute/issues/187) | Connect to Gen1Recomp: a small mod that listens to the app | S | nothing |
| [#188](https://github.com/pueo-labs/pokebrute/issues/188) | Show the real game's walk in Gen1Recomp's 3D world | M | #187, #152 |
| [#189](https://github.com/pueo-labs/pokebrute/issues/189) | Show battles, menus, and text in the better picture | L | #188 |
| [#190](https://github.com/pueo-labs/pokebrute/issues/190) | Choose the picture in Let's Play: original or 3D | M | #188, #155 |
| [#191](https://github.com/pueo-labs/pokebrute/issues/191) | Play Gen1Recomp itself as its own game | L | #187, #140, #141 |
| [#192](https://github.com/pueo-labs/pokebrute/issues/192) | Compare with a 3D view of our own | S | #188, #161 |

### Order

1. Done on 2026-12-25: the parallel wild hunts ([#113](https://github.com/pueo-labs/pokebrute/issues/113)). The tree uses their file handling and locks.
2. The mockup and the roads work, side by side. They do not depend on each other.
3. The three tests that can sink the plan: joined runs, copies that differ, short waits.
4. The starter hunt as a show. It needs none of the run engine and can ship alone.
5. Whole runs against a tree, then the battle work.
6. Episode 1 in the window. Only then does the app open on it.
7. The rest of Crystal, then LeafGreen, then Emerald. The [roads](roads.md) list every milestone.

The better picture runs beside this. Its connection test (#187) needs nothing and can come early. The 3D walk needs a recording that plays in the window (#152).

The model work starts once there is a table of real decisions to judge it by.

## A local model

The five parts of this research agree on where a model helps.

- **Say.** Commentary from facts the app supplies, with fixed sentences as the fallback. It presses nothing.
- **Propose.** Before a gym it writes a few battle or team plans in a small checked file. Copies play each plan many times, beside as many plans made at random. The best one is used.
- **Choose.** It picks an option live. It must first run in shadow and beat both the script and a random choice.

Episode 1 needs no model. The recorded runs already reach the second badge, and the battle script is the weak part: it ignores HP, levels, and knockouts.

Published speeds on the laptop's graphics suggest 70 to 85 seconds for a plan from a 26B model, which is fine between batches and too slow for live choices. Nobody has published how a model runs beside twelve emulators, so nothing is promised until it is measured.

These three permissions differ from the rule in the [roadmap](../ROADMAP.md), which keeps every model in shadow until it beats the script. The owner decides whether to change it.

## What stays outside

The app must work fully without any of these. None is bundled, downloaded for the player, or linked in.

| Program | For | Without it |
| --- | --- | --- |
| A model server the player runs, such as llama.cpp or Ollama | The optional model | The script plays |
| ffmpeg, if the player has it | Turning a recording into a video file | The recording still plays in the app |
| OBS, if the player uses it | Capturing the window | Nothing changes |
| Gen1Recomp, if the player has it | A 3D picture of the run, and a game of its own | The original screen is shown |

Battle plans use the JSON the app already reads and writes. The world map is read by our own code from the player's ROM.

## Words we use

| Say | Do not say |
| --- | --- |
| The best run this search found, out of N | The luckiest run possible |
| Tool-assisted: N copies were played from saved states | Beat the game first try |
| At Falkner, 37 of 96 copies won without a loss | A 1 in 40,000 run |
| Replayed from power-on on this ROM and engine; every milestone matched | Verified real |

"Luckiest run found" is fine as a title when the first row stands under it.

## For the owner to decide

The plan assumes the answer given here until the owner says otherwise.

| Question | Assumed |
| --- | --- |
| Does one faint rank below a clean run, even with a shiny? | Yes, no losses first |
| Do strong stats mean DVs only, not levels? | Yes, or the search is rewarded for grinding |
| Does losing the first rival battle count, though the game goes on? | Yes |
| May a run finish with a loss? | Yes, and the screen says so |
| May the chooser know hidden values, such as a wild Pokemon's DVs? | No, only what a player could know. Hunts still read them |
| May the show go on by itself after a find? | Yes, after 15 seconds. The find is already safe |
| Is streaming in public a goal? | Not assumed. Nintendo's guidelines object to content that features software it has not licensed |
| May a model propose plans before it has beaten the script? | Not until the owner agrees |

## What will not work

- A local model reasoning its way through every step on this laptop.
- More copies as the cure for a weak team. If one copy in twenty is clean, 96 copies give eight clean ones about one time in ten. Train more.
- Longer hand-written roads. The credits need a walker that can plan across maps.
- Sixteen live hunt workers on screen as the show. Video costs a worker 20 to 33 percent of its speed, and the pictures are near-identical text boxes.
- Counting on a wild shiny in Episode 1. One run meets 50 to 190 wild Pokemon up to the second badge, so 0.6 to 2.3 percent of runs would meet one.
- A run that goes on across an engine update. Saved states open only in the exact build, so a side save is kept at each badge.

## Where the ideas come from

Read as code or full text unless noted. No code is copied from any of them.

| Source | What we take | License |
| --- | --- | --- |
| [open-red](https://github.com/Hugh-ONeill/open-red): reports one untouched finish of Red by a 31B model at home, in 33.9 hours | Show the chooser the truth, never press buttons with a model, a battle policy written once | MIT |
| [pokemon-red-completion-agent](https://github.com/PeteAndrews1289/pokemon-red-completion-agent): reports finishing Red with no language model at run time | Typed goals, reasons, and a separate check of success | MIT |
| [gpt-play-pokemon-firered](https://github.com/Clad3815/gpt-play-pokemon-firered) | Ideas only | CC BY-NC |
| [PokeRL](https://drubinstein.github.io/pokerl/): beat Red with a small trained network and some simplifications | A search that produces a solution, not a player | None found |
| [PokeAgent Challenge](https://arxiv.org/abs/2603.15563): the fastest entry used scripts written by a model, then trained on them | Scripts first, search and small models for battles | Paper |
| [Continual Harness](https://arxiv.org/abs/2605.09998) | A caution: a small model that rewrote its own tools did worse | Paper |
| [Go-Explore](https://arxiv.org/abs/1901.10995): go back to a promising state, then explore | The archive, and never giving up on a state for good | Non-commercial, so the idea only |
| [Diverse beam search](https://arxiv.org/abs/1610.02424) (abstract) | Places reserved for different runs | Paper |
| [TASVideos rules](https://tasvideos.org/MovieRules) | Recordings start at power-on, and tool-assisted runs say so | Page |
| [pokecrystal](https://github.com/pret/pokecrystal), pokefirered, pokeemerald | Facts such as addresses and event numbers | None found, so facts only |

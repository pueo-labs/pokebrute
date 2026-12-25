# The mathematics of PokeBrute

Why do these games feel lucky, what does a hunt really prove, and which copy of a run deserves to go on? This page answers with the games' own code, 2.3 million real rolls, and 30 recorded runs. It was written for people who love these games first and the maths second.

Every claim carries one of four marks:

- **Exact**: derived, and counted over every case by a program.
- **Measured**: seen in the real game, in the emulator.
- **Model**: simulated from the published rules. Not yet played.
- **Open**: nobody here knows.

The work was done in four parts, and a fifth pass recomputed the main results with separate programs. Where they disagreed, this page gives the settled figure. The issue is #184, and nothing here adds prediction, seed tables, or number manipulation to the app.

## In short

1. **Crystal's dice stutter.** The two bytes that make a starter's stats come up equal about 1.73 times as often as even dice give (measured, one save). That makes the shiny with 10 in everything about 1 in 37,800 instead of 1 in 65,536, and any shiny about 1 in 7,530 instead of 1 in 8,192 (computed from the byte counts; the shiny count itself cannot tell yet).
2. **A shiny starter in Crystal is always a boy.** Female needs an Attack value of 0 or 1. Shiny needs at least 2.
3. **LeafGreen has six perfect starters.** Among 4,294,967,296 states of its generator, six give 31 in every stat: three Modest, one Timid, one Calm, one Docile.
4. **A save decides its own luck.** From one save, the same wait always gives the same Pokemon. Searching it again is a replay, not a second chance.
5. **A potion beats a perfect roll.** In the early fights a good roll is worth about one level, and a Super Potion with a Berry two to four. Healing before Falkner may matter more than training (model).
6. **Luck climbs like a staircase.** Keeping the best copy at each of 25 milestones gains five times as much as picking the best of as many whole runs (exact for equal, independent stages whose luck adds up).

## 1. Crystal's dice

### The routine

Crystal keeps two bytes of randomness. Each call adds a fast hardware clock, D, to the first and subtracts it from the second:

    A = A + D + carry
    S = S - D - carry

The second byte is the result. A starter calls it twice in a row: the first byte is Attack and Defense, the next is Speed and Special. So

    first byte - second byte = D + c

where c is the carry out of the second addition. The bytes are equal when D + c is 0: either D = 0 with no carry, or D = 255 with a carry, which wraps around to 0. Every difference has two such ways, but the carry is likelier the larger D is. For most differences the two chances add up to one full share. At D = 0 there is almost never a carry, and at D = 255 almost always, so equal bytes get nearly two shares. **Two doors lead to doubles, and both stand open.**

Counted over all 2^30 cases, with 11 machine cycles between the routine's two clock readings and no interrupt between them, equal bytes should come up 1.826 times as often as with even dice (exact for that model, averaged over random starts). Each byte on its own stays even, which is why checking each stat separately never showed this.

### The test

The prediction and its pass marks were [written down first](https://github.com/pueo-labs/pokebrute/issues/184). Then the real game rolled 2,097,152 new Cyndaquils: 1,024 different arrivals in the lab, with 2,048 waits each. Nothing was read before the last one was in.

| Count | Even dice | Predicted | Seen | |
| --- | --- | --- | --- | --- |
| Equal bytes | 8,192 | 14,957 | **14,207** | Even dice rejected. So is the predicted size |
| 10/10/10/10 | 32 | 58 | **54** | The pass mark was 45 |
| The other seven shinies | 224 | 223 | **223** | |
| Any shiny | 256 | 281.5 | **277** | Too close to tell apart |

The favour is real, and in this save its size is **1.73, range 1.68 to 1.79** (95 percent), not 1.83. The range groups rolls by total wait, because they are not independent. That grouping was chosen after the data, and it is the cautious one: the planned grouping, by arrival, gives 1.71 to 1.76. An earlier 208,226 rolls gave 1.70, range 1.52 to 1.89. The missing part sits one step away: equal, or one apart, come up 2.990 times as often as even dice together, where 2.996 was predicted. Only the split between them is off, as if the two clock readings were about 17 cycles apart and not 11. A likely cause is in the game's code: an interrupt at the end of each visible screen line takes about 27 cycles, and sometimes it falls between the two readings. In a simulation with random timing it lowers 1.826 to 1.78, so it explains part of the gap. The rest is open.

What follows (computed from those byte counts, not counted directly):

| Crystal | Even dice | Crystal's dice |
| --- | --- | --- |
| Any shiny | 1 in 8,192 | about 1 in 7,530 |
| 10/10/10/10 | 1 in 65,536 | about 1 in 37,800 |
| 15/10/10/10, the app's default target | 1 in 65,536 | about 1 in 65,800 |

The app goes on printing the usual odds for even dice. All of these rolls come from one emulator, and the big sample from one save. To see the shiny rate itself, and not its cause, would take about 12 million rolls over many saves.

Red, Blue, and Yellow use the other byte of the same routine. There the extra weight falls on differences of 1 and 2 (measured, 1.48 and 1.56 times over 183,800 rolls). No shiny and no perfect roll has such a difference, so nobody gains.

### Why hunts repeated themselves

Older pages here said that Crystal favours some combinations, because hunts met the same one twice too often. The count was right and the reading was wrong. If dice favour a face, two hunts from different saves favour the same one. They do not: five Crystal hunts share 228,247 equal pairs, and even dice give 228,045 (measured).

What repeats is the moment:

- **Our own rhythm.** The first search pressed a button every 16 frames. Waiting 16 frames longer sometimes saved one press, so two attempts met the same moment of the same game. The first Cyndaquil hunt has 114 equal pairs at most 64 waits apart, where even dice give 9.5. The search in use since 2026-12-23 does not do this.
- **The clock's carousel.** The clock is a 16-bit counter of cycles, and a frame is 70,224 of them. The two share a factor of 16, so the clock is back at the same point of a frame after 65,536 / 16 = 4,096 frames, 68.6 seconds. The resumed Bulbasaur hunt has 257 equal pairs at multiples of 4,096 waits, where even dice give 0.3. The return is common, not certain: some hunts show no such pairs.

`hunt-stats` counts both kinds of pair next to what even dice give.

### Special cases

All exact for even dice.

| Case | Odds |
| --- | --- |
| A female Crystal starter | 1 in 8 |
| A shiny female Crystal starter | never |
| A shiny Unown | only the letters I and V |
| The Odd Egg | 14.0 percent shiny |
| An egg from a shiny parent that passes on its values | 1 in 64 |

## 2. LeafGreen's dice

LeafGreen has one 32-bit number that visits all 4,294,967,296 values in a fixed order. A Pokemon's personality and stats come from four steps in a row. All 46,943 starters rolled here follow that rule (measured).

So everything can be counted (exact):

- **Every mix of six stats exists**, but only six states give 31 in all six (for the usual order of the rolls, which all 46,943 starters had). An Adamant Charmander with six perfect stats never comes from that order.
- **30 percent of personalities never occur.**
- **A shiny perfect starter exists for 3 trainers in 8,192**, two Pokemon each. For everyone else there is none, however long they wait.

In LeafGreen shininess has nothing to do with strength. In Crystal shininess *is* the stats. That is the deepest difference between the two hunts.

## 3. What a hunt proves

**What is random.** Not the wait: from one save, each wait gives a fixed result. The save is the random part. "1 in 65,536" is a statement about saves. One new Yellow game shows it well: everyone who starts it the way this app does meets a perfect Pikachu at wait 124.

**Luck.** The chance of a hit by try n is `1 - (1 - p)^n`. A lovely identity checks it: average that over all 65,536 possible targets and you get the number of different results seen, divided by 65,536. A hunt measures its own luck. Across eleven real streams the two agree within 0.55 points.

**Waiting.** For odds of 1 in N, half of all hunts are done by 0.69 N. The share still waiting:

| Tries | 1x the odds | 2x | 3x | 4x | 5x |
| --- | --- | --- | --- | --- | --- |
| Still waiting | 37% | 14% | 5% | 1.8% | 0.7% |

The next try is worth exactly what the first one was. In real roulette play, bets against a streak rose from half to 85 percent after six in a row. Viewers will feel that a shiny is due, so the show must never say so.

**Traps.**

- One find in N tries is not a rate of 1/N. Hunts stop at a find, and that guess is 9 to 11 times too high on average.
- Watching a fairness score live and stopping when it looks odd gives a false alarm in half of all fair hunts.
- Zero losses in 96 is not zero risk. It says less than about 4 percent, for that save.
- Nine published hunts are eight: the shiny Cyndaquil hunt is the first 9,750 tries of the perfect one.

## 4. The best of many runs

**When a tree beats whole runs.** Say stage i costs c and goes well with chance p. Replaying whole runs until one is clean costs the sum of `c_i / (p_i p_(i+1) ... p_m)`. Going on from a kept state costs the sum of `c_i / p_i`. The second is never larger. The gain comes only from stages that fail, so split where the chance of a clean result is below about 80 percent.

**How many copies.** For one clean copy with 95 percent certainty, about 3 / p: 29 copies at 10 percent, 14 at 20, 6 at 40. Take them from several parents. Copies of one parent share its fate.

**The staircase.** Keep the best of N at each of m equal stages, and luck adds up m times. Pick once among N whole runs, and it adds up only like the square root of m. At equal cost the tree gains sqrt(m): 1.7 times for three stages, 5 times for 25.

**How lucky is the luckiest run?** Count luck in bits: a run with b bits is one that honest dice give 1 time in 2^b. Then subtract what the search was worth. For n copies a layer, K kept, and m layers, that price is `log2(n) + (m - 1) log2(n / K)`. What is left over is real surprise, and a surplus of s bits has a chance of at most 2^-s. That holds only if the dice counted, the layers, and the copies are all fixed before play. In 200,000 simulated trees of each of four shapes the bound was never passed. Dividing by the number of copies instead is wrong every time.

**A fair contest between a tree and whole runs.** One tree is one sample, however many leaves it has. Give both sides the same number of frames, let each hand in one champion, and do that eight times. The tree must win seven. A coin does that 3.5 percent of the time. A tree that truly wins 90 percent passes 81 percent of the time.

## 5. The early walls

Thirty recorded runs to Headbutt lost 153 battles (measured). Where depends on the starter:

| First try won | Chikorita | Cyndaquil | Totodile |
| --- | --- | --- | --- |
| First rival | 9 of 10 | 2 of 10 | 9 of 10 |
| Falkner | 1 of 10 | 10 of 10 | 10 of 10 |
| Bugsy | 0 of 10 | 10 of 10 | 4 of 10 |
| Rival in Azalea | 9 of 10 | 1 of 10 | 4 of 10 |

**The rival in Azalea.** Quilava won 10 of 66 tries. It used Tackle on Croconaw 289 times out of 289, because the co-player scores a move without looking at the stats, and Croconaw's Defense is high. The chance to win, by level:

| Quilava (model) | Tackle, as now | Best expected damage | Two Smokescreens first | Super Potion and Berry, Tackle |
| --- | --- | --- | --- | --- |
| Level 21 | 9% | 17% | 36% | 77% |
| Level 22 | 16% | 30% | 46% | 86% |
| Level 23 | 41% | 61% | 64% | 94% |
| Level 24 | 66% | 79% | 76% | 97% |

The first column predicts 10.9 wins for the 66 recorded tries, and play gave 10. The others have not been played.

**Chikorita at Falkner.** It lost 9 of 9 at level 14 and won 9 of 9 at level 16. It looks like a matter of level. At 16 it had also evolved into Bayleef, and the gym's trainers were already beaten. And at 14 the road went from those trainers straight to Falkner, so Chikorita arrived hurt. At 16 it came back with full health. The model gives level 14 a 63 percent chance at full health and 4 percent at half.

**Chikorita at Bugsy.** Scyther's Fury Cutter doubles with each hit, 10, 20, 40, 80, 160, so healing only feeds it. A Geodude from Union Cave, on the way there, beats Scyther alone 84 to 93 percent of the time at level 11, and better than 99 percent at level 15 (model). A level 15 Geodude is nine levels below the level 24 Bayleef that wins about one time in five (model).

**One Growl is genius and two are a blunder.** For a level 14 Chikorita against Falkner, one Growl lifts 59 percent to 71, and always using a second drops it to 42 (model). Damage is rounded down: the first Growl cuts Gust from 12 to 8, the second leaves it at 8.

**What a perfect roll is worth.** The best shiny, 15/10/10/10, gives up about 4 percent of the stats of 15 in everything: 6 to 8 points at level 14, 54 at level 100. In these fights that is half a level to one level. It is hunted because it is beautiful.

### What the co-player should learn, in order

1. Choose moves by expected damage from the real stats.
2. Heal between a gym's trainers and its leader.
3. Buy Super Potions and hold a Berry. The largest gain, and the most new code.
4. Train to a level set for the starter and the fight, not one level for all.
5. Smokescreen twice, for that rival below level 24 only.
6. Bring a Geodude for Scyther, once it can switch.

Training two levels after each loss to that rival is *not* on the list. It costs about 122,000 frames, and trying again costs about 37,000 (model). A lost try also trains faster than the grass does.

## 6. Why anyone cares

One hunter spent five years on a shiny Mewtwo, by hand, and would not manipulate the numbers because it seemed like cheating ([Kotaku](https://kotaku.com/one-mans-five-year-quest-to-find-a-shiny-pokemon-1603763304)). A machine that finds one in seconds takes that story away. It must not pretend otherwise.

But it can keep what mattered there: the roll is the game's own, nothing is written in, and the odds are paid in full. And it adds something no player has had. Everyone can show their one shiny. This can show the thousands that were not.

## Open questions

- Whether the screen-line interrupt explains all of the 17 cycles. Logging the clock readings in the emulator would settle it.
- The shiny rate itself, counted over about 12 million rolls from many saves.
- Gold and Silver, wild Pokemon, and a real console. Nothing here has checked them.
- Every line marked model. First on the list: better moves at the rival (130 to 210 copies a side), then potions there, and Falkner with and without a heal (36 a side each).
- Who first worked out the hidden stats and the shiny rule. The earliest dated source found is a [fan guide begun in September 2001](https://www.oocities.org/thelegendarydogs/faqs/all/genes/genesfaq.htm).

## Sources

**Game code, by [pret](https://github.com/pret):** Crystal's [random routine](https://github.com/pret/pokecrystal/blob/master/home/random.asm), [frame interrupt](https://github.com/pret/pokecrystal/blob/master/home/vblank.asm), and [starter stats](https://github.com/pret/pokecrystal/blob/master/engine/pokemon/move_mon.asm); the same files of [Red](https://github.com/pret/pokered) and [Yellow](https://github.com/pret/pokeyellow); [FireRed and LeafGreen](https://github.com/pret/pokefirered).

**Community:** [TASVideos on Generation 2](https://tasvideos.org/GameResources/GB/PokemonGen2); [The Cave of Dragonflies on Generation 1's dice](https://www.dragonflycave.com/mechanics/gen-i-rng/), which describes the carry but calls the next number evenly likely. A short search found no earlier statement of the doubled carry. That does not prove that it is new.

**Research, read in the parts used:**

- Aldous and Vazirani, ["Go with the winners" algorithms](https://www.cs.berkeley.edu/%7Evazirani/pubs/winners.pdf): keeping the survivors beats starting over.
- Paninski, [testing evenness by coincidences](https://sites.stat.columbia.edu/liam/research/pubs/sparse-unif-test.pdf).
- Croson and Sundali, [streaks and bets in real casinos](https://www.stat.berkeley.edu/~aldous/157/Papers/croson.pdf).
- Ferguson, [optimal stopping](https://www.math.ucla.edu/~tom/Stopping/sr4.pdf).
- The [report on a disputed Minecraft record](https://mcspeedrun.com/dream.pdf): how to judge luck after someone went looking for it.
- Aloupis and others, [classic Nintendo games are hard](https://arxiv.org/abs/1203.1895): a general Pokemon map can encode any puzzle.

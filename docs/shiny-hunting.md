# How PokeBrute hunts a shiny, with numbers

This page explains what a PokeBrute shiny hunt does, the math behind the odds, and what real hunts measured. Every number in the tables comes from a saved report and can be recomputed with `pokebrute hunt-stats --report FILE`. Every hunt so far, Gen 1 and Gen 2, perfect and shiny, is charted on the [hunt analysis](hunt-analysis.md) page.

## The method: the same thing a player does, many times at once

A player soft-resets for a shiny starter. They save before the choice, take the starter, check its stats, and reset if it is not shiny. The game decides the starter's DVs from its random number generator at the moment the starter is given. Crystal mixes the hardware divider into that generator every frame, so what the player gets depends on exactly when they pressed the buttons.

PokeBrute does the same, played by the real game in an emulator:

1. Load the player's own save at Elm's prompt, read from their cartridge with `pokebrute cart-dump`. Play on through the dialogue to the last button press before the game rolls the starter, and keep that moment.
2. Attempt `n` waits `n` frames there, then presses through the rest like a player would, and reads the starter's DVs from game memory. Two samples must agree.
3. Many workers run at once, each taking the next delay. Each attempt is still one complete, ordinary play of the game; nothing in memory is written.
4. When an attempt meets the target, that attempt is replayed and saved through the in-game Start menu, the save is exported, and the export is checked after a fresh boot.
5. `pokebrute cart-write` puts the save back on the cartridge, after a backup, and reads it back to confirm.

No value is edited into the save. The Pokemon in the exported save is the one the game itself gave at that moment of play. The same delay always gives the same DVs, so any result can be replayed and checked. A saved starter comes with a proof, the starting save and every button from power-on, and `pokebrute verify` plays it again and compares the result. [Proofs of a find](development.md#proofs-of-a-find) says what that shows and what it does not: not where the starting save came from, not how many attempts were made, and not that a person played it.

## The odds

Gen 2 stores four DVs (Attack, Defense, Speed, Special), each 0 to 15, so there are 65,536 combinations. HP's DV is derived from the other four. A Pokemon is shiny when Defense, Speed and Special are all 10 and Attack is one of 2, 3, 6, 7, 10, 11, 14 or 15: 8 of the 65,536 combinations, or 1 in 8,192.

| Target | `--target` | Odds | Expected attempts |
| --- | --- | --- | --- |
| The perfect shiny (Attack 15, HP 8), the default | `perfect` or `shiny:15,10,10,10` | 1 in 65,536 | 65,536 |
| Any shiny | `shiny` | 1 in 8,192 | 8,192 |
| Perfect DVs (never shiny) | `15,15,15,15` | 1 in 65,536 | 65,536 |

PokeBrute hunts for the perfect starter by default and keeps going until it finds it, even when that takes hours; `--target shiny` settles for any shiny. What perfect means depends on the game: in Crystal it is the best shiny, in Yellow (no shinies) it is 15 in all four DVs, and for the Odd Egg, whose only shiny is 2/10/10/10, it is that egg.

Gen 1 games show no shinies, but they roll the same four DVs, and the Time Capsule carries DVs unchanged into Gold, Silver, and Crystal, where the Gen 2 rule applies. So `--target shiny` and `--target shiny:15,10,10,10` work in Yellow too: they find a Pikachu that is shiny once traded to Gen 2.

A shiny's Defense, Speed and Special are fixed at 10, so no shiny has perfect DVs. The strongest shiny maximizes the only DV left free, Attack. A shiny target that asks for more than 10 in those three is refused, because it can never be met.

The attempt count to the first shiny follows a geometric distribution, so luck matters. With 1 in 8,192 odds, half of all hunts need more than 5,678 attempts, one in ten needs more than 18,862, and one in a hundred more than 37,724. `hunt-stats` reports `chance_by_then`, the share of fair hunts that would have found a shiny by the attempt this one did: 0.5 is average, lower is lucky.

## Measured hunts

Crystal 1.1 from the owner's cartridge, the pre-starter save read with `cart-dump`, on a Linux laptop (Ryzen 7 7840U, 16 threads) with 12 workers (`--admission fixed`), 2026-12-23.

| Starter | Target | Attempts | Time | Per second | Found at delay | Chance by then | DVs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Cyndaquil | shiny | 9,750 | 184 s | 53.0 | 9,740 | 0.70 | 2/10/10/10 |
| Chikorita | shiny | 3,545 | 46 s | 77.7 | 3,530 | 0.35 | 10/10/10/10 |
| Totodile | `shiny:15,10,10,10` | 16,659 | 228 s | 73.0 | 16,647 | 0.22 | 15/10/10/10 |

The Totodile hunt passed two ordinary shinies on the way, Attack 3 at attempt 6,096 and Attack 10 at 9,557, and kept going until the strongest one. Its chance-by-then is for the strongest shiny, whose odds are 1 in 65,536, so it was a lucky hunt: about one in 4.5 finds it that soon. Over the three hunts' 29,954 attempts the game rolled 5 shinies, against 3.7 expected. Attempts include the few in flight when the target was met. Delays count from 0, so the [hunt analysis](hunt-analysis.md), which counts attempts from 1, lists each find one higher. The rate depends on the host's load and power state: the Chikorita run had the machine to itself.

Every export was replayed from a fresh boot: the strongest Totodile's save reopened identically and decoded as a level 5 shiny Totodile with DVs 15/10/10/10. The Cyndaquil save was written to the cartridge with `cart-write`. `cart-verify` found 0 differing bytes, and a new `cart-dump` decoded the shiny Cyndaquil in the party.

### Against resetting by hand

A soft reset by hand, from reset through the title screen, Elm's dialogue and the stats screen, takes a player roughly 30 to 60 seconds (the owner's estimate, not a measurement). At 53 attempts per second, PokeBrute covers what a player would do in 1,600 to 3,200 seconds every second: about 26 to 53 minutes of resetting in each second of hunting. An average shiny, 8,192 attempts, is 68 to 137 hours of resetting by hand, and about 2.6 minutes here.

Each attempt is cheaper than a player's because a worker does not reboot the game. It keeps the pre-starter state in memory and waits only the extra frames to its next delay, so an attempt in the hunts above cost about 414 emulated frames (6.9 seconds of game time) instead of a full reset. Since 2026-12-23 the kept moment is the last press before the roll, and an attempt costs 5 to 16 frames: about 1,100 to 1,500 Crystal attempts per second on the Linux laptop. The hunts on this page were made before that. See [attempt cost](development.md#attempt-cost) for how that is done without changing any outcome.

### Yellow, for the Time Capsule

Yellow from a new game, 12 workers, target `shiny:15,10,10,10`: 51,576 attempts in 3,132 s (16.5 per second, slower than Crystal because Oak's Pikachu scene runs about 1,840 frames before the DVs are set). Four Pikachu had Gen 2 shiny DVs, at attempts 82 (10/10/10/10), 25,408 (2/10/10/10), 33,844 (14/10/10/10), and 51,559 (15/10/10/10, the target). That last one is shiny with the best possible Attack once traded to Gold, Silver, or Crystal. Expected for that many attempts: 6.3 shinies and 0.8 at Attack 15.

Yellow's dice look even: 35,681 distinct combinations, 15,895 repeats against 15,873 for fair dice (z 0.3), every DV's chi-square under the 5 percent line (13.5, 16.6, 17.7, 20.9), and no neighboring delays alike. Two things are uneven: which bytes follow each other, which favors no shiny and no perfect roll, and equal rolls up to 64 waits apart, 246 where fair dice give 50, because attempts met the same moment again ([the mathematics](mathematics.md)).

## Are the dice fair?

The hunt only finds what the game rolls, so the rolls themselves are worth checking. `hunt-stats` runs three checks:

- **Each DV on its own:** a chi-square test of its 16 values against an even spread (15 degrees of freedom; 25.0 is the 5 percent line).
- **Repeated combinations:** the number of attempts that gave a combination seen earlier, against what fair dice give for that many attempts, as a z score.
- **Neighboring delays:** delays `n` and `n + 1` that rolled the same DVs. Fair dice give about one in 65,536 neighbors; a stuck generator would give many.

| Hunt | Attack | Defense | Speed | Special | Repeats (fair dice) | z | Neighbor repeats |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Cyndaquil | 7.7 | 14.1 | 16.0 | 11.9 | 793 (691) | 4.3 | 0 |
| Chikorita | 19.9 | 8.6 | 9.4 | 11.0 | 119 (94) | 2.7 | 0 |
| Totodile | 23.7 | 14.8 | 33.1 | 17.3 | 2,019 (1,949) | 1.9 | 0 |

No two neighboring delays matched in 29,954 attempts. Eleven of the twelve per-DV tests pass at 5 percent; Totodile's Speed, at 33.1, is past the 1 percent line, which twelve fair tests give less than one time in eight. Repeats run above fair dice in all three hunts, because attempts met the same moment again: this search pressed a button every 16 frames, and the game's clock comes back to the same point of a frame every 4,096 frames. Hunts from different saves share no favorites.

Crystal does have one favor. Its two stat bytes come up equal 1.73 times as often as even dice give, measured on 2,097,152 new rolls whose number and pass marks were fixed in advance. That makes 10/10/10/10 about 1 in 37,800 and any shiny about 1 in 7,530. The strongest shiny, 15/10/10/10, gains nothing. A player resetting by hand rolls the same dice. [The mathematics](mathematics.md) explains the cause, the test, and its limits.

**The odds are over saves.** From one save, each wait always gives the same Pokemon, so searching it again is a replay and not a second chance.

## Reproduce

```text
pokebrute starter-search --session DIR --starter cyndaquil --target shiny --workers 12 --save best > hunt.json
pokebrute hunt-stats --report hunt.json
```

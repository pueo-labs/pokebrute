# Hunt analysis

Every number and chart on this page is computed by `pokebrute hunt-charts` from the saved report of a real hunt, and can be recomputed from those reports. The hunts ran in the emulator from the owner's own cartridges, each with 12 workers, on one Framework 13 laptop (Ryzen 7 7840U), between 2026-12-21 and 2026-12-23. How a hunt works, and why it is the same thing a player does by hand, is on [How PokeBrute hunts a shiny](shiny-hunting.md).

## Every hunt

| Hunt | Target | Odds | Found at | Average | Luck | Attempts | Time | Rate | Average time | By hand | Faster | Repeats vs fair |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Crystal Cyndaquil (shiny) | any shiny | 1 in 8,192 | 9,741 | 8,192 | 70% | 9,750 | 3 min | 53.0/s | 3 min | 5.1 days | 2,385x | 114.8% (fair 93.2 to 106.8%) |
| Crystal Chikorita (shiny) | any shiny | 1 in 8,192 | 3,531 | 8,192 | 35% | 3,545 | 46 s | 77.7/s | 105 s | 44.3 h | 3,499x | 126.4% (fair 80.5 to 119.5%) |
| Crystal Totodile (perfect shiny) | shiny 15/10/10/10 | 1 in 65,536 | 16,648 | 65,536 | 22% | 16,659 | 4 min | 73.0/s | 15 min | 8.7 days | 3,283x | 103.6% (fair 96.3 to 103.7%) |
| Crystal Cyndaquil (perfect shiny) | shiny 15/10/10/10 | 1 in 65,536 | 50,768 | 65,536 | 54% | 50,781 | 12 min | 72.2/s | 15 min | 26.4 days | 3,249x | 102.4% (fair 99.1 to 100.9%) |
| Crystal Chikorita (perfect shiny resumed) | shiny 15/10/10/10 | 1 in 65,536 | 261,781 | 65,536 | 98% | 61,772 | 20 min | 51.4/s | - | 32.2 days | 2,312x | 100.5% (fair 99.3 to 100.7%) |
| Yellow Pikachu (Gen 2 perfect shiny) | shiny 15/10/10/10 | 1 in 65,536 | 51,560 | 65,536 | 54% | 51,576 | 52 min | 16.5/s | 66 min | 26.9 days | 741x | 100.1% (fair 99.1 to 100.9%) |
| Blue Charmander (perfect) | 15/15/15/15 | 1 in 65,536 | 12,813 | 65,536 | 18% | 12,823 | 3 min | 73.5/s | 15 min | 6.7 days | 3,305x | 101.2% (fair 95.0 to 105.0%) |
| Blue Squirtle (perfect) | 15/15/15/15 | 1 in 65,536 | 82,927 | 65,536 | 72% | 82,941 | 20 min | 69.2/s | 16 min | 43.2 days | 3,115x | 100.1% (fair 99.6 to 100.4%) |
| Blue Bulbasaur (perfect resumed) | 15/15/15/15 | 1 in 65,536 | 215,757 | 65,536 | 96% | 15,769 | 6 min | 42.6/s | - | 8.2 days | 1,918x | 110.1% (fair 96.0 to 104.0%) |

How to read the columns:

- **Odds** is the chance one attempt meets the target with even dice, counted exactly over all 65,536 DV combinations. Crystal's dice are not quite even: any shiny is nearer 1 in 7,530 there, and 15/10/10/10 stays where it is ([why](mathematics.md#1-crystals-dice)). A Gen 2 shiny is 1 in 8,192. The perfect shiny (Attack 15, the other three 10) and the perfect Gen 1 spread (15 in every stat) are each 1 in 65,536.
- **Found at** is the attempt that met the target, and **Average** is how many attempts fair dice need on average.
- **Luck** is the chance that fair dice would have met the target by then. Half of all hunts land below 50%.
- **By hand** is the same number of attempts at 45 seconds each, a soft reset by hand from reset to the stats screen (the owner's estimate, not a measurement). **Faster** compares it with the hunt's time.
- **Repeats vs fair** compares the repeated DV combinations with what fair dice give: 100% is fair, and the range is where independent fair rolls land 95% of the time.

The two hunts marked resumed ran under the old limit of 200,000 attempts first, missed, and were continued from delay 200,000 with `--from-delay 200000` once the limit was raised. Their Found at and Luck count every delay from 0. Their Attempts, Time, Rate, and repeat figures cover the resumed run only, because the program in use then printed no report for a missed hunt (fixed since: a miss now prints the report and the best starter).

## How long a hunt takes

![The chance of a hit by each attempt, with each hunt's result](charts/time-to-target.svg)

A shiny usually comes within a few thousand attempts. A perfect result needs about eight times as many, and a long hunt is normal: one in five perfect hunts passes 100,000 attempts.

## How lucky each hunt was

![Luck of each hunt](charts/luck.svg)

The hunts spread across the range, as fair dice should, though so few cannot prove much. They are eight and not nine: the shiny Cyndaquil hunt played the same first 9,750 attempts as the perfect one. The two resumed hunts were unlucky, at 96% and 98%; they are also why the hunt now keeps going until it finds the target.

## Speed

![Attempts per second](charts/speed.svg)

A worker does not reboot the game. It keeps the moment before the choice in memory and waits only the extra frames for each new delay, so an attempt costs a fraction of a second. All hunts used 12 workers on the same laptop. Yellow ran at 16.5 attempts a second against about 70 for Blue and Crystal, which has not been measured to a cause yet. The two resumed runs were slower because each worker first had to play up to delay 200,000, and the Chikorita run also lost five of its twelve workers. Their average time is left out for that reason.

These hunts were made before 2026-12-23. Searches now start at the last press before the game rolls the starter and run about 25 times as many attempts per second; see [attempt cost](development.md#attempt-cost).

## Are the dice fair?

![Repeated DVs against fair dice](charts/repeats.svg)

If every attempt were an independent roll of fair dice, the number of repeated combinations would land in the gray band. Crystal's two shiny hunts, its perfect Cyndaquil hunt, and the resumed Blue Bulbasaur run repeat more often than that.

An earlier version of this page took that to mean that the game favors some combinations. It does not: hunts from different saves share no favorites (228,247 equal pairs between five Crystal hunts, 228,045 for fair dice). The hunts met the same moments again. These searches pressed a button every 16 frames, so attempts 16 waits apart could roll at the same instant, and the game's clock is back at the same point of a frame every 4,096 frames. `hunt-stats` counts both:

| Hunt | Equal pairs up to 64 waits apart (fair) | At multiples of 4,096 waits (fair) |
| --- | --- | --- |
| Crystal Cyndaquil (shiny) | 114 (9.5) | 0 (0.1) |
| Crystal Chikorita (shiny) | 33 (3.4) | none that far |
| Crystal Totodile | 114 (16.2) | 78 (0.4) |
| Crystal Cyndaquil (perfect shiny) | 502 (49.6) | 257 (4.4) |
| Crystal Chikorita (resumed) | 591 (60.3) | 199 (6.6) |
| Yellow Pikachu | 246 (50.3) | 104 (4.6) |
| Blue Charmander | 33 (12.5) | 6 (0.2) |
| Blue Squirtle | 227 (81.0) | 467 (12.2) |
| Blue Bulbasaur (resumed) | 49 (15.4) | 257 (0.3) |

So the band is only a guide: attempts from one save are not independent. Crystal does have one real favor, for spreads whose two stat bytes are equal, and it is far too small to show here. [The mathematics](mathematics.md) has both.

## DVs in each hunt

Each chart counts how often each value of each stat came up in one hunt. A fair hunt shows flat bars around the dashed line, 1 in 16 each.

![Blue Charmander](charts/dvs-blue-charmander-perfect.svg)
![Blue Squirtle](charts/dvs-blue-squirtle-perfect.svg)
![Blue Bulbasaur, resumed](charts/dvs-blue-bulbasaur-perfect-resumed.svg)
![Yellow Pikachu](charts/dvs-yellow-pikachu-gen-2-perfect-shiny.svg)
![Crystal Cyndaquil, shiny](charts/dvs-crystal-cyndaquil-shiny.svg)
![Crystal Cyndaquil, perfect shiny](charts/dvs-crystal-cyndaquil-perfect-shiny.svg)
![Crystal Totodile, perfect shiny](charts/dvs-crystal-totodile-perfect-shiny.svg)
![Crystal Chikorita, perfect shiny, resumed](charts/dvs-crystal-chikorita-perfect-shiny-resumed.svg)

## Recompute it

```sh
pokebrute starter-search --session DIR --starter cyndaquil --target perfect --workers 12 --save best > hunt.json
pokebrute hunt-charts --reports "Crystal Cyndaquil (perfect shiny)=hunt.json" --out charts
```

`hunt-charts` takes any number of `LABEL=FILE` pairs and writes the SVG charts, `summary.json` with every figure, and `table.md`. The reports themselves hold save-derived values and are kept out of the repository.

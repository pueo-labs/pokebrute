# Hunt analysis

Every number and chart on this page is computed by `pokebrute hunt-charts` from the saved report of a real hunt, and can be recomputed from those reports. The hunts ran in the emulator from the owner's own cartridges, each with 12 workers, on one Framework 13 laptop (Ryzen 7 7840U), between 2026-12-21 and 2026-12-23. How a hunt works, and why it is the same thing a player does by hand, is on [How PokeBrute hunts a shiny](shiny-hunting.md).

## Every hunt

| Hunt | Target | Odds | Found at | Average | Luck | Attempts | Time | Rate | Average time | By hand | Faster | Reachable combinations | Repeats vs fair |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Crystal Cyndaquil (shiny) | any shiny | 1 in 8,192 | 9,741 | 8,192 | 70% | 9,750 | 3 min | 53.0/s | 3 min | 5.1 days | 2,385x | 56,637 | 115% (fair 93 to 107%) |
| Crystal Chikorita (shiny) | any shiny | 1 in 8,192 | 3,531 | 8,192 | 35% | 3,545 | 46 s | 77.7/s | 105 s | 44.3 h | 3,499x | 51,600 | 126% (fair 81 to 119%) |
| Crystal Totodile (perfect shiny) | shiny 15/10/10/10 | 1 in 65,536 | 16,648 | 65,536 | 22% | 16,659 | 4 min | 73.0/s | 15 min | 8.7 days | 3,283x | 63,051 | 104% (fair 96 to 104%) |
| Crystal Cyndaquil (perfect shiny) | shiny 15/10/10/10 | 1 in 65,536 | 50,768 | 65,536 | 54% | 50,781 | 12 min | 72.2/s | 15 min | 26.4 days | 3,249x | 63,588 | 102% (fair 99 to 101%) |
| Crystal Chikorita (perfect shiny resumed) | shiny 15/10/10/10 | 1 in 65,536 | 261,781 | 65,536 | 98% | 61,772 | 20 min | 51.4/s | 21 min | 32.2 days | 2,312x | 65,104 | 100% (fair 99 to 101%) |
| Yellow Pikachu (Gen 2 perfect shiny) | shiny 15/10/10/10 | 1 in 65,536 | 51,560 | 65,536 | 54% | 51,576 | 52 min | 16.5/s | 66 min | 26.9 days | 741x | 65,417 | 100% (fair 99 to 101%) |
| Blue Charmander (perfect) | 15/15/15/15 | 1 in 65,536 | 12,813 | 65,536 | 18% | 12,823 | 3 min | 73.5/s | 15 min | 6.7 days | 3,305x | 64,739 | 101% (fair 95 to 105%) |
| Blue Squirtle (perfect) | 15/15/15/15 | 1 in 65,536 | 82,927 | 65,536 | 72% | 82,941 | 20 min | 69.2/s | 16 min | 43.2 days | 3,115x | 65,456 | 100% (fair 100 to 100%) |
| Blue Bulbasaur (perfect resumed) | 15/15/15/15 | 1 in 65,536 | 215,757 | 65,536 | 96% | 15,769 | 6 min | 42.6/s | 26 min | 8.2 days | 1,918x | 59,045 | 110% (fair 96 to 104%) |

How to read the columns:

- **Odds** is the chance one attempt meets the target, counted exactly over all 65,536 DV combinations. A Gen 2 shiny is 1 in 8,192. The perfect shiny (Attack 15, the other three 10) and the perfect Gen 1 spread (15 in every stat) are each 1 in 65,536.
- **Found at** is the attempt that met the target, and **Average** is how many attempts fair dice need on average.
- **Luck** is the chance that fair dice would have met the target by then. Half of all hunts land below 50%.
- **By hand** is the same number of attempts at 45 seconds each, a soft reset by hand from reset to the stats screen (the owner's estimate, not a measurement). **Faster** compares it with the hunt's time.
- **Reachable combinations** is how many distinct DV combinations the hunt's attempts would cover if each combination were equally likely, estimated from how often combinations repeated. **Repeats vs fair** compares the repeats with what fair dice give: 100% is fair, and the range is where fair dice land 95% of the time.

The two hunts marked resumed ran under the old limit of 200,000 attempts first, missed, and were continued from delay 200,000 with `--from-delay 200000` once the limit was raised. Their Found at and Luck count every delay from 0. Their Attempts, Time, Rate, and repeat figures cover the resumed run only, because the program in use then printed no report for a missed hunt (fixed since: a miss now prints the report and the best starter).

## How long a hunt takes

![The chance of a hit by each attempt, with each hunt's result](charts/time-to-target.svg)

A shiny usually comes within a few thousand attempts. A perfect result needs about eight times as many, and a long hunt is normal: one in five perfect hunts passes 100,000 attempts.

## How lucky each hunt was

![Luck of each hunt](charts/luck.svg)

Nine hunts spread across the range, as fair dice should. The two resumed hunts were unlucky, at 96% and 98%; they are also why the hunt now keeps going until it finds the target.

## Speed

![Attempts per second](charts/speed.svg)

A worker does not reboot the game. It keeps the moment before the choice in memory and waits only the extra frames for each new delay, so an attempt costs a fraction of a second. All hunts used 12 workers on the same laptop. Yellow ran at 16.5 attempts a second against about 70 for Blue and Crystal, and the two resumed runs, far out in delays, were slower than the hunts from delay 0; neither difference has been measured to a cause yet.

These hunts were made before 2026-12-23. Searches now start at the last press before the game rolls the starter and run about 25 times as many attempts per second; see [attempt cost](development.md#attempt-cost).

## Are the dice fair?

![Repeated DVs against fair dice](charts/repeats.svg)

If every DV combination were equally likely, the number of repeated combinations would land in the gray band. Crystal's two shiny hunts and its perfect Cyndaquil hunt repeat more often than that, and Totodile sits at the top edge of the band: the game's random number generator favors some combinations, so in Crystal some spreads come up more often and others less often than 1 in 65,536. The Blue and Yellow hunts from delay 0 are fair. The resumed Blue Bulbasaur run, from delay 200,000 on, repeats more than fair dice too, which suggests that far delays revisit combinations; it has not been measured further. A player resetting by hand rolls the same dice, so this is a property of the cartridge's code, not of PokeBrute.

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

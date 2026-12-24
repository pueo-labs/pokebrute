# The roads to the credits

What stands between today's co-player and the end of each game, for the [Let's Play plan](lets-play.md). Written 2026-12-24.

**Read on paper, not played.** Every address, party, puzzle answer, and level here comes from reading the pret disassemblies and from searches over their map data. Nothing below was tried in a game. The searches ignore wandering people. The facts are used; no code or text of those projects is, because no license was found in them.

Crystal is English 1.1, from pokecrystal at the commit the project pins. LeafGreen is English 1.0. The co-player today reaches the Day Care on Crystal's Route 34 and has no road in LeafGreen or Emerald.

## Reading the Crystal tables

- Event flag n is byte `0xda72 + n / 8`, bit `n % 8`. The numbers were worked out from pret's `constants/event_flags.asm`. Five constants the app already uses (0x10, 0x1f, 0x2b, 0x2d, 0x6fa) agree.
- Johto badges are `wJohtoBadges` `0xd857`, Kanto badges `0xd858`, one bit each.
- "Fights to expect" lists bosses and the trainers a shortest road cannot avoid by sight range. Wandering trainers may add some.
- Skill letters: **W** world travel, **F** fact reader, **B** battle with items and switching, **I** items and marts, **P** party care (catch a carrier, teach a chosen member, reorder), **S** Surf, Whirlpool and Waterfall, **R** Strength solver, **G** ice slides, **Q** scripted talk (named choices, second talks, passwords, switches), **E** set encounters, **D** radio, **C** Cut anywhere.

A milestone counts only when two samples agree. An unread field is "not yet", never "no".

## Crystal: the second badge to the Hall of Fame

| Id | Milestone | Proof in memory | Maps | Needs and puzzle | Fights to expect | Skills |
|---|---|---|---|---|---|---|
| C1 | Plain Badge | `d857` bit 2 | Route 34, Goldenrod City, Goldenrod Gym | Beat Whitney, then talk again after she stops crying: the badge is a second step (GoldenrodGym.asm:43-61) | Lass Carrie (forced by sight), Whitney: Clefairy 18, Miltank 20 | W F Q B |
| C2 | Squirtbottle | event 92, `da7d.4` | Route 35 and gate, Route 36, Goldenrod Flower Shop | Plain Badge; talk to Floria beside Sudowoodo, then in the shop (GoldenrodFlowerShop.asm:11-26). Route 35 is cut through at (17,7) for a short road | none forced | W F Q C |
| C3 | Sudowoodo gone | event 42, `da77.2` | Route 36 | Squirtbottle, answer YES (Route36.asm:51-79) | Sudowoodo 20, wild: catch it or beat it | W F Q E |
| C4 | Beasts released | event 123, `da81.3` | Route 37, Ecruteak, Burned Tower 1F and B1F | The gym sends the player out until this scene has run (BurnedTowerB1F.asm:82-91) | Rival: Haunter 20, Magnemite 18, Zubat 20, starter 22; Psychic Greg | W F B |
| C5 | HM03 Surf | event 18, `da74.2` | Dance Theater | Beat all five, then talk to the gentleman (DanceTheater.asm:77-109) | Five Kimono Girls, one level 17 Eevee evolution each | W F Q |
| C6 | Fog Badge (Surf in the field) | `d857` bit 3 | Ecruteak Gym | Invisible floor: wrong tiles drop the player to the door | Morty: Gastly 21, Haunter 21, Gengar 25, Haunter 23. Normal moves do nothing | W F B |
| C7 | HM04 Strength | event 19, `da74.3` | Routes 38 and 39, Olivine City, Olivine Cafe | Talk (OlivineCafe.asm:14-19). Plain Badge allows use | Beauty Valerie, Beauty Olivia, Pokefan Derek on the shortest road; rival scene without a battle | W F Q |
| C8 | Jasmine asks for medicine | event 55, `da78.7` | Lighthouse 1F to 6F | Climb by warps; the solver finds a walk of 140 tiles | Gentlemen Alfred and Preston, Lass Connie, Sailor Ernest on the shortest road | W F Q |
| C9 | SecretPotion | event 35, `da76.3` | Routes 40 and 41, Cianwood, Pharmacy | Surf, a party member that knows it | Swimmer Kaylee on the shortest road | W F S P Q |
| C10 | Storm Badge | `d857` bit 5 | Cianwood Gym | Strength: 3 pushes (see puzzles) | Chuck: Primeape 27, Poliwrath 30 | W F R P B |
| C11 | HM02 Fly | event 17, `da74.1` | Cianwood City | Talk to the woman outside after Chuck (CianwoodCity.asm:86-102). Not required, but it removes most later walking | none | W F Q |
| C12 | Mineral Badge | `d857` bit 4 | Lighthouse 6F, Olivine Gym | Hand over the SecretPotion (event 32, `da76.0`), then the gym | Jasmine: Magnemite 30, 30, Steelix 35 | W F S Q B |
| C13 | Lance agrees to help | event 96, `da7e.0` | Route 42, Mahogany, Route 43, Lake of Rage | Surf twice on Route 42 and to the Gyarados. Answer YES | Red Gyarados 30, always shiny: catch it | W F S Q E |
| C14 | Rocket Hideout cleared, HM06 Whirlpool | event 34, `da76.2`; HM06 event 21, `da74.5` | Mahogany Mart, base B1F, B2F, B3F | Two passwords open the B3F office (events 769, 770, 771): each grunt must be beaten and then talked to a second time; the Murkrow gives the third (767) for the B2F door (768). All 22 floor traps can be walked round; the cameras cannot | Executives: Zubat 22, Raticate 24, Koffing 22; Arbok 23, Gloom 23, Murkrow 25; three Electrode 23; grunts 18 and 19 and both password grunts. Lance heals once | W F Q E B |
| C15 | Glacier Badge | `d857` bit 6 | Mahogany Gym | Ice floor | Pryce: Seel 27, Dewgong 29, Piloswine 31 | W F G B |
| C16 | Basement door open | event 73, `da7b.1` | Goldenrod Radio Tower 1F to 5F, Underground | Starts when the seventh Johto badge is counted, whichever it is (`ifequal 7`, GoldenrodGym.asm:82-91) | False director: Koffing 30 x5, Weezing 32; up to eight grunts and scientists on the shortest road | W F Q B |
| C17 | Card Key | event 74, `da7b.2` | Underground switch rooms, Warehouse | Three switches, order 3, 2, 1 (see puzzles) | Rival: Golbat 30, Magnemite 28, Haunter 30, Sneasel 32, starter 32; three grunts | W F Q B |
| C18 | Radio Tower cleared | event 33, `da76.1` | Radio Tower 3F to 5F | Card Key slot on 3F (event 37, `da76.5`) | Executives: Golbat 36; Arbok, Vileplume, Murkrow 32; Houndour 33, Koffing 33, Houndoom 35 | W F Q B |
| C19 | HM07 Waterfall | event 1672, `db43.0` | Route 44, Ice Path 1F | Surf on Route 44, ice floor, item ball at (31,7) | none forced | W F S G |
| C20 | Ice Path crossed | event 1802, `db53.2`, then map Blackthorn | Ice Path B1F, B2F, B3F | One boulder and one jump (see puzzles), ice floors | none forced | W F R G |
| C21 | Clair beaten | event 1220, `db0a.4` | Blackthorn Gym 1F, 2F | Boulders 1 and 3 dropped (see puzzles) | Clair: Dragonair 37 x3, Kingdra 40; at least one gym trainer | W F R B |
| C22 | Rising Badge | `d857` bit 7 | Dragons Den, Dragon Shrine | Surf, Whirlpool at (10,19), five-question quiz. The badge is given here, not by Clair (DragonShrine.asm:161) | Cooltrainer Darin | W F S Q |
| C23 | League road open | fly point Indigo (engine flag) or map Indigo Center | Route 27, Tohjo Falls, Route 26, gate, Victory Road | Surf and Waterfall in Tohjo Falls; gate asks for 8 or more badges (VictoryRoadGate.asm:29). Victory Road itself needs no field move | Megan, Joyce, Beth; rival: Sneasel 34, Golbat 36, Magneton 35, Haunter 35, Kadabra 35, starter 38 | W F S B I |
| C24 | Elite Four and Lance | events 1464 to 1468, `db29.0` to `db29.4` | Indigo Plateau rooms | Five battles with no Center between; the lobby clears the flags again after a loss | Will 40 to 42, Koga 40 to 44, Bruno 42 to 46, Karen 42 to 47, Lance 44 to 50 | W F B I P |
| C25 | Hall of Fame | event 68, `da7a.4` | Hall of Fame | First credits. The game saves by itself | none | F |

Whirl Islands is optional and left out. So are Lugia, Ho-Oh, the Bug Contest, the Bicycle (event 91) and Rock Smash (event 75).

**Order can move.** Jasmine, Chuck and Pryce can be reordered once Surf works. The Radio Tower starts at the seventh badge, whichever it is. Leaving Mahogany eastward is blocked until then, and Blackthorn Gym is blocked until the Radio Tower is cleared (RadioTower5F.asm:103-113).

## Crystal: on to Red

| Id | Milestone | Proof in memory | Maps | Needs and puzzle | Fights to expect | Skills |
|---|---|---|---|---|---|---|
| K1 | S.S. Ticket | event 36, `da76.4` | Elm's Lab | Talk to Elm | none | W F Q |
| K2 | Kanto reached | event 49, `da78.1` | Olivine Port, Fast Ship, Vermilion Port | First trip ignores the weekday; find the lost girl (event 50) | one or more sailors by choice | W F Q |
| K3 | Thunder Badge | `d858` bit 2 | Vermilion Gym | Cut tree at (13,17) | Surge: Raichu 44, Electrode 40 x2, Magneton 40, Electabuzz 46 | W F B C |
| K4 | Marsh Badge | `d858` bit 5 | Saffron Gym | Warp panels: the solver finds a 27 tile road | Sabrina: Espeon 46, Mr. Mime 46, Alakazam 48 | W F B |
| K5 | Kanto power restored | event 205, `da8b.5` | Route 9, Power Plant, Cerulean Gym, Route 24 | Surf at Route 9; manager (202), grunt in the gym, grunt on Route 24, hidden Machine Part in the gym (251), return it (201) | Route 24 grunt | W F S Q |
| K6 | Cascade Badge | `d858` bit 1 | Route 25, Cerulean Gym | Misty comes back only after the Route 25 scene | Misty: Golduck 42, Quagsire 42, Lapras 44, Starmie 47 | W F B |
| K7 | Rainbow Badge | `d858` bit 3 | Celadon Gym | Cut tree at (28,34) | Erika: Tangela 42, Jumpluff 41, Victreebel 46, Bellossom 46 | W F B C |
| K8 | Soul Badge | `d858` bit 4 | Cycling Road or Route 15, Fuchsia Gym | Five look-alikes; only one is Janine | Janine: Crobat 36, Weezing 36 x2, Ariados 33, Venomoth 39 | W F B |
| K9 | EXPN card | `d957` bit 3 (radio card is bit 1) | Goldenrod Radio Tower 1F, Lavender Radio Tower | The radio card quiz in Goldenrod first, then Lavender after K5 | none | W F Q |
| K10 | Snorlax gone | event 1872, `db5c.0` | Vermilion City | Tune the radio to the Poke Flute channel beside it | Snorlax 50 | W F D E |
| K11 | Boulder Badge | `d858` bit 0 | Diglett's Cave, Route 2, Pewter Gym | Cut tree at (5,9) | Brock: Graveler 41, Rhyhorn 41, Omastar 42, Onix 44, Kabutops 42 | W F B C |
| K12 | Volcano Badge | `d858` bit 6 | Viridian, Route 21, Cinnabar, Route 20, Seafoam Gym | Surf | Blaine: Magcargo 45, Magmar 45, Rapidash 50 | W F S B |
| K13 | Earth Badge | `d858` bit 7 | Cinnabar, Viridian Gym | Talk to Blue on Cinnabar first, else the gym is empty | Blue: 54 to 58, six Pokemon | W F Q B |
| K14 | Mt. Silver open | event 1871, `db5b.7` | Oak's Lab | Talk with 16 badges (OaksLab.asm:26-43) | none | W F Q |
| K15 | Red beaten | event 1890, `db5e.2`, clear since C25 and now set | Route 28, Silver Cave 1 to 3 | Red's script hides him, which sets the flag, then rolls the credits (SilverCaveRoom3.asm:9-35). No trainer flag exists | Red: Pikachu 81, Espeon 73, Snorlax 75, Venusaur, Charizard, Blastoise 77 | W F B I |

Any order works for K3, K4, K7 and K8. K5 gates K6 and K9; K9 gates K10; K10 gates K11 and the way west to Viridian, because a guard in the Victory Road gate leaves only after Snorlax (VictoryRoadGate object flags).

## Crystal: puzzles on paper

All of these come from breadth-first search over the real collision data. None was tried in a game.

| Puzzle | Result |
|---|---|
| Ice Path 1F | Entrance to Waterfall in 79 tiles of walking and sliding; entrance to B1F in 96 |
| Ice Path boulders | From the normal stairs the lower floor needs all four boulders. If the player jumps into hole 3 at B1F (5,12), only boulder 2 is needed. 10 pushes in all: push boulder 3 right; 2 left, left, up, up, left, down; 3 down three times; then walk to (5,12) |
| Cianwood Gym | 3 pushes on the row of three: left boulder up, right boulder up, middle boulder left. Then a clear walk to Chuck |
| Blackthorn Gym | Boulders 1 and 3 open the way to Clair; boulder 2 is not needed. Boulder 1 takes 4 pushes, boulder 3 takes 14 |
| Underground switches | From all off: switch 3, then 2, then 1. Doors 6, 8, 9 and 11 are then open |
| Rocket base B1F | All 22 floor traps can be avoided. The cameras cannot be avoided on foot; each brings a grunt |
| Dragon Shrine quiz | Rows 1, 1, 2, 1, 2 are accepted (DragonShrine.asm:28-78) |
| Victory Road | No field move and no forced trainer except the rival |

Four scripts will trap a naive player. Whitney's badge needs a second talk. The two password grunts must be beaten and then spoken to again. Clair does not give her badge. Blue must be met on Cinnabar before his gym fills.

## Crystal: missing skills

"Needed by" counts milestones that cannot be done without it, out of 40. "First wall" is where the road stops without it.

| Rank | Skill | Needed by | To the Hall of Fame (25) | First wall | Size |
|---|---|---|---|---|---|
| 1 | F: general flag, badge and pocket reader | 40 | 25 | C1 | S |
| 2 | W: world travel over a map graph, with ledges, side walls and warps | 39 | 24 | C1 | L |
| 3 | B: battle with items, switching, status and new moves | 22 | 13 | C6 in practice | L |
| 4 | Q: scripted talk with named choices | 21 | 15 | C1 | M |
| 5 | S: Surf, Whirlpool, Waterfall | 8 | 6 | C9 | M |
| 6 | E: set encounters, with catch or beat chosen | 4 | 3 | C3 | S |
| 7 | C: Cut on any map | 4 | 1 | C2, for the short road | S |
| 8 | R: Strength solver | 3 | 3 | C10 | M |
| 9 | P: party care | 3 | 3 | C9 | M |
| 10 | G: ice slides | 3 | 3 | C15 | S, inside W |
| 11 | I: items and marts | 3 | 2 | C23 | M |
| 12 | D: radio | 1 | 0 | K10 | S |

Counts hide position. S, R, P and G are each a full stop: without Surf nothing after C8 can happen. Fly is not required, but it should come soon after C11. Flash is not needed, because dark caves change only the picture and the walker reads memory.

## Crystal: team and levels

One strong starter plus helpers is the simplest plan a script can follow. It fits the present policy of leading with row 1.

| Slot | Who | Why |
|---|---|---|
| 1 | Starter | Takes almost all experience |
| 2 | Red Gyarados, level 30, from C13 | Surf, Strength, Whirlpool, Waterfall; second fighter |
| 3 | Early water carrier until C13 | Wooper (Route 32 at night, level 4) or Tentacool (Old Rod in New Bark Town). Skip it with Totodile |
| 4 | Flier | Spearow or Pidgey line; Fly only |
| 5 | Sudowoodo, level 20, from C3 | Strength and Rock Smash; Rock type for Flying foes |
| 6 | Left empty | The shrine's Dratini and any catch need room |

| | Totodile | Cyndaquil | Chikorita |
|---|---|---|---|
| Field moves it can hold | Cut, Surf, Strength, Whirlpool | Cut, Strength | Cut, Strength, Flash |
| Moves to keep | Surf, Ice Punch, Bite then Slash, Strength | Flame Wheel, ThunderPunch, Strength, Dig or Swift | Razor Leaf, Body Slam, Strength, Reflect |
| Worst walls | Erika; Lance's Thunder | Lance; Misty; Blue | Morty and Koga (Poison), Jasmine, Pryce, Lance |
| Extra care | none | Buy ThunderPunch for water foes | Hardest. Needs Gyarados and 2 to 4 more levels at each gym |

Goldenrod's department store sells ThunderPunch, Fire Punch and Ice Punch (`data/items/marts.asm:136-165`). In this generation punches use Special, which suits Typhlosion and is only fair for Feraligatr. HM moves cannot be forgotten without the Move Deleter in Blackthorn, so do not put Surf and Strength on a starter that needs the slots once Gyarados can carry them.

**Levels, by estimate.** These add up trainer experience from `parties.asm` and base stats, giving all of it to a starter that begins at level 24. "Forced" is a hand list of bosses and unavoidable trainers. "All" adds first battles on the listed road maps. Wild battles are not counted. Black Belts and Mr. Mime are missing or estimated, so read these as plus or minus one level.

| After | Forced only | All trainers | Target to enter the next boss |
|---|---|---|---|
| Whitney | 24 | 31 | 26 for Whitney herself |
| Ecruteak rival and Kimono Girls | 28 | 33 | 30 for Morty |
| Chuck | 32 | 42 | 33 for Chuck |
| Jasmine | 33 | 43 | 35 for Jasmine |
| Pryce | 36 | 48 | 36 |
| Radio Tower | 43 | 54 | 42 for Clair |
| Clair | 44 | 56 | |
| Victory Road | 46 | 60 | 50 for the League, Gyarados 40 |
| League | 52 | 64 | 55 for Kanto |
| Kanto leaders | 58 | 78 | 60 for Blue, 75 for Red |

Reading it: do not grind before the League. Fight every trainer near the road until the target is met, then stop. The targets are a judgment, not a measurement. The gap from 58 or so to 75 before Red is the only long grind; most Silver Cave wild Pokemon are level 42 to 51 by day. Repeating the League pays about 42,000 points a lap and also earns money.

**Medicine, a guess:** 5 Super Potions per gym, 10 Hyper Potions and 5 Full Heals for the League, 3 Revives. Morty needs a sleep cure.

## LeafGreen and Emerald: what to read

Addresses from the symbol files. LeafGreen is revision 1.0 as in `pokeleafgreen.sym`; reject other revisions by hash.

| What | LeafGreen | Emerald | Note |
|---|---|---|---|
| Save block 1, 2, storage pointers | 03005008, 0300500c, 03005010 | 03005d8c, 03005d90, 03005d94 | The blocks move, with a new key, when the overworld screen is set up and at battle start (pokefirered `load_save.c:85-132`, `overworld.c:1337`, `battle_main.c:614`). Follow the pointer in every sample; never cache it |
| Position, map group, map number | block 1 +0, +4, +5 | same | |
| Money, coins | +0x290, +0x294 | +0x490, +0x494 | XOR with the key |
| Encryption key | block 2 +0xf20 | block 2 +0xac | `include/global.h:358` and `:532` |
| Bag pockets: items, key, balls, TMs, berries | +0x310, +0x3b8, +0x430, +0x464, +0x54c | +0x560, +0x5d8, +0x650, +0x690, +0x790 | Quantity is XOR low half of the key; PC items are plain |
| Event flags | +0xee0 | +0x1270 | Flag n is byte n/8, bit n%8 |
| Vars | +0x1000 | +0x139c | Two bytes each, index is id minus 0x4000 |
| Badges | flags 0x820 to 0x827, the byte at +0xfe4 | flags 0x867 to 0x86e, byte +0x137c bit 7 and +0x137d bits 0 to 6 | |
| Game cleared | flag 0x82c | flag 0x864 | |
| Party, count, foe party | 02024284, 02024029, 0202402c | 020244ec, 020244e9, 02024744 | 100 bytes each, first part encrypted by personality and trainer id |
| Map header and live map grid | 02036dfc; size at 03005040, grid 02031dfc | 02037318; size 03005dc0, grid 02032318 | Each cell: 10 bits tile, 2 bits collision, 4 bits height |
| Object events, player avatar | 02036e38, 02037078 | 02037350, 02037590 | |
| Active battlers | 02023be4 | 02024084 | 0x58 bytes each, same layout in both, **not encrypted**, with stat stages, PP and status |
| Battle type, outcome | 02022b4c, 02023e8a | 02022fec, 0202433a | |
| Action cursor, move cursor | 02023ff8, 02023ffc | 020244ac, 020244b0 | |
| Who has control in battle | 03004fe0 | 03005d60 | Compare with `HandleInputChooseAction`: 0802e438 and 08057588; `HandleInputChooseMove`: 0802ea10 and 08057bfc |
| Text buffers | 02021d18; battle 0202298c | 02021fc4; battle 02022e2c | |
| Script state, field lock | 03000ea8, 03000eb0, 03000f9c | 03000e38, 03000e40, 03000f2c | |

Do not read or show `gRngValue`. The fixed rules forbid using it.

**Tearing.** A block can move between two samples, and the key changes with it. Take pointer, key and data from one snapshot, require two matching decodes, and treat a bad party checksum as "not yet".

## LeafGreen and Emerald: what carries over

**FireRed to LeafGreen: nearly everything.** Same engine, maps, flags and save layout. The build switches found cover names, title, wild tables, a few learnsets and trades, and the Celadon prize room. Wild tables differ on 98 of 132 map entries. Addresses in code and data differ, so use the LeafGreen symbol file, not FireRed's. FireRed route notes are good; FireRed RAM maps are not.

**LeafGreen to Emerald: the method, not the numbers.**

- Same: Pokemon record and decryption, battler struct, flag and var arithmetic, collision cell format, key XOR, menu task pattern, damage and capture rules.
- Different: every address and most offsets; 640 primary tiles against 512; four-byte against two-byte tile attributes; tile behavior ids (55 names shared, but Emerald defines 240 against 111, and ice is 0x23 against 0x20); badges needed for field moves; two bikes, Dive, weather, currents, a second trainer in double battles (77 double entries against 33).
- Correction to a common claim: Emerald also moves its save blocks and changes the key. LeafGreen offsets by a random number; Emerald adds a random number to a sum of trainer id bytes (each game's `src/load_save.c`, about lines 70 to 130).

## LeafGreen milestones

Flags from `include/constants/flags.h`. Parties from `trainer_parties.h`.

| # | Milestone | Proof | Notes and bosses |
|---|---|---|---|
| 1 | Parcel, Pokedex | flag 0x829 | Rival 5 in the lab |
| 2 | Boulder | 0x820 | Brock 12, 14; opens Flash |
| 3 | Cascade | 0x821 | Mt. Moon; rival 15 to 18; Misty 18, 21; opens Cut |
| 4 | S.S. Ticket, HM01 Cut | 0x234, 0x237 | Rival 16 to 20 |
| 5 | Thunder | 0x822 | Cut; trash can locks, chosen at random; Surge 18 to 24 |
| 6 | Rock Tunnel, Rainbow | 0x823 | Erika 24 to 29 |
| 7 | Rocket Hideout | 0x26d, then Silph Scope taken | Spin tiles, Lift Key; Giovanni 24 to 29 |
| 8 | Poke Flute | 0x23d | Pokemon Tower; rival 20 to 25 |
| 9 | Snorlax | 0x253 or the Route 16 flag | |
| 10 | Surf, Strength | 0x239, 0x23a | Safari Zone step limit, Gold Teeth |
| 11 | Tea and Saffron | 0x2a6 | |
| 12 | Silph Co. cleared | flag 0x53 | Card Key, warp pads; rival 35 to 40; Giovanni 35 to 41 |
| 13 | Soul, Marsh | 0x824, 0x825 | Koga 37 to 43; Sabrina 37 to 43 |
| 14 | Secret Key, Volcano | 0x1a8, 0x826 | Mansion switches; Blaine 40 to 47; answer NO to Bill's trip |
| 15 | Earth | 0x827 | Spin tiles; Giovanni 42 to 50 |
| 16 | Victory Road | map | Strength, Surf; rival 45 to 53 |
| 17 | League, credits | 0x4b8 to 0x4bc, 0x82c | Lorelei 51 to 54, Bruno 51 to 56, Agatha 53 to 58, Lance 54 to 60, rival 57 to 63 |

Skills new here: spin tiles, warp pad graph, random lock search, Safari Zone, double battles.

## Emerald milestones

| # | Milestone | Proof | Notes and bosses |
|---|---|---|---|
| 1 | Birch saved, rival | 0x52, 0x82 | |
| 2 | Stone; Devon Goods | 0x867, 0x8f | Roxanne 12 to 15 |
| 3 | Knuckle; letter | 0x868, 0xbd | Brawly 16 to 19 |
| 4 | Goods to Slateport | 0x95 | |
| 5 | Dynamo | 0x869 | Wally 16; Wattson 20 to 24 |
| 6 | Mt. Chimney | 0x8b | Maxie 24 to 25 |
| 7 | Heat; Go-Goggles | 0x86a, 0xdd | Flannery 24 to 29 |
| 8 | Balance; Surf | 0x86b, 0x7a | Norman 27 to 31 |
| 9 | Weather Institute; Fly | 0x6e | Shelly 28 |
| 10 | Devon Scope; Feather | 0x11d, 0x86c | Winona 29 to 33 |
| 11 | Magma Hideout | 0x6f | Strength; Maxie 37 to 39 |
| 12 | Aqua Hideout | 0x70 | Matt 34 |
| 13 | Mind | 0x86d | Tate and Liza 41 to 42, a double battle |
| 14 | Space Center | 0x75 | Double battle with Steven; Maxie 42 to 44 |
| 15 | Seafloor Cavern | 0x81 | Dive; Archie 41 to 43 |
| 16 | Sky Pillar and Sootopolis | 0x137, then the city scene ends | |
| 17 | Rain; Waterfall | 0x86e, 0x138 | Ice floor; Juan 41 to 46 |
| 18 | Victory Road | 0x7e | Wally 41 to 45 |
| 19 | League, credits | 0x864 | Sidney 46 to 49, Phoebe 48 to 51, Glacia 50 to 53, Drake 52 to 55, Wallace 55 to 58 |

Both lists are shorter studies. They rest on flags, parties, and selected scripts, not on each map's road. The order is partly from general knowledge and needs the same solver treatment as Crystal.

## The ten hardest parts

| # | Part | Why | Test |
|---|---|---|---|
| 1 | Elite Four and Lance in one go | Five battles, no Center, needs medicine and switching | 100 copies from one Indigo checkpoint at level 50. Pass: 20 wins |
| 2 | Red | Levels 73 to 81 | 100 copies at level 75 with 20 Hyper Potions. Pass: 10 wins; else raise the level target |
| 3 | World travel with changing maps | Doors, floors and people change | 100 random pairs of reached towns. Pass: 97 arrive, 0 loops |
| 4 | Radio Tower and Underground | Longest chain: 3 proofs, about 20 battles, a key door, switches | 20 runs from the seventh badge. Pass: 18 reach event 33, each switch pressed once |
| 5 | Rocket base | Traps, cameras, second talks, two doors | 20 runs. Pass: 18 reach event 34 with 0 trap battles |
| 6 | Ice Path | Slides, a boulder and a deliberate fall | 20 runs with the one boulder plan. Pass: 20 cross. If the fall fails, use the four boulder plan |
| 7 | Chikorita's road | Weak into many bosses | Same plan, 30 copies per starter, badge 2 to 8. Pass: Chikorita at least half of Totodile's finish rate |
| 8 | LeafGreen battle control | New menus, animations, doubles | 500 wild and trainer battles. Pass: 0 wrong menu choices, 0 stalls |
| 9 | Silph Co. and the Hideout | Warp pads, spin tiles, Card Key doors | Static solver agrees with live arrival on every pad. Pass: 100 percent of pads used |
| 10 | Emerald's sea: Dive, currents, Seafloor Cavern, Sootopolis | Two linked layers, forced movement | 20 runs from the seventh badge to flag 0x81. Pass: 16 |

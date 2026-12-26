use pokebrute::{Result, game, printable::printable, session};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
/// Standard output, in place of the standard macro: a report that was not
/// written is an error to exit with, not a panic.
macro_rules! println {
    () => { crate::out(format_args!("")) };
    ($($text:tt)*) => { crate::out(format_args!($($text)*)) };
}

#[macro_use]
mod say;

#[cfg(feature = "desktop")]
pub(crate) mod desktop;
mod doctor;
mod find;
mod hostmem;
mod interrupt;
mod mcp;
pub(crate) mod runtime;
#[cfg(unix)]
mod serial;
mod wild_hunt;
mod worker;

fn main() {
    // Options are kept as text, so an argument that is not is refused here
    // by name. A path like that has to be renamed or reached another way.
    let args: std::result::Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(std::ffi::OsString::into_string)
        .collect();
    let mut args = match args {
        Ok(args) => args.into_iter(),
        Err(argument) => {
            // Debug escapes what the terminal could take for a command.
            eprintln!(
                "PokéBrute: the argument {argument:?} is not valid UTF-8, so it cannot be used. Rename the file or folder, or give a path without it."
            );
            std::process::exit(2);
        }
    };
    let command = args.next().unwrap_or_else(|| "help".into());
    if command == "--help" || command == "help" || command == "-h" {
        println!("{}", top_help());
        return;
    }
    if command == "--version" || command == "version" {
        if let Err(error) = print_version(&BTreeMap::new()) {
            eprintln!("PokéBrute: {}", printable(&error.to_string()));
            std::process::exit(1);
        }
        return;
    }
    match command.as_str() {
        "inspect" | "prepare" | "worker" | "smoke" | "starter-search" | "episode" | "grind"
        | "hunt" | "reach" | "travel" | "doctor" | "library" | "export" | "recover" | "verify"
        | "mcp" | "hunt-stats" | "hunt-charts" | "cart-info" | "cart-dump" | "cart-verify"
        | "cart-write" => {}
        #[cfg(feature = "desktop")]
        "play" | "replay" => {}
        #[cfg(not(feature = "desktop"))]
        "play" | "replay" => {
            eprintln!(
                "This build has no desktop window. Rebuild with `cargo build --features desktop`."
            );
            std::process::exit(2);
        }
        unknown => {
            eprintln!(
                "Unknown command '{}'. Run pokebrute --help.",
                printable(unknown)
            );
            std::process::exit(2);
        }
    }
    if let Err(error) = run(&command, args) {
        eprintln!("PokéBrute: {}", printable(&error.to_string()));
        std::process::exit(1);
    }
}

/// Write a line to standard output, and flush it.
fn write_out(text: std::fmt::Arguments) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .map_err(|error| format!("The output could not be written: {error}").into())
}

fn out(text: std::fmt::Arguments) {
    if let Err(error) = write_out(text) {
        eprintln!("PokéBrute: {error}");
        std::process::exit(1);
    }
}

fn run(command: &str, args: impl Iterator<Item = String>) -> Result<()> {
    let mut args = args.peekable();
    // The proof may be named without its option.
    let named = matches!(command, "verify" | "replay")
        && args.peek().is_some_and(|first| !first.starts_with('-'));
    let args = named.then(|| "--proof".to_owned()).into_iter().chain(args);
    let options = parse_options(command, args)?;
    if options.contains_key("--help") || options.contains_key("-h") {
        println!("{}", command_help(command));
        return Ok(());
    }
    let option = |key: &str| -> Result<&str> {
        options
            .get(key)
            .map(String::as_str)
            .ok_or_else(|| format!("Missing {key}").into())
    };
    match command {
        "inspect" => {
            let rom = game::read_bounded(Path::new(option("--rom")?), game::MAX_ROM_SIZE, "ROM")?;
            let game = game::Game::identify(&rom)?;
            let save = game::read_bounded(
                Path::new(option("--save")?),
                game::MAX_IMPORTED_SAVE,
                "save",
            )?;
            let save = game::cartridge_sram(&save)?;
            let mut output =
                serde_json::json!({ "game": game.id(), "save": game.inspect_save(save)? });
            if let Some(warning) = game::other_version(game, save) {
                output["warning"] = serde_json::json!(warning);
            }
            if game.gen3() {
                output["other_slot_damaged"] =
                    serde_json::json!(game::gen3::damaged_slot(game, save));
            }
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
        "prepare" => {
            let directory = session::prepare(
                Path::new(option("--rom")?),
                options.get("--save").map(Path::new),
                Path::new(option("--sessions")?),
            )?;
            println!("{}", directory.display());
            let start = directory.join("working.sav");
            if let Some(warning) = session_game(&directory)
                .and_then(|game| Ok((game, game::read_bounded(&start, game.save_bytes(), "save")?)))
                .ok()
                .and_then(|(game, save)| game::other_version(game, &save))
            {
                eprintln!("Warning: {warning}");
            }
        }
        "worker" => {
            let video = video_option(&options)?;
            interrupt::leave_to_supervisor();
            if options.contains_key("--probe") {
                worker::run_probe(&backend(&options)?, video)?;
            } else {
                worker::run(Path::new(option("--session")?), &backend(&options)?, video)?;
            }
        }
        "smoke" => smoke(Path::new(option("--session")?), &options)?,
        "cart-info" => cart_info(&options)?,
        "cart-dump" => cart_dump(Path::new(option("--out")?), &options)?,
        "cart-verify" => cart_verify(Path::new(option("--save")?), &options)?,
        "cart-write" => cart_write(
            Path::new(option("--save")?),
            Path::new(option("--backup")?),
            &options,
        )?,
        "starter-search" => starter_search(&options)?,
        "episode" => episode(&options)?,
        "hunt-stats" => hunt_stats(Path::new(option("--report")?))?,
        "hunt-charts" => hunt_charts(option("--reports")?, Path::new(option("--out")?))?,
        "verify" => {
            let code = find::verify(
                Path::new(option("--proof")?),
                Path::new(option("--rom")?),
                &backend(&options)?,
            )?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        #[cfg(feature = "desktop")]
        "replay" => desktop::replay(
            Path::new(option("--proof")?),
            Path::new(option("--rom")?),
            &backend(&options)?,
        )?,
        "grind" => grind(&options, &std::env::current_exe()?)?,
        "hunt" => hunt(&options)?,
        "reach" => reach(&options)?,
        "travel" => travel(&options, &std::env::current_exe()?)?,
        #[cfg(feature = "desktop")]
        "play" => match (options.get("--session"), options.get("--sessions")) {
            (Some(_), Some(_)) => {
                return Err(
                    "Use --session for one game or --sessions for a folder, not both".into(),
                );
            }
            (Some(session), None) => desktop::run(
                Path::new(session),
                &backend(&options)?,
                options.get("--checkpoint").map(String::as_str),
            )?,
            (None, _) if options.contains_key("--checkpoint") => {
                return Err("--checkpoint needs the --session it belongs to".into());
            }
            (None, folder) => {
                // A mistyped folder is not an empty library. The default one
                // need not exist before the first game is added.
                if let Some(folder) = folder
                    && !Path::new(folder).is_dir()
                {
                    return Err(format!("No sessions folder at {folder}").into());
                }
                let root = folder.map_or_else(doctor::session_root, PathBuf::from);
                desktop::start(&root, &backend(&options)?)?;
            }
        },
        "library" => {
            let root = options
                .get("--sessions")
                .map_or_else(doctor::session_root, PathBuf::from);
            println!(
                "{}",
                serde_json::to_string_pretty(&session::library::list(&root)?)?
            );
        }
        "export" => {
            // Opening takes the writer lock, so a session a window or a
            // worker owns is refused instead of read mid-save.
            let session = session::Session::open(Path::new(option("--session")?))?;
            // After a recovery the store holds an older revision than the
            // newest one written. That is not exported as if it were.
            if let Some(recovery) = session.recovery() {
                return Err(format!(
                    "The newest saved revision could not be read, so nothing is exported: {recovery} Run `pokebrute recover --session DIRECTORY` to see what was found and accept it."
                )
                .into());
            }
            if session.revision() == 0 {
                return Err(
                    "No revision has been saved in this session yet. Save inside the game first."
                        .into(),
                );
            }
            let path = match options.get("--revision") {
                Some(number) => session.export_revision(number.parse()?)?,
                None => session.export(&session.save)?,
            };
            let receipt: serde_json::Value = game::read_json(
                &path.with_file_name("receipt.json"),
                65536,
                "export receipt",
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "export": path.display().to_string(),
                    "receipt": receipt,
                }))?
            );
        }
        "recover" => {
            let acknowledge = options.contains_key("--acknowledge");
            let mut session = session::Session::open(Path::new(option("--session")?))?;
            let notice = session.recovery().map(str::to_owned);
            let found = session.recovery_entries().to_vec();
            if acknowledge {
                session.acknowledge_recovery_on_disk()?;
            }
            let next = match (&notice, acknowledge) {
                (None, _) => "Nothing to acknowledge. The newest save opened normally.",
                (Some(_), true) => {
                    "Acknowledged. The session opens at this revision, and every entry listed is still on disk."
                }
                (Some(_), false) => {
                    "Nothing was changed. To continue from this revision, run again with --acknowledge."
                }
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "session": session.directory.display().to_string(),
                    "revision": session.revision(),
                    "save": session.game.inspect_save(&session.save).ok(),
                    "recovery": notice,
                    "entries": found,
                    "acknowledged": notice.is_some() && acknowledge,
                    "next": next,
                }))?
            );
        }
        "mcp" => mcp::serve(options.get("--backend").map(PathBuf::from))?,
        "doctor" => {
            let code = doctor::run(&options)?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[cfg(feature = "desktop")]
const PLAY_SUMMARY: &str =
    "  play            Live desktop window with game view and controller handoff
  replay          Play back a proof recording with video, audio, and markers";
#[cfg(not(feature = "desktop"))]
const PLAY_SUMMARY: &str = "  play            Desktop window; rebuild with --features desktop
  replay          Replay window; rebuild with --features desktop";

fn top_help() -> String {
    format!(
        "\
PokéBrute {version}
Native Pokémon sessions, observation, and controller handoff

Start here:
  doctor          Check native bridge, worker, and session environment
  prepare         Create a session workspace from a ROM and optional save
{play}

Search:
  starter-search  Search starter DVs or IVs across parallel worker sessions
  hunt-stats      Speed, luck, and DV fairness of a starter-search report
  hunt-charts     Charts and a table comparing starter-search reports
  hunt            Walk Crystal grass on one map and print the trial log
  reach           Walk Crystal to Route 29 grass and save there
  episode         Play Crystal Episode 1 and write a RunProof v3 artifact
  verify          Play a find's proof again from power-on and check it

Co-play:
  grind           Local scripted co-player raising the party lead on Route 1
  travel          Walk Yellow between Route 1, Viridian City, and its Center

Tools:
  library         List sessions and what each holds, as JSON (reads only)
  inspect         Read ROM and save files, emitting JSON summary
  export          Write the newest saved revision as a labeled save file
  recover         Show what an interrupted save left, and accept the recovery
  smoke           Exercise basic title, menu, and save cycles in a worker

Cartridge reader (GB Operator):
  cart-info       Show the reader firmware and the inserted cartridge
  cart-dump       Read a cartridge's ROM, save, and clock into new files
  cart-verify     Check that the cartridge holds a given save, byte for byte
  cart-write      Replace a cartridge's save after a backup, and read it back

Agents:
  mcp             Serve these commands to a local agent over stdin and stdout

Options:
  --version       Print version, git commit, and engine revision
  --help          Print this help summary

Run 'pokebrute <command> --help' for command-specific options.",
        version = env!("CARGO_PKG_VERSION"),
        play = PLAY_SUMMARY,
    )
}

struct OptionSpec {
    name: &'static str,
    /// Flags take no value. Grind `--save` may also be followed by `true`.
    flag: bool,
}

struct CommandSpec {
    name: &'static str,
    /// Printed by `<command> --help` and `<command> -h`.
    usage: &'static str,
    options: &'static [OptionSpec],
}

const fn flag(name: &'static str) -> OptionSpec {
    OptionSpec { name, flag: true }
}

const fn value(name: &'static str) -> OptionSpec {
    OptionSpec { name, flag: false }
}

/// Accepted options for each command. `--help` reads `usage`; the parser
/// rejects any key that is not in `options`.
const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "replay",
        usage: "Usage: pokebrute replay PROOF_DIR --rom FILE [--backend LIBRARY]
Play a proof recording in a window with picture, sound at 1x, pause, speed
control (1x to 8x), and marker jumps. --proof PROOF_DIR is accepted too.
The window always shows REPLAY mode and never forwards game keys.",
        options: &[
            value("--proof"),
            value("--rom"),
            value("--backend"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "verify",
        usage: "Usage: pokebrute verify PROOF_DIR --rom FILE [--backend LIBRARY]
Play a proof again from power-on and compare it with what it says: the ROM and
starting save, memory where the Pokemon was read, its species and DVs, and the
final save when there is one. PROOF_DIR holds proof.json and start.sav; a hunt
prints its path. --proof PROOF_DIR is accepted too. Nothing is written.

A verified proof shows that these inputs, on this ROM and engine and from this
save, give this Pokemon. It does not show where the save came from, that a
person or a real console played it, how many attempts were made, or that the
Pokemon is legitimate.

Exit codes: 0 verified, 1 failed or could not be read, 3 cannot be checked with
this engine, which says nothing about the proof.",
        options: &[
            value("--proof"),
            value("--rom"),
            value("--backend"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "doctor",
        usage: "Usage: pokebrute doctor [--json] [--verbose] [--backend LIBRARY]\nCheck native bridge, worker, and session environment.",
        options: &[
            flag("--json"),
            flag("--verbose"),
            value("--backend"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "library",
        usage: "Usage: pokebrute library [--sessions DIRECTORY]\n  --sessions DIRECTORY  Where the sessions are. Default: the app's sessions.\nList sessions, their saved revisions, and what each holds, as JSON.\nReads only: no session lock, no file written, no save edited.\nOnly an identified ROM is counted. An unread box leaves a count incomplete.",
        options: &[value("--sessions"), flag("--help"), flag("-h")],
    },
    CommandSpec {
        name: "export",
        usage: "Usage: pokebrute export --session DIRECTORY [--revision N]\n  --session DIRECTORY  Session to export. Required.\n  --revision N  An older saved revision instead. Default: the newest.\nWrite a saved revision as exports/NAME/save.sav with a receipt\nthat names the game, its length (32768 bytes, or 131072 for a Game Boy\nAdvance game), and the clock handling, and print both as JSON. Earlier\nexports are kept. Refused while a window or a worker owns the session,\nwhen no revision has been saved yet, and when the newest revision could\nnot be read and an older one was recovered. This does not write a cartridge.",
        options: &[
            value("--session"),
            value("--revision"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "recover",
        usage: "Usage: pokebrute recover --session DIRECTORY [--acknowledge]\n  --session DIRECTORY  Session to look at. Required.\n  --acknowledge  Accept the recovered revision and remember that for the\n                 entries listed. Default: off, only report.\nAfter a power cut or a full disk, a session can hold an unfinished save\nor a revision that does not read back. It then opens at the newest valid\nrevision and waits for you to accept that. This prints that revision and\nthe entries behind the notice, as JSON. Nothing is deleted or moved, and\nanything found later needs its own acknowledgment. Refused while a window\nor a worker owns the session.",
        options: &[
            value("--session"),
            flag("--acknowledge"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "mcp",
        usage: "Usage: pokebrute mcp [--backend LIBRARY]\n  --backend LIBRARY  Native bridge for every tool. Default: as each command.\nServe the bounded commands to a local agent as Model Context Protocol\ntools, one JSON message a line on standard input and output.\nProtocol 2026-07-28, and the initialize handshake of 2025-11-25 and\n2025-06-18. No socket, no network call, no model, nothing collected.\nTools: doctor, library, session, inspect, prepare, reach, hunt, finds,\ngrind, travel, starter_search, export. A played tool needs an explicit budget,\nruns as the command of the same name, and takes the session writer lock.\nThere is no tool that edits a save, a DV, an item, or memory, no button\nstream, and no cartridge write. A tool call cannot choose the bridge.\nA cancelled or timed out tool stops its command and worker.",
        options: &[value("--backend"), flag("--help"), flag("-h")],
    },
    CommandSpec {
        name: "prepare",
        usage: "Usage: pokebrute prepare --rom FILE [--save FILE] --sessions DIRECTORY\nCreate a new session workspace from a ROM and optional save.",
        options: &[
            value("--rom"),
            value("--save"),
            value("--sessions"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "play",
        usage: "Usage: pokebrute play [--session DIRECTORY | --sessions DIRECTORY]\n       [--checkpoint ID] [--backend LIBRARY]\n  --session DIRECTORY  Open this game. Default: choose one in the window.\n  --checkpoint ID  With --session, start paused at this\n                   checkpoint, such as a hunt's match.\n  --sessions DIRECTORY  Folder of games to choose from. Default: the app's\n                        sessions.\nRun the desktop window with live game view and controller handoff. Without\n--session it opens on your games, where you can add one from files or read\none from a cartridge in a GB Operator. The cartridge is only read.",
        options: &[
            value("--session"),
            value("--sessions"),
            value("--backend"),
            value("--checkpoint"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "hunt-stats",
        usage: "Usage: pokebrute hunt-stats --report FILE\n  --report FILE  A starter-search report, as it printed it.\nSpeed, luck, and whether the rolled DVs look like fair dice.\nAttempts count from 1. Delays, and a report's own index, count from 0.",
        options: &[value("--report"), flag("--help"), flag("-h")],
    },
    CommandSpec {
        name: "hunt-charts",
        usage: "Usage: pokebrute hunt-charts --reports LIST --out DIRECTORY\n  --reports LIST  LABEL=FILE pairs, comma separated: starter-search\n                  reports and the label to show for each. A file name\n                  may hold a comma.\n  --out DIRECTORY  Where to write the SVG charts, summary.json, table.md.\nCharts of time to target, luck, speed, repeated DVs, and DV values.",
        options: &[
            value("--reports"),
            value("--out"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "starter-search",
        usage: "Usage: pokebrute starter-search --session DIRECTORY [options]\n  --session DIRECTORY  Session to search. Required.\n  --backend LIBRARY  Native bridge. Default: beside the program or build/native.\n  --attempts N  Attempts to run. Default: until the target is met, through\n                5000000 delays; 64 with --target best. Not with --delay.\n  --target SPEC  perfect, shiny, best, ATK,DEF,SPD,SPC (0-15 each), or\n                 shiny:ATK,DEF,SPD,SPC (at least these DVs and shiny).\n                 perfect is the game's best: Crystal 15/10/10/10 shiny,\n                 Red, Blue, and Yellow 15/15/15/15. best keeps the best in\n                 the budget. Default: perfect.\n                 LeafGreen: shiny, a nature, total:N (the least the six\n                 IVs add up to), several of them with commas\n                 (shiny,timid), or best. Default: shiny.\n  --starter NAME  Crystal: chikorita, cyndaquil, or totodile (default\n                  cyndaquil). Red, Blue, LeafGreen: charmander, squirtle,\n                  bulbasaur (default charmander).\n  --checkpoint ID  Checkpoint to replay. Default: walk to the starter first.\n  --from-delay N  First delay to try. Default: the first one no earlier\n                  run from the same start has played.\n  --another  Look for one more: go on after the delays already played, and\n             leave out the starter an earlier run found.\n  --fresh  Play from delay 0 again. Attempts already in the ledger are\n           counted as repeated.\n  --delay N  Replay one delay. Requires --checkpoint. Default: none.\n  --workers N  Parallel workers, 1 to 64. Default: 1.\n  --admission MODE  measured or fixed. Default: measured.\n  --short-wait  Crystal only: 256x256 arrival and wait split (<= 8.54 s).\n  --save VALUE  Only best writes the starter into the game. Default: off.\nSearch starter DVs, or LeafGreen's IVs, nature, and shininess, across\nparallel worker sessions. LeafGreen needs a new game, and --save best also\ncontinues the save from power-on to check it.\nEvery attempt is kept in the session's ledger directory, so running the\nsame command again goes on where it stopped, after Ctrl-C or a crash too.\nThe first Ctrl-C stops the search and prints its report.",
        options: &[
            value("--session"),
            value("--backend"),
            value("--attempts"),
            value("--target"),
            value("--starter"),
            value("--checkpoint"),
            value("--from-delay"),
            flag("--another"),
            flag("--fresh"),
            value("--delay"),
            value("--workers"),
            value("--admission"),
            flag("--short-wait"),
            value("--save"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "hunt",
        usage: "Usage: pokebrute hunt --session DIRECTORY --map NAME [options]\n       pokebrute hunt --session DIRECTORY --finds\n       pokebrute hunt --session DIRECTORY --set-aside ID\n  --session DIRECTORY  English Crystal 1.1 session. Required.\n  --backend LIBRARY  Native bridge. Default: beside the program or build/native.\n  --map NAME  Observation map, such as ROUTE_29. Required, except odd-egg.\n  --method NAME  grass, fish, headbutt, or odd-egg. Default: grass.\n  --target SPEC  perfect, shiny, perfect-dvs, species:N, or item:N.\n                 perfect is the best shiny, 15/10/10/10; shiny is any;\n                 perfect-dvs is 15/15/15/15. Default: perfect (shiny\n                 for odd-egg).\n  --frames N  Frames after the continue screen. Default: 20000.\n  --catch  On a match, throw balls from the bag, save in the game, and seal.\n  --checkpoint ID  Start at a find, to catch it later.\n  --workers N  Hunt with up to N workers on copies of the save, 1 to 64.\n               Not for odd-egg. Default: 1.\n  --wait N  Frames the first worker waits before its first step. Default:\n            the lowest free number no hunt from this save has planned.\n            A number that was used plays the same encounters again.\n  --admission MODE  measured adds workers while they help; fixed starts\n                    all of them. Default: measured.\n  --ask-if-several  With --catch: if several are found, catch none and\n                    list them.\n  --instead-of N  Go back past revision N, the newest, to catch a find\n                  from before it. The newest save then holds that find\n                  and nothing saved since.\n  --from-revision N  Hunt from the save of revision N instead of the newest,\n                     to meet again what an earlier hunt could not write.\n                     On copies: nothing is saved here. Not with --catch.\n  --finds  List every find, best first, with its state. No hunt.\n  --set-aside ID  Decide not to catch a find now, or, with the ID of a\n                  hunt, let go of what it lost, was cut short in, or\n                  left in missing folders. Nothing is deleted.\n  --pass-shinies  Also run from a shiny that is not the target. Without\n                  this, any shiny stops the hunt.\n  --fresh  Odd Egg: play from delay 0 again. Default: go on after the\n           delays earlier runs from this save played.\n  --trace  Write scene, place, battle, and text changes to standard error.\nWalk visible grass on that map and print each trial. A match stops\nbefore any further button, and its state is kept as a checkpoint.\nThe report names the published save revision the hunt started from.\nWithout --catch this does not save and does not seal.\nWith --catch a match is followed by balls from the Balls pocket. It never\nchooses FIGHT or RUN. A catch is saved in the game, and the keep record\nnames the revision before the encounter, the revision after that save,\nand the four DVs. A Pokemon that breaks out of every ball is not a keep.\nThe save must already be on that map.\nfish casts the rod registered on SELECT at the water the player faces.\nheadbutt answers YES at the tree the player faces. Neither walks, and\neach stops before a button unless the tile in front is water, or a\nheadbutt tree. A headbutt trial names the tree's score and its table.\nThe reach command's old-rod and headbutt stops are where they start.\nodd-egg starts in the Day Care facing the Day-Care Man, where the reach\ncommand's day-care stop ends. Each attempt restores that point, waits its\nown number of frames, talks to him, and reads the egg. An egg that does not\nmatch is never saved. --catch keeps a match: it lets him finish, saves in\nthe game, and seals. Without it a match is kept as a find: the point in\nfront of him and the wait, to catch it later.\nThe Odd Egg is 14 in 100 shiny, not one in 8192.\nTrials are kept in the session's ledger directory. The same save and the\nsame wait play the same trials, so ledger in the report counts new ones\nand repeats.\nA match, and a shiny that stops a hunt, is a find. It is undecided until\nit is caught and saved, or set aside, and until then no other hunt\nstarts in the session. Catching one sets aside the others of its hunt.\nA hunt that was cut short or lost an encounter is named until it is played\nagain or set aside, and nothing is caught from that save before.\nEach worker waits its own number of frames before its first step. The\nfirst hunt from a save starts at 0 and each later one takes free numbers,\nso the same command plays new encounters. Every find is kept in this\nsession before another worker stops. --catch then catches the best one:\nthe target before another shiny, then the DV total.",
        options: &[
            value("--session"),
            value("--backend"),
            value("--map"),
            value("--method"),
            value("--target"),
            value("--frames"),
            value("--checkpoint"),
            value("--workers"),
            value("--wait"),
            value("--admission"),
            flag("--catch"),
            flag("--ask-if-several"),
            value("--instead-of"),
            value("--from-revision"),
            flag("--finds"),
            value("--set-aside"),
            flag("--pass-shinies"),
            flag("--fresh"),
            flag("--trace"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "episode",
        usage: "Usage: pokebrute episode --session DIRECTORY [options]\n  --session DIRECTORY  English Crystal 1.1 session. Required.\n  --backend LIBRARY  Native bridge. Default: beside the program or build/native.\n  --starter NAME  chikorita, cyndaquil, or totodile. Default: cyndaquil.\n  --until MILESTONE  poke-balls, zephyr, old-rod, hive, or headbutt.\n      Default: headbutt.\n  --budget N  Frame budget per milestone. Default: 1600000.\n  --fanout N  Fork N copies at Azalea Gym door (hive/headbutt, 1 to 64).\n  --workers W  Parallel workers for --fanout (1 to 64). Default: 1.\nPlay Crystal Episode 1 milestones from a blank or current save through\nthe typed skill layer and write run-proof.json (schema 3) plus\nfanout-plan.json atomically into the session directory. Badge milestones\nalso save a side-branch checkpoint inside session/episode-branches.",
        options: &[
            value("--session"),
            value("--backend"),
            value("--starter"),
            value("--until"),
            value("--budget"),
            value("--fanout"),
            value("--workers"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "reach",
        usage: "Usage: pokebrute reach --session DIRECTORY [options]\n  --session DIRECTORY  English Crystal 1.1 session. Required.\n  --backend LIBRARY  Native bridge. Default: beside the program or build/native.\n  --starter NAME  chikorita, cyndaquil, or totodile. Default: cyndaquil.\n  --until STOP  grass, poke-balls, old-rod, headbutt, or day-care.\n      Default: grass.\n  --gym-level N  The lead challenges Falkner at this level, 1 to 30.\n      Default: 14.\n  --heal-below PERCENT  Go back to heal below this share of HP. Default: 50.\n      With less than 40, the lead also runs from wild battles later,\n      but not on the way to the grass and the Poke Balls.\n  --checkpoint ID  Go on from the recording an earlier reach ended with.\n      Keeps that run's starter, so not with --starter, and, unless\n      given, its settings.\n  --trace  Write scene, place, battle, and text changes to standard error.\nPlay from a new game, or the current save, to Route 29.\nStop on land once grass is visible, then save in the game.\nWith poke-balls, first carry the Mystery Egg from Route 30 to Elm,\nwhich is how the game hands over its first five Poke Balls.\nWith old-rod, play on from there: train on Route 31, win Falkner's badge,\ntake the egg from Elm's aide, cross Route 32, accept the Old Rod, put it\non SELECT, and stop on Route 32 facing water. It fights trainers and wild\nPokemon with the local move policy and heals at the Pokemon Centers.\nWith headbutt, play on again: Union Cave, Azalea Town, Kurt and the\nSlowpoke Well, Bugsy's badge, the rival, the Farfetch'd in Ilex Forest,\nHM01, and TM02. For Cut and then for Headbutt the lead forgets a move:\nits first with no power, or else its weakest. The game does not let\nCut be forgotten. The stop is in Ilex Forest facing a tree.\nWith day-care, play on north through the gate and up Route 34 into the\nDay Care, and stop facing the Day-Care Man without talking to him.\nThe report counts faints, lost battles, and blackouts, and names the\nrecording: every input from power-on to the save, kept in the session.\nThe recording is not replayed here. Without --checkpoint, a save that was\nplayed before counts losses only since this power-on.\nThis does not hunt and does not seal a result.",
        options: &[
            value("--session"),
            value("--backend"),
            value("--starter"),
            value("--until"),
            value("--gym-level"),
            value("--heal-below"),
            value("--checkpoint"),
            flag("--trace"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "grind",
        usage: "Usage: pokebrute grind --session DIRECTORY --target-level N [options]\n  --session DIRECTORY  Red, Blue, or Yellow session to continue. Required.\n  --backend LIBRARY  Native bridge. Default: beside the program or build/native.\n  --target-level N  Party-lead level to reach. Required.\n  --heal-below PERCENT  Heal below this HP percent. Default: 40.\n  --heal-at PLACE  auto, home, or center. Default: auto.\n  --wild POLICY  fight, flee, or catch. Default: fight.\n  --max-battles N  Stop after this many battles. Default: 100.\n  --save  Save in the game afterwards. Default: off. Also accepts true.\n    Nothing is saved when the controller comes back.\nLocal scripted co-player raising the party lead on Route 1.\nauto heals at the Viridian Pokemon Center once the save has been to\nViridian City, and with Mom until then.\nA battle or text that is open when the run is over is played to its\nend first, which can be one battle more than --max-battles.\nThe controller comes back when the lead faints, a move that does not\nfit is offered, a catch cannot be made, or what is open does not end.\n\"handback\" then says why.",
        options: &[
            value("--session"),
            value("--backend"),
            value("--target-level"),
            value("--heal-below"),
            value("--heal-at"),
            value("--wild"),
            value("--max-battles"),
            flag("--save"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "travel",
        usage: "Usage: pokebrute travel --session DIRECTORY --to PLACE [options]\n  --session DIRECTORY  Red, Blue, or Yellow session to continue. Required.\n  --backend LIBRARY  Native bridge. Default: beside the program or build/native.\n  --to PLACE  viridian-city, center, or route-1. Required.\n  --wild POLICY  fight, flee, or catch. Default: flee.\n  --save  Save in the game afterwards. Default: off.\n  --trace  Write scene, place, battle, and text changes to standard error.\nLocal scripted co-player walking one segment of Red, Blue, or Yellow.\nStart on Route 1, in Viridian City, or in its Pokemon Center.\ncenter heals at the Viridian Pokemon Center and stops at its door.\nroute-1 stops on the nearest Route 1 grass.\nThe controller comes back when the lead faints or a move is offered.",
        options: &[
            value("--session"),
            value("--backend"),
            value("--to"),
            value("--wild"),
            flag("--save"),
            flag("--trace"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "cart-info",
        usage: "Usage: pokebrute cart-info [--port DEVICE]\n  --port DEVICE  Serial device of the reader.\n                 Default: the GB Operator found on USB (Linux).\nAsk a GB Operator for its firmware and the inserted cartridge.\nRead only.",
        options: &[value("--port"), flag("--help"), flag("-h")],
    },
    CommandSpec {
        name: "cart-dump",
        usage: "Usage: pokebrute cart-dump --out DIRECTORY [--port DEVICE]\n  --out DIRECTORY  New directory for game.gb, save.sav, and receipt.json.\n                   It must not exist.\n  --port DEVICE  Serial device of the reader.\n                 Default: the GB Operator found on USB (Linux).\nRead the ROM, save, and clock of a Game Boy cartridge in a GB Operator.\nThe save is read twice and must agree. Nothing is written to the cartridge.",
        options: &[value("--out"), value("--port"), flag("--help"), flag("-h")],
    },
    CommandSpec {
        name: "cart-write",
        usage: "Usage: pokebrute cart-write --save FILE --backup DIRECTORY [--confirm CODE]\n  --save FILE  Save to put on the cartridge, such as an export.\n  --backup DIRECTORY  New directory for the cartridge's current save.\n  --confirm CODE  The code a run without it printed. Without it,\n                  nothing is written: the plan and the code are shown.\n  --replace-progress  Write even though the cartridge has moved on from\n                  the save the file was made from. Default: refuse.\n  --port DEVICE  Serial device of the reader.\nReplace a cartridge's save. The cartridge ROM must be the save's game,\nthe current save is backed up first, and the result is read back.\nThe clock and the ROM are never written.",
        options: &[
            value("--save"),
            value("--backup"),
            value("--confirm"),
            flag("--replace-progress"),
            value("--port"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "cart-verify",
        usage: "Usage: pokebrute cart-verify --save FILE [--port DEVICE]\n  --save FILE  Save file the cartridge should now hold, such as an export.\n  --port DEVICE  Serial device of the reader.\n                 Default: the GB Operator found on USB (Linux).\nRead the cartridge save twice and compare it with FILE, byte for byte.\nA clock footer in FILE is not cartridge memory and is not compared.\nUse it after writing a save with Playback. Nothing is written.",
        options: &[value("--save"), value("--port"), flag("--help"), flag("-h")],
    },
    CommandSpec {
        name: "inspect",
        usage: "Usage: pokebrute inspect --rom FILE --save FILE\nRead ROM and save files, emitting JSON summary.",
        options: &[value("--rom"), value("--save"), flag("--help"), flag("-h")],
    },
    CommandSpec {
        name: "smoke",
        usage: "Usage: pokebrute smoke --session DIRECTORY [--backend LIBRARY]\nExercise basic title, menu, and save cycles in a worker.\nThe session needs a save: one prepared with a save file, or a new game that\nwas saved in the game. A new game without one fails at the export.",
        options: &[
            value("--session"),
            value("--backend"),
            flag("--help"),
            flag("-h"),
        ],
    },
    CommandSpec {
        name: "worker",
        usage: "Usage: pokebrute worker --session DIRECTORY [--backend LIBRARY]\n       [--video on|off] [--probe]\nRun one game session. --probe checks the native bridge without a session.",
        options: &[
            value("--session"),
            value("--backend"),
            value("--video"),
            flag("--probe"),
            flag("--help"),
            flag("-h"),
        ],
    },
];

/// Whether a GB Operator is plugged in where this program can find it.
#[cfg(feature = "desktop")]
fn cart_reader_attached() -> Result<()> {
    #[cfg(unix)]
    return serial::find().map(|_| ());
    #[cfg(not(unix))]
    Err("The cartridge reader works on Linux and macOS for now.".into())
}

#[cfg(unix)]
fn cart_reader(
    options: &BTreeMap<String, String>,
) -> Result<pokebrute::cart::Operator<serial::Serial>> {
    let port = match options.get("--port") {
        Some(port) => PathBuf::from(port),
        None => serial::find()?,
    };
    Ok(pokebrute::cart::Operator::new(serial::Serial::open(&port)?))
}

#[cfg(not(unix))]
fn cart_reader(_: &BTreeMap<String, String>) -> Result<pokebrute::cart::Operator<NoSerial>> {
    Err("The cartridge reader commands support Linux and macOS for now.".into())
}

#[cfg(not(unix))]
struct NoSerial;

#[cfg(not(unix))]
mod serial {
    pub fn signals_held<T>(f: impl FnOnce() -> T) -> T {
        f()
    }
}

#[cfg(not(unix))]
impl pokebrute::cart::Transport for NoSerial {
    fn write(&mut self, _: &[u8], _: std::time::Duration) -> Result<()> {
        Err("unsupported".into())
    }
    fn read(&mut self, _: usize, _: std::time::Duration) -> Result<Vec<u8>> {
        Err("unsupported".into())
    }
}

fn cart_info(options: &BTreeMap<String, String>) -> Result<()> {
    let mut reader = cart_reader(options)?;
    let signature = reader.signature()?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "protocol": reader.protocol(),
            "signature": signature,
            "reads_clock": signature.reads_clock(),
        }))?
    );
    Ok(())
}

/// The reader and the inserted cartridge, Game Boy or Game Boy Advance.
fn any_cartridge(
    options: &BTreeMap<String, String>,
) -> Result<(
    pokebrute::cart::Operator<impl pokebrute::cart::Transport>,
    pokebrute::cart::Signature,
    pokebrute::cart::Cartridge,
)> {
    let mut reader = cart_reader(options)?;
    let signature = reader.signature()?;
    let cartridge = signature
        .cartridge
        .clone()
        .ok_or("No cartridge is inserted in the reader")?;
    if !matches!(cartridge.platform, "gb" | "gba") {
        return Err(format!(
            "This reads Game Boy, Game Boy Color, and Game Boy Advance cartridges; the reader reports {}",
            cartridge.platform
        )
        .into());
    }
    // Measured on an Emerald cartridge with poor contact: no logo, a zero
    // key, and data packets that carry the reader's unstable marker.
    if cartridge.platform == "gba" && !cartridge.nintendo_logo {
        return Err(
            "The reader cannot see the cartridge's Nintendo logo: reseat it and clean its contacts"
                .into(),
        );
    }
    Ok((reader, signature, cartridge))
}

/// The reader and the inserted Game Boy cartridge.
fn gb_cartridge(
    options: &BTreeMap<String, String>,
) -> Result<(
    pokebrute::cart::Operator<impl pokebrute::cart::Transport>,
    pokebrute::cart::Signature,
    pokebrute::cart::Cartridge,
)> {
    let mut reader = cart_reader(options)?;
    let signature = reader.signature()?;
    let cartridge = signature
        .cartridge
        .clone()
        .ok_or("No cartridge is inserted in the reader")?;
    if cartridge.platform != "gb" {
        return Err(format!(
            "This reads Game Boy and Game Boy Color cartridges; the reader reports {}",
            cartridge.platform
        )
        .into());
    }
    Ok((reader, signature, cartridge))
}

/// The save, read twice; the reads must agree byte for byte.
fn read_save_twice(
    reader: &mut pokebrute::cart::Operator<impl pokebrute::cart::Transport>,
    cartridge: &pokebrute::cart::Cartridge,
) -> Result<Vec<u8>> {
    let first = reader.read_save(cartridge)?;
    let second = reader.read_save(cartridge)?;
    if first != second {
        return Err(
            "Two reads of the save differ; reseat the cartridge and clean its contacts".into(),
        );
    }
    Ok(first)
}

/// Replace a cartridge's save after identifying the destination and backing
/// it up. A run without `--confirm` writes nothing and prints the code that
/// authorizes this exact change: it covers the cartridge's current save and
/// the new one, so a changed cartridge or file stops the write.
fn cart_write(file: &Path, backup: &Path, options: &BTreeMap<String, String>) -> Result<()> {
    let bytes = game::read_bounded(file, game::MAX_IMPORTED_SAVE, "save")?;
    let new = game::cartridge_sram(&bytes)?.to_vec();
    if backup.exists() {
        return Err(format!(
            "{} already exists; name a new backup directory",
            backup.display()
        )
        .into());
    }
    let (mut reader, signature, cartridge) = gb_cartridge(options)?;
    if !signature.streaming() {
        return Err(
            "Writing a save needs reader firmware 9.5.1 or later; nothing was written".into(),
        );
    }
    if usize::try_from(cartridge.save_size)? != new.len() {
        return Err(format!(
            "The cartridge has {} bytes of save memory and the file {}; nothing was written",
            cartridge.save_size,
            new.len()
        )
        .into());
    }
    // A ROM that fails to identify is refused below, so one read is enough.
    let rom = reader.read_game(&cartridge)?;
    let game = game::Game::identify(&rom)
        .map_err(|error| format!("The cartridge is not a supported game build: {error}"))?;
    // An export or a cart-write backup names the ROM it belongs to, and a
    // backup names its own hash.
    let receipt_path = file.with_file_name("receipt.json");
    let receipt: Option<serde_json::Value> = if receipt_path.exists() {
        Some(game::read_json(&receipt_path, 1 << 20, "receipt")?)
    } else {
        None
    };
    if let Some(made_with) = receipt.as_ref().and_then(|r| r["rom_sha256"].as_str())
        && made_with != game::sha256(&rom)
    {
        return Err("The file's receipt names a different ROM than this cartridge".into());
    }
    let current = read_save_twice(&mut reader, &cartridge)?;
    // A cart-write backup is a restore only while the cartridge still holds
    // the save that replaced it: then restoring loses nothing but that
    // write. Only then may it hold a save that does not pass the checks (a
    // blank or damaged cartridge save). A receipt alone proves nothing.
    let restoring = receipt.as_ref().is_some_and(|r| {
        r["replaced_by_sha256"].as_str() == Some(game::sha256(&current).as_str())
            && r["sram_sha256"].as_str() == Some(game::sha256(&new).as_str())
    });
    let new_summary = match game.inspect_save(&new) {
        Ok(summary) => serde_json::to_value(summary)?,
        Err(error) if restoring => serde_json::json!({
            "restoring_backup": true,
            "check": error.to_string(),
        }),
        Err(error) => {
            return Err(format!("The file is not a valid {} save: {error}", game.name()).into());
        }
    };
    // An export names the save its session started from. A cartridge that
    // no longer holds it has progress the export does not: play on the Game
    // Boy since the dump, or another write. Replacing that needs saying so.
    let started_from = receipt
        .as_ref()
        .and_then(|r| r["source_sram_sha256"].as_str())
        .map(str::to_owned);
    let moved_on = started_from
        .as_deref()
        .is_some_and(|hash| hash != game::sha256(&current))
        && current != new;
    if moved_on
        && !restoring
        && !options.contains_key("--replace-progress")
        && game.inspect_save(&current).is_err()
    {
        return Err("The cartridge's save does not pass its checks and is not the one this file was made from. An interrupted write leaves it like that. Nothing was written. To put the earlier save back, write cart-before.sav from that write's backup folder; to write this file instead, run again with --replace-progress (what is there now is still backed up first).".into());
    }
    if moved_on && !restoring && !options.contains_key("--replace-progress") {
        return Err("The cartridge no longer holds the save this file was made from: it has progress since (play on the Game Boy, or another write), and writing would replace it. Nothing was written. Dump the cartridge and hunt from that save, or run again with --replace-progress to replace it anyway (it is still backed up first).".into());
    }
    // A file that does not say what it was made from (no receipt, or a new
    // game) cannot show the cartridge's save is not newer. A valid save on
    // the cartridge is then replaced only when asked.
    let unknown_origin = started_from.is_none()
        && !restoring
        && current != new
        && game.inspect_save(&current).is_ok();
    if unknown_origin && !options.contains_key("--replace-progress") {
        return Err("Nothing says which save this file was made from, so it cannot be shown that the cartridge's save is not newer, and writing would replace it. Nothing was written. Write an export made from a dump of this cartridge, or run again with --replace-progress to replace it anyway (it is still backed up first).".into());
    }
    if current == new {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "written": false,
                "reason": "The cartridge already holds this save.",
            }))?
        );
        return Ok(());
    }
    // The code covers this cartridge (its ROM and the reader's key for it)
    // and both saves, so it cannot authorize a write to another cartridge.
    let code = game::sha256(
        &[
            game::sha256(&rom).as_bytes(),
            cartridge.key.as_bytes(),
            current.as_slice(),
            new.as_slice(),
        ]
        .concat(),
    )[..12]
        .to_owned();
    let current_summary = match game.inspect_save(&current) {
        Ok(summary) => serde_json::to_value(summary)?,
        Err(error) => serde_json::json!({ "error": error.to_string() }),
    };
    let mut plan = serde_json::json!({
        "game": game.id(),
        "firmware": signature.firmware,
        "cartridge_now": current_summary,
        "cartridge_now_sha256": game::sha256(&current),
        "file_made_from_sha256": started_from,
        "replaces_newer_progress": moved_on,
        "origin_unknown": unknown_origin,
        "will_hold": new_summary,
        "will_hold_sha256": game::sha256(&new),
        "backup": backup.display().to_string(),
        "confirm": code,
    });
    match options.get("--confirm") {
        None => {
            plan["written"] = serde_json::json!(false);
            plan["next"] = serde_json::json!(format!(
                "Nothing was written. To replace the cartridge's save, run again with --confirm {code}"
            ));
            println!("{}", serde_json::to_string_pretty(&plan)?);
            return Ok(());
        }
        Some(given) if *given != code => {
            return Err("The confirm code does not match: the cartridge or the file changed. Run again without --confirm.".into());
        }
        Some(_) => {}
    }
    // Back up before any byte is written, with the clock when it reads.
    let mut kept = current.clone();
    let clock = if game == game::Game::Crystal && signature.reads_clock() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let packet = reader.read_clock_packet().map_err(|error| {
            format!("The clock did not read ({error}); nothing was written. Run again.")
        })?;
        match pokebrute::cart::clock_footer(&packet, i64::try_from(now)?) {
            Ok(footer) => {
                kept.extend_from_slice(&footer);
                "footer appended".to_owned()
            }
            Err(error) => format!("not appended: {error}"),
        }
    } else {
        "none".to_owned()
    };
    let made = (|| -> Result<()> {
        std::fs::create_dir(backup)?;
        session::write_new(&backup.join("cart-before.sav"), &kept)?;
        session::write_new(
        &backup.join("receipt.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "game": game.id(),
            "rom_sha256": game::sha256(&rom),
            "sram_sha256": game::sha256(&current),
            "clock": clock,
            "replaced_by_sha256": game::sha256(&new),
            "note": "The cartridge's save before cart-write, made before the write was sent; the cart-write output says whether it was. Restore it with cart-write --save cart-before.sav --backup NEW_DIRECTORY.",
        }))?
        .as_bytes(),
        )
    })();
    if let Err(error) = made {
        return Err(format!(
            "The backup could not be made in {} ({error}); nothing was written to the cartridge",
            backup.display()
        )
        .into());
    }
    // The backup must survive a crash or power loss during the write.
    let durable = (|| -> Result<()> {
        session::durable::sync_directory(backup)?;
        session::durable::sync_parent(backup)?;
        // The backup on disk, not the copy in memory, is what a restore uses.
        let on_disk = std::fs::read(backup.join("cart-before.sav"))?;
        if on_disk.get(..current.len()) != Some(current.as_slice()) {
            return Err("the backup file does not read back as the cartridge's save".into());
        }
        Ok(())
    })();
    if let Err(error) = durable {
        return Err(format!(
            "The backup in {} could not be confirmed ({error}); nothing was written to the cartridge",
            backup.display()
        )
        .into());
    }
    // The result is printed before held signals are let through, so a
    // Ctrl-C pressed during the write cannot hide whether it succeeded.
    serial::signals_held(|| -> Result<()> {
        reader
            .write_save(&cartridge, &new, &current)
            .map_err(|error| {
                format!(
                    "{error}. The previous save is in {}",
                    backup.join("cart-before.sav").display()
                )
            })?;
        plan["written"] = serde_json::json!(true);
        plan["verified"] = serde_json::json!("read back twice and equal to the file");
        println!("{}", serde_json::to_string_pretty(&plan)?);
        Ok(())
    })
}

/// Compare the cartridge's save with a file it should now hold.
fn cart_verify(file: &Path, options: &BTreeMap<String, String>) -> Result<()> {
    let expected = game::read_bounded(file, game::MAX_IMPORTED_SAVE, "save")?;
    let expected = game::cartridge_sram(&expected)?;
    let (mut reader, _, cartridge) = gb_cartridge(options)?;
    let actual = read_save_twice(&mut reader, &cartridge)?;
    let differing: Vec<usize> = (0..actual.len().max(expected.len()))
        .filter(|&index| actual.get(index) != expected.get(index))
        .collect();
    let report = serde_json::json!({
        "matches": differing.is_empty(),
        "cartridge_sram_sha256": game::sha256(&actual),
        "file_sram_sha256": game::sha256(expected),
        "differing_bytes": differing.len(),
        "first_difference": differing.first(),
        "note": "Read only. A clock footer is not cartridge memory and is not compared.",
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    if !differing.is_empty() {
        return Err("The cartridge does not hold this save".into());
    }
    Ok(())
}

/// Read a Game Boy cartridge into a new directory. The save is read twice
/// and the two reads must match byte for byte; a clock cartridge also gets
/// the 48-byte footer emulators expect. Only read commands exist.
fn cart_dump(out: &Path, options: &BTreeMap<String, String>) -> Result<()> {
    println!("{}", dump_cartridge(out, options, |_| Ok(()))?);
    Ok(())
}

/// `cart-dump` without the printing: returns the receipt. `accept` sees what
/// the reader says about the cartridge and can refuse it before the long read.
fn dump_cartridge(
    out: &Path,
    options: &BTreeMap<String, String>,
    accept: impl FnOnce(&pokebrute::cart::Cartridge) -> Result<()>,
) -> Result<String> {
    use pokebrute::cart::Header;
    let started = std::time::Instant::now();
    if out.exists() {
        return Err(format!("{} already exists; name a new directory", out.display()).into());
    }
    let parent = out
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !parent.is_dir() {
        return Err(format!("{} is not a directory", parent.display()).into());
    }
    let (mut reader, signature, cartridge) = any_cartridge(options)?;
    accept(&cartridge)?;
    let (rom, rom_read) = reader.read_game_agreed(&cartridge, 4)?;
    if cartridge.platform == "gba" {
        return gba_dump(out, reader, signature, cartridge, (rom, rom_read), started);
    }
    let header = Header::parse(&rom)?;
    let identified = game::Game::identify(&rom).ok();
    if identified.is_none() && !header.header_checksum_ok {
        return Err(
            "The ROM header check failed: reseat the cartridge and clean its contacts".into(),
        );
    }
    // A cartridge without save memory still dumps its ROM.
    let mut save = if cartridge.save_size == 0 {
        Vec::new()
    } else {
        read_save_twice(&mut reader, &cartridge)?
    };
    let sram_len = save.len();
    // A clock that cannot be trusted is recorded, and the save is kept
    // without a footer instead of losing the dump.
    let clock = if header.has_clock && signature.reads_clock() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        match reader.read_clock_packet() {
            Err(error) => serde_json::json!({
                "state": "not appended: the clock did not read",
                "reason": error.to_string(),
            }),
            Ok(packet) => {
                let registers = pokebrute::cart::clock_registers(&packet);
                match pokebrute::cart::clock_footer(&packet, i64::try_from(now)?) {
                    Ok(footer) => {
                        save.extend_from_slice(&footer);
                        let (halted, day_overflow) =
                            pokebrute::cart::clock_flags(&packet).unwrap_or_default();
                        serde_json::json!({
                            "state": "footer appended: MBC3 registers and the host time",
                            "registers": registers,
                            "halted": halted,
                            "day_overflow": day_overflow,
                        })
                    }
                    Err(error) => serde_json::json!({
                        "state": "not appended: the clock reading is not valid",
                        "reason": error.to_string(),
                        "registers": registers,
                    }),
                }
            }
        }
    } else if header.has_clock {
        serde_json::json!({ "state": "not read: reader firmware older than 9.5" })
    } else {
        serde_json::json!({ "state": "none: the cartridge has no clock" })
    };
    let summary = match identified {
        Some(game) if sram_len > 0 => Some(game.inspect_save(game::cartridge_sram(&save)?)),
        _ => None,
    };

    let receipt = serde_json::json!({
        "reader": "GB Operator",
        "firmware": signature.firmware,
        "protocol": reader.protocol(),
        "cartridge": cartridge,
        "header": header,
        "rom_read": rom_read,
        "rom_bytes": rom.len(),
        "rom_sha256": game::sha256(&rom),
        "game": identified.map(game::Game::id),
        "save_bytes": save.len(),
        "save_sha256": game::sha256(&save),
        "sram_sha256": game::sha256(&save[..sram_len]),
        "save_reads_agree": sram_len > 0,
        "clock": clock,
        "save": match &summary {
            Some(Ok(summary)) => serde_json::to_value(summary)?,
            Some(Err(error)) => serde_json::json!({ "error": error.to_string() }),
            None => serde_json::Value::Null,
        },
        "elapsed_ms": started.elapsed().as_millis(),
        "note": "Read only. Nothing was written to the cartridge.",
    });
    let text = serde_json::to_string_pretty(&receipt)?;
    publish_dump(
        out,
        &[
            ("game.gb", &rom),
            ("save.sav", &save),
            ("receipt.json", text.as_bytes()),
        ],
    )?;
    Ok(text)
}

/// Write a dump's files into a hidden staging directory beside `out`, then
/// rename it into place: a failed dump leaves no half-written directory, and
/// `out` appears only once every file is complete and synced.
fn publish_dump(out: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    let name = out
        .file_name()
        .ok_or("Name a directory for the dump")?
        .to_string_lossy();
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = parent.join(format!(".{name}.partial-{}", std::process::id()));
    std::fs::create_dir(&staging).map_err(|error| game::named(&staging, error))?;
    let written = files
        .iter()
        .try_for_each(|(file, bytes)| session::write_new(&staging.join(file), bytes))
        .and_then(|()| session::durable::sync_directory(&staging));
    if let Err(error) = written {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    if out.exists() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!(
            "{} appeared during the dump; it was not replaced",
            out.display()
        )
        .into());
    }
    session::durable::rename(&staging, out)
}

/// The GBA half of `cart-dump`: header, save chip from the ROM, the save
/// read twice. The cartridge clock (Emerald has one) is not read yet.
fn gba_dump(
    out: &Path,
    mut reader: pokebrute::cart::Operator<impl pokebrute::cart::Transport>,
    signature: pokebrute::cart::Signature,
    mut cartridge: pokebrute::cart::Cartridge,
    (rom, rom_read): (Vec<u8>, pokebrute::cart::RomRead),
    started: std::time::Instant,
) -> Result<String> {
    let header = pokebrute::cart::GbaHeader::parse(&rom)?;
    if !header.header_checksum_ok {
        return Err(
            "The ROM header check failed: reseat the cartridge and clean its contacts".into(),
        );
    }
    let (chip, implied, library) = pokebrute::cart::gba_save_chip(&rom)
        .ok_or("The ROM names no save library, so its save chip is unknown")?;
    if implied.is_some_and(|size| size != cartridge.save_size) {
        return Err(format!(
            "{library} implies {} bytes of save, but the reader reports {}; nothing was read",
            implied.unwrap_or_default(),
            cartridge.save_size
        )
        .into());
    }
    if chip == pokebrute::cart::SaveChip::Eeprom && !matches!(cartridge.save_size, 512 | 8192) {
        return Err(format!(
            "{library} is EEPROM, which holds 512 or 8192 bytes, but the reader reports {}; nothing was read",
            cartridge.save_size
        )
        .into());
    }
    cartridge.save_chip = Some(chip);
    let save = read_save_twice(&mut reader, &cartridge)?;

    let receipt = serde_json::json!({
        "reader": "GB Operator",
        "firmware": signature.firmware,
        "protocol": reader.protocol(),
        "cartridge": cartridge,
        "header": header,
        "save_library": library,
        "rom_read": rom_read,
        "rom_bytes": rom.len(),
        "rom_sha256": game::sha256(&rom),
        "game": serde_json::Value::Null,
        "save_bytes": save.len(),
        "save_sha256": game::sha256(&save),
        "save_reads_agree": true,
        "clock": { "state": "not read: GBA cartridge clocks are not handled yet" },
        "elapsed_ms": started.elapsed().as_millis(),
        "note": "Read only. Nothing was written to the cartridge.",
    });
    let text = serde_json::to_string_pretty(&receipt)?;
    publish_dump(
        out,
        &[
            ("game.gba", &rom),
            ("save.sav", &save),
            ("receipt.json", text.as_bytes()),
        ],
    )?;
    Ok(text)
}

fn command_spec(command: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|spec| spec.name == command)
}

fn command_help(command: &str) -> &'static str {
    command_spec(command).map_or("Run pokebrute --help.", |spec| spec.usage)
}

fn parse_options(
    command: &str,
    args: impl Iterator<Item = String>,
) -> Result<BTreeMap<String, String>> {
    let spec = command_spec(command)
        .ok_or_else(|| format!("Unknown command '{command}'. Run pokebrute --help."))?;
    let args: Vec<String> = args.collect();
    let mut options = BTreeMap::new();
    let mut index = 0;
    while index < args.len() {
        let key = args[index].clone();
        let Some(known) = spec.options.iter().find(|option| option.name == key) else {
            if key.starts_with("--") || key == "-h" {
                return Err(format!(
                    "Unknown option {key} for '{command}'. Run pokebrute {command} --help."
                )
                .into());
            }
            return Err(format!("Unexpected argument: {key}").into());
        };
        index += 1;
        // Grind also accepts the historical `--save true`.
        let value = if known.flag {
            if command == "grind"
                && key == "--save"
                && index < args.len()
                && !args[index].starts_with("--")
            {
                let value = args[index].clone();
                index += 1;
                if value != "true" {
                    return Err("--save accepts only: true".into());
                }
                value
            } else {
                "true".into()
            }
        } else if index >= args.len() || args[index].starts_with("--") {
            return Err(format!("{key} requires a value").into());
        } else {
            let value = args[index].clone();
            index += 1;
            value
        };
        if options.insert(key, value).is_some() {
            return Err("Duplicate option".into());
        }
    }
    Ok(options)
}

fn video_option(options: &BTreeMap<String, String>) -> Result<bool> {
    match options.get("--video").map(String::as_str) {
        None | Some("on") => Ok(true),
        Some("off") => Ok(false),
        Some(_) => Err("--video accepts on or off".into()),
    }
}

fn print_version(options: &BTreeMap<String, String>) -> Result<()> {
    println!(
        "pokebrute {} commit {}",
        env!("CARGO_PKG_VERSION"),
        env!("POKEBRUTE_COMMIT")
    );
    match backend(options) {
        Ok(path) => match runtime::describe(&path) {
            Ok(info) => println!("engine {} abi {}", info.engine, info.abi),
            Err(error) => println!("engine unavailable: {error}"),
        },
        Err(error) => println!("engine unavailable: {error}"),
    }
    Ok(())
}

fn smoke(directory: &Path, options: &BTreeMap<String, String>) -> Result<()> {
    use pokebrute::control::Owner;
    use pokebrute::{client::Client, protocol::Command};
    let game = session_game(directory)?;
    let backend = backend(options)?;
    let started = std::time::Instant::now();
    let mut client = Client::spawn(&std::env::current_exe()?, directory, &backend)?;
    let first = client.request(Command::Control {
        owner: Owner::Agent,
    })?;
    let agent_epoch = first.header.epoch;
    let mut reply = client.request(Command::Step {
        frames: 120,
        keys: 0,
        epoch: agent_epoch,
        owner: Owner::Agent,
    })?;
    if reply.header.title_byte != b'P' || reply.pixels.len() != game.platform().frame_bytes() {
        return Err("ROM memory/frame check failed".into());
    }
    // Bounded title/menu inputs on an isolated branch, never the source save.
    for (keys, frames) in [
        (0, 120),
        (0, 120),
        (0, 120),
        (0, 120),
        (0, 120),
        (0, 120),
        (8, 8),
        (0, 120),
        (0, 120),
        (1, 8),
        (0, 120),
        (0, 120),
    ] {
        reply = client.request(Command::Step {
            frames,
            keys,
            epoch: agent_epoch,
            owner: Owner::Agent,
        })?;
        if reply.header.error.is_some() {
            return Err("Bounded input was rejected".into());
        }
    }
    let manual = client.request(Command::Control {
        owner: Owner::Manual,
    })?;
    let stale = client.request(Command::Step {
        frames: 1,
        keys: 1,
        epoch: agent_epoch,
        owner: Owner::Agent,
    })?;
    if stale.header.error.is_none() || stale.header.frame != reply.header.frame {
        return Err("Stale action advanced the game".into());
    }
    let paused = client.request(Command::Control {
        owner: Owner::Paused,
    })?;
    let rejected = client.request(Command::Step {
        frames: 1,
        keys: 1,
        epoch: paused.header.epoch,
        owner: Owner::Manual,
    })?;
    if rejected.header.error.is_none() || rejected.header.frame != reply.header.frame {
        return Err("Paused session accepted input".into());
    }
    let exported = client.request(Command::Export)?;
    let export = exported.header.export.ok_or_else(|| {
        exported
            .header
            .error
            .or(exported.header.save_error)
            .unwrap_or_else(|| "No export returned".into())
    })?;
    let bytes = game::read_bounded(Path::new(&export), game.save_bytes(), "export")?;
    let summary = game.inspect_save(&bytes)?;
    client.stop()?;
    drop(client);
    let reopened = session::Session::open(directory)?;
    // Stepping the title screen rewrites only the game's scratch SRAM (Gen 1
    // decompresses pictures there), which persist deliberately skips. The
    // saved progress outside scratch memory must match exactly.
    if !reopened.game.same_progress(&reopened.save, &bytes) {
        return Err("Reopened session differs from the exported saved progress".into());
    }
    let (width, height) = game.platform().screen();
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    for pixel in reply.pixels.as_chunks::<4>().0 {
        ppm.extend_from_slice(&pixel[..3]);
    }
    let image_path = directory.join("smoke-frame.ppm");
    game::write_no_follow(&image_path, &ppm)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "status": "passed", "frames": reply.header.frame, "title_byte": reply.header.title_byte,
            "stale_action_rejected": true, "pause_rejected_input": true, "manual_epoch": manual.header.epoch,
            "save_reopened_identically": true, "revision": reopened.revision(),
            "elapsed_ms": started.elapsed().as_millis(), "frame": image_path, "export": export, "save": summary,
            "limits": ["No physical cartridge test", "No audio playback", "Export checksum/party checks are not a full progress round trip"]
        }))?
    );
    Ok(())
}

/// Search starter DVs through gameplay. Without --checkpoint, the session is
/// driven to the starter (Oak's lab in a new Yellow game, or Elm's lab from a
/// Crystal save) and a pre-starter checkpoint is created. --delay replays one
/// known attempt from an existing checkpoint, such as a hunt report's best.
/// Analyze a starter-search report: the printed output or the bare report.
fn hunt_stats(file: &Path) -> Result<()> {
    let report = read_report(file)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&pokebrute::stats::analyze(&report))?
    );
    Ok(())
}

fn read_report(file: &Path) -> Result<pokebrute::search::Report> {
    let value: serde_json::Value = game::read_json(file, 256 * 1024 * 1024, "report")?;
    let report = value.get("report").cloned().unwrap_or(value);
    let gen3 = report["game_id"]
        .as_str()
        .and_then(game::Game::from_id)
        .filter(|game| game.gen3());
    if let Some(game) = gen3 {
        return Err(format!(
            "{} is a {} report. Statistics and charts read DVs, so they cover Game Boy reports only; a {} report counts its own attempts, repeats, and shinies under ledger.cumulative",
            file.display(),
            game.name(),
            game.name()
        )
        .into());
    }
    Ok(serde_json::from_value(report)
        .map_err(|error| format!("{} is not a starter-search report: {error}", file.display()))?)
}

/// Split `--reports` into labels and files. A comma separates two pairs, and
/// can also be part of a file's name: what follows it is a pair of its own
/// when it holds a '=', unless only the longer name is a file.
fn report_list(list: &str, is_file: impl Fn(&str) -> bool) -> Result<Vec<(String, String)>> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for piece in list.split(',') {
        if let Some((_, file)) = pairs.last_mut() {
            let longer = format!("{file},{piece}");
            if is_file(longer.trim()) || (!piece.contains('=') && !is_file(file.trim())) {
                *file = longer;
                continue;
            }
        }
        if piece.trim().is_empty() {
            continue;
        }
        let (label, file) = piece
            .split_once('=')
            .ok_or_else(|| format!("'{piece}' is not LABEL=FILE"))?;
        pairs.push((label.trim().to_owned(), file.to_owned()));
    }
    for (_, file) in &mut pairs {
        *file = file.trim().to_owned();
    }
    Ok(pairs)
}

fn hunt_charts(list: &str, out: &Path) -> Result<()> {
    use pokebrute::charts;
    let mut hunts = Vec::new();
    for (label, file) in report_list(list, |file| Path::new(file).is_file())? {
        hunts.push(charts::summarize(&label, &read_report(Path::new(&file))?));
    }
    if hunts.is_empty() {
        return Err("--reports names no reports".into());
    }
    std::fs::create_dir_all(out).map_err(|error| game::named(out, error))?;
    let write = |name: &str, text: String| {
        let path = out.join(name);
        std::fs::write(&path, text).map_err(|error| game::named(&path, error))
    };
    let mut written = Vec::new();
    for chart in charts::draw(&hunts) {
        write(&chart.name, chart.svg)?;
        written.push(chart.name);
    }
    write("summary.json", serde_json::to_string_pretty(&hunts)? + "\n")?;
    write("table.md", charts::table(&hunts))?;
    written.extend(["summary.json".to_owned(), "table.md".to_owned()]);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({"out": out, "written": written}))?
    );
    Ok(())
}

/// What differs between the games in one `starter-search` command.
struct Setup<V: pokebrute::search::Roll> {
    game: game::Game,
    choice: V::Choice,
    target: Option<V::Target>,
    /// What a proof calls this search.
    method: String,
    /// The same in the ledger's key, which also has to say how a delay's
    /// number is played.
    ledger_method: String,
    /// What a command that plays one delay again must also be given, when the
    /// checkpoint comes before the choice of starter.
    replay: String,
    /// Printed with a report that met its target.
    note: Option<&'static str>,
}

fn starter_search(options: &BTreeMap<String, String>) -> Result<()> {
    use pokebrute::{
        game::{Dvs, Game, gen3},
        search::{self, KantoStarter, Roll, SearchDriver, leafgreen},
    };
    let get = |key: &str| options.get(key).map(String::as_str);
    let game = session_game(Path::new(get("--session").ok_or("Missing --session")?))?;
    if game == Game::Emerald {
        return Err(game::unread(game));
    }
    let kanto = || {
        get("--starter")
            .map(KantoStarter::parse)
            .transpose()
            .map(|starter| starter.unwrap_or(KantoStarter::Charmander))
    };
    if game == Game::LeafGreen {
        let starter = kanto()?;
        let target = match get("--target") {
            None => Some(leafgreen::Wish::parse("shiny")?),
            Some("best") => None,
            Some("perfect") => {
                return Err("LeafGreen has no perfect target: a starter with six IVs of 31 is about 1 in 716 million, and a search ends after 5,000,000 delays. Use shiny, a nature such as timid, total:N for the least the six IVs add up to, or several with commas: shiny,timid".into());
            }
            Some(text) => Some(leafgreen::Wish::parse(text)?),
        };
        let method = format!("starter/{}", starter.name().to_lowercase());
        let setup = Setup::<gen3::Starter> {
            game,
            choice: starter,
            target,
            ledger_method: format!("{method}/{} delays a game", gen3::Starter::GAME_DELAYS),
            method,
            replay: format!(" --starter {}", starter.name().to_lowercase()),
            note: None,
        };
        return search_starters(options, setup, |driver| {
            leafgreen::route_to_naming(driver)?;
            driver.checkpoint(leafgreen::BASE_LABEL)
        });
    }
    // The default target is the game's perfect starter, and the search runs
    // until it is met, through every delay unless --attempts is given.
    // `--target best` keeps the best found within the budget instead.
    let target = match get("--target") {
        None | Some("perfect") => Some(search::Target::perfect(game)),
        Some("best") => None,
        Some(text) => Some(search::Target::parse(text)?),
    };
    if game == Game::Yellow && get("--starter").is_some() {
        return Err(
            "--starter applies to Crystal, Red, Blue, and LeafGreen; Yellow's starter is Pikachu"
                .into(),
        );
    }
    // Crystal's starter is chosen on Elm's table, Red and Blue's on Oak's.
    let crystal_starter = match game {
        Game::Crystal => get("--starter")
            .map(search::CrystalStarter::parse)
            .transpose()?
            .unwrap_or(search::CrystalStarter::Cyndaquil),
        _ => search::CrystalStarter::Cyndaquil,
    };
    let kanto_starter = match game {
        Game::Red | Game::Blue => kanto()?,
        _ => KantoStarter::Charmander,
    };
    let time_capsule = game.gen1() && target.is_some_and(|target| target.shiny);
    if options.contains_key("--short-wait") {
        if game != Game::Crystal {
            return Err("--short-wait is currently supported for Crystal only".into());
        }
        return starter_search_short_wait(options, crystal_starter, target);
    }
    let setup = Setup::<Dvs> {
        game,
        choice: (),
        target,
        method: "starter".into(),
        ledger_method: "starter".into(),
        replay: String::new(),
        note: time_capsule.then_some(
            "Red, Blue, and Yellow show no shinies. These DVs are shiny once the Pokemon is traded to Gold, Silver, or Crystal through the Time Capsule, which keeps DVs as they are.",
        ),
    };
    search_starters(options, setup, |driver| {
        match game {
            Game::Yellow => search::route_to_starter(driver)?,
            Game::Crystal => search::route_to_crystal_starter(driver, crystal_starter)?,
            Game::Red | Game::Blue => search::route_to_kanto_starter(driver, kanto_starter)?,
            Game::LeafGreen | Game::Emerald => return Err(game::unread(game)),
        };
        search::approach_roll(driver)?;
        driver.checkpoint(search::BASE_LABEL)
    })
}

fn starter_search_short_wait(
    options: &BTreeMap<String, String>,
    starter: pokebrute::search::CrystalStarter,
    target: Option<pokebrute::search::Target>,
) -> Result<()> {
    use pokebrute::{
        client::Client,
        game::Dvs,
        routine::{WorkerDriver, continue_saved_game},
        search::{
            self, CrystalStarter, SHORT_WAIT_ARRIVALS, SHORT_WAIT_MAX_FRAMES,
            SHORT_WAIT_MAX_SECONDS, SHORT_WAIT_ROLLS, SHORT_WAIT_SPACE, ShortWaitPoint,
            ShortWaitReport, Target,
        },
        session,
    };
    use std::{
        collections::BTreeSet,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicU32, Ordering},
        },
        thread,
    };

    let get = |key: &str| options.get(key).map(String::as_str);
    let directory = Path::new(get("--session").ok_or("Missing --session")?);
    let backend = backend(options)?;
    if get("--checkpoint").is_some()
        || get("--delay").is_some()
        || options.contains_key("--another")
        || get("--save").is_some()
    {
        return Err("--short-wait excludes --checkpoint, --delay, --another, and --save".into());
    }
    let from_delay = get("--from-delay").map_or(Ok(0), str::parse::<u32>)?;
    if from_delay >= SHORT_WAIT_SPACE {
        return Err(format!("--from-delay must be below {SHORT_WAIT_SPACE}").into());
    }
    let max_attempts = get("--attempts").map_or(Ok(SHORT_WAIT_SPACE), str::parse::<u32>)?;
    if max_attempts == 0 || max_attempts > SHORT_WAIT_SPACE {
        return Err(format!("--attempts must be from 1 to {SHORT_WAIT_SPACE}").into());
    }
    let workers = get("--workers").map_or(Ok(1), str::parse::<usize>)?;
    if !(1..=64).contains(&workers) {
        return Err("--workers must be from 1 to 64".into());
    }

    let executable = std::env::current_exe()?;
    let bedroom_cp = {
        let mut client = Client::spawn_headless(&executable, directory, &backend)?;
        let mut driver = WorkerDriver::start(&mut client)?;
        let obs = continue_saved_game(&mut driver, 8_000)?;
        if obs.location.as_ref().and_then(|l| l.map.as_deref()) != Some("PLAYERS_HOUSE_2F") {
            return Err("--short-wait requires a Crystal new game at PLAYERS_HOUSE_2F".into());
        }
        driver.checkpoint("short-wait-bedroom")?
    };

    let first_point = search::short_wait_point(from_delay)
        .ok_or_else(|| format!("--from-delay {from_delay} is outside 256x256"))?;
    let next_arrival = AtomicU32::new(first_point.arrival_frames);
    let remaining_attempts = AtomicU32::new(max_attempts);
    let total_attempts = AtomicU32::new(0);
    let stop = AtomicBool::new(false);
    #[derive(Default)]
    struct ShortWaitState {
        arrivals_played: u32,
        distinct: BTreeSet<[u8; 4]>,
        found: Option<(ShortWaitPoint, Dvs)>,
        best: Option<(ShortWaitPoint, Dvs)>,
    }
    let state = Mutex::new(ShortWaitState::default());
    let branches_root = std::env::temp_dir().join(format!(
        "pokebrute-short-wait-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(&branches_root)?;

    let run_result: Result<()> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|worker_idx| {
                let branches_root = &branches_root;
                let backend = &backend;
                let executable = &executable;
                let bedroom_cp = &bedroom_cp;
                let next_arrival = &next_arrival;
                let remaining_attempts = &remaining_attempts;
                let total_attempts = &total_attempts;
                let stop = &stop;
                let state = &state;
                scope.spawn(move || -> Result<()> {
                    let worker_dir = branches_root.join(format!("w{worker_idx}"));
                    std::fs::create_dir_all(&worker_dir)?;
                    let (branch_dir, copy_cp) =
                        session::branch(directory, bedroom_cp, &worker_dir)?;
                    let mut client = Client::spawn_headless(executable, &branch_dir, backend)?;
                    let mut driver = WorkerDriver::start(&mut client)?;
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let arrival = next_arrival.fetch_add(1, Ordering::Relaxed);
                        if arrival >= SHORT_WAIT_ARRIVALS {
                            break;
                        }
                        let first_wait = if arrival == first_point.arrival_frames {
                            first_point.roll_wait_frames
                        } else {
                            0
                        };
                        let room = SHORT_WAIT_ROLLS - first_wait;
                        let budget = loop {
                            let rem = remaining_attempts.load(Ordering::Relaxed);
                            if rem == 0 {
                                break 0;
                            }
                            let take = room.min(rem);
                            if remaining_attempts
                                .compare_exchange_weak(
                                    rem,
                                    rem - take,
                                    Ordering::Relaxed,
                                    Ordering::Relaxed,
                                )
                                .is_ok()
                            {
                                break take;
                            }
                        };
                        if budget == 0 {
                            break;
                        }
                        let outcome = search::search_short_wait_crystal_on_arrival(
                            &mut driver,
                            &copy_cp,
                            starter,
                            arrival,
                            first_wait,
                            budget,
                            target,
                        )?;
                        let count = outcome.attempts.len() as u32;
                        total_attempts.fetch_add(count, Ordering::Relaxed);
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.arrivals_played += 1;
                        for (point, dvs) in outcome.attempts {
                            guard.distinct.insert([
                                dvs.attack,
                                dvs.defense,
                                dvs.speed,
                                dvs.special,
                            ]);
                            let rank = Target::rank(target, &dvs);
                            if guard
                                .best
                                .is_none_or(|(_, best)| rank > Target::rank(target, &best))
                            {
                                guard.best = Some((point, dvs));
                            }
                        }
                        if let Some(found) = outcome.matched {
                            guard.found.get_or_insert(found);
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        for handle in handles {
            handle.join().map_err(|_| "short-wait worker panicked")??;
        }
        Ok(())
    });
    let _ = std::fs::remove_dir_all(&branches_root);
    run_result?;

    let starter_name = match starter {
        CrystalStarter::Chikorita => "chikorita",
        CrystalStarter::Cyndaquil => "cyndaquil",
        CrystalStarter::Totodile => "totodile",
    };
    let final_state = state.into_inner().unwrap_or_else(|e| e.into_inner());
    let report = ShortWaitReport {
        starter: starter_name.to_owned(),
        arrivals_played: final_state.arrivals_played,
        attempts: total_attempts.load(Ordering::Relaxed),
        distinct_outcomes: final_state.distinct.len(),
        max_wait_frames: SHORT_WAIT_MAX_FRAMES,
        max_wait_seconds: SHORT_WAIT_MAX_SECONDS,
        found: final_state.found,
        best: final_state.best,
    };
    out(format_args!("{}", serde_json::to_string_pretty(&report)?));
    Ok(())
}

fn episode(options: &BTreeMap<String, String>) -> Result<()> {
    use pokebrute::{
        client::Client,
        episode::EpisodeRecorder,
        fanout::{CandidateStatus, RunCandidate, SafeFact, build_layer_plan, write_layer_plan},
        game::{self, Game, Platform},
        proof::Saved,
        protocol::Segment,
        road::{Run, Settings},
        routine::{Driver, WorkerDriver},
        run_proof::BadgeSideSave,
        search::CrystalStarter,
        session::{self, checkpoint, durable},
        skill::{Milestone, Skill, SkillContext, SkillOutcome, run_skill_in_run},
    };
    use std::time::Instant;

    let get = |key: &str| options.get(key).map(String::as_str);
    let directory = Path::new(get("--session").ok_or("Missing --session")?);
    let backend_path = backend(options)?;
    let bridge = find::Bridge::read(&backend_path)?;
    let starter = get("--starter")
        .map(CrystalStarter::parse)
        .transpose()?
        .unwrap_or(CrystalStarter::Cyndaquil);
    let until = get("--until").unwrap_or("headbutt");
    let budget = get("--budget").map_or(Ok(1_600_000), str::parse::<u64>)?;
    let fanout_copies = get("--fanout").map(str::parse::<u32>).transpose()?;
    if fanout_copies.is_some_and(|n| n == 0 || n > 64) {
        return Err("--fanout must be from 1 to 64".into());
    }
    let fanout_workers = get("--workers").map_or(Ok(1), str::parse::<usize>)?;
    if !(1..=64).contains(&fanout_workers) {
        return Err("--workers must be from 1 to 64".into());
    }
    if fanout_copies.is_none() && options.contains_key("--workers") {
        return Err("--workers on episode requires --fanout".into());
    }
    if fanout_copies.is_some() && !matches!(until, "hive" | "headbutt") {
        return Err("--fanout currently forks at AZALEA_GYM for --until hive or headbutt".into());
    }
    let plan_steps: Vec<(&str, Milestone, Option<u8>)> = match until {
        "poke-balls" => vec![("poke_balls", Milestone::PokeBalls, None)],
        "zephyr" => vec![
            ("poke_balls", Milestone::PokeBalls, None),
            ("zephyr_badge", Milestone::ZephyrBadge, Some(1)),
        ],
        "old-rod" => vec![
            ("poke_balls", Milestone::PokeBalls, None),
            ("zephyr_badge", Milestone::ZephyrBadge, Some(1)),
            ("old_rod_ready", Milestone::OldRodReady, None),
        ],
        "hive" => vec![
            ("poke_balls", Milestone::PokeBalls, None),
            ("zephyr_badge", Milestone::ZephyrBadge, Some(1)),
            ("old_rod_ready", Milestone::OldRodReady, None),
            ("hive_badge", Milestone::HiveBadge, Some(2)),
        ],
        "headbutt" => vec![
            ("poke_balls", Milestone::PokeBalls, None),
            ("zephyr_badge", Milestone::ZephyrBadge, Some(1)),
            ("old_rod_ready", Milestone::OldRodReady, None),
            ("hive_badge", Milestone::HiveBadge, Some(2)),
            ("tm_headbutt", Milestone::TmHeadbutt, None),
        ],
        other => {
            return Err(format!(
                "Unknown --until milestone '{other}' (expected poke-balls, zephyr, old-rod, hive, or headbutt)"
            )
            .into());
        }
    };

    let opened = session::Session::open(directory)?;
    if opened.game != Game::Crystal {
        return Err("pokebrute episode currently supports English Crystal 1.1 only".into());
    }
    let start_save = opened.save.clone();
    drop(opened);

    let branches_dir = directory.join("episode-branches");
    durable::create_dir_all(&branches_dir)?;
    let started = Instant::now();
    let executable = std::env::current_exe()?;
    let mut client = Client::spawn_headless(&executable, directory, &backend_path)?;
    let mut driver = WorkerDriver::start(&mut client)?;
    let mut run = Run::new(&mut driver);
    let mut recorder = EpisodeRecorder::new();
    let mut ctx = SkillContext::with_settings(Settings::default(), starter);
    ctx.search_driver_available = true;
    let mut recorded_inputs = pokebrute::proof::Inputs::default();
    let mut final_mem = Vec::new();
    let mut final_sram = Vec::new();
    let mut final_cp = String::new();
    let mut final_healed = false;
    let mut model_byte = 0u8;
    let mut total_faints = 0u32;
    let mut total_lost_battles = 0u32;
    let mut total_blackouts = 0u32;

    for (idx, (name, milestone, badge_count)) in plan_steps.iter().enumerate() {
        let skill = Skill::StoryTo {
            milestone: *milestone,
            starter,
        };
        let report = run_skill_in_run(&mut run, &skill, &[], budget, &mut ctx);
        if report.outcome != SkillOutcome::Done {
            return Err(format!("Milestone '{name}' failed: {:?}", report.outcome).into());
        }
        let obs = run.run(&[Segment { keys: 0, frames: 2 }])?;
        let frame = run.frames();
        let mem = run.sampled().to_vec();
        if mem.is_empty() {
            return Err(format!("Empty memory snapshot at milestone '{name}'").into());
        }
        let kept = run.keep(name, &start_save, ctx.settings, &ctx.memory)?;
        let cp_id = kept.notes.checkpoint;
        recorded_inputs = kept.way.inputs;
        let cp_dir = directory.join("checkpoints").join(&cp_id);
        let sram = std::fs::read(cp_dir.join("save.sav"))?;
        let state = std::fs::read(cp_dir.join("state.bin"))?;
        let (_, model) = checkpoint::state_header(Platform::GameBoy, &state)?;
        model_byte = model;

        let badge_side_save = match badge_count {
            Some(count) => {
                let (branch_dir, _) = session::branch(directory, &cp_id, &branches_dir)?;
                let branch_session_id = branch_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("branch")
                    .to_owned();
                Some(BadgeSideSave {
                    badge_count: *count,
                    branch_session_id,
                    save_sha256: game::sha256(&sram),
                })
            }
            None => None,
        };

        let _ = recorder.observe_decision(&obs, Some(name), false);
        final_healed = pokebrute::episode::is_party_healed(&obs);
        recorder.record_milestone(name, frame, &mem, &sram, badge_side_save)?;
        recorder.stats_mut().layers = (idx + 1) as u32;
        if let Some(l) = run.losses() {
            total_faints = l.faints;
            total_lost_battles = l.lost_battles;
            total_blackouts = l.blackouts;
        }
        final_mem = mem;
        final_sram = sram;
        final_cp = cp_id;
    }

    recorder.stats_mut().wall_ms = started.elapsed().as_millis() as u64;
    let proof = recorder.build_run_proof(
        Game::Crystal,
        &bridge.engine,
        bridge.abi,
        &bridge.sha256,
        model_byte,
        &start_save,
        &recorded_inputs,
        Vec::new(),
        Some(Saved {
            memory_sha256: game::sha256(&final_mem),
            sram_sha256: game::sha256(&final_sram),
        }),
    )?;

    let proof_path = directory.join("run-proof.json");
    if let Ok(meta) = std::fs::symlink_metadata(&proof_path)
        && (meta.file_type().is_symlink() || !meta.file_type().is_file())
    {
        return Err(format!(
            "Refusing non-file or symlink proof path: {}",
            proof_path.display()
        )
        .into());
    }
    let proof_bytes = serde_json::to_vec_pretty(&proof)?;
    let pending = directory.join(format!(
        ".pending-run-proof-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    durable::write_new(&pending, &proof_bytes)?;
    durable::rename(&pending, &proof_path)?;

    let final_name = plan_steps.last().map_or("headbutt", |(n, _, _)| *n);
    let badge_fact = match until {
        "zephyr" | "old-rod" => SafeFact::Badge {
            count: 1,
            name: "zephyr".into(),
        },
        "hive" | "headbutt" => SafeFact::Badge {
            count: 2,
            name: "hive".into(),
        },
        _ => SafeFact::EventFlag {
            name: final_name.into(),
        },
    };
    let starter_name = match starter {
        CrystalStarter::Chikorita => "chikorita",
        CrystalStarter::Cyndaquil => "cyndaquil",
        CrystalStarter::Totodile => "totodile",
    };
    let fanout_plan_path = directory.join("fanout-plan.json");
    let fanout_summary = if let Some(copies) = fanout_copies {
        use pokebrute::{
            episode::{
                FanoutLayerConfig, candidate_from_live_obs, heal_in_azalea, run_fanout_layer,
            },
            road::{Memory, Next, Trip, Went},
            search::SearchDriver,
            tree,
            world::WorldGraph,
        };
        use std::{
            sync::{
                Mutex,
                atomic::{AtomicUsize, Ordering},
            },
            thread,
        };
        const HIVE_BADGE: u8 = 0x02;
        let rom_bytes = std::fs::read(directory.join("game.gb"))?;
        let graph = WorldGraph::from_crystal_rom(&rom_bytes)?;
        let starter_name_local = match starter {
            CrystalStarter::Chikorita => "chikorita",
            CrystalStarter::Cyndaquil => "cyndaquil",
            CrystalStarter::Totodile => "totodile",
        };
        let hive_fact = SafeFact::Badge {
            count: 2,
            name: "hive".into(),
        };
        // Reach the Azalea Gym door from a fresh side branch so run-proof.json
        // stays untouched while N copies fork from the door checkpoint.
        let door_dir = directory.join("episode-fanout-door");
        durable::create_dir_all(&door_dir)?;
        let door_session = session::prepare(&directory.join("game.gb"), None, &door_dir)?;
        let (door_cp, door_mem, door_frames): (String, Memory, u64) = {
            let mut dc = Client::spawn_headless(&executable, &door_session, &backend_path)?;
            let mut dd = WorkerDriver::start(&mut dc)?;
            let mut dr = Run::new(&mut dd);
            let mut found = None;
            let mut trip = Trip::new(Settings::default()).on_hop(|_, hop| {
                let map = hop
                    .observation
                    .location
                    .as_ref()
                    .and_then(|l| l.map.as_deref());
                let has_hive = hop
                    .observation
                    .player
                    .as_ref()
                    .is_some_and(|p| p.badges & HIVE_BADGE != 0);
                if map == Some("AZALEA_GYM") && !has_hive {
                    found = Some(hop.memory.clone());
                    Ok(Next::Stop)
                } else {
                    Ok(Next::GoOn)
                }
            });
            let went = tree::reach_ilex_forest_with_headbutt_with(&mut dr, starter, &mut trip)?;
            if !matches!(went, Went::Stopped(_)) {
                return Err("Failed to reach AZALEA_GYM door before Bugsy".into());
            }
            drop(trip);
            let mem = found.ok_or("Stopped at AZALEA_GYM without road memory")?;
            let cp = dr.checkpoint("azalea-door")?;
            (cp, mem, dr.frames())
        };
        let cfg = FanoutLayerConfig {
            copies,
            workers: fanout_workers.min(copies as usize),
            seed: 1,
            wait_stride: 1,
            copy_budget: budget,
        };
        let copy_branches = directory.join("episode-fanout-workers");
        durable::create_dir_all(&copy_branches)?;
        let outcome = run_fanout_layer(
            &fanout_plan_path,
            "crystal-episode-1-fanout",
            2,
            hive_fact.clone(),
            cfg,
            |idx| format!("azalea-copy-{idx}"),
            |pending| {
                let next_pos = AtomicUsize::new(0);
                let out_cands = Mutex::new(Vec::with_capacity(pending.len()));
                let door_mem_ref = &door_mem;
                let door_session_ref = &door_session;
                let door_cp_ref = &door_cp;
                let graph_ref = &graph;
                let copy_branches_ref = &copy_branches;
                let backend_ref = &backend_path;
                let exec_ref = &executable;
                let fact_ref = &hive_fact;
                thread::scope(|scope| -> Result<()> {
                    let handles: Vec<_> = (0..cfg.workers)
                        .map(|w| {
                            let next_pos = &next_pos;
                            let out_cands = &out_cands;
                            scope.spawn(move || -> Result<()> {
                                let wdir = copy_branches_ref.join(format!("w{w}"));
                                durable::create_dir_all(&wdir)?;
                                let (branch_dir, copy_cp) =
                                    session::branch(door_session_ref, door_cp_ref, &wdir)?;
                                let mut wc =
                                    Client::spawn_headless(exec_ref, &branch_dir, backend_ref)?;
                                let mut wd = WorkerDriver::start(&mut wc)?;
                                loop {
                                    let pos = next_pos.fetch_add(1, Ordering::Relaxed);
                                    let Some(&copy_idx) = pending.get(pos) else {
                                        break;
                                    };
                                    wd.restore(&copy_cp)?;
                                    let wait = u64::from(copy_idx * cfg.wait_stride);
                                    if wait > 0 {
                                        wd.idle(wait)?;
                                    }
                                    let start_f = wd.frames();
                                    let mut wr = Run::new(&mut wd);
                                    let mut trip =
                                        Trip::resume(Settings::default(), door_mem_ref.clone())
                                            .on_hop(|_, hop| {
                                                let has_hive =
                                                    hop.observation.player.as_ref().is_some_and(
                                                        |p| p.badges & HIVE_BADGE != 0,
                                                    );
                                                if has_hive {
                                                    Ok(Next::Stop)
                                                } else {
                                                    Ok(Next::GoOn)
                                                }
                                            });
                                    let went = tree::learn_headbutt_with(&mut wr, &mut trip)?;
                                    drop(trip);
                                    let obs = match went {
                                        Went::Arrived(o) | Went::Stopped(o) => o,
                                    };
                                    let passed = obs
                                        .player
                                        .as_ref()
                                        .is_some_and(|p| p.badges & HIVE_BADGE != 0);
                                    let healed_obs = if passed {
                                        heal_in_azalea(&mut wr, graph_ref, obs)?
                                    } else {
                                        obs
                                    };
                                    let used = wr.frames().saturating_sub(start_f);
                                    let cand_cp = wr.checkpoint(&format!("copy-{copy_idx}"))?;
                                    let cand = candidate_from_live_obs(
                                        format!("azalea-copy-{copy_idx}"),
                                        starter_name_local.to_owned(),
                                        Some(door_cp_ref.clone()),
                                        cand_cp,
                                        2,
                                        fact_ref.clone(),
                                        &healed_obs,
                                        wr.losses(),
                                        door_frames.saturating_add(used),
                                        passed,
                                    );
                                    out_cands
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .push(cand);
                                }
                                Ok(())
                            })
                        })
                        .collect();
                    for handle in handles {
                        handle.join().map_err(|_| "fan-out worker panicked")??;
                    }
                    Ok(())
                })?;
                Ok(out_cands.into_inner().unwrap_or_else(|e| e.into_inner()))
            },
        )?;
        serde_json::json!({
            "copies": copies,
            "workers": cfg.workers,
            "resumed": outcome.resumed,
            "passed_count": outcome.passed_count,
            "kept_count": outcome.kept_count,
            "held_count": outcome.held_count,
            "action": outcome.action,
            "plan_path": fanout_plan_path.display().to_string(),
        })
    } else {
        let candidate = RunCandidate {
            id: format!("ep1-{final_name}"),
            origin_run_id: starter_name.to_owned(),
            parent_id: None,
            checkpoint_id: final_cp,
            layer: plan_steps.len() as u32,
            fact: badge_fact.clone(),
            healed: final_healed,
            standing_still: true,
            passed: true,
            losses: total_blackouts,
            rare_finds: 0,
            player_marked: false,
            stat_score: 0,
            next_gym_score: 0,
            frames: proof.frames,
            held_shiny_ids: Vec::new(),
            status: CandidateStatus::Active,
        };
        let fanout_plan = build_layer_plan(
            "crystal-episode-1",
            plan_steps.len() as u32,
            badge_fact,
            1,
            vec![candidate],
            None,
        )?;
        write_layer_plan(&fanout_plan_path, &fanout_plan)?;
        serde_json::Value::Null
    };

    let summary = serde_json::json!({
        "game": Game::Crystal.id(),
        "starter": starter_name,
        "until": until,
        "frames": proof.frames,
        "milestones": proof.milestones.iter().map(|m| serde_json::json!({
            "name": m.name,
            "frame": m.frame,
            "badge_side_save": m.badge_side_save.is_some(),
        })).collect::<Vec<_>>(),
        "losses": {
            "faints": total_faints,
            "lost_battles": total_lost_battles,
            "blackouts": total_blackouts,
        },
        "proof_path": proof_path.display().to_string(),
        "fanout_plan_path": fanout_plan_path.display().to_string(),
        "fanout": fanout_summary,
    });
    out(format_args!("{}", serde_json::to_string_pretty(&summary)?));
    Ok(())
}

/// Search, print the report, and keep the best when it is asked for. `route`
/// plays from power-on to the point the delays count from, and returns its
/// checkpoint.
fn search_starters<V: pokebrute::search::Roll>(
    options: &BTreeMap<String, String>,
    setup: Setup<V>,
    route: impl FnOnce(
        &mut pokebrute::proof::Recorder<'_, pokebrute::routine::WorkerDriver<'_>>,
    ) -> Result<String>,
) -> Result<()> {
    use pokebrute::{
        client::Client,
        ledger::{Journal, Ledger},
        proof::{Log, Place, Recorder, Taken},
        routine::WorkerDriver,
        search::{self, SearchDriver},
        session::evidence::{self, Way},
    };
    let Setup {
        game,
        choice,
        target,
        method,
        ledger_method,
        replay,
        note,
    } = setup;
    let get = |key: &str| options.get(key).map(String::as_str);
    let directory = Path::new(get("--session").ok_or("Missing --session")?);
    let backend = &backend(options)?;
    // The session's ledger says which delays earlier runs played, and the
    // search goes on after them. --from-delay names the first delay instead,
    // and --fresh plays from delay 0 again; both count repeats as repeats.
    let from_delay = get("--from-delay").map(str::parse::<u32>).transpose()?;
    if from_delay.is_some_and(|delay| delay >= search::MAX_ATTEMPTS) {
        return Err(format!("--from-delay must be below {}", search::MAX_ATTEMPTS).into());
    }
    let budget = get("--attempts").map(str::parse::<u32>).transpose()?;
    if budget.is_some_and(|attempts| attempts > search::MAX_ATTEMPTS) {
        return Err(format!("At most {} attempts are supported", search::MAX_ATTEMPTS).into());
    }
    let workers = get("--workers").map_or(Ok(1), str::parse::<usize>)?;
    if !(1..=64).contains(&workers) {
        return Err("--workers must be from 1 to 64".into());
    }
    let admission = match get("--admission") {
        None | Some("measured") => search::Admission::Measured,
        Some("fixed") => search::Admission::Fixed,
        Some(_) => return Err("--admission accepts measured or fixed".into()),
    };
    let delay = get("--delay").map(str::parse::<u32>).transpose()?;
    if delay.is_some_and(|delay| delay >= search::MAX_ATTEMPTS) {
        return Err(format!("--delay must be below {}", search::MAX_ATTEMPTS).into());
    }
    if delay.is_some()
        && (get("--checkpoint").is_none() || get("--attempts").is_some() || workers != 1)
    {
        return Err("--delay needs --checkpoint and excludes --attempts and --workers".into());
    }
    let fresh = options.contains_key("--fresh");
    if fresh && (delay.is_some() || from_delay.is_some()) {
        return Err("--fresh starts at delay 0 and excludes --from-delay and --delay".into());
    }
    if delay.is_some() && from_delay.is_some() {
        return Err("--delay plays one delay and excludes --from-delay".into());
    }
    let another = options.contains_key("--another");
    if another && (fresh || delay.is_some() || from_delay.is_some()) {
        return Err("--another goes on after the delays already played and excludes --fresh, --from-delay, and --delay".into());
    }
    let save_best = match get("--save") {
        None => false,
        Some("best") => true,
        Some(_) => return Err("--save accepts only: best".into()),
    };
    let executable = std::env::current_exe()?;
    let bridge = find::Bridge::read(backend)?;
    // What the console is switched on with, read before the worker locks it.
    let power_on = session::Session::open(directory)?.save.clone();
    let mut client = Client::spawn_headless(&executable, directory, backend)?;
    let mut worker = WorkerDriver::start(&mut client)?;
    let mut driver = Recorder::new(&mut worker);
    // How a base from an earlier run was reached, if that run kept it.
    let earlier = get("--checkpoint").map(|id| evidence::load_route(directory, id));
    if let (Some(id), Some(Ok(way))) = (get("--checkpoint"), &earlier) {
        driver.know(id, way.inputs.clone());
    }
    let base = match get("--checkpoint") {
        Some(id) => {
            // The worker checks it here, before the ledger is named for it.
            driver.restore(id)?;
            id.to_owned()
        }
        None => route(&mut driver)?,
    };
    let mut unproven = None;
    let way = match earlier {
        Some(Ok(way)) => Some(way),
        Some(Err(error)) => {
            unproven = Some(format!(
                "how the checkpoint was reached is not known: {error}"
            ));
            None
        }
        None => driver.log().whole(None).map(|inputs| Way {
            start: power_on,
            inputs,
        }),
    };
    if let (None, Some(way)) = (get("--checkpoint"), &way) {
        // Lets a later run that starts at this checkpoint prove its find.
        unproven = evidence::save_route(directory, &base, way)
            .err()
            .map(|error| format!("the way to the checkpoint was not kept: {error}"));
    }
    // Delays count from the base, so its exact state names the ledger.
    let start = find::receipt(directory, &base)?;
    let model = start.model;
    let ledger: Ledger<V> = Ledger::open(
        directory,
        &bridge.key(
            game,
            start.save_sha256,
            Some(start.state_sha256),
            ledger_method,
        ),
    )?;
    let resume = !fresh && from_delay.is_none() && delay.is_none();
    // An earlier run may already have met this target on the way to another,
    // or hold a better starter than this run finds. It is played again, not
    // searched for again.
    let known = ledger
        .best(target)
        .filter(|known| target.is_none_or(|target| known.dvs.met(&target)))
        .filter(|_| resume && !another);
    let mut progress = search::Progress::<V>::default();
    if resume {
        progress.skip = ledger.played();
        progress.trainers = std::sync::Mutex::new(ledger.trainers());
    }
    progress.journal = Some(Journal::new(ledger));
    let first_delay = from_delay.unwrap_or_else(|| progress.skip.span(0, 1).start);
    let left = search::MAX_ATTEMPTS - first_delay;
    let attempts = match budget {
        Some(attempts) if from_delay.is_some() => attempts,
        Some(attempts) => attempts.min(left),
        None if delay.is_some() => 1,
        None if target.is_none() => left.min(64),
        None => left,
    };
    let progress = &progress;
    if workers == 1 {
        progress
            .workers
            .store(1, std::sync::atomic::Ordering::Relaxed);
    }
    let done = &std::sync::atomic::AtomicBool::new(false);
    let searched = std::thread::scope(|scope| {
        let watch = interrupt::watch();
        // The frames each worker plays before its first attempt.
        let wait = delay.unwrap_or(first_delay) % V::GAME_DELAYS;
        scope.spawn(move || report_progress(progress, done, attempts, wait));
        let mut played = || -> Result<search::Report<V>> {
            let again = known
                .map(|known| {
                    let once = std::iter::once(known.delay);
                    search::search_these(&mut driver, &base, choice, once, target, progress)
                })
                .transpose()?;
            let again = match again {
                Some(met) if met.target_met => return Ok(met),
                other => other,
            };
            let mut report = if let Some(delay) = delay {
                let once = std::iter::once(delay);
                search::search_these(&mut driver, &base, choice, once, target, progress)?
            } else if workers == 1 {
                search::search_from(
                    &mut driver,
                    &base,
                    choice,
                    first_delay,
                    attempts,
                    target,
                    progress,
                )?
            } else {
                // Branch sessions only read this one; the parallel workers do
                // the search.
                let options = search::Parallel {
                    executable: &executable,
                    backend,
                    parent: directory,
                    base: &base,
                    workers,
                    admission,
                    first_delay,
                    attempts,
                    target,
                    memory: Some(hostmem::sample),
                };
                search::search_parallel_for(&options, choice, progress)?
            };
            if let Some(again) = again {
                search::join(&mut report, again);
            }
            Ok(report)
        };
        let searched = played();
        done.store(true, std::sync::atomic::Ordering::Release);
        drop(watch);
        searched
    });
    let reason = match &searched {
        Ok(report) => report.stop_reason.clone(),
        Err(error) => error.to_string(),
    };
    // Written before anything else can fail.
    let ledger = progress
        .journal
        .as_ref()
        .map(|journal| journal.finish(&reason, target));
    let mut report = searched?;
    report.ledger = ledger;
    // A worker that did not stop cleanly must not lose the report of what was
    // found. The client is dropped here, so the session is free again.
    let stop_error = client.stop().err().map(|error| error.to_string());
    drop(client);
    // A target that was not met in the budget saves nothing, but the report
    // and the best candidate are still printed: a long hunt is never lost.
    let missed = target.filter(|target| {
        report
            .best
            .as_ref()
            .is_none_or(|best| !best.dvs.met(target))
    });
    // The best starter of a miss is played again by its delay, from the
    // checkpoint in this session. Its copy of the session is of no more use,
    // and would be left behind by every run.
    let stopped = progress.cancel.load(std::sync::atomic::Ordering::Acquire);
    if missed.is_some()
        && copy_is_spare(stopped, report.ledger.as_ref())
        && let Some(best) = &mut report.best
        && let Some(copy) = best.session.take()
    {
        if session::remove_branch(Path::new(&copy)).is_ok() {
            best.checkpoint.clone_from(&report.base_checkpoint);
        } else {
            best.session = Some(copy);
        }
    }
    if let Some(best) = &mut report.best {
        // From power-on instead of from the branch's checkpoint.
        best.replay = best.replay.take().and_then(|taken| {
            let inputs = taken.log.whole(way.as_ref().map(|way| &way.inputs))?;
            Some(Taken {
                log: Log::since_power_on(inputs),
                ..taken
            })
        });
    }
    // A failed save or export must not lose the report of what was found.
    let finished = match (&report.best, save_best, missed) {
        (Some(best), true, None) => Some(finish_best(
            &executable,
            backend,
            best.session.as_deref().map_or(directory, Path::new),
            best,
            target,
        )),
        _ => None,
    };
    let keep = |delay: u32| {
        format!(
            "pokebrute starter-search --session {} --checkpoint {} --delay {delay}{replay} --target best --save best",
            shell_word(&directory.to_string_lossy()),
            report.base_checkpoint
        )
    };
    let mut output = serde_json::json!({ "report": report, "export": null });
    let unfinished = match (&finished, &report.best) {
        (Some(finished), Some(best)) => {
            let holder = best.session.as_deref().map_or(directory, Path::new);
            // The game may have been saved before something else failed. Its
            // session then holds the starter, and going back to a checkpoint
            // from before that save is refused.
            let saved = finished.is_err()
                && session::Session::open(holder)
                    .is_ok_and(|held| matches!(best.dvs.saved_in(game, &held.save), Ok(Some(_))));
            let keep = match saved {
                true => Keep::Export(holder),
                false => Keep::Again(keep(best.delay)),
            };
            tell_of_save(&mut output, finished, &keep)
        }
        _ => None,
    };
    let finished = finished.and_then(Result::ok);
    if let Some(error) = &stop_error {
        output["stop_error"] = serde_json::json!(error);
    }
    if progress.repeated_games() > 0 {
        output["repeated_games"] = serde_json::json!(progress.repeated_games());
    }
    if let (Some(finished), Some(best)) = (&finished, &report.best) {
        let proven = find::Evidence {
            session: directory,
            bridge: &bridge,
            game,
            model,
            method,
            start: way.as_ref().map(|way| way.start.as_slice()),
            place: Place::Party,
            species_index: finished.species_index,
            values: best.dvs.into(),
        }
        .publish(
            best.replay.as_ref(),
            Some((finished.end.as_ref(), finished.sram_sha256.clone())),
        )
        .map_err(|error| unproven.map_or(error.to_string(), |why| format!("{error}; {why}")));
        find::describe(&mut output, proven);
    }
    let total = report.ledger.as_ref().map(|ledger| &ledger.cumulative);
    if report.ledger.as_ref().is_some_and(|l| l.conflicts > 0) {
        output["warning"] = serde_json::json!(
            "A repeated delay came out differently, so this engine did not replay exactly here. The ledger's counts cannot be trusted."
        );
    }
    if let Some(error) = unfinished {
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Err(error.into());
    }
    if missed.is_some() {
        let attempts = report.attempts.len();
        let all = total.map_or(attempts, |total| total.attempts as usize);
        // The best so far may be an earlier run's, which only its delay keeps.
        let best = total.and_then(|total| total.best);
        output["note"] = serde_json::json!(match best {
            Some(best) => {
                // With --another, the starter an earlier run found is still
                // the best from this start.
                let met = target.is_some_and(|target| best.dvs.met(&target));
                format!(
                    "{} in {attempts} attempts ({all} different ones from this start in all), so nothing was saved. The best was {} at delay {}. To keep it: {}. To go on after the delays already played, run the same command again.",
                    if met {
                        "The target was not met again"
                    } else {
                        "The target was not met"
                    },
                    best.dvs.describe(),
                    best.delay,
                    keep(best.delay)
                )
            }
            None => format!(
                "The target was not met in {attempts} attempts, and no attempt gave a starter."
            ),
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Err("The target was not met; the report is printed and nothing was saved".into());
    }
    if let (Some(known), Some(best)) = (known, &report.best)
        && known.delay == best.delay
        && target.is_some()
    {
        let saved_here = finished.is_some() && best.session.is_none();
        output["note"] = serde_json::json!(found_before(known.delay, saved_here));
    }
    if let Some(note) = note {
        output["note"] = serde_json::json!(note);
    }
    println!("{}", serde_json::to_string_pretty(&output)?);
    match stop_error {
        Some(error) => Err(format!(
            "The search is printed, but its worker did not stop cleanly: {error}"
        )
        .into()),
        None => Ok(()),
    }
}

/// Whether the copy that holds the best of a missed search can go, because
/// its delay plays that starter again. A search the user stopped keeps the
/// copy: the moment itself was all there was time for. So does one whose
/// replays came out differently, or were not all compared, because the copy
/// may then be the only way to that starter.
fn copy_is_spare<V: pokebrute::search::Roll>(
    stopped: bool,
    ledger: Option<&pokebrute::ledger::Summary<V>>,
) -> bool {
    !stopped && ledger.is_some_and(|ledger| ledger.conflicts == 0 && ledger.error.is_none())
}

/// How a best that was not kept is kept after all.
enum Keep<'a> {
    /// The command that plays its delay again and saves it.
    Again(String),
    /// The game in this session was saved with it.
    Export(&'a Path),
}

/// Add what became of saving the best to the printed report, with the command
/// that keeps it when that failed. Returns the command's own error, if it is
/// one.
fn tell_of_save(
    output: &mut serde_json::Value,
    finished: &Result<Finished>,
    keep: &Keep<'_>,
) -> Option<String> {
    let finished = match finished {
        Ok(finished) => finished,
        Err(error) => {
            output["export_error"] = serde_json::json!(error.to_string());
            let (failed, note) = match keep {
                Keep::Again(command) => (
                    "its best was not saved and exported",
                    format!("To keep the best: {command}"),
                ),
                Keep::Export(session) => (
                    "its best, which was saved in the game, was not exported",
                    format!(
                        "The best was saved in the game. To export it: pokebrute export --session {}",
                        shell_word(&session.to_string_lossy())
                    ),
                ),
            };
            output["note"] = serde_json::json!(note);
            return Some(format!(
                "The search is printed, but {failed}: {error}. {note}"
            ));
        }
    };
    let export = &finished.export;
    output["export"] = serde_json::json!(export);
    match finished.cold_boot.as_ref()? {
        Ok(()) => {
            output["cold_boot"] = serde_json::json!(
                "The save was continued from power-on, and the same starter was read from the party."
            );
            None
        }
        Err(error) => {
            output["cold_boot_error"] = serde_json::json!(error);
            output["note"] = serde_json::json!(
                "The best was saved in the game and exported, and it was read back from the export. Only continuing that save from power-on failed."
            );
            Some(format!(
                "The best was saved and exported to {export}, but continuing that save from power-on did not show it: {error}"
            ))
        }
    }
}

/// Said when the result is a starter that an earlier run found.
fn found_before(delay: u32, saved_here: bool) -> String {
    let again = format!(
        "An earlier run from this start already met the target at delay {delay}, so that delay was played again."
    );
    if saved_here {
        // The search plays a game from before its first Pokemon.
        format!(
            "{again} This session's game now holds that starter. To look for another, prepare a new session from the same ROM and save, and search there with --from-delay {}.",
            delay + 1
        )
    } else {
        format!("{again} To look for another, add --another.")
    }
}

/// `text` as one word of a printed command, quoted when it needs to be.
fn shell_word(text: &str) -> String {
    if cfg!(windows) {
        windows_word(text)
    } else {
        unix_word(text)
    }
}

/// What stands in a printed command for a text that no quotes make safe in
/// both shells of Windows. A command with it fails, because `?` is in no path
/// and no name.
const UNPRINTABLE: &str = "\"? this name has characters that a shell acts on ?\"";

/// Between double quotes, cmd still replaces `%` and `!`, and PowerShell `$`
/// and the backtick. PowerShell also ends the quotes at a typographic one, and
/// `^` differs between them.
fn windows_word(text: &str) -> String {
    let acts =
        |c: char| c.is_control() || "\"%^!$`".contains(c) || ('\u{201c}'..='\u{201f}').contains(&c);
    if text.chars().any(acts) {
        return UNPRINTABLE.into();
    }
    // A comma or an at sign means something to PowerShell without quotes.
    let plain = |c: char| c.is_ascii_alphanumeric() || r"/._-+:=\".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.into();
    }
    // A backslash before the closing quote would take it away.
    let end = if text.ends_with('\\') { "\\" } else { "" };
    format!("\"{text}{end}\"")
}

fn unix_word(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:,@%=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.into();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Print a progress line to stderr every five seconds until `done` is set.
fn report_progress<V: pokebrute::search::Roll>(
    progress: &pokebrute::search::Progress<V>,
    done: &std::sync::atomic::AtomicBool,
    attempts: u32,
    wait: u32,
) {
    use std::sync::atomic::Ordering;
    let started = std::time::Instant::now();
    let mut printed = started;
    while !done.load(Ordering::Acquire) {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if interrupt::requested() && !progress.cancel.swap(true, Ordering::AcqRel) {
            eprintln!(
                "Stopping after the attempts now running, then printing the report. Press Ctrl-C again to quit at once."
            );
        }
        if printed.elapsed() < std::time::Duration::from_secs(5) {
            continue;
        }
        printed = std::time::Instant::now();
        let finished = progress.finished.load(Ordering::Relaxed);
        let best = progress
            .best()
            .map_or("none yet".to_owned(), |(delay, dvs)| {
                format!("{} at delay {delay}", dvs.describe())
            });
        eprintln!(
            "{finished} of {attempts} attempts, {:.1} per second, {} workers, best {best}",
            f64::from(finished) / started.elapsed().as_secs_f64(),
            progress.workers.load(Ordering::Relaxed)
        );
        if finished == 0
            && let Some(why) = first_wait(wait)
        {
            eprintln!("{why}");
        }
    }
}

/// Why no attempt has finished yet, when the first one waits long: a delay is
/// a number of frames the game really plays.
fn first_wait(frames: u32) -> Option<String> {
    // A minute of the game, which a worker plays in about a second.
    const LONG: u32 = 3_600;
    (frames >= LONG).then(|| {
        format!(
            "Each worker first plays the {frames} frames before its first attempt, {:.0} minutes of the game.",
            f64::from(frames) / pokebrute::stats::FRAMES_PER_SECOND / 60.0
        )
    })
}

/// Save the chosen candidate in game from the session that holds it, export it,
/// and confirm the export contains that starter. For a game that asks for it,
/// also continue the save from power-on and read the starter again.
fn finish_best<V: pokebrute::search::Roll>(
    executable: &Path,
    backend: &Path,
    session: &Path,
    best: &pokebrute::search::Candidate<V>,
    target: Option<V::Target>,
) -> Result<Finished> {
    if let Some(target) = target
        && !best.dvs.met(&target)
    {
        return Err("Selected starter does not meet the requested target".into());
    }
    use pokebrute::{client::Client, proof::Recorder, routine::WorkerDriver, search::SearchDriver};
    let mut client = Client::spawn_headless(executable, session, backend)?;
    let mut worker = WorkerDriver::start(&mut client)?;
    let mut driver = Recorder::new(&mut worker);
    if let Some(inputs) = best.replay.as_ref().and_then(|taken| taken.log.whole(None)) {
        driver.know(&best.checkpoint, inputs);
    }
    driver.restore(&best.checkpoint)?;
    best.dvs.save(&mut driver)?;
    let end = driver.recorded();
    let path = worker.export()?;
    let sram = game::read_bounded(Path::new(&path), game::MAX_SAVE_SIZE, "export")?;
    let species_index = best
        .dvs
        .saved_in(session_game(session)?, &sram)?
        .ok_or("Exported save does not contain the selected starter")?;
    client.stop()?;
    drop(client);
    // The starter is saved and exported by now, whatever comes of this.
    let cold_boot = V::COLD_BOOTS.then(|| {
        let again = || -> Result<()> {
            let mut client = Client::spawn_headless(executable, session, backend)?;
            best.dvs.continued(&mut WorkerDriver::start(&mut client)?)?;
            client.stop()
        };
        again().map_err(|error| error.to_string())
    });
    if let Some(session_path) = best.session.as_deref() {
        let p = Path::new(session_path);
        if p != session {
            let _ = session::remove_branch(p);
        }
    }
    Ok(Finished {
        export: path,
        species_index,
        end,
        sram_sha256: game::sha256(&sram),
        cold_boot,
    })
}

/// A starter that was saved in the game and exported.
#[derive(Debug)]
struct Finished {
    export: String,
    species_index: u8,
    /// The last frame, after the save.
    end: Option<pokebrute::proof::Taken>,
    sram_sha256: String,
    /// Whether the save, continued from power-on, showed the starter. None
    /// when that is not checked.
    cold_boot: Option<std::result::Result<(), String>>,
}

/// The native bridge from --backend, or else next to the executable, or else
/// in the build/native tree when running from target/<profile>/, or in the
/// source tree it was built from. Never the working directory.
fn backend(options: &BTreeMap<String, String>) -> Result<PathBuf> {
    if let Some(path) = options.get("--backend") {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = std::env::var_os("POKEBRUTE_BACKEND") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
    }
    let name = format!(
        "{}pokebrute_runtime{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let mut candidates = Vec::new();
    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
    {
        candidates.push(directory.join(&name));
        if let Some(project) = directory.parent().and_then(Path::parent) {
            candidates.push(project.join("build/native/Release").join(&name));
            candidates.push(project.join("build/native").join(&name));
        }
    }
    // No path relative to the working directory: a library planted in the
    // folder pokebrute is run from would otherwise be loaded and run.
    if let Some(manifest_dir) = option_env!("CARGO_MANIFEST_DIR") {
        let base = Path::new(manifest_dir);
        candidates.push(base.join("build/native/Release").join(&name));
        candidates.push(base.join("build/native").join(&name));
    }
    if let Some(found) = candidates.iter().find(|candidate| candidate.is_file()) {
        return Ok(found.clone());
    }
    let searched = candidates
        .iter()
        .map(|candidate| candidate.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(
        format!("Native bridge {name} not found; searched {searched}; pass --backend LIBRARY")
            .into(),
    )
}

/// Local scripted co-play: continue the saved game and raise the party lead
/// to a target level on Route 1, healing with Mom or at the Viridian Pokemon
/// Center. Supports saves in Pallet
/// Town, Red's house, Oak's lab, or Route 1. With --save, saves in game afterward.
fn grind(options: &BTreeMap<String, String>, program: &Path) -> Result<()> {
    require_yellow(Path::new(
        options.get("--session").ok_or("Missing --session")?,
    ))?;
    use pokebrute::{
        client::Client,
        grind,
        routine::{self, WorkerDriver},
    };
    let get = |key: &str| options.get(key).map(String::as_str);
    let directory = Path::new(get("--session").ok_or("Missing --session")?);
    let backend = backend(options)?;
    let goal = grind::Goal {
        target_level: get("--target-level")
            .ok_or("Missing --target-level")?
            .parse()?,
        heal_below_percent: get("--heal-below").map_or(Ok(40), str::parse)?,
        max_battles: get("--max-battles").map_or(Ok(100), str::parse)?,
        wild: get("--wild").map_or(
            Ok(pokebrute::journey::Wild::Fight),
            pokebrute::journey::Wild::parse,
        )?,
    };
    let heal_at = get("--heal-at").map_or(Ok(grind::HealAt::Auto), grind::HealAt::parse)?;
    if !(1..=100).contains(&goal.target_level) {
        return Err("--target-level must be from 1 to 100".into());
    }
    if goal.heal_below_percent > 100 {
        return Err("--heal-below must be from 0 to 100".into());
    }
    let save = options.contains_key("--save");
    let mut client = Client::spawn_headless(program, directory, &backend)?;
    let mut driver = WorkerDriver::start(&mut client)?;
    let before = driver.client.revision();
    routine::continue_saved_game(&mut driver, 6000)?;
    grind::to_route_1(&mut driver)?;
    let mut last = None;
    let played = grind::grind(
        &mut driver,
        goal,
        |driver| grind::heal(driver, heal_at, goal.wild),
        3_000_000,
        |report| {
            if let Some(event) = report.events.last() {
                eprintln!("{}: {}", event.kind, event.detail);
            }
            last = Some(report.clone());
        },
    );
    let (report, failed) = match played {
        Ok(report) => (Some(report), None),
        Err(error) => (last, Some(error.to_string())),
    };
    let handback = report.as_ref().and_then(grind::Report::handback);
    let mut kept = save_after_play(save, handback.or(failed.as_deref()), || {
        driver.save_and_confirm().map(drop)
    });
    let export = if kept.saved {
        driver
            .export()
            .map_err(|error| {
                kept.error = Some(format!(
                    "The progress is saved in the session, but it was not exported: {error}"
                ));
            })
            .ok()
    } else {
        None
    };
    let stopped = client.stop();
    let kept = kept.after_stop(before, client.revision());
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "report": report,
            "handback": handback,
            "saved": kept.saved,
            "not_saved": kept.not_saved,
            "export": export,
        }))?
    );
    if let Some(error) = failed.or(kept.error) {
        return Err(error.into());
    }
    stopped
}

/// What became of `--save` after a co-play command.
#[derive(Debug, Default, PartialEq)]
struct Kept {
    saved: bool,
    /// Why nothing was saved, for the report.
    not_saved: Option<String>,
    /// A save that was tried and failed, which the command ends on.
    error: Option<String>,
}

impl Kept {
    /// Correct this by the session's newest revision in the worker's first
    /// reply and in its answer to the stop. A worker publishes the game's
    /// save as it stops, so a save that could not be confirmed may be in the
    /// session after all.
    fn after_stop(mut self, before: Option<u64>, after: Option<u64>) -> Self {
        if self.saved {
            return self;
        }
        match (before, after, &self.error) {
            (Some(before), Some(after), _) if after > before => {
                self.saved = true;
                self.not_saved = None;
                self.error = self.error.map(|error| {
                    format!("The progress is saved in the session as revision {after}, which was published as the worker stopped. Before that: {error}")
                });
            }
            (_, None, Some(error)) => {
                self.not_saved = Some(format!(
                    "{error}. The worker did not say whether it was published as it stopped"
                ));
            }
            _ => {}
        }
        self
    }
}

/// Save the game a co-play command played, unless it gave the controller
/// back or failed. Saving there would first play on through the battle or
/// the prompt that is the player's to answer.
fn save_after_play(asked: bool, ended: Option<&str>, save: impl FnOnce() -> Result<()>) -> Kept {
    let not_saved = match (asked, ended) {
        (false, _) => "--save was not given".to_owned(),
        (true, Some(why)) => format!("The run stopped before a point where it can save: {why}"),
        (true, None) => match save() {
            Ok(()) => {
                return Kept {
                    saved: true,
                    ..Kept::default()
                };
            }
            Err(error) => {
                let error = format!("The game was not saved: {error}");
                return Kept {
                    not_saved: Some(error.clone()),
                    error: Some(error),
                    ..Kept::default()
                };
            }
        },
    };
    Kept {
        not_saved: Some(not_saved),
        ..Kept::default()
    }
}

/// Local scripted co-play: continue the saved Yellow game and walk one
/// segment between Route 1, Viridian City, and its Pokemon Center.
fn travel(options: &BTreeMap<String, String>, program: &Path) -> Result<()> {
    use pokebrute::{
        client::Client,
        journey::{self, Walked, Wild},
        routine::{self, Traced, WorkerDriver},
    };
    let get = |key: &str| options.get(key).map(String::as_str);
    let directory = Path::new(get("--session").ok_or("Missing --session")?);
    require_yellow(directory)?;
    let to = get("--to").ok_or("Missing --to")?;
    if !["viridian-city", "center", "route-1"].contains(&to) {
        return Err("--to must be viridian-city, center, or route-1".into());
    }
    let wild = get("--wild").map_or(Ok(Wild::Flee), Wild::parse)?;
    let save = options.contains_key("--save");
    let backend = backend(options)?;
    let mut client = Client::spawn_headless(program, directory, &backend)?;
    let mut driver = WorkerDriver::start(&mut client)?;
    let before = driver.client.revision();
    fn go(driver: &mut impl routine::Driver, to: &str, wild: Wild) -> Result<Walked> {
        routine::continue_saved_game(driver, 6000)?;
        match to {
            "viridian-city" => journey::to_viridian(driver, wild),
            "center" => journey::heal_at_center(driver, wild),
            _ => journey::to_route_1_grass(driver, wild),
        }
    }
    let walked = if options.contains_key("--trace") {
        go(&mut Traced::new(&mut driver), to, wild)
    } else {
        go(&mut driver, to, wild)
    };
    let walked = match walked {
        Ok(walked) => walked,
        Err(error) => {
            // The walk's own error says more than a stop that fails after it.
            let _ = client.stop();
            return Err(error);
        }
    };
    let (handback, observation) = match walked {
        Walked::Arrived(observation) => (None, observation),
        Walked::HandedBack(why, observation) => (Some(why.reason()), observation),
    };
    // A handback leaves a battle or a prompt open, and that is not saved.
    let kept = save_after_play(save, handback, || driver.save_and_confirm().map(drop));
    let stopped = client.stop();
    let kept = kept.after_stop(before, client.revision());
    let location = observation.location.as_ref();
    let lead = observation.party.as_ref().and_then(|party| party.first());
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "to": to,
            "wild_policy": wild.label(),
            "arrived": handback.is_none(),
            "handback": handback,
            "map": location.and_then(|location| location.map.clone()),
            "x": location.map(|location| location.x),
            "y": location.map(|location| location.y),
            "lead": lead.map(|lead| serde_json::json!({
                "species": lead.species,
                "level": lead.level,
                "hp": lead.hp,
                "max_hp": lead.max_hp,
            })),
            "poke_balls": journey::poke_balls(&observation),
            "saved": kept.saved,
            "not_saved": kept.not_saved,
        }))?
    );
    if let Some(error) = kept.error {
        return Err(error.into());
    }
    stopped
}

fn session_game(session: &Path) -> Result<game::Game> {
    session::require_session(session)?;
    let manifest: session::Manifest =
        game::read_json(&session.join("session.json"), 16384, "session manifest")?;
    game::Game::from_id(&manifest.game_id).ok_or_else(|| "Unsupported session game".into())
}

/// Co-play routines use Gen 1 maps, text, and memory, which Yellow and
/// Blue share (Blue's memory is read in Yellow's layout).
fn require_yellow(session: &Path) -> Result<()> {
    let game = session_game(session)?;
    if !game.gen1() {
        return Err(format!(
            "This command supports Red, Blue, and Yellow sessions; this session is {}",
            game.id()
        )
        .into());
    }
    Ok(())
}

fn require_crystal(session: &Path) -> Result<()> {
    let game = session_game(session)?;
    if game != game::Game::Crystal {
        return Err(format!(
            "An encounter hunt needs English Crystal 1.1; this session is {}",
            game.id()
        )
        .into());
    }
    Ok(())
}

/// Observation map names are the pret constants, such as `ROUTE_29`.
fn hunt_map(name: &str) -> Result<String> {
    if (1..=32).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        // A name no map has would end the hunt with "the save is elsewhere".
        if game::methods::map_key(name).is_none() {
            return Err(format!(
                "No map of Crystal is called {name}. The names are the game's own, such as ROUTE_29 or ILEX_FOREST; `pokebrute library --sessions DIRECTORY` shows where a save is"
            )
            .into());
        }
        Ok(name.to_string())
    } else {
        Err("--map must be 1-32 characters of A-Z, digits, or underscore".into())
    }
}

fn hunt_target(spec: &str) -> Result<pokebrute::hunt::Target> {
    use pokebrute::hunt::Target;
    if spec == "shiny" {
        return Ok(Target::Shiny);
    }
    if spec == "perfect" {
        return Ok(Target::PerfectShiny);
    }
    if spec == "perfect-dvs" {
        return Ok(Target::PerfectDvs);
    }
    if let Some(rest) = spec.strip_prefix("species:") {
        let index: u16 = rest
            .parse()
            .map_err(|_| "species target must be from 1 to 251")?;
        if (1..=251).contains(&index) {
            return Ok(Target::Species(u8::try_from(index)?));
        }
        return Err("species target must be from 1 to 251".into());
    }
    if let Some(rest) = spec.strip_prefix("item:") {
        let index: u16 = rest
            .parse()
            .map_err(|_| "item target must be from 0 to 255")?;
        if index <= 255 {
            return Ok(Target::HeldItem(u8::try_from(index)?));
        }
        return Err("item target must be from 0 to 255".into());
    }
    Err("--target accepts perfect, shiny, perfect-dvs, species:N, or item:N".into())
}

fn hunt_frames(spec: Option<&str>) -> Result<u64> {
    let frames = match spec {
        None => 20_000,
        Some(spec) => spec
            .parse::<u64>()
            .map_err(|_| "--frames must be from 1 to 2000000")?,
    };
    if (1..=2_000_000).contains(&frames) {
        Ok(frames)
    } else {
        Err("--frames must be from 1 to 2000000".into())
    }
}

/// The starter a new run takes. A run that goes on from a checkpoint already
/// has one, so asking for another is refused and not passed over.
fn reach_starter(options: &BTreeMap<String, String>) -> Result<pokebrute::search::CrystalStarter> {
    use pokebrute::search::CrystalStarter;
    match options.get("--starter") {
        Some(_) if options.contains_key("--checkpoint") => {
            Err("The run at this checkpoint already has its starter: leave out --starter".into())
        }
        Some(name) => CrystalStarter::parse(name),
        None => Ok(CrystalStarter::Cyndaquil),
    }
}

/// The settings of a road: the options given, over `base`.
fn road_settings(
    options: &BTreeMap<String, String>,
    base: pokebrute::road::Settings,
) -> Result<pokebrute::road::Settings> {
    let number = |name: &str, base: u8| match options.get(name) {
        Some(text) => text
            .parse::<u8>()
            .map_err(|_| format!("{name} must be a whole number, not {text}")),
        None => Ok(base),
    };
    pokebrute::road::Settings {
        gym_level: number("--gym-level", base.gym_level)?,
        heal_below_percent: number("--heal-below", base.heal_below_percent)?,
    }
    .check()
}

/// What a reach starts with: the checkpoint or the session's save, and the
/// settings that were asked for.
fn reach_opening(
    options: &BTreeMap<String, String>,
    earlier: Option<pokebrute::road::Kept>,
    current: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<pokebrute::reach::Opening> {
    pokebrute::reach::Opening::choose(earlier, current, |base| road_settings(options, base))
}

/// The stop `--until` names, from the one list of stops.
fn reach_until(asked: Option<&str>) -> Result<&'static str> {
    let stops = game::CRYSTAL_STOPS.map(|(stop, _)| stop);
    let asked = asked.unwrap_or(stops[0]);
    stops
        .into_iter()
        .find(|stop| *stop == asked)
        .ok_or_else(|| format!("--until takes {}, not {asked}", stops.join(", ")).into())
}

fn reach(options: &BTreeMap<String, String>) -> Result<()> {
    use pokebrute::{
        client::Client,
        reach,
        road::{Kept, Run},
        routine::WorkerDriver,
        search,
    };
    let directory = Path::new(options.get("--session").ok_or("Missing --session")?);
    let game = session_game(directory)?;
    if game != game::Game::Crystal {
        return Err(format!(
            "reach plays English Crystal 1.1 out to Route 29; this session is {}",
            game.id()
        )
        .into());
    }
    let starter = reach_starter(options)?;
    let until = reach_until(options.get("--until").map(String::as_str))?;
    let earlier = options
        .get("--checkpoint")
        .map(|id| Kept::load(directory, id))
        .transpose()?;
    let backend = backend(options)?;
    // The save is read before the worker locks the session.
    let opening = reach_opening(options, earlier, || {
        Ok(session::Session::open(directory)?.save.clone())
    })?;
    let mut client = Client::spawn_headless(&std::env::current_exe()?, directory, &backend)?;
    let mut worker = WorkerDriver::start(&mut client)?;
    if worker.game != game::Game::Crystal {
        return Err(format!(
            "Worker reported {}; reach needs English Crystal 1.1",
            worker.game.id()
        )
        .into());
    }
    let mut driver = Run::new(&mut worker);
    let trace = options.contains_key("--trace");
    let (standing, memory) = opening.play(&mut driver, starter, until, trace)?;
    reach::arrived(until, &standing)?;
    let before = driver.flush()?;
    let saved = search::save_in_game(&mut driver)?;
    let after = driver.flush()?;
    if after <= before {
        return Err(pokebrute::routine::not_published(before).into());
    }
    let report = opening.close(&mut driver, &memory, until, directory, &standing, &saved);
    client.stop()?;
    reach::on_stop_map(until, &saved)
        .map_err(|error| format!("The save did not finish at the stop. {error}"))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

/// What one hunt process did after the continue screen.
struct Hunted {
    played: pokebrute::hunt::Played,
    catch: Option<pokebrute::hunt::Catch>,
    /// True only when the catch was followed by an in-game save.
    saved: bool,
    /// Why the in-game save after a catch did not finish.
    save_error: Option<String>,
    /// Why the catch itself did not finish. The match is still reported.
    catch_error: Option<String>,
    /// Engine checkpoint written at the encounter before any further button,
    /// so it is not lost whatever the catch or the worker does next.
    match_checkpoint: Option<String>,
    /// Why that checkpoint could not be written.
    checkpoint_error: Option<String>,
    /// The find on record in the session, by its checkpoint.
    find: Option<String>,
}

/// Frames a catch may take: five balls, the Pokedex page, and the nickname.
const CATCH_FRAMES: u64 = 40_000;

/// What a wild hunt was asked for.
struct WildHunt<'a> {
    method: pokebrute::hunt::Method,
    target: pokebrute::hunt::Target,
    frames: u64,
    catch: bool,
    pass_shinies: bool,
    /// A kept encounter to open at, instead of walking from the save.
    from: Option<&'a str>,
    /// The find it is, when it is one already.
    known: Option<&'a session::finds::Find>,
    record: Record<'a>,
}

/// Where a hunt with one worker keeps what stops it.
struct Record<'a> {
    session: &'a Path,
    plan: &'a session::hunts::Plan,
    /// The save its inputs from power-on start with.
    power_on: &'a [u8],
    /// The newest revision when it starts. A catch is saved in the next one.
    head: u64,
}

impl Record<'_> {
    fn way(&self, inputs: pokebrute::proof::Inputs) -> session::evidence::Way {
        session::evidence::Way {
            start: self.power_on.to_vec(),
            inputs,
        }
    }

    /// Write a find down with `write`, more than once if that fails. The
    /// first failure is told at once, because this run may not live to put it
    /// in its report.
    fn insist<D: pokebrute::search::SearchDriver>(
        &self,
        driver: &mut D,
        lost: impl Fn(&str) -> pokebrute::wild::Lost,
        mut write: impl FnMut(&mut D) -> Result<String>,
    ) -> Result<String> {
        let mut tries = 0;
        loop {
            let error = match write(driver) {
                Ok(id) => return Ok(id),
                Err(error) => error,
            };
            tries += 1;
            if tries == 1 {
                wild_hunt::announce(
                    &self.session.to_string_lossy(),
                    self.plan,
                    "",
                    &lost(&error.to_string()),
                );
            }
            if tries >= pokebrute::wild::LAST_TRIES || !driver.alive() {
                return Err(error);
            }
            std::thread::sleep(wild_hunt::PATIENCE.saturating_mul(tries));
        }
    }
}

/// Settles a plan that was never played, when the command fails before.
struct Unplayed<'a>(&'a Path, &'a session::hunts::Plan);

impl Drop for Unplayed<'_> {
    fn drop(&mut self) {
        let _ = session::hunts::finished(self.0, self.1, &[], &[]);
    }
}

fn hunt_once(
    driver: &mut impl pokebrute::search::SearchDriver,
    asked: &WildHunt,
    follow: &mut pokebrute::wild::Follow,
) -> Result<Hunted> {
    use pokebrute::hunt::{self, CatchEnd};
    let &WildHunt {
        method,
        target,
        frames,
        catch,
        pass_shinies,
        from,
        known,
        ref record,
    } = asked;
    match from {
        // A checkpoint from an earlier hunt opens at its encounter.
        // An observation compares two frames, and a restore leaves none.
        Some(checkpoint) => {
            driver.restore(checkpoint)?;
            driver.run(&[pokebrute::protocol::Segment { keys: 0, frames: 2 }])?;
        }
        None => pokebrute::wild::load(driver, record.plan.first_wait(), || {
            follow.interrupted.is_some_and(|interrupted| interrupted())
        })?,
    }
    let played = hunt::play_logged(driver, method, target, frames, pass_shinies, follow)?;
    if played.stop == "match" || played.stop == hunt::OTHER_SHINY {
        driver.note_match();
    }
    let mut hunted = Hunted {
        played,
        catch: None,
        saved: false,
        save_error: None,
        catch_error: None,
        match_checkpoint: None,
        checkpoint_error: None,
        find: None,
    };
    let matched = hunted.played.stop == "match";
    let Some(reading) = hunted.played.reading.filter(|_| {
        matched || [hunt::OTHER_SHINY, hunt::UNPLAYED_SHINY].contains(&hunted.played.stop)
    }) else {
        return Ok(hunted);
    };
    // Keep the encounter before anything else is pressed: without this it
    // exists only in the printed report once the worker stops.
    // A hunt opened from a checkpoint writes one too: it may have gone on
    // from that encounter to another. A find it opened at has one.
    let known = known.filter(|find| {
        hunted.played.log.trials().len() == 1
            && reading.species_index == Some(find.species_index)
            && reading.dvs == Some(find.dvs)
    });
    let kept = match known {
        Some(find) => Ok(find.checkpoint.clone()),
        None => {
            let played = &hunted.played;
            let made = &mut hunted.match_checkpoint;
            record.insist(
                driver,
                |error| pokebrute::wild::Lost::new(record.plan, 0, played, follow, error),
                |driver| {
                    let id = match made {
                        Some(id) => id.clone(),
                        None => {
                            let id = driver.checkpoint(&pokebrute::wild::label(played)?)?;
                            made.insert(id).clone()
                        }
                    };
                    let way = driver.way_to(&id).map(|inputs| record.way(inputs));
                    let find = pokebrute::wild::find(
                        record.plan,
                        0,
                        &record.plan.session_id,
                        &id,
                        played,
                        follow,
                        driver.recorded().as_ref(),
                    )?;
                    session::finds::record(record.session, &find, way.as_ref())?;
                    Ok(id)
                },
            )
        }
    };
    match kept {
        Ok(id) => {
            hunted.match_checkpoint = Some(id.clone());
            hunted.find = Some(id);
        }
        Err(error) => {
            // Without it a failed catch would lose the match, so no ball is
            // thrown.
            hunted.checkpoint_error = Some(error.to_string());
            return Ok(hunted);
        }
    }
    // The player asked for the target to be caught, not for this shiny.
    if !catch || !matched {
        return Ok(hunted);
    }
    // On disk before the first ball, so that the save it leads to counts for
    // this find and no other.
    if let Some(id) = &hunted.find
        && let Err(error) = session::finds::intend(record.session, id, record.head)
    {
        hunted.catch_error = Some(format!("no ball was thrown: {error}"));
        return Ok(hunted);
    }
    // A failed catch must not lose the report of what was matched.
    let caught = match hunt::catch(driver, reading, CATCH_FRAMES) {
        Ok((_, caught)) => caught,
        Err(error) => {
            hunted.catch_error = Some(error.to_string());
            return Ok(hunted);
        }
    };
    hunted.catch = Some(caught);
    if caught.end == CatchEnd::Caught {
        // A failed save must not lose the report of what was caught.
        match pokebrute::search::save_in_game(driver) {
            Ok(_) => hunted.saved = true,
            Err(error) => hunted.save_error = Some(error.to_string()),
        }
    }
    Ok(hunted)
}

/// Hunt the Odd Egg from a save that faces the Day-Care Man. With `keep`, a
/// match is followed by the rest of his talk and an in-game save. Without
/// it the checkpoint from before the egg is restored once the match has
/// been read, so that stopping the worker publishes nothing: the game
/// writes a new member's mail slot to save RAM as the egg is handed over.
fn hunt_egg_once(
    driver: &mut impl pokebrute::search::SearchDriver,
    target: pokebrute::hunt::Target,
    frames: u64,
    keep: bool,
    fresh: bool,
    ledger: &mut pokebrute::ledger::Ledger,
    (record, decided, known_egg): (
        &Record,
        &[session::finds::Find],
        Option<&session::finds::Find>,
    ),
) -> Result<(Hunted, pokebrute::egg::EggHunt)> {
    use pokebrute::{egg, hunt, ledger::Trial, session::finds};
    // An egg the player already decided about is not met again by hunting.
    let settled = |delay: u32| {
        decided.iter().any(|find| {
            find.delay == Some(delay) && find.base_save_sha256 == record.plan.base_save_sha256
        })
    };
    // An egg an earlier run read and passed over is played again first when
    // it is what this run wants. Then come the delays no run has played.
    let matches = |trial: &Trial| {
        let reading = hunt::Reading {
            species_index: trial.species_index,
            dvs: trial.dvs,
            held_item: None,
        };
        hunt::judge(target, reading) == hunt::Verdict::Keep
    };
    let known = ledger
        .trials()
        .iter()
        .find(|&(&delay, trial)| matches(trial) && !u32::try_from(delay).is_ok_and(settled));
    let mut delays: Vec<u32> = known
        .filter(|_| !fresh)
        .and_then(|(&delay, _)| u32::try_from(delay).ok())
        .into_iter()
        .collect();
    delays.extend(
        (0..egg::MAX_ATTEMPTS)
            .filter(|&delay| !settled(delay))
            .filter(|&delay| fresh || !ledger.trials().contains_key(&u64::from(delay))),
    );
    match known_egg {
        // This egg and no other.
        Some(find) => {
            delays = find.delay.into_iter().collect();
            driver.restore(&find.checkpoint)?;
        }
        None => {
            pokebrute::routine::continue_saved_game(driver, 6000)?;
        }
    }
    let mut tried = |delay: u32, egg: Option<&egg::Seen>| {
        let trial = Trial {
            species_index: egg.map(|egg| egg.species_index),
            dvs: egg.map(|egg| egg.dvs),
        };
        ledger.trial(delay.into(), trial);
    };
    let hunt = egg::hunt_odd_egg_over(
        driver,
        target,
        frames,
        known_egg.map(|find| find.checkpoint.as_str()),
        delays.into_iter(),
        &mut tried,
    )?;
    if hunt.played.stop == "match" {
        driver.note_match();
    }
    let mut hunted = Hunted {
        played: hunt.played.clone(),
        catch: None,
        saved: false,
        save_error: None,
        catch_error: None,
        match_checkpoint: None,
        checkpoint_error: None,
        find: None,
    };
    // The find is the point in front of the Day-Care Man and the delay from
    // there, on record before he goes on.
    let kept = match (known_egg, hunted.played.stop, hunt.seen.last()) {
        (Some(find), "match", _) => Some(Ok(find.checkpoint.clone())),
        (None, "match", Some(egg)) => {
            let taken = driver.recorded();
            let plan = record.plan;
            let find = finds::Find {
                schema_version: finds::SCHEMA,
                session_id: plan.session_id.clone(),
                game_id: plan.game_id.clone(),
                rom_sha256: plan.rom_sha256.clone(),
                checkpoint: hunt.base.clone(),
                delay: Some(egg.delay),
                hunt: plan.id.clone(),
                worker: 0,
                wait: 0,
                base_revision: plan.base_revision,
                base_save_sha256: plan.base_save_sha256.clone(),
                frame: driver
                    .way_to(&hunt.base)
                    .map_or(0, |inputs| inputs.frames()),
                kind: finds::Kind::Match,
                method: plan.method.clone(),
                map: plan.map.clone(),
                target: plan.target.clone(),
                frames: plan.frames,
                species_index: egg.species_index,
                level: None,
                shiny: egg.shiny,
                dvs: egg.dvs,
                held_item: None,
                memory_sha256: taken.map(|taken| taken.memory_sha256),
                origin: None,
            };
            let lost = |error: &str| pokebrute::wild::Lost {
                worker: 0,
                wait: 0,
                species_index: Some(egg.species_index),
                dvs: Some(egg.dvs),
                frame: find.frame,
                error: error.into(),
            };
            Some(record.insist(driver, lost, |driver| {
                let way = driver.way_to(&hunt.base).map(|inputs| record.way(inputs));
                finds::record(record.session, &find, way.as_ref())?;
                Ok(find.checkpoint.clone())
            }))
        }
        _ => None,
    };
    match kept {
        Some(Ok(id)) => hunted.find = Some(id),
        Some(Err(error)) => hunted.checkpoint_error = Some(error.to_string()),
        None => {}
    }
    if let (true, "match", Some(reading), Some(_)) = (
        keep,
        hunted.played.stop,
        hunted.played.reading,
        &hunted.find,
    ) {
        // A failed save must not lose the report of what was received.
        let id = hunted.find.as_deref().unwrap_or_default();
        let saved = finds::intend(record.session, id, record.head)
            .and_then(|()| pokebrute::egg::finish_talk(driver, reading))
            .and_then(|_| pokebrute::search::save_in_game(driver));
        match saved {
            Ok(_) => hunted.saved = true,
            Err(error) => hunted.save_error = Some(error.to_string()),
        }
    } else if hunted.played.stop == "match" {
        driver.restore(&hunt.base)?;
    }
    Ok((hunted, hunt))
}

/// Boot the session's newest save in a new worker and say whether the party
/// it loads holds a Pokemon with this species and these DVs. None means the
/// party was not read, which is not the same as not holding it.
fn fresh_boot_holds(
    directory: &Path,
    backend: &Path,
    species_index: u8,
    dvs: game::Dvs,
) -> Result<Option<bool>> {
    use pokebrute::{client::Client, routine::WorkerDriver};
    let mut client = Client::spawn_headless(&std::env::current_exe()?, directory, backend)?;
    let observed = {
        let mut driver = WorkerDriver::start(&mut client)?;
        pokebrute::routine::continue_saved_game(&mut driver, 6000)
    };
    client.stop()?;
    Ok(observed?.party.map(|party| {
        party
            .iter()
            .any(|member| member.species_index == species_index && member.dvs == dvs)
    }))
}

/// The method and the map of the battle a checkpoint was made in, as the
/// command line takes them. Nothing is pressed and nothing is saved.
fn met_at(directory: &Path, backend: &Path, id: &str) -> Result<(&'static str, String)> {
    use pokebrute::{client::Client, observation::EncounterKind, routine::WorkerDriver};
    let head = session::Session::open(directory)?.revision();
    let mut client = Client::spawn_headless(&std::env::current_exe()?, directory, backend)?;
    let seen = {
        let mut driver = WorkerDriver::start(&mut client)?;
        // It goes no further than looking, also when the save has moved on.
        driver.instead_of = Some(head);
        driver.restore(id).and_then(|()| {
            pokebrute::routine::Driver::run(
                &mut driver,
                &[pokebrute::protocol::Segment { keys: 0, frames: 2 }],
            )
        })
    };
    client.stop()?;
    let seen = seen?;
    let method = match seen.encounter_kind {
        Some(EncounterKind::Normal) => "grass",
        Some(EncounterKind::Fish) => "fish",
        Some(EncounterKind::Tree) => "headbutt",
        _ => return Err(format!("{id} is not in a wild battle a hunt can catch in").into()),
    };
    let map = seen.location.and_then(|location| location.map);
    Ok((
        method,
        map.ok_or("The map of that checkpoint was not read")?,
    ))
}

fn target_label(target: pokebrute::hunt::Target) -> String {
    use pokebrute::hunt::Target;
    match target {
        Target::Shiny => "shiny".into(),
        Target::PerfectShiny => "perfect".into(),
        Target::PerfectDvs => "perfect-dvs".into(),
        Target::Species(index) => format!("species:{index}"),
        Target::HeldItem(item) => format!("item:{item}"),
    }
}

/// Walk grass on one Crystal map and print the trial log.
///
/// The map string is kept for this process. The command runs one hunt.
/// A match stops the walker. The report names the published revision the
/// hunt started from. Without `--catch` it does not save and does not seal.
/// With `--catch`, a caught match is saved in the game and sealed against
/// the two revisions.
fn hunt(options: &BTreeMap<String, String>) -> Result<()> {
    let directory = Path::new(options.get("--session").ok_or("Missing --session")?);
    let only = |wanted: &str| {
        let extra = options
            .keys()
            .find(|name| ![wanted, "--session", "--backend"].contains(&name.as_str()));
        extra.map_or(Ok(()), |extra| {
            Err(format!("{wanted} starts no hunt and does not take {extra}"))
        })
    };
    // Only to say of a checkpoint that this engine does not open it.
    let engine = || {
        let bridge = backend(options).and_then(|backend| find::Bridge::read(&backend));
        bridge.ok().map(|bridge| bridge.engine)
    };
    if options.contains_key("--finds") {
        only("--finds")?;
        require_crystal(directory)?;
        return wild_hunt::list(directory, engine().as_deref());
    }
    if let Some(id) = options.get("--set-aside") {
        only("--set-aside")?;
        require_crystal(directory)?;
        return wild_hunt::set_aside(directory, id, engine().as_deref());
    }
    let (report, failure) = hunt_report(options)?;
    wild_hunt::tell_once(directory, &report)?;
    // The report is printed first so a caught Pokemon is never lost with it.
    failure.map_or(Ok(()), |error| Err(error.into()))
}

/// One hunt, its report, and what of it failed.
fn hunt_report(options: &BTreeMap<String, String>) -> Result<(serde_json::Value, Option<String>)> {
    use pokebrute::{
        client::Client,
        hunt::{self, Method, Verdict},
        proof::{Place, Recorder},
        routine::{Traced, WorkerDriver},
        search::SearchDriver,
        session::{
            evidence::{self, Way},
            keep::Claim,
        },
    };
    let directory = Path::new(options.get("--session").ok_or("Missing --session")?);
    require_crystal(directory)?;
    let chosen = options.get("--method").map_or("grass", String::as_str);
    let from = options.get("--checkpoint").map(String::as_str);
    // A find's checkpoint says itself where it was met, for one whose record
    // is damaged.
    if let (Some(id), None, None) = (from, options.get("--map"), options.get("--method")) {
        let (method, map) = met_at(directory, &backend(options)?, id)?;
        let mut named = options.clone();
        named.insert("--method".into(), method.into());
        named.insert("--map".into(), map);
        return hunt_report(&named);
    }
    let odd_egg = chosen == "odd-egg";
    // The Odd Egg is hunted in one place, so its map is not asked for.
    let map_name = match options.get("--map") {
        Some(name) if odd_egg && name != "DAY_CARE" => {
            return Err("The Odd Egg hunt is in DAY_CARE. Leave --map out.".into());
        }
        Some(name) => hunt_map(name)?,
        None if odd_egg => "DAY_CARE".to_string(),
        None => return Err("Missing --map".into()),
    };
    let target = hunt_target(
        options
            .get("--target")
            .map(String::as_str)
            // The Odd Egg's best is the shiny 2/10/10/10.
            .unwrap_or(if odd_egg { "shiny" } else { "perfect" }),
    )?;
    let frames = hunt_frames(options.get("--frames").map(String::as_str))?;
    let catch = options.contains_key("--catch");
    let pass_shinies = options.contains_key("--pass-shinies");
    let fresh = options.contains_key("--fresh");
    if fresh && !odd_egg {
        return Err("--fresh is for odd-egg. A wild hunt always plays from the save, and its report says which trials were repeated.".into());
    }
    if odd_egg && pass_shinies {
        return Err("--pass-shinies is for wild hunts, not odd-egg".into());
    }
    let workers = options
        .get("--workers")
        .map_or(Ok(1), |count| count.parse::<usize>())?;
    if !(1..=64).contains(&workers) {
        return Err("--workers must be from 1 to 64".into());
    }
    let admission = match options.get("--admission").map(String::as_str) {
        None | Some("measured") => pokebrute::search::Admission::Measured,
        Some("fixed") => pokebrute::search::Admission::Fixed,
        Some(_) => return Err("--admission accepts measured or fixed".into()),
    };
    if workers > 1 && (odd_egg || from.is_some() || options.contains_key("--trace")) {
        return Err(
            "--workers is for a new grass, fish, or headbutt hunt, without --checkpoint or --trace"
                .into(),
        );
    }
    let wait = options
        .get("--wait")
        .map(|wait| wait.parse::<u32>())
        .transpose()?;
    if wait.is_some_and(|wait| wait > session::hunts::MAX_WAIT) {
        return Err(format!("--wait must be from 0 to {}", session::hunts::MAX_WAIT).into());
    }
    if wait.is_some() && (odd_egg || from.is_some()) {
        return Err("--wait is for a new grass, fish, or headbutt hunt".into());
    }
    let ask_if_several = options.contains_key("--ask-if-several");
    if ask_if_several && !catch {
        return Err("--ask-if-several goes with --catch".into());
    }
    let instead_of = options
        .get("--instead-of")
        .map(|revision| revision.parse::<u64>())
        .transpose()?;
    let from_revision = options
        .get("--from-revision")
        .map(|revision| revision.parse::<u64>())
        .transpose()?;
    if from_revision.is_some() && (odd_egg || from.is_some()) {
        return Err("--from-revision is for a new grass, fish, or headbutt hunt".into());
    }
    // Method stores the map for the life of the process, and this command
    // hunts once.
    let map: &'static str = Box::leak(map_name.into_boxed_str());
    let method = match chosen {
        "grass" => Method::WildGrass { map },
        "fish" => Method::Fishing { map },
        "headbutt" => Method::Headbutt { map },
        "odd-egg" => Method::OddEgg,
        other => {
            return Err(
                format!("--method takes grass, fish, headbutt, or odd-egg, not {other}").into(),
            );
        }
    };
    hunt::admit(game::Game::Crystal, method)?;
    hunt::admit_target(method, target)?;
    // No worker starts while a find of this session is undecided.
    let bridge = backend(options).and_then(|path| Ok((find::Bridge::read(&path)?, path)));
    let engine = bridge.as_ref().ok().map(|(bridge, _)| &*bridge.engine);
    // Held until the plan is on disk, so that nothing is found in between.
    let open = session::Session::open(directory)?;
    let standing = wild_hunt::look_in(&open, directory, true, engine)?;
    // The newest save is played from without this option too.
    let from_revision = from_revision.filter(|&revision| revision != open.revision());
    if let Some(revision) = from_revision {
        open.revision_save(revision)
            .map_err(|error| format!("Revision {revision} cannot be played from: {error}"))?;
        if catch {
            return Err("--from-revision does not go with --catch, which saves. The find it keeps names the command that catches it, and what going back costs.".into());
        }
    }
    let known = standing.admit(from, catch, target, instead_of)?;
    if odd_egg && from.is_some() && known.as_ref().is_none_or(|find| find.delay.is_none()) {
        return Err("With odd-egg, --checkpoint takes a find of an earlier Odd Egg hunt".into());
    }
    if !odd_egg && known.as_ref().is_some_and(|find| find.delay.is_some()) {
        return Err("That find is an Odd Egg. Catch it with --method odd-egg".into());
    }
    let (bridge, backend) = bridge?;
    standing.warn();
    let method_label = method.map().map_or(method.name().to_owned(), |map| {
        format!("{}/{map}", method.name())
    });
    let target_name = target_label(target);
    let asked = session::hunts::Asked {
        method: chosen,
        map,
        target: &target_name,
        pass_shinies,
        frames,
    };
    // An older save is only played on a copy, so that nothing can be saved
    // in this session from it.
    if workers > 1 || from_revision.is_some() {
        if options.contains_key("--trace") {
            return Err("--trace does not go with --from-revision".into());
        }
        let many = wild_hunt::Many {
            directory,
            backend: &backend,
            bridge: &bridge,
            method,
            target,
            asked: &asked,
            workers,
            admission,
            wait,
            catch,
            ask_if_several,
            from_revision,
        };
        return wild_hunt::many(&many, open, &standing, &method_label);
    }
    let planned = !odd_egg && from.is_none();
    // The first Ctrl-C ends a walk between two encounters. A catch goes on.
    // From before the plan is on disk: a hunt that is ended in between without
    // a report would be named as one that was cut short.
    let _watch = planned.then(interrupt::watch);
    // Read the published head before the worker takes the writer lock.
    // `before` is the save from before any encounter this command plays: the
    // head, or the older one a kept encounter continues.
    let (save_revision, start, before, plan) = {
        let before = match from {
            Some(id) => find::receipt(directory, id)?.save_revision,
            None => open.revision(),
        };
        let engine = session::hunts::Engine {
            name: &bridge.engine,
            abi: bridge.abi,
            sha256: &bridge.sha256,
        };
        let alone = |wait| session::hunts::Plan::alone(&open, &engine, &asked, wait);
        let plan = if odd_egg || from.is_some() {
            // It plays from a checkpoint, or by delays that its ledger keeps.
            let mut plan = alone(0)?;
            plan.base_revision = before;
            plan.base_save_sha256 = wild_hunt::base_hash(&open, before)?;
            plan
        } else {
            let wait =
                wild_hunt::first_wait(&open, &bridge, &method_label, wait, 1, open.revision())?;
            // On disk before the first press, so that whatever becomes of
            // this run, what it met can be met again.
            (*alone(wait)?.publish(&open)?).clone()
        };
        (open.revision(), open.save.clone(), before, plan)
    };
    drop(open);
    // A hunt that fails before it plays met nothing.
    let mut unplayed = planned.then(|| Unplayed(directory, &plan));
    let mut client = Client::spawn_headless(&std::env::current_exe()?, directory, &backend)?;
    let mut worker = WorkerDriver::start(&mut client)?;
    // The worker has the session now. Until it did, others could have it.
    wild_hunt::unchanged(directory, &standing)?;
    worker.instead_of = instead_of;
    // Records what a proof needs. An encounter opened at its checkpoint is
    // provable when the run that made it kept the way there.
    let mut driver = Recorder::new(&mut worker);
    let mut unproven = None;
    let mut power_on = start.clone();
    if let Some(id) = from {
        match evidence::load_route(directory, id) {
            Ok(way) => {
                driver.know(id, way.inputs);
                power_on = way.start;
            }
            Err(error) => {
                unproven = Some(format!(
                    "how the checkpoint was reached is not known: {error}"
                ));
            }
        }
    }
    if driver.game() != game::Game::Crystal {
        return Err(format!(
            "Worker reported {}; a hunt needs English Crystal 1.1",
            driver.game().id()
        )
        .into());
    }
    // Every hunt plays from power-on on this save. One opened at a kept
    // encounter does not, and that encounter is in the ledger already.
    let mut ledger = (odd_egg || from.is_none())
        .then(|| {
            let key = bridge.key(
                game::Game::Crystal,
                plan.base_save_sha256.clone(),
                None,
                wild_hunt::wait_label(&method_label, plan.first_wait()),
            );
            pokebrute::ledger::Ledger::open(directory, &key)
        })
        .transpose()?;
    let asked = WildHunt {
        method,
        target,
        frames,
        catch,
        pass_shinies,
        from,
        known: known.as_ref(),
        record: Record {
            session: directory,
            plan: &plan,
            power_on: &power_on,
            head: save_revision,
        },
    };
    // A find that is opened on purpose is not one to run from.
    let decided = from.map_or_else(|| standing.decided(), |_| Vec::new());
    let mut follow = pokebrute::wild::Follow::alone(None, &decided, &plan.base_save_sha256);
    follow.interrupted = planned.then_some(&interrupt::requested);
    let mut eggs = None;
    if let Some(unplayed) = unplayed.take() {
        std::mem::forget(unplayed);
    }
    let hunted = if let (true, Some(ledger)) = (odd_egg, ledger.as_mut()) {
        let settled = (&asked.record, decided.as_slice(), known.as_ref());
        let hunted = if options.contains_key("--trace") {
            let mut traced = Traced::new(&mut driver);
            hunt_egg_once(&mut traced, target, frames, catch, fresh, ledger, settled)
        } else {
            hunt_egg_once(&mut driver, target, frames, catch, fresh, ledger, settled)
        };
        hunted.map(|(hunted, hunt)| {
            eggs = Some(hunt);
            hunted
        })
    } else {
        follow.ledger = ledger.take();
        let hunted = if options.contains_key("--trace") {
            hunt_once(&mut Traced::new(&mut driver), &asked, &mut follow)
        } else {
            hunt_once(&mut driver, &asked, &mut follow)
        };
        ledger = follow.ledger.take();
        hunted
    };
    let matched = driver.matched().cloned();
    let end = driver.recorded();
    // Stop the worker first: that is when the in-game save is published.
    // A failed stop is reported with the match, not raised in its place.
    let stopped = client.stop();
    // One that did not stop still has the session, which is needed below.
    drop(client);
    let reason = match &hunted {
        Ok(hunted) => hunted.played.stop.to_owned(),
        Err(error) => error.to_string(),
    };
    let summary = ledger.map(|mut ledger| ledger.finish(&reason, None));
    let mut hunted = match hunted {
        Ok(hunted) => hunted,
        Err(error) => {
            // This is its report. An encounter it had read stays named until
            // it is met again; one that was run from needs no naming.
            if planned {
                let lost = follow.unkept(&plan, target, &error.to_string());
                let waits: Vec<u32> = lost.iter().map(|lost| lost.wait).collect();
                let _ = session::hunts::finished(directory, &plan, &waits, &[]);
                if let Some(lost) = &lost {
                    let session = directory.to_string_lossy();
                    return Err(wild_hunt::unkept(&session, &plan, lost).into());
                }
            }
            return Err(error);
        }
    };
    let mut report = hunt::report(&hunted.played, Some(before));
    standing.note(&mut report);
    if planned {
        report["hunt"] = serde_json::json!(plan.id);
        report["wait"] = serde_json::json!(plan.first_wait());
        let wait = [plan.first_wait()];
        let lost = hunted.checkpoint_error.is_some();
        let through = hunted.find.is_some() || hunted.played.stop == pokebrute::wild::PLAYED;
        let settled = session::hunts::finished(
            directory,
            &plan,
            if lost { &wait } else { &[] },
            if through { &wait } else { &[] },
        );
        if let Err(error) = settled {
            report["not_written"] = serde_json::json!(format!(
                "What came of this hunt is in this report and could not be written to disk: {error}. The next command may name the hunt as one that was cut short."
            ));
        }
    }
    if let Some(summary) = summary {
        if summary.conflicts > 0 {
            report["warning"] = serde_json::json!(
                "A repeated trial came out differently, so this engine did not replay exactly here. The ledger's counts cannot be trusted."
            );
        } else if summary.repeated > 0 && !odd_egg {
            let replayed = wild_hunt::replayed(summary.repeated);
            eprintln!("{replayed}");
            report["replayed"] = serde_json::json!(replayed);
        }
        report["ledger"] = serde_json::to_value(&summary)?;
        if !odd_egg {
            // Only delays are resumed. A wild hunt walks from power-on.
            report["ledger"]
                .as_object_mut()
                .map(|ledger| ledger.remove("next_delay"));
        }
    }
    if let Err(error) = &stopped {
        report["stop_error"] = serde_json::json!(error.to_string());
        // Without a clean stop the in-game save may not be published, so
        // nothing below may seal it.
        if hunted.saved {
            hunted.saved = false;
            hunted.save_error = Some(format!("the worker did not stop cleanly: {error}"));
        }
    }
    if let Some(id) = &hunted.match_checkpoint {
        report["match_checkpoint"] = serde_json::json!(id);
        let shiny = hunted.played.stop == hunt::OTHER_SHINY;
        let session = shell_word(&directory.to_string_lossy());
        if !hunted.saved {
            report["open"] = serde_json::json!(format!(
                "pokebrute play --session {session} --checkpoint {id}"
            ));
        }
        if hunted.played.stop == hunt::UNPLAYED_SHINY {
            report["note"] = serde_json::json!(
                "A shiny met this hunt in a kind of battle it does not play. match_checkpoint holds the engine state at the encounter in this session; it is not a save. The line in open lets you play it in the window."
            );
        } else if !hunted.saved {
            report["note"] = serde_json::json!(if shiny {
                "A shiny that is not the target stopped the hunt. match_checkpoint holds the engine state at the encounter in this session; it is not a save and not a sealed keep. The next line catches it. --pass-shinies hunts on past it."
            } else {
                "match_checkpoint holds the engine state at the encounter in this session; it is not a save and not a sealed keep. The next line catches it."
            });
            report["next"] = serde_json::json!(format!(
                "pokebrute hunt --session {session} --method {chosen} --map {map} --target {} --frames {frames}{} --checkpoint {id} --catch",
                if shiny {
                    "shiny".to_owned()
                } else {
                    target_label(target)
                },
                if pass_shinies { " --pass-shinies" } else { "" },
            ));
        }
    }
    if let Some(error) = &hunted.checkpoint_error {
        let session = directory.to_string_lossy();
        report["checkpoint_error"] = serde_json::json!(error);
        report["play_again"] = serde_json::json!([if planned {
            wild_hunt::hunt_command(&session, &plan, "")
        } else if let Some(id) = from {
            format!(
                "pokebrute hunt --session {} --method {chosen} --map {map} --target {target_name} --frames {frames} --checkpoint {id} --catch",
                shell_word(&session)
            )
        } else {
            format!(
                "pokebrute hunt --session {} --method odd-egg --target {target_name} --frames {frames}",
                shell_word(&session)
            )
        }]);
    }
    if let Some(error) = &hunted.catch_error {
        report["catch_error"] = serde_json::json!(error);
    }
    if let Some(hunt::Reading {
        species_index: Some(species_index),
        dvs: Some(dvs),
        ..
    }) = hunted.played.reading
    {
        let proven = || -> Result<PathBuf> {
            let kept_at = eggs
                .as_ref()
                .map(|hunt| &hunt.base)
                .or(hunted.match_checkpoint.as_ref())
                .ok_or("the match has no checkpoint")?;
            let saved = if hunted.saved {
                let open = session::Session::open(directory)?;
                if open.revision() <= save_revision {
                    return Err("the save was not published".into());
                }
                Some((end.as_ref(), game::sha256(&open.save)))
            } else {
                None
            };
            let found = matched.as_ref();
            if let (None, None, Some(id), Some(inputs)) = (
                from,
                &eggs,
                &hunted.match_checkpoint,
                found.and_then(|taken| taken.log.whole(None)),
            ) {
                let start = power_on.clone();
                evidence::save_route(directory, id, &Way { start, inputs })?;
            }
            find::Evidence {
                session: directory,
                bridge: &bridge,
                game: game::Game::Crystal,
                model: find::receipt(directory, kept_at)?.model,
                method: method_label.clone(),
                start: Some(&power_on),
                place: if odd_egg {
                    Place::Party
                } else {
                    Place::Opponent
                },
                species_index,
                values: dvs.into(),
            }
            .publish(found, saved)
        }();
        let proven = proven
            .map_err(|error| unproven.map_or(error.to_string(), |why| format!("{error}; {why}")));
        find::describe(&mut report, proven);
    }
    if let Some(hunt) = &eggs {
        let seen = &hunt.seen;
        // An egg is read from the party, so every attempt names what it
        // was. `tries` is the attempts made.
        report["eggs"] = seen
            .iter()
            .map(|egg| {
                serde_json::json!({
                    "delay": egg.delay,
                    "species": game::methods::species_name(egg.species_index),
                    "species_index": egg.species_index,
                    "shiny": egg.shiny,
                    "attack": egg.dvs.attack,
                    "defense": egg.dvs.defense,
                    "speed": egg.dvs.speed,
                    "special": egg.dvs.special,
                })
            })
            .collect();
        report["shiny_percent"] = serde_json::json!(game::methods::odd_egg_shiny_percent());
        report["saved_in_game"] = serde_json::json!(hunted.saved);
        report["note"] = serde_json::json!(
            "Each attempt restored the checkpoint in front of the Day-Care Man. An egg that did not match was never in the saved game. A match is a sealed keep only when sealed is true."
        );
    }
    if let Some(caught) = hunted.catch {
        report["catch"] = serde_json::json!({
            "end": caught.end.label(),
            "balls_thrown": caught.thrown,
            "saved_in_game": hunted.saved,
        });
        if let Some(error) = &hunted.save_error {
            report["catch"]["save_error"] = serde_json::json!(error);
        }
        if hunted.saved {
            report["note"] = serde_json::json!(
                "A match was followed by an explicit catch. It is a sealed keep only when sealed is true."
            );
        }
    }
    let mut failure: Option<String> = None;
    // Noted before the seal, which needs more than the catch does.
    if let Some(id) = &hunted.find {
        let went_back = instead_of.filter(|_| hunted.saved);
        if let Err(error) = wild_hunt::settle(
            directory,
            id,
            hunted.saved,
            went_back,
            &bridge.engine,
            &mut report,
        ) {
            report["find_error"] = serde_json::json!(error.to_string());
            failure = Some(format!(
                "The find is kept, but it could not be marked as caught: {error}"
            ));
        }
    }
    let kept = hunted
        .played
        .log
        .trials()
        .iter()
        .rev()
        .find(|trial| trial.verdict == Verdict::Keep);
    if let (true, Some(reading), Some(trial)) = (hunted.saved, hunted.played.reading, kept)
        && let (Some(species_index), Some(dvs)) = (reading.species_index, reading.dvs)
    {
        let claim = Claim {
            method: method.name().into(),
            target: target_label(target),
            map: trial.map.clone(),
            x: trial.x,
            y: trial.y,
            time_of_day: trial.time_of_day,
            repel_steps: trial.repel_steps,
            species_index,
            dvs,
            held_item: reading.held_item,
            before_revision: before,
            readable: hunted.played.log.readable(),
            failures: hunted.played.log.failures(),
            distinct_spreads: hunted.played.log.distinct_spreads(),
            repeats: hunted.played.log.repeats(),
            balls_thrown: hunted.catch.map_or(0, |caught| caught.thrown),
        };
        // The session is opened and dropped here, so the writer lock is free
        // again before the fresh boot below.
        let sealed = session::Session::open(directory).and_then(|open| open.seal_keep(&claim));
        match sealed {
            Ok((path, record)) => {
                report["sealed"] = serde_json::json!(true);
                report["keep"] = serde_json::to_value(&record)?;
                report["keep_file"] = serde_json::json!(path.display().to_string());
                // Boot the saved game in a new worker and look for the kept
                // Pokemon in the party it loads. The keep is already
                // sealed, so a failure here is reported, not raised.
                match fresh_boot_holds(directory, &backend, species_index, dvs) {
                    Ok(holds) => report["fresh_boot_holds_it"] = serde_json::json!(holds),
                    Err(error) => {
                        report["fresh_boot_holds_it"] = serde_json::Value::Null;
                        report["fresh_boot_error"] = serde_json::json!(error.to_string());
                    }
                }
            }
            Err(error) => failure = Some(format!("The match was saved but not sealed: {error}")),
        }
    }
    if let Some(error) = &hunted.save_error {
        failure = Some(format!("The match was not saved in the game: {error}"));
    }
    if let Some(error) = &failure {
        report["seal_error"] = serde_json::json!(error);
    }
    if failure.is_none() {
        failure = hunted
            .catch_error
            .as_ref()
            .map(|error| format!("The match was found but the catch failed: {error}"))
            .or_else(|| {
                hunted.catch.filter(|_| !hunted.saved).map(|caught| {
                    format!(
                        "The match was not caught ({}). It is kept in match_checkpoint",
                        caught.end.label()
                    )
                })
            })
            .or_else(|| {
                hunted
                    .checkpoint_error
                    .as_ref()
                    .map(|error| format!("The match could not be kept as a checkpoint: {error}. The command in play_again meets it again, as long as the save stays the same"))
            })
            .or_else(|| {
                stopped
                    .as_ref()
                    .err()
                    .map(|error| format!("The worker did not stop cleanly: {error}"))
            });
    }
    Ok((report, failure))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_printed_command_survives_a_path_with_spaces_and_quotes() {
        for path in ["sessions/one", "my sessions/it's $HOME", "a;b", ""] {
            let printed = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s {}", shell_word(path)))
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(printed.stdout).unwrap(), path);
        }
        assert_eq!(shell_word("sessions/one"), "sessions/one");
        // What Windows gets, checked on every system.
        for (text, word) in [
            (r"C:\games\one", r"C:\games\one"),
            ("species:16", "species:16"),
            (r"C:\my games\it's", r#""C:\my games\it's""#),
            (r"C:\my games\", r#""C:\my games\\""#),
            ("a,b", r#""a,b""#),
            ("a & b | c ; d > e", r#""a & b | c ; d > e""#),
            ("", r#""""#),
        ] {
            assert_eq!(windows_word(text), word);
        }
        for acts in [
            "\"", "%", "^", "!", "$", "`", "\n", "\0", "\u{201c}", "\u{201d}",
        ] {
            let text = format!("ROUTE_29{acts}PATH{acts}");
            assert_eq!(windows_word(&text), UNPRINTABLE, "{acts:?}");
        }
    }

    #[test]
    fn finish_best_rejects_candidate_not_meeting_target() {
        let best = pokebrute::search::Candidate {
            attempt: 0,
            delay: 0,
            dvs: pokebrute::game::Dvs {
                attack: 14,
                defense: 15,
                speed: 15,
                special: 15,
                hp: 15,
            },
            checkpoint: "cp".into(),
            session: None,
            replay: None,
        };
        let target = pokebrute::search::Target::parse("15,10,10,10").unwrap();
        let result = finish_best(
            Path::new("dummy"),
            Path::new("dummy"),
            Path::new("dummy"),
            &best,
            Some(target),
        );
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("does not meet the requested target")
        );
    }

    #[test]
    fn help_text_and_the_parser_share_one_option_list() {
        for spec in COMMANDS {
            for option in spec.options {
                if option.name.starts_with("--") && option.name != "--help" {
                    assert!(
                        spec.usage.contains(option.name),
                        "{} help omits {}",
                        spec.name,
                        option.name
                    );
                }
            }
            for token in spec.usage.split_whitespace() {
                let token = token.trim_start_matches('[');
                if !token.starts_with("--") {
                    continue;
                }
                let end = token
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                    .unwrap_or(token.len());
                let name = &token[..end];
                assert!(
                    spec.options.iter().any(|option| option.name == name),
                    "{} help mentions {name}, which the parser does not accept",
                    spec.name
                );
            }
            assert!(
                spec.options.iter().any(|option| option.name == "-h"),
                "{} does not accept -h",
                spec.name
            );
            for line in spec.usage.lines() {
                assert!(
                    line.len() <= 80,
                    "{} help line exceeds 80 columns: {line}",
                    spec.name
                );
            }
        }
    }

    #[test]
    fn unknown_options_are_rejected_with_or_without_a_value() {
        for (command, key) in [
            ("doctor", "--jsno"),
            ("doctor", "--bogus"),
            ("inspect", "--bogus"),
            ("starter-search", "--targt"),
        ] {
            let err = parse_options(command, [key.to_string()].into_iter())
                .unwrap_err()
                .to_string();
            assert_eq!(
                err,
                format!("Unknown option {key} for '{command}'. Run pokebrute {command} --help.")
            );
            let err = parse_options(command, [key.to_string(), "1".to_string()].into_iter())
                .unwrap_err()
                .to_string();
            assert!(err.contains("Unknown option"), "{err}");
            assert!(!err.contains("requires a value"), "{err}");
        }
    }

    #[test]
    fn known_options_still_parse() {
        let options = parse_options(
            "inspect",
            ["--rom", "game.gb", "--save", "game.sav"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert_eq!(options.get("--rom").map(String::as_str), Some("game.gb"));
        assert_eq!(options.get("--save").map(String::as_str), Some("game.sav"));

        let options = parse_options("doctor", ["--json"].into_iter().map(str::to_string)).unwrap();
        assert_eq!(options.get("--json").map(String::as_str), Some("true"));

        let missing = parse_options(
            "starter-search",
            ["--attempts"].into_iter().map(str::to_string),
        )
        .unwrap_err()
        .to_string();
        assert_eq!(missing, "--attempts requires a value");
    }

    #[test]
    fn hunt_options_name_a_crystal_map_and_a_target() {
        assert_eq!(hunt_map("ROUTE_29").unwrap(), "ROUTE_29");
        assert!(hunt_map("route_29").is_err());
        assert!(hunt_map("").is_err());
        let unknown = hunt_map("NOWHERE").unwrap_err().to_string();
        assert!(unknown.contains("NOWHERE"), "{unknown}");
        assert!(matches!(
            hunt_target("shiny").unwrap(),
            pokebrute::hunt::Target::Shiny
        ));
        assert!(matches!(
            hunt_target("perfect").unwrap(),
            pokebrute::hunt::Target::PerfectShiny
        ));
        assert!(matches!(
            hunt_target("perfect-dvs").unwrap(),
            pokebrute::hunt::Target::PerfectDvs
        ));
        assert!(matches!(
            hunt_target("species:155").unwrap(),
            pokebrute::hunt::Target::Species(155)
        ));
        assert!(matches!(
            hunt_target("item:0").unwrap(),
            pokebrute::hunt::Target::HeldItem(0)
        ));
        assert!(hunt_target("species:0").is_err());
        assert!(hunt_target("species:252").is_err());
        assert!(hunt_target("item:256").is_err());
        assert!(hunt_target("cyndaquil").is_err());
        assert_eq!(hunt_frames(None).unwrap(), 20_000);
        assert!(hunt_frames(Some("0")).is_err());
        assert!(hunt_frames(Some("2000001")).is_err());
        assert_eq!(hunt_frames(Some("10000")).unwrap(), 10_000);

        let options = parse_options(
            "hunt",
            [
                "--session",
                "s",
                "--map",
                "ROUTE_29",
                "--target",
                "species:155",
            ]
            .into_iter()
            .map(str::to_string),
        )
        .unwrap();
        assert_eq!(options.get("--map").map(String::as_str), Some("ROUTE_29"));
        assert!(parse_options("hunt", ["--bogus"].into_iter().map(str::to_string)).is_err());
        let catching = parse_options(
            "hunt",
            ["--session", "S", "--map", "ROUTE_29", "--catch"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert!(catching.contains_key("--catch"));
        assert!(command_help("hunt").contains("never\nchooses FIGHT or RUN"));
        assert_eq!(
            target_label(hunt_target("species:161").unwrap()),
            "species:161"
        );
        assert_eq!(target_label(hunt_target("shiny").unwrap()), "shiny");
    }

    #[test]
    fn reach_options_name_a_crystal_session_and_a_starter() {
        let options = parse_options(
            "reach",
            ["--session", "s", "--starter", "totodile"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert_eq!(options.get("--session").map(String::as_str), Some("s"));
        assert_eq!(
            options.get("--starter").map(String::as_str),
            Some("totodile")
        );
        assert!(parse_options("reach", ["--bogus"].into_iter().map(str::to_string)).is_err());
        let until = parse_options(
            "reach",
            ["--session", "S", "--until", "poke-balls", "--trace"]
                .into_iter()
                .map(str::to_string),
        )
        .unwrap();
        assert_eq!(until.get("--until").map(String::as_str), Some("poke-balls"));
        assert!(until.contains_key("--trace"));
        let help = command_help("reach");
        for (stop, _) in game::CRYSTAL_STOPS {
            assert_eq!(reach_until(Some(stop)).unwrap(), stop);
            assert!(help.contains(stop), "{stop} is not in the help");
        }
        assert_eq!(reach_until(None).unwrap(), "grass");
        // Settings not named keep the ones the road already had.
        let base = pokebrute::road::Settings {
            gym_level: 18,
            heal_below_percent: 60,
        };
        let set = |options: &[&str]| {
            let options = options.iter().map(|text| (*text).to_string());
            road_settings(&parse_options("reach", options).unwrap(), base)
        };
        assert_eq!(set(&[]).unwrap(), base);
        let changed = set(&["--gym-level", "16", "--heal-below", "0"]).unwrap();
        assert_eq!((changed.gym_level, changed.heal_below_percent), (16, 0));
        for wrong in [
            ["--gym-level", "0"],
            ["--gym-level", "high"],
            ["--heal-below", "101"],
        ] {
            assert!(set(&wrong).is_err(), "{wrong:?}");
        }
        let asked = ["--gym-level", "16", "--heal-below", "20"].map(String::from);
        let asked = parse_options("reach", asked.into_iter()).unwrap();
        let opening = reach_opening(&asked, None, || Ok(vec![3])).unwrap();
        assert_eq!(opening.start, [3]);
        let settings = opening.settings;
        assert_eq!((settings.gym_level, settings.heal_below_percent), (16, 20));
        let starter = |options: &[&str]| {
            let options = options.iter().map(|text| (*text).to_string());
            reach_starter(&parse_options("reach", options).unwrap())
        };
        use pokebrute::search::CrystalStarter::{Cyndaquil, Totodile};
        assert_eq!(starter(&[]).unwrap(), Cyndaquil);
        assert_eq!(starter(&["--starter", "totodile"]).unwrap(), Totodile);
        assert!(starter(&["--checkpoint", "checkpoint-1"]).is_ok());
        let both = ["--starter", "totodile", "--checkpoint", "checkpoint-1"];
        let refused = starter(&both).unwrap_err().to_string();
        assert!(refused.contains("leave out --starter"), "{refused}");
        let refused = reach_until(Some("league")).unwrap_err().to_string();
        assert!(refused.contains("day-care"), "{refused}");
    }

    #[test]
    fn a_leafgreen_report_is_refused_by_the_dv_statistics() {
        let path = std::env::temp_dir().join(format!("pokebrute-gen3-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"report":{"game_id":"leafgreen-en-1.0"}}"#).unwrap();
        let error = read_report(&path).unwrap_err().to_string();
        std::fs::remove_file(&path).unwrap();
        assert!(error.contains("cover Game Boy reports only"), "{error}");
    }

    #[test]
    fn a_report_list_allows_a_comma_in_a_file_name() {
        let list = |text: &str, files: &[&str]| {
            report_list(text, |file| files.contains(&file))
                .map(|pairs| {
                    let pair = |(label, file)| format!("{label}>{file}");
                    pairs.into_iter().map(pair).collect::<Vec<_>>()
                })
                .map_err(|error| error.to_string())
        };
        let two = Ok(vec!["Red>a.json".to_owned(), "Blue>b.json".to_owned()]);
        assert_eq!(list("Red=a.json, Blue=b.json,", &["a.json", "b.json"]), two);
        assert_eq!(list("Red=a.json,Blue=b.json", &[]), two);
        let comma = Ok(vec![
            "Red>a,b.json".to_owned(),
            "Blue>c=d,,e.json".to_owned(),
        ]);
        assert_eq!(
            list(
                "Red=a,b.json,Blue=c=d,,e.json",
                &["a,b.json", "c=d,,e.json"]
            ),
            comma
        );
        let equals = Ok(vec!["Red>a,b=c.json".to_owned()]);
        assert_eq!(list("Red=a,b=c.json", &["a,b=c.json"]), equals);
        // What follows a file and is neither is named.
        let wrong = list("Red=a.json,b.json", &["a.json"]).unwrap_err();
        assert!(wrong.contains("'b.json' is not LABEL=FILE"), "{wrong}");
        assert!(list("a.json", &["a.json"]).is_err());
        assert_eq!(list("", &[]), Ok(vec![]));
    }

    #[test]
    fn a_long_wait_for_the_first_attempt_is_explained() {
        assert_eq!(first_wait(0), None);
        assert_eq!(first_wait(3_599), None);
        let why = first_wait(4_000_000).unwrap();
        assert!(why.contains("4000000 frames"), "{why}");
        assert!(why.contains("1116 minutes"), "{why}");
    }

    #[test]
    fn a_run_that_handed_the_controller_back_is_never_saved() {
        for why in ["the lead fainted", "a new move is offered"] {
            let kept = save_after_play(true, Some(why), || panic!("saved after a handback"));
            assert!(!kept.saved && kept.error.is_none());
            assert!(kept.not_saved.unwrap().ends_with(why));
        }
        assert!(!save_after_play(false, None, || panic!("saved without --save")).saved);
        let kept = save_after_play(true, None, || Ok(()));
        assert!(kept.saved && kept.not_saved.is_none() && kept.error.is_none());
        // A failed save still leaves a report to print, and then an error.
        let kept = save_after_play(true, None, || Err("disk full".into()));
        assert!(!kept.saved && kept.error.is_some());
        assert!(kept.not_saved.unwrap().contains("disk full"));
    }

    /// The worker publishes the game's save as it stops, also one that could
    /// not be confirmed before.
    #[test]
    fn a_save_published_by_the_stop_is_reported_as_saved() {
        let failed = || save_after_play(true, None, || Err("too slow".into()));
        let kept = failed().after_stop(Some(3), Some(4));
        assert!(kept.saved && kept.not_saved.is_none());
        let error = kept.error.unwrap();
        assert!(
            error.contains("saved in the session as revision 4"),
            "{error}"
        );
        assert!(error.contains("too slow"), "{error}");
        assert_eq!(failed().after_stop(Some(3), Some(3)), failed());
        let kept = failed().after_stop(Some(3), None);
        assert!(!kept.saved && kept.error == failed().error);
        assert!(kept.not_saved.unwrap().contains("did not say"));
        // Nothing was asked for, and the game's save changed all the same.
        let unasked = || save_after_play(false, None, || Ok(()));
        let kept = unasked().after_stop(Some(0), Some(1));
        assert!(kept.saved && kept.not_saved.is_none() && kept.error.is_none());
        assert_eq!(unasked().after_stop(Some(1), Some(1)), unasked());
        let saved = || save_after_play(true, None, || Ok(()));
        assert_eq!(saved().after_stop(Some(1), Some(2)), saved());
    }

    /// The commands themselves on the real Yellow ROM. A script stands between
    /// them and the real worker: after the first flush a file takes the place
    /// of the revision store, so that publishing fails, and it is gone again
    /// when the worker is told to stop.
    #[cfg(unix)]
    #[test]
    #[ignore = "Requires the private Yellow fixtures, the native bridge, and a built pokebrute; see docs/development.md"]
    fn a_save_that_only_the_stop_publishes_is_told_by_grind_and_travel() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let built = |name: &str, fallback: &str| {
            std::env::var_os(name).map_or_else(|| root.join(fallback), std::path::PathBuf::from)
        };
        let backend = built("POKEBRUTE_BACKEND", "build/native/libpokebrute_runtime.so");
        let program = built("POKEBRUTE_PROGRAM", "target/release/pokebrute");
        let fixtures = root.join(".local/fixtures/yellow");
        let scratch = std::env::temp_dir().join(format!("pokebrute-late-{}", std::process::id()));
        let session = session::prepare(
            &fixtures.join("yellow.gb"),
            Some(&fixtures.join("progress.sav")),
            &scratch,
        )
        .unwrap();
        let proxy = scratch.join("worker.sh");
        let script = format!(
            r#"#!/bin/sh
blocked=
while IFS= read -r line; do
  case "$line" in
    *Flush*) [ "$blocked" ] || {{ mv '{store}' '{store}.kept'; : > '{store}'; blocked=1; }} ;;
    *Stop*) rm '{store}'; mv '{store}.kept' '{store}'; printf '%s\n' "$line"; exit ;;
  esac
  printf '%s\n' "$line"
done | '{program}' "$@"
"#,
            store = session.join("revisions").display(),
            program = program.display(),
        );
        fs::write(&proxy, script).unwrap();
        fs::set_permissions(&proxy, fs::Permissions::from_mode(0o700)).unwrap();
        let options = |more: [&str; 2]| {
            BTreeMap::from(
                [
                    ("--session", session.to_str().unwrap()),
                    ("--backend", backend.to_str().unwrap()),
                    ("--save", "true"),
                    (more[0], more[1]),
                ]
                .map(|(name, value)| (name.to_owned(), value.to_owned())),
            )
        };
        let told = |ended: Result<()>, revision| {
            let error = ended.unwrap_err().to_string();
            let saved = format!("saved in the session as revision {revision},");
            assert!(error.contains(&saved), "{error}");
            let session = session::Session::open(&session).unwrap();
            assert_eq!(session.revision(), revision);
        };
        // The grind ends on Route 1, where the walk can begin.
        told(grind(&options(["--target-level", "1"]), &proxy), 1);
        told(travel(&options(["--to", "viridian-city"]), &proxy), 2);
        fs::remove_dir_all(&scratch).unwrap();
    }

    #[test]
    fn the_copy_of_a_missed_search_goes_only_when_its_delay_is_sure() {
        let ledger = |conflicts, error: Option<&str>| pokebrute::ledger::Summary::<game::Dvs> {
            key: String::new(),
            file: String::new(),
            new: 1,
            repeated: conflicts,
            conflicts,
            damaged_lines: 0,
            next_delay: 1,
            cumulative: Default::default(),
            error: error.map(str::to_owned),
        };
        let sure = ledger(0, None);
        assert!(copy_is_spare(false, Some(&sure)));
        assert!(!copy_is_spare(true, Some(&sure)), "the user stopped it");
        assert!(!copy_is_spare(false, Some(&ledger(1, None))));
        assert!(!copy_is_spare(false, Some(&ledger(0, Some("disk full")))));
        assert!(!copy_is_spare::<game::Dvs>(false, None));
    }

    #[test]
    fn a_failed_save_and_a_failed_cold_boot_are_told_apart() {
        let again = "pokebrute starter-search --delay 7 --save best";
        let saved = |cold_boot| {
            Ok(Finished {
                export: "/s/save.sav".into(),
                species_index: 4,
                end: None,
                sram_sha256: String::new(),
                cold_boot,
            })
        };
        let keep = Keep::Again(again.into());
        let told = |finished: Result<Finished>, keep: &Keep<'_>| {
            let mut output = serde_json::json!({ "export": null });
            let error = tell_of_save(&mut output, &finished, keep);
            (output, error.unwrap_or_default())
        };
        let (output, error) = told(Err("disk full".into()), &keep);
        assert!(output["export"].is_null() && output.get("cold_boot_error").is_none());
        assert_eq!(output["export_error"], "disk full");
        assert!(output["note"].as_str().unwrap().ends_with(again));
        assert!(
            error.contains("not saved") && error.ends_with(again),
            "{error}"
        );
        // Saved in the game, and then not exported: another command.
        let held = Keep::Export(Path::new("/s/one"));
        let (output, error) = told(Err("disk full".into()), &held);
        let note = output["note"].as_str().unwrap();
        assert!(note.ends_with("pokebrute export --session /s/one"));
        assert!(!error.contains("not saved") && !error.contains("--delay"));

        let (output, error) = told(saved(Some(Err("no control".into()))), &keep);
        assert_eq!(output["export"], "/s/save.sav");
        assert_eq!(output["cold_boot_error"], "no control");
        assert!(output.get("export_error").is_none() && output.get("cold_boot").is_none());
        assert!(!output["note"].as_str().unwrap().contains("pokebrute"));
        assert!(error.contains("was saved and exported to /s/save.sav"));
        assert!(!error.contains("not saved"), "{error}");

        let (output, error) = told(saved(Some(Ok(()))), &keep);
        assert!(output["cold_boot"].is_string() && error.is_empty());
        let (output, error) = told(saved(None), &keep);
        assert!(output["export"].is_string() && error.is_empty());
        assert!(output.get("cold_boot").is_none());
    }

    #[test]
    fn a_starter_found_before_is_followed_by_advice_that_works() {
        let here = found_before(121, true);
        assert!(here.contains("prepare a new session") && here.contains("--from-delay 122"));
        let kept = found_before(121, false);
        assert!(kept.contains("--another") && !kept.contains("--from-delay"));
    }
}

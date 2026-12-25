//! A local Model Context Protocol server over standard input and output.
//!
//! `pokebrute mcp` lets an agent use the application through the same
//! bounded commands the command line has. It speaks protocol revision
//! 2026-07-28: every request names its revision in `_meta`, and
//! `server/discover` describes the server. A client that still opens with
//! the `initialize` handshake of 2025-11-25 or 2025-06-18 is answered in
//! that revision. Any other revision is refused with the supported list.
//!
//! The server opens no socket, makes no network call, starts no model, and
//! collects nothing. It offers no tool that writes a save, a DV, an item,
//! or memory, no button stream, and no cartridge write. A played tool runs
//! the command of the same name in a child process, so it takes the session
//! writer lock and the agent owner the way that command does, and a session
//! a window or another worker owns is refused by that lock. A cancelled or
//! timed out tool stops its child. The game worker then sees its input
//! close and exits the way it does when its command ends. Results carry the
//! command's own JSON, hashes, and paths. ROM and save bytes never appear.

use crate::doctor;
use pokebrute::{
    Result, game,
    session::{
        keep::{self, KeepRecord},
        library,
    },
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// The revision this server is built for.
pub const PROTOCOL: &str = "2026-07-28";
/// Handshake revisions still answered for clients that have not moved.
pub const HANDSHAKE_PROTOCOLS: [&str; 2] = ["2025-11-25", "2025-06-18"];

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

/// Command tools that may run at once. A further call is refused.
const MAX_RUNNING: usize = 4;
/// A tool that names no time budget gets this one, in seconds.
const DEFAULT_SECONDS: u64 = 3600;
const MAX_SECONDS: u64 = 86_400;
/// The most command output kept for a result.
const OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;
const LINE_LIMIT: usize = 4 * 1024 * 1024;
const RECORD_LIMIT: usize = 65_536;

const INSTRUCTIONS: &str = "PokeBrute plays the user's own Pokemon Red, Blue, Yellow, or Crystal 1.1 ROM in a local emulator, and searches LeafGreen 1.0's starter. Start with doctor, then library to see the sessions. A played tool (reach, hunt, grind, travel, starter_search) needs an explicit budget, takes the session's writer lock, and is refused while a window or another worker owns the session. Every result is the JSON the command of the same name prints. Read its stop reason before the next call: a stop is a handback, not a failure to retry blindly. A find of a hunt is the user's to decide: ask before catching it or setting it aside. There is no tool that edits a save, a DV, an item, or memory, no savestate frame search, no button stream, and no cartridge upload. A kept Pokemon is a record of what was preserved, not a claim that it is legitimate or tournament legal. An unread value is unknown, never a negative.";

type Output = Arc<Mutex<Box<dyn Write + Send>>>;

/// A played command that prints nothing still reports this often.
const HEARTBEAT: Duration = Duration::from_secs(5);

/// Progress notifications for one request that gave a token.
struct Progress {
    out: Output,
    token: Value,
    running: Arc<Running>,
    /// Notifications sent so far. The count only goes up.
    sent: Mutex<u64>,
}

impl Progress {
    fn note(&self, message: &str) {
        let mut sent = self.sent.lock().unwrap();
        // Nothing more is sent for a request the client cancelled.
        if self.running.cancelled.load(Ordering::SeqCst) {
            return;
        }
        *sent += 1;
        let note = json!({
            "jsonrpc": "2.0",
            "method": "notifications/progress",
            "params": { "progressToken": self.token, "progress": *sent, "message": message },
        });
        let mut out = self.out.lock().unwrap();
        let _ = writeln!(out, "{note}");
        let _ = out.flush();
    }
}

/// One running `tools/call`, by its request id.
#[derive(Default)]
struct Running {
    cancelled: AtomicBool,
}

pub struct Server {
    /// The program to run for a command tool: this executable.
    program: PathBuf,
    /// The native bridge named when the server started, if any. A tool
    /// call cannot choose a library to load.
    backend: Option<PathBuf>,
    out: Output,
    /// A client opened with the `initialize` handshake.
    handshake: AtomicBool,
    /// Running command tools, by request id. At most `MAX_RUNNING`.
    calls: Mutex<BTreeMap<String, Arc<Running>>>,
}

fn error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

fn server_info() -> Value {
    json!({ "name": "pokebrute", "version": env!("CARGO_PKG_VERSION") })
}

/// A finished result: the fields, the result type, and who answered.
fn complete(id: Value, mut result: Value) -> Value {
    result["resultType"] = json!("complete");
    result["_meta"] = json!({ SERVER_INFO_KEY: server_info() });
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn text_result(text: String, structured: Option<Value>, is_error: bool) -> Value {
    let mut result = json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    });
    if let Some(structured) = structured {
        result["structuredContent"] = structured;
    }
    result
}

fn refusal(text: impl Into<String>) -> Value {
    text_result(text.into(), None, true)
}

/// The arguments of one tool call, checked as they are read.
struct Arguments<'a> {
    given: &'a Map<String, Value>,
}

impl<'a> Arguments<'a> {
    fn only(&self, allowed: &[&str]) -> std::result::Result<(), String> {
        match self
            .given
            .keys()
            .find(|key| !allowed.contains(&key.as_str()))
        {
            Some(key) => Err(format!(
                "Unknown argument '{key}'. This tool takes: {}.",
                if allowed.is_empty() {
                    "no arguments".to_owned()
                } else {
                    allowed.join(", ")
                }
            )),
            None => Ok(()),
        }
    }

    /// A path or a name. It is passed to the command as one argument, so
    /// it must not read as an option.
    fn text(&self, key: &str) -> std::result::Result<Option<&'a str>, String> {
        match self.given.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => {
                if text.is_empty() || text.starts_with('-') || text.chars().any(char::is_control) {
                    Err(format!(
                        "'{key}' must be a non-empty value that does not start with a dash"
                    ))
                } else {
                    Ok(Some(text))
                }
            }
            Some(_) => Err(format!("'{key}' must be a string")),
        }
    }

    fn required(&self, key: &str) -> std::result::Result<&'a str, String> {
        self.text(key)?
            .ok_or_else(|| format!("'{key}' is required"))
    }

    fn choice(&self, key: &str, choices: &[&str]) -> std::result::Result<Option<&'a str>, String> {
        match self.text(key)? {
            Some(text) if !choices.contains(&text) => {
                Err(format!("'{key}' must be one of: {}", choices.join(", ")))
            }
            other => Ok(other),
        }
    }

    fn number(&self, key: &str, least: u64, most: u64) -> std::result::Result<Option<u64>, String> {
        match self.given.get(key) {
            None => Ok(None),
            // A whole number written as 5.0 is still a whole number.
            Some(value) => match value.as_u64().or_else(|| {
                value
                    .as_f64()
                    .filter(|number| number.fract() == 0.0 && (0.0..1e15).contains(number))
                    .map(|number| number as u64)
            }) {
                Some(number) if (least..=most).contains(&number) => Ok(Some(number)),
                _ => Err(format!(
                    "'{key}' must be a whole number from {least} to {most}"
                )),
            },
        }
    }

    /// A budget the caller must state. A played tool does not pick its own.
    fn budget(&self, key: &str, least: u64, most: u64) -> std::result::Result<u64, String> {
        self.number(key, least, most)?.ok_or_else(|| {
            format!(
                "'{key}' is required: a played tool needs an explicit budget ({least} to {most})"
            )
        })
    }

    fn flag(&self, key: &str) -> std::result::Result<bool, String> {
        match self.given.get(key) {
            None => Ok(false),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(_) => Err(format!("'{key}' must be true or false")),
        }
    }
}

/// What a tool call turns into.
enum Plan {
    /// Answered here, from files, without a child process.
    Read(Value),
    /// A command of this program, with a time budget in seconds.
    Command {
        arguments: Vec<String>,
        seconds: u64,
        /// The command prints one line that is not JSON, under this name.
        line_as: Option<&'static str>,
    },
}

fn string(properties: &mut Map<String, Value>, name: &str, description: &str) {
    properties.insert(
        name.into(),
        json!({ "type": "string", "description": description }),
    );
}

fn choices(properties: &mut Map<String, Value>, name: &str, description: &str, values: &[&str]) {
    properties.insert(
        name.into(),
        json!({ "type": "string", "enum": values, "description": description }),
    );
}

fn integer(
    properties: &mut Map<String, Value>,
    name: &str,
    description: &str,
    least: u64,
    most: u64,
) {
    properties.insert(
        name.into(),
        json!({ "type": "integer", "minimum": least, "maximum": most, "description": description }),
    );
}

fn boolean(properties: &mut Map<String, Value>, name: &str, description: &str) {
    properties.insert(
        name.into(),
        json!({ "type": "boolean", "description": description }),
    );
}

const SESSION: &str = "Path of the session directory, from library or prepare.";
const SECONDS: &str =
    "Wall-clock budget in seconds. At the limit the command and its worker are stopped.";
const STARTERS: [&str; 3] = ["chikorita", "cyndaquil", "totodile"];
/// Every starter `starter_search` can pick; each game has three of them.
const SEARCH_STARTERS: [&str; 6] = [
    "chikorita",
    "cyndaquil",
    "totodile",
    "charmander",
    "squirtle",
    "bulbasaur",
];
const WILD: [&str; 3] = ["fight", "flee", "catch"];
/// The played hunt methods.
const ADMISSION: [&str; 2] = ["measured", "fixed"];
const HUNT_METHODS: [&str; 4] = ["grass", "fish", "headbutt", "odd-egg"];
const REACH_STOPS: [&str; crate::game::CRYSTAL_STOPS.len()] = {
    let mut names = [""; crate::game::CRYSTAL_STOPS.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = crate::game::CRYSTAL_STOPS[index].0;
        index += 1;
    }
    names
};

fn tool(
    name: &str,
    title: &str,
    description: &str,
    read_only: bool,
    required: &[&str],
    fill: impl FnOnce(&mut Map<String, Value>),
) -> Value {
    let mut properties = Map::new();
    fill(&mut properties);
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": { "readOnlyHint": read_only, "openWorldHint": false },
    })
}

/// Every tool, in a fixed order.
pub fn tools() -> Vec<Value> {
    vec![
        tool(
            "doctor",
            "Check the installation",
            "Check the native bridge, a worker round trip on a generated test ROM, and the sessions directory. It changes no session and no save. It does create the sessions directory when it is missing, writes and removes one probe file there, and starts a worker. Run this first.",
            false,
            &[],
            |_| {},
        ),
        tool(
            "library",
            "List sessions",
            "List the sessions in a folder with their saved revisions, the party, the build's capabilities, and the held, shiny, and owned species of each session's newest readable revision. Reads only and takes no lock. A session is counted only when its ROM is an identified build. An unread box makes a count incomplete, and Yellow's shininess is not read: neither is a zero.",
            true,
            &[],
            |p| {
                string(
                    p,
                    "sessions",
                    "Folder that holds the sessions. Default: the application's sessions directory.",
                )
            },
        ),
        tool(
            "session",
            "Read one session",
            "Read one session: its game, saved revisions, capabilities, counts, keep records, and export receipts. Reads only and takes no lock. A keep record says what was preserved; it does not say the Pokemon is legitimate.",
            true,
            &["session"],
            |p| string(p, "session", SESSION),
        ),
        tool(
            "inspect",
            "Identify a ROM and check a save",
            "Identify a ROM by its hash and validate a save against it. Reads only. The result names hashes and the party, never file contents.",
            true,
            &["rom", "save"],
            |p| {
                string(p, "rom", "Path of the user's own ROM file.");
                string(p, "save", "Path of a save file for that ROM.");
            },
        ),
        tool(
            "prepare",
            "Create a session",
            "Create a new session directory from the user's own ROM and an optional save. The ROM must be an identified build. The original files are copied and never changed. Returns the session path.",
            false,
            &["rom", "sessions"],
            |p| {
                string(p, "rom", "Path of the user's own ROM file.");
                string(
                    p,
                    "save",
                    "Path of a save to import. Leave out for a new game.",
                );
                string(p, "sessions", "Folder to create the session in.");
            },
        ),
        tool(
            "reach",
            "Walk Crystal to Route 29",
            "Crystal 1.1 only. Play from a new game or the current save to Route 29, stop on land with grass in view, and save in the game. With until poke-balls, first run the Mystery Egg errand that gives the first five Poke Balls. With until old-rod, play on through Falkner's badge to the Old Rod, register it on SELECT, and stop on Route 32 facing water, which is where a fish hunt starts. With until headbutt, play on through Azalea Town, Bugsy's badge, and Ilex Forest until the lead knows Cut and Headbutt, and stop in Ilex Forest facing a tree, which is where a headbutt hunt starts. That changes the lead for good: for each of the two it forgets a move, its first with no power or else its weakest, and the game does not let Cut be forgotten. With until day-care, play on north through the gate and up Route 34 into the Day Care and stop facing the Day-Care Man without talking to him, which is where an odd-egg hunt starts. These fight trainers and wild Pokemon on the way. It does not hunt and does not seal a result.",
            false,
            &["session", "max_seconds"],
            |p| {
                string(p, "session", SESSION);
                choices(
                    p,
                    "starter",
                    "Starter to take on a new game. Default: cyndaquil.",
                    &STARTERS,
                );
                choices(p, "until", "Where to stop. Default: grass.", &REACH_STOPS);
                integer(p, "max_seconds", SECONDS, 1, MAX_SECONDS);
            },
        ),
        tool(
            "hunt",
            "Hunt wild Pokemon on one Crystal map",
            "Crystal 1.1 only. On the named map, which the save must already be on, walk visible grass, or with method fish cast the rod registered on SELECT at the water the player faces, or with method headbutt use Headbutt on the tree the player faces, and return the trial log with that method's own odds. fish and headbutt do not walk: each stops before any button unless the tile in front of the player is water, or a headbutt tree. reach with until old-rod ends where a fish hunt starts, and with until headbutt where a headbutt hunt starts. A headbutt trial names tree_score (bad, good, or rare), battles_in_ten, and the table that tree uses, worked out from its tile and the trainer ID. A match stops before any further button, keeps the encounter as match_checkpoint, and hands the battle back. A shiny that is not the target stops the hunt the same way with stop other shiny, unless pass_shinies is set. Both are finds: a find is undecided until it is caught and saved, or set aside with the finds tool, and until then hunt refuses to start another hunt in that session and returns the finds best first. Ask the user which it is to be. To catch one, call hunt with the method, map, target, and frames in its catch line, its checkpoint, and catch; a catch line without a map means the checkpoint says it. hunt also refuses while a folder in branches_left may hold a find that is not in the session yet: do what its what_to_do says. A repeated hunt plays new encounters; wait plays those of an earlier one again. If the report has play_again, tell the user before anything else: a find was met and could not be written. Catching one sets aside the others of the same hunt. With workers above 1, that many copies of the save are hunted at once, each after a wait of its own; every find is kept in this session, and catch then catches the best one. Without catch nothing is saved and nothing is sealed. With catch, a match is followed by balls from the bag, an in-game save, and a keep record over the two revisions; it never chooses FIGHT or RUN. Those three play the encounter and are not a savestate frame search. Method odd-egg is the starter search's shape instead: map is DAY_CARE, the save must face the Day-Care Man with one to five in the party and the Odd Egg not yet taken, and each attempt restores a checkpoint at that spot, waits its own number of frames, talks to him, and reads the egg, until one matches or frames run out. The report lists every egg in eggs. An egg that does not match is never in the saved game. With catch, a match is followed by the rest of his talk, an in-game save, and a keep record. The Odd Egg is 14 in 100 shiny, never one in 8192.",
            false,
            &["session", "frames"],
            |p| {
                string(p, "session", SESSION);
                string(
                    p,
                    "map",
                    "Map name as the observation prints it, such as ROUTE_29. Required, except with a checkpoint whose catch line has none.",
                );
                choices(
                    p,
                    "method",
                    "How to meet the Pokemon. Default: grass.",
                    &HUNT_METHODS,
                );
                string(
                    p,
                    "target",
                    "perfect (the best shiny, 15/10/10/10), shiny (any), perfect-dvs (15/15/15/15), species:N, or item:N. Default: perfect; shiny for the Odd Egg.",
                );
                integer(
                    p,
                    "frames",
                    "Emulated frames to play after the continue screen. This is the budget.",
                    1,
                    2_000_000,
                );
                boolean(
                    p,
                    "catch",
                    "On a match, throw balls from the bag, save in the game, and seal. Default: false.",
                );
                string(
                    p,
                    "checkpoint",
                    "The checkpoint of a find in this session, to open it again and catch it.",
                );
                integer(
                    p,
                    "workers",
                    "Copies of the save to hunt at once, for a new grass, fish, or headbutt hunt. Workers are added while they help. Default: 1.",
                    1,
                    64,
                );
                integer(
                    p,
                    "wait",
                    "Frames the first worker waits before its first step, only to play an earlier hunt's encounters again, as a play_again or again line says. Default: the first number no hunt from this save has planned, which plays new ones.",
                    0,
                    1 << 20,
                );
                choices(
                    p,
                    "admission",
                    "measured adds workers while they help, fixed starts all of them at once. Pass fixed when a play_again or again line says so. Default: measured.",
                    &ADMISSION,
                );
                integer(
                    p,
                    "from_revision",
                    "Hunt from the save of this older revision, only when an again or meet_again line says so. It plays on copies and saves nothing here. Not with catch.",
                    0,
                    1_000_000_000,
                );
                boolean(
                    p,
                    "ask_if_several",
                    "With catch: when several are found, catch none and return the list. Default: false, so the best is caught.",
                );
                integer(
                    p,
                    "instead_of",
                    "Only when the user said so after reading goes_back: go back past this revision, the newest, to catch a find from before it. The newest save then holds that find and nothing saved since. The older revision stays and can be exported.",
                    1,
                    1_000_000_000,
                );
                boolean(
                    p,
                    "pass_shinies",
                    "Also run from a shiny that is not the target. Default: false, so any shiny stops the hunt.",
                );
                integer(p, "max_seconds", SECONDS, 1, MAX_SECONDS);
            },
        ),
        tool(
            "finds",
            "List a Crystal session's finds, or set one aside",
            "Every find of the session's hunts, best first, with its state (undecided, caught, or set_aside), species, level, shininess, DVs, held item, and the command that catches it. Also brings home what a hunt that was cut short had found. With set_aside, the user has decided not to catch that find now: nothing is deleted, and it can still be caught later. unfinished_hunts names hunts that were cut short, with the command that plays them again, and branches_left the folders of workers that could not be brought home and what to do. Never set anything aside without asking.",
            false,
            &["session"],
            |p| {
                string(p, "session", SESSION);
                string(
                    p,
                    "set_aside",
                    "The checkpoint of the find to set aside, or the ID of a hunt whose missing folders the user gives up on.",
                );
            },
        ),
        tool(
            "grind",
            "Raise the Yellow party lead",
            "Red, Blue, and Yellow. The local scripted co-player battles on Route 1 until the lead reaches the target level, healing with Mom or at the Viridian Pokemon Center. The controller comes back, with the game left as it is, when the lead faints, a move that does not fit is offered, the battle budget is hit, or a catch cannot be made.",
            false,
            &["session", "target_level", "max_battles"],
            |p| {
                string(p, "session", SESSION);
                integer(p, "target_level", "Party-lead level to reach.", 2, 100);
                integer(
                    p,
                    "max_battles",
                    "Stop after this many battles. This is the budget.",
                    1,
                    1000,
                );
                integer(
                    p,
                    "heal_below",
                    "Heal below this HP percent. Default: 40.",
                    1,
                    99,
                );
                choices(
                    p,
                    "heal_at",
                    "Where to heal. Default: auto.",
                    &["auto", "home", "center"],
                );
                choices(
                    p,
                    "wild",
                    "What to do with a wild Pokemon. Default: fight.",
                    &WILD,
                );
                boolean(p, "save", "Save in the game afterwards. Default: false.");
                integer(p, "max_seconds", SECONDS, 1, MAX_SECONDS);
            },
        ),
        tool(
            "travel",
            "Walk one segment of Yellow",
            "Red, Blue, and Yellow. Walk between Route 1, Viridian City, and its Pokemon Center. center heals there and stops at the door. The controller comes back when the lead faints or a move is offered.",
            false,
            &["session", "to", "max_seconds"],
            |p| {
                string(p, "session", SESSION);
                choices(
                    p,
                    "to",
                    "Where to go.",
                    &["viridian-city", "center", "route-1"],
                );
                choices(
                    p,
                    "wild",
                    "What to do with a wild Pokemon. Default: flee.",
                    &WILD,
                );
                boolean(p, "save", "Save in the game afterwards. Default: false.");
                integer(p, "max_seconds", SECONDS, 1, MAX_SECONDS);
            },
        ),
        tool(
            "starter_search",
            "Search starter DVs",
            "Search the starter's DVs, or in LeafGreen its IVs, nature, and shininess, by playing up to the choice in isolated background copies of the session, each trying a different timing. Calling it again goes on where the last call from the same start stopped; ledger in the result counts new, repeated, and all distinct attempts. The user's save changes only with keep_best. Needs a new game (Yellow, Red, Blue, LeafGreen) or a save before the starter (Crystal).",
            false,
            &["session", "attempts"],
            |p| {
                string(p, "session", SESSION);
                integer(
                    p,
                    "attempts",
                    "Attempts to run. This is the budget. Every attempt is listed in the result.",
                    1,
                    20_000,
                );
                string(
                    p,
                    "target",
                    "perfect (the game's best: Crystal 15/10/10/10 shiny, Yellow 15/15/15/15), shiny (any), best (best within the attempts), ATK,DEF,SPD,SPC (0 to 15 each), or shiny:ATK,DEF,SPD,SPC. Default: perfect. LeafGreen: shiny (the default), a nature, total:N (the least the six IVs add up to), several with commas such as shiny,timid, or best.",
                );
                choices(
                    p,
                    "starter",
                    "Crystal: chikorita, cyndaquil (default), or totodile. Red, Blue, and LeafGreen: charmander (default), squirtle, or bulbasaur. Not for Yellow.",
                    &SEARCH_STARTERS,
                );
                integer(p, "workers", "Parallel workers. Default: 1.", 1, 64);
                boolean(
                    p,
                    "fresh",
                    "Play from the first timing again. Default: false, which goes on after the timings earlier runs from the same start played.",
                );
                boolean(
                    p,
                    "another",
                    "Look for one more: go on after the timings already played and leave out the starter an earlier call found. Default: false. Not with fresh.",
                );
                boolean(
                    p,
                    "keep_best",
                    "Replay the best result and save it in the game. Default: false.",
                );
                integer(p, "max_seconds", SECONDS, 1, MAX_SECONDS);
            },
        ),
        tool(
            "export",
            "Export the saved progress",
            "Write the session's newest saved revision, or an older one named by revision, as a labeled cartridge save file with a receipt that names the game, its length (32,768 bytes, or 131,072 for a Game Boy Advance game), and the clock handling. Returns the path. The application does not write a cartridge: the user carries the file to their own dumper after their own backup.",
            false,
            &["session"],
            |p| {
                string(p, "session", SESSION);
                integer(
                    p,
                    "revision",
                    "An older saved revision. Default: the newest.",
                    1,
                    1_000_000_000,
                );
            },
        ),
    ]
}

/// A hunt or search target: letters, digits, a colon, and commas only.
fn target(text: &str) -> std::result::Result<&str, String> {
    if text
        .chars()
        .all(|letter| letter.is_ascii_alphanumeric() || letter == ':' || letter == ',')
    {
        Ok(text)
    } else {
        Err("'target' may hold only letters, digits, a colon, and commas".into())
    }
}

/// The parts of an export receipt that are shown.
const EXPORT_FIELDS: [&str; 10] = [
    "schema_version",
    "session_id",
    "game_id",
    "rom_sha256",
    "revision",
    "bytes",
    "source_sram_sha256",
    "clock",
    "save",
    "kind",
];

/// Longer than any text the application writes in a record it shows.
const RECORD_TEXT: usize = 120;

/// Larger than any record it shows, as JSON.
const RECORD_SHOWN: usize = 4096;

/// Refuse a record with long text in it, or with much of it. A session made by someone else can
/// hold any words, and an agent would read them.
fn brief(value: Value) -> Result<Value> {
    fn short(value: &Value) -> bool {
        match value {
            Value::String(text) => text.chars().count() <= RECORD_TEXT,
            Value::Array(items) => items.iter().all(short),
            Value::Object(fields) => fields
                .iter()
                .all(|(name, item)| name.chars().count() <= RECORD_TEXT && short(item)),
            _ => true,
        }
    }
    if short(&value) && value.to_string().len() <= RECORD_SHOWN {
        Ok(value)
    } else {
        Err("The record holds text the application does not write".into())
    }
}

fn keep_record(bytes: &[u8]) -> Result<Value> {
    let mut record: KeepRecord =
        serde_json::from_slice(bytes).map_err(|error| game::json_error(&error))?;
    record.note.clear();
    let mut shown = brief(serde_json::to_value(record)?)?;
    shown["note"] = keep::NOTE.into();
    Ok(shown)
}

/// An export receipt has had more than one shape, so only the fields it is
/// known to have are passed on.
fn export_record(bytes: &[u8]) -> Result<Value> {
    let mut fields: Map<String, Value> =
        serde_json::from_slice(bytes).map_err(|error| game::json_error(&error))?;
    fields.retain(|name, _| EXPORT_FIELDS.contains(&name.as_str()));
    brief(Value::Object(fields))
}

/// The JSON records under `directory`, one per subdirectory, oldest name
/// first. Reads only. A session can come from someone else, so a link is
/// never followed out of it: every folder and file must be a real one.
fn records(directory: &Path, file: &str, read: fn(&[u8]) -> Result<Value>) -> Vec<Value> {
    let folder = |path: &Path| path.symlink_metadata().is_ok_and(|kind| kind.is_dir());
    if !folder(directory) {
        return Vec::new();
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| folder(path))
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| !name.to_string_lossy().starts_with('.'))
        })
        .map(|path| {
            let name = path.join(file);
            let found = if name.symlink_metadata().is_ok_and(|kind| kind.is_symlink()) {
                Err(format!("{} is a link, and links are not followed", name.display()).into())
            } else {
                game::read_bounded(&name, RECORD_LIMIT, "record").and_then(|bytes| read(&bytes))
            };
            match found {
                Ok(record) => json!({ "directory": path.display().to_string(), "record": record }),
                Err(error) => {
                    json!({ "directory": path.display().to_string(), "problem": error.to_string() })
                }
            }
        })
        .collect()
}

/// A Windows path that names another computer or a device.
fn on_network(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

/// Refuse a `session` or `sessions` argument outside the sessions directory.
/// An agent may be steered by text it reads, so the folders it names are
/// held to the one place PokeBrute keeps sessions, after symlinks resolve.
fn confine(given: &Map<String, Value>, root: &Path) -> std::result::Result<(), String> {
    let root = std::fs::canonicalize(root).map_err(|error| {
        format!(
            "The sessions directory {} is not usable: {error}",
            root.display()
        )
    })?;
    for key in ["session", "sessions"] {
        let Some(Value::String(folder)) = given.get(key) else {
            continue;
        };
        // A value that reads as an option is refused by the plan itself.
        if folder.starts_with('-') {
            continue;
        }
        // Going up from a folder that does not exist yet would be judged
        // before that folder is made, and could end anywhere after it is.
        // Windows drops a dot or a space at the end of a name.
        if Path::new(folder).components().any(|part| match part {
            std::path::Component::ParentDir => true,
            std::path::Component::Normal(name) => {
                cfg!(windows) && name.to_string_lossy().ends_with(['.', ' '])
            }
            _ => false,
        }) {
            return Err(format!(
                "'{key}' must not hold '..' or a name that ends in a dot"
            ));
        }
        // Looking at a network path would already contact that computer.
        if on_network(Path::new(folder)) && !on_network(&root) {
            return Err(format!("'{key}' must not be on another computer"));
        }
        // A folder that does not exist yet is judged by its nearest existing
        // parent, so a mistyped name still gets its own clear refusal.
        let mut existing = Path::new(folder);
        let resolved = loop {
            match std::fs::canonicalize(existing) {
                Ok(resolved) => break resolved,
                Err(_) if existing.symlink_metadata().is_ok() => {
                    return Err(format!("'{key}' goes through a link that leads nowhere"));
                }
                Err(_) => match existing.parent() {
                    Some(parent) if !parent.as_os_str().is_empty() => existing = parent,
                    _ => break std::env::current_dir().map_err(|error| error.to_string())?,
                },
            }
        };
        if !resolved.starts_with(&root) || !resolved.is_dir() {
            return Err(format!(
                "'{key}' must be a folder inside the sessions directory {}",
                root.display()
            ));
        }
    }
    Ok(())
}

fn plan(name: &str, given: &Map<String, Value>) -> std::result::Result<Plan, String> {
    let arguments = Arguments { given };
    let mut command: Vec<String> = Vec::new();
    let mut push = |parts: &[&str]| command.extend(parts.iter().map(|part| (*part).to_owned()));
    let seconds = |arguments: &Arguments| {
        arguments
            .number("max_seconds", 1, MAX_SECONDS)
            .map(|seconds| seconds.unwrap_or(DEFAULT_SECONDS))
    };
    let (seconds, line_as) = match name {
        "doctor" => {
            arguments.only(&[])?;
            push(&["doctor", "--json"]);
            (120, None)
        }
        "library" => {
            arguments.only(&["sessions"])?;
            let root = arguments
                .text("sessions")?
                .map_or_else(doctor::session_root, PathBuf::from);
            let listed = library::list(&root).map_err(|error| error.to_string())?;
            return serde_json::to_value(listed)
                .map(Plan::Read)
                .map_err(|error| error.to_string());
        }
        "session" => {
            arguments.only(&["session"])?;
            let directory = Path::new(arguments.required("session")?);
            if !directory.join("session.json").is_file() {
                return Err(format!(
                    "Not a PokeBrute session directory: {}",
                    directory.display()
                ));
            }
            return Ok(Plan::Read(json!({
                "session": library::session(directory),
                "keeps": records(&directory.join("keeps"), "keep.json", keep_record),
                "exports": records(&directory.join("exports"), "receipt.json", export_record),
            })));
        }
        "inspect" => {
            arguments.only(&["rom", "save"])?;
            push(&[
                "inspect",
                "--rom",
                arguments.required("rom")?,
                "--save",
                arguments.required("save")?,
            ]);
            (120, None)
        }
        "prepare" => {
            arguments.only(&["rom", "save", "sessions"])?;
            push(&["prepare", "--rom", arguments.required("rom")?]);
            if let Some(save) = arguments.text("save")? {
                push(&["--save", save]);
            }
            push(&["--sessions", arguments.required("sessions")?]);
            (120, Some("session"))
        }
        "reach" => {
            arguments.only(&["session", "starter", "until", "max_seconds"])?;
            push(&["reach", "--session", arguments.required("session")?]);
            if let Some(starter) = arguments.choice("starter", &STARTERS)? {
                push(&["--starter", starter]);
            }
            if let Some(until) = arguments.choice("until", &REACH_STOPS)? {
                push(&["--until", until]);
            }
            (arguments.budget("max_seconds", 1, MAX_SECONDS)?, None)
        }
        "hunt" => {
            arguments.only(&[
                "session",
                "map",
                "method",
                "target",
                "frames",
                "catch",
                "checkpoint",
                "pass_shinies",
                "workers",
                "wait",
                "admission",
                "from_revision",
                "ask_if_several",
                "instead_of",
                "max_seconds",
            ])?;
            push(&["hunt", "--session", arguments.required("session")?]);
            match arguments.text("map")? {
                Some(map) => push(&["--map", map]),
                // Without a map the checkpoint says where it was made.
                None if arguments.text("checkpoint")?.is_some() => {}
                None => return Err("map is required".into()),
            }
            if let Some(method) = arguments.choice("method", &HUNT_METHODS)? {
                push(&["--method", method]);
            }
            if let Some(wanted) = arguments.text("target")? {
                push(&["--target", target(wanted)?]);
            }
            let frames = arguments.budget("frames", 1, 2_000_000)?.to_string();
            push(&["--frames", &frames]);
            if arguments.flag("catch")? {
                push(&["--catch"]);
            }
            if let Some(id) = arguments.text("checkpoint")? {
                if !id.starts_with("checkpoint-") {
                    return Err("checkpoint takes the checkpoint of a find".into());
                }
                push(&["--checkpoint", id]);
            }
            if let Some(workers) = arguments.number("workers", 1, 64)? {
                push(&["--workers", &workers.to_string()]);
            }
            if let Some(wait) = arguments.number("wait", 0, 1 << 20)? {
                push(&["--wait", &wait.to_string()]);
            }
            if let Some(mode) = arguments.choice("admission", &ADMISSION)? {
                push(&["--admission", mode]);
            }
            if let Some(revision) = arguments.number("from_revision", 0, 1_000_000_000)? {
                push(&["--from-revision", &revision.to_string()]);
            }
            if arguments.flag("ask_if_several")? {
                push(&["--ask-if-several"]);
            }
            if let Some(revision) = arguments.number("instead_of", 1, 1_000_000_000)? {
                push(&["--instead-of", &revision.to_string()]);
            }
            if arguments.flag("pass_shinies")? {
                push(&["--pass-shinies"]);
            }
            (seconds(&arguments)?, None)
        }
        "finds" => {
            arguments.only(&["session", "set_aside"])?;
            push(&["hunt", "--session", arguments.required("session")?]);
            match arguments.text("set_aside")? {
                Some(id) if id.starts_with("checkpoint-") || id.starts_with("hunt-") => {
                    push(&["--set-aside", id]);
                }
                Some(_) => {
                    return Err("set_aside takes the checkpoint of a find, or a hunt".into());
                }
                None => push(&["--finds"]),
            }
            (120, None)
        }
        "grind" => {
            arguments.only(&[
                "session",
                "target_level",
                "max_battles",
                "heal_below",
                "heal_at",
                "wild",
                "save",
                "max_seconds",
            ])?;
            push(&["grind", "--session", arguments.required("session")?]);
            let level = arguments
                .number("target_level", 2, 100)?
                .ok_or("'target_level' is required")?
                .to_string();
            push(&["--target-level", &level]);
            let battles = arguments.budget("max_battles", 1, 1000)?.to_string();
            push(&["--max-battles", &battles]);
            if let Some(percent) = arguments.number("heal_below", 1, 99)? {
                push(&["--heal-below", &percent.to_string()]);
            }
            if let Some(place) = arguments.choice("heal_at", &["auto", "home", "center"])? {
                push(&["--heal-at", place]);
            }
            if let Some(wild) = arguments.choice("wild", &WILD)? {
                push(&["--wild", wild]);
            }
            if arguments.flag("save")? {
                push(&["--save"]);
            }
            (seconds(&arguments)?, None)
        }
        "travel" => {
            arguments.only(&["session", "to", "wild", "save", "max_seconds"])?;
            push(&["travel", "--session", arguments.required("session")?]);
            let to = arguments
                .choice("to", &["viridian-city", "center", "route-1"])?
                .ok_or("'to' is required")?;
            push(&["--to", to]);
            if let Some(wild) = arguments.choice("wild", &WILD)? {
                push(&["--wild", wild]);
            }
            if arguments.flag("save")? {
                push(&["--save"]);
            }
            (arguments.budget("max_seconds", 1, MAX_SECONDS)?, None)
        }
        "starter_search" => {
            arguments.only(&[
                "session",
                "attempts",
                "target",
                "starter",
                "workers",
                "fresh",
                "another",
                "keep_best",
                "max_seconds",
            ])?;
            push(&[
                "starter-search",
                "--session",
                arguments.required("session")?,
            ]);
            let attempts = arguments.budget("attempts", 1, 20_000)?.to_string();
            push(&["--attempts", &attempts]);
            if let Some(wanted) = arguments.text("target")? {
                push(&["--target", target(wanted)?]);
            }
            if let Some(starter) = arguments.choice("starter", &SEARCH_STARTERS)? {
                push(&["--starter", starter]);
            }
            if let Some(workers) = arguments.number("workers", 1, 64)? {
                push(&["--workers", &workers.to_string()]);
            }
            if arguments.flag("fresh")? {
                push(&["--fresh"]);
            }
            if arguments.flag("another")? {
                push(&["--another"]);
            }
            if arguments.flag("keep_best")? {
                push(&["--save", "best"]);
            }
            (seconds(&arguments)?, None)
        }
        "export" => {
            arguments.only(&["session", "revision"])?;
            push(&["export", "--session", arguments.required("session")?]);
            if let Some(revision) = arguments.number("revision", 1, 1_000_000_000)? {
                push(&["--revision", &revision.to_string()]);
            }
            (120, None)
        }
        _ => unreachable!("the caller checks the tool name"),
    };
    Ok(Plan::Command {
        arguments: command,
        seconds,
        line_as,
    })
}

/// Commands that load the native bridge take the server's `--backend`.
fn takes_backend(command: &str) -> bool {
    !matches!(command, "inspect" | "prepare" | "export")
}

enum Stopped {
    Cancelled,
    TimeBudget,
}

struct Finished {
    success: bool,
    stdout: String,
    /// The command printed more than `OUTPUT_LIMIT`.
    truncated: bool,
    stderr: Vec<String>,
    stopped: Option<Stopped>,
    /// A pipe stayed open after the command ended: something it started
    /// is still running.
    left_running: bool,
}

impl Server {
    pub fn new(program: PathBuf, backend: Option<PathBuf>, out: Box<dyn Write + Send>) -> Self {
        Self {
            program,
            backend,
            out: Arc::new(Mutex::new(out)),
            handshake: AtomicBool::new(false),
            calls: Mutex::new(BTreeMap::new()),
        }
    }

    fn send(&self, message: &Value) {
        // serde_json writes no raw newline, so one message is one line.
        let mut out = self.out.lock().unwrap();
        let _ = writeln!(out, "{message}");
        let _ = out.flush();
    }

    /// The versions a request may name, with the current one first.
    fn supported() -> Vec<&'static str> {
        std::iter::once(PROTOCOL)
            .chain(HANDSHAKE_PROTOCOLS)
            .collect()
    }

    /// Refuse a request whose protocol revision is missing or unsupported.
    fn check_version(&self, id: &Value, params: &Value) -> std::result::Result<(), Value> {
        let meta = params.get("_meta");
        match meta.and_then(|meta| meta.get(VERSION_KEY)) {
            Some(Value::String(version)) if version == PROTOCOL => {
                if meta
                    .and_then(|meta| meta.get(CAPABILITIES_KEY))
                    .is_some_and(Value::is_object)
                {
                    Ok(())
                } else {
                    Err(error(
                        id.clone(),
                        INVALID_PARAMS,
                        &format!("Missing required _meta field {CAPABILITIES_KEY}"),
                        None,
                    ))
                }
            }
            Some(Value::String(version)) if HANDSHAKE_PROTOCOLS.contains(&version.as_str()) => {
                Ok(())
            }
            Some(requested) => Err(error(
                id.clone(),
                UNSUPPORTED_VERSION,
                "Unsupported protocol version",
                Some(json!({ "supported": Self::supported(), "requested": requested })),
            )),
            None if self.handshake.load(Ordering::SeqCst) => Ok(()),
            None => Err(error(
                id.clone(),
                INVALID_PARAMS,
                &format!(
                    "Missing required _meta field {VERSION_KEY}. This server speaks {PROTOCOL}, and answers the initialize handshake of {}.",
                    HANDSHAKE_PROTOCOLS.join(" and ")
                ),
                None,
            )),
        }
    }

    /// Handle one line from the client. A `tools/call` is answered later,
    /// from its own thread.
    pub fn handle(self: &Arc<Self>, line: &str) {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(_) => {
                self.send(&error(Value::Null, PARSE_ERROR, "Parse error", None));
                return;
            }
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        let valid_id = id
            .as_ref()
            .is_none_or(|id| id.is_string() || id.is_i64() || id.is_u64());
        let Some(method) = method.filter(|_| {
            message.get("jsonrpc") == Some(&json!("2.0")) && message.is_object() && valid_id
        }) else {
            self.send(&error(
                id.filter(|_| valid_id).unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid request",
                None,
            ));
            return;
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let Some(id) = id else {
            // A notification. Only a cancellation means anything here.
            if method == "notifications/cancelled"
                && let Some(request) = params.get("requestId")
                && let Some(running) = self.calls.lock().unwrap().get(&request.to_string())
            {
                running.cancelled.store(true, Ordering::SeqCst);
            }
            return;
        };
        if method == "initialize" {
            self.send(&self.initialize(id, &params));
            return;
        }
        if let Err(refused) = self.check_version(&id, &params) {
            self.send(&refused);
            return;
        }
        match method {
            "server/discover" => self.send(&complete(
                id,
                json!({
                    "supportedVersions": Self::supported(),
                    "capabilities": { "tools": {} },
                    "instructions": INSTRUCTIONS,
                    "ttlMs": 3_600_000,
                    "cacheScope": "public",
                }),
            )),
            "ping" => self.send(&complete(id, json!({}))),
            "tools/list" => self.send(&complete(
                id,
                json!({ "tools": tools(), "ttlMs": 3_600_000, "cacheScope": "public" }),
            )),
            "tools/call" => self.call(id, params),
            _ => self.send(&error(
                id,
                METHOD_NOT_FOUND,
                &format!("Method not found: {method}"),
                None,
            )),
        }
    }

    /// The handshake of the earlier revisions. A client that asks for a
    /// revision this server does not answer by handshake, the current one
    /// included, is offered the newest one that it does.
    fn initialize(&self, id: Value, params: &Value) -> Value {
        let version = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| HANDSHAKE_PROTOCOLS.contains(version))
            .unwrap_or(HANDSHAKE_PROTOCOLS[0]);
        self.handshake.store(true, Ordering::SeqCst);
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": server_info(),
                "instructions": INSTRUCTIONS,
            },
        })
    }

    fn call(self: &Arc<Self>, id: Value, params: Value) {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let known = tools()
            .iter()
            .any(|tool| tool.get("name").and_then(Value::as_str) == Some(name));
        if !known {
            self.send(&error(
                id,
                INVALID_PARAMS,
                &format!("Unknown tool: {name}"),
                None,
            ));
            return;
        }
        let empty = Map::new();
        let given = match params.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(given)) => given,
            Some(_) => {
                self.send(&error(
                    id,
                    INVALID_PARAMS,
                    "arguments must be an object",
                    None,
                ));
                return;
            }
        };
        // Read tools read inside plan, so their folders are confined first.
        // A played tool's arguments are checked first, so a missing budget or
        // a wrong argument is named, and then its folders are confined.
        let root = doctor::session_root();
        let checked = if matches!(name, "library" | "session") {
            confine(given, &root).and_then(|()| plan(name, given))
        } else {
            plan(name, given).and_then(|planned| confine(given, &root).map(|()| planned))
        };
        match checked {
            Ok(Plan::Read(value)) => {
                let text = serde_json::to_string_pretty(&value).unwrap_or_default();
                self.send(&complete(id, text_result(text, Some(value), false)));
            }
            Ok(Plan::Command {
                arguments,
                seconds,
                line_as,
            }) => {
                let token = params
                    .get("_meta")
                    .and_then(|meta| meta.get("progressToken"))
                    .filter(|token| token.is_string() || token.is_number())
                    .cloned();
                self.start(id, arguments, seconds, line_as, token);
            }
            // A wrong argument is the caller's to fix, so it is a tool
            // result the model can read, not a protocol error.
            Err(problem) => self.send(&complete(id, refusal(problem))),
        }
    }

    /// Run one command on its own thread and answer the request when it
    /// ends, unless the request was cancelled.
    fn start(
        self: &Arc<Self>,
        id: Value,
        arguments: Vec<String>,
        seconds: u64,
        line_as: Option<&'static str>,
        token: Option<Value>,
    ) {
        let running = Arc::new(Running::default());
        {
            let mut calls = self.calls.lock().unwrap();
            // A second call under a running call's id could not be told
            // apart from it by a cancellation.
            if calls.contains_key(&id.to_string()) {
                drop(calls);
                self.send(&error(
                    id,
                    INVALID_REQUEST,
                    "This request id belongs to a call that is still running",
                    None,
                ));
                return;
            }
            if calls.len() >= MAX_RUNNING {
                drop(calls);
                self.send(&complete(
                    id,
                    refusal(format!(
                        "{MAX_RUNNING} commands are already running. Wait for one to finish or cancel it."
                    )),
                ));
                return;
            }
            calls.insert(id.to_string(), Arc::clone(&running));
        }
        // The entry goes when the thread ends, however it ends.
        let slot = Slot {
            server: Arc::clone(self),
            key: id.to_string(),
        };
        thread::spawn(move || {
            let finished = slot.server.run(&arguments, seconds, &running, token);
            let server = Arc::clone(&slot.server);
            drop(slot);
            let result = match finished {
                // No further message is sent for a cancelled request.
                Ok(Finished {
                    stopped: Some(Stopped::Cancelled),
                    ..
                }) => return,
                Ok(finished) => outcome(finished, seconds, line_as),
                Err(problem) => refusal(format!("The command could not be run: {problem}")),
            };
            server.send(&complete(id, result));
        });
    }

    /// Run one command of this program to its end, to its time budget, or
    /// until the request is cancelled.
    fn run(
        &self,
        arguments: &[String],
        seconds: u64,
        running: &Arc<Running>,
        token: Option<Value>,
    ) -> Result<Finished> {
        let mut command = Command::new(&self.program);
        command.args(arguments);
        if let Some(backend) = &self.backend
            && arguments.first().is_some_and(|name| takes_backend(name))
        {
            command.arg("--backend").arg(backend);
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().ok_or("no standard output")?;
        let stderr = child.stderr.take().ok_or("no standard error")?;
        let reader = thread::spawn(move || {
            let mut text = Vec::new();
            let mut limited = stdout.take(OUTPUT_LIMIT);
            let _ = limited.read_to_end(&mut text);
            // Drain what is past the limit so the child is never blocked.
            let more = std::io::copy(&mut limited.into_inner(), &mut std::io::sink());
            (
                String::from_utf8_lossy(&text).into_owned(),
                more.is_ok_and(|bytes| bytes > 0),
            )
        });
        let progress = token.map(|token| {
            Arc::new(Progress {
                out: Arc::clone(&self.out),
                token,
                running: Arc::clone(running),
                sent: Mutex::new(0),
            })
        });
        let notes = progress.clone();
        let lines = thread::spawn(move || {
            let mut tail: VecDeque<String> = VecDeque::new();
            let mut last: Option<Instant> = None;
            let mut stderr = BufReader::new(stderr);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                // Bytes, so a line that is not UTF-8 does not end the read.
                match (&mut stderr).take(65536).read_until(b'\n', &mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let line = String::from_utf8_lossy(&bytes).trim_end().to_owned();
                // Progress is the command's own standard error, at most
                // five lines a second.
                if let Some(notes) = &notes
                    && last.is_none_or(|last| last.elapsed() >= Duration::from_millis(200))
                {
                    last = Some(Instant::now());
                    notes.note(&line);
                }
                if tail.len() == 20 {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
            Vec::from(tail)
        });
        let started = Instant::now();
        let deadline = started + Duration::from_secs(seconds);
        let mut heartbeat = started + HEARTBEAT;
        let mut stopped = None;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            // A quiet command still says it is alive.
            if let Some(progress) = &progress
                && Instant::now() >= heartbeat
            {
                heartbeat += HEARTBEAT;
                progress.note(&format!(
                    "Running for {} seconds of at most {seconds}.",
                    started.elapsed().as_secs()
                ));
            }
            if running.cancelled.load(Ordering::SeqCst) {
                stopped = Some(Stopped::Cancelled);
            } else if Instant::now() >= deadline {
                stopped = Some(Stopped::TimeBudget);
            }
            if stopped.is_some() {
                // The game worker reads its commands from this child. When
                // the child goes, the worker's input closes and it exits.
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            thread::sleep(Duration::from_millis(25));
        };
        // The pipes close when the last process holding them exits, and a
        // worker holds the command's standard error. A worker that does
        // not exit must not hold this call, and its slot, for good.
        let output = join_within(reader, PIPE_WAIT);
        let messages = join_within(lines, PIPE_WAIT);
        let left_running = output.is_none() || messages.is_none();
        let (stdout, truncated) = output.unwrap_or_default();
        Ok(Finished {
            success: status.is_some_and(|status| status.success()),
            stdout,
            truncated,
            stderr: messages.unwrap_or_default(),
            stopped,
            left_running,
        })
    }

    /// Stop every running tool. Called when the client closes the input.
    fn cancel_all(&self) {
        for running in self.calls.lock().unwrap().values() {
            running.cancelled.store(true, Ordering::SeqCst);
        }
    }

    fn idle(&self) -> bool {
        self.calls.lock().unwrap().is_empty()
    }
}

/// How long a finished or stopped command's pipes are waited for.
const PIPE_WAIT: Duration = Duration::from_secs(5);

/// One running call's place in `Server::calls`.
struct Slot {
    server: Arc<Server>,
    key: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut calls = self
            .server
            .calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        calls.remove(&self.key);
    }
}

/// The thread's result, or None when it has not ended within `limit`. The
/// thread is then left to end on its own.
fn join_within<T>(handle: thread::JoinHandle<T>, limit: Duration) -> Option<T> {
    let deadline = Instant::now() + limit;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
    handle.join().ok()
}

/// Turn a finished command into a tool result.
fn outcome(finished: Finished, seconds: u64, line_as: Option<&'static str>) -> Value {
    let worker = if finished.left_running {
        " A process it started did not exit within 5 seconds and may still hold the session."
    } else {
        ""
    };
    if let Some(Stopped::TimeBudget) = finished.stopped {
        let mut text = format!(
            "Stopped at the time budget of {seconds} seconds. The command was stopped before it printed a result.{worker} A step that was saving or sealing may be incomplete, so a catch can be saved without a keep record. Read the session before the next step."
        );
        if !finished.stderr.is_empty() {
            text.push_str("\nLast messages:\n");
            text.push_str(&finished.stderr.join("\n"));
        }
        return refusal(text);
    }
    if finished.truncated {
        return refusal(format!(
            "The command {} and printed more than {} MiB, so its result is not returned here. What it saved is in the session: read the session.{worker}",
            if finished.success {
                "finished"
            } else {
                "failed"
            },
            OUTPUT_LIMIT / (1024 * 1024)
        ));
    }
    let output = finished.stdout.trim();
    let structured = match line_as {
        Some(name) if finished.success && !output.is_empty() => Some(json!({ name: output })),
        Some(_) => None,
        None => serde_json::from_str::<Value>(output).ok(),
    };
    match structured {
        // The command's own JSON, whether it reports a success or a stop.
        Some(value) => {
            let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
            if !finished.success && !finished.stderr.is_empty() {
                text = format!("{}\n{text}", finished.stderr.join("\n"));
            }
            text.push_str(worker.trim_start());
            text_result(text, Some(value), !finished.success)
        }
        None => refusal(if finished.stderr.is_empty() {
            format!("The command printed no result.{worker}")
        } else {
            format!("{}{worker}", finished.stderr.join("\n"))
        }),
    }
}

/// Serve until the input closes. Nothing but protocol messages is written
/// to standard output.
pub fn serve(backend: Option<PathBuf>) -> Result<()> {
    let server = Arc::new(Server::new(
        std::env::current_exe()?,
        backend,
        Box::new(std::io::stdout()),
    ));
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut input)
            .take(LINE_LIMIT as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        if line.len() > LINE_LIMIT && !line.ends_with(b"\n") {
            // Too long to be a request. Pass over the rest of the line
            // without keeping it.
            loop {
                let buffered = input.fill_buf()?;
                if buffered.is_empty() {
                    break;
                }
                match buffered.iter().position(|byte| *byte == b'\n') {
                    Some(end) => {
                        input.consume(end + 1);
                        break;
                    }
                    None => {
                        let length = buffered.len();
                        input.consume(length);
                    }
                }
            }
            server.send(&error(
                Value::Null,
                INVALID_REQUEST,
                "Request too large",
                None,
            ));
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if !text.is_empty() {
            server.handle(text);
        }
    }
    // The client closed the input: stop running tools and leave promptly.
    server.cancel_all();
    let deadline = Instant::now() + PIPE_WAIT * 2;
    while !server.idle() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A writer the test can read back.
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn server() -> (Arc<Server>, Sink) {
        let sink = Sink::default();
        let server = Arc::new(Server::new(
            PathBuf::from("pokebrute-not-run-in-unit-tests"),
            None,
            Box::new(sink.clone()),
        ));
        (server, sink)
    }

    /// Every complete reply line so far. A background call writes its line
    /// in several pieces, so the last line can still be partway written; it
    /// is read once its newline arrives, as a client on a pipe reads it.
    fn replies(sink: &Sink) -> Vec<Value> {
        let bytes = sink.0.lock().unwrap().clone();
        let complete = bytes
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |end| end + 1);
        String::from_utf8(bytes[..complete].to_vec())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn meta() -> Value {
        json!({ VERSION_KEY: PROTOCOL, CAPABILITIES_KEY: {} })
    }

    fn ask(server: &Arc<Server>, sink: &Sink, request: Value) -> Value {
        let before = replies(sink).len();
        server.handle(&request.to_string());
        let after = replies(sink);
        assert_eq!(after.len(), before + 1, "one reply to {request}");
        after.last().unwrap().clone()
    }

    #[test]
    fn discover_names_the_revision_the_tools_and_the_refusals() {
        let (server, sink) = server();
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": "d", "method": "server/discover", "params": { "_meta": meta() } }),
        );
        let result = &reply["result"];
        assert_eq!(reply["id"], "d");
        assert_eq!(result["resultType"], "complete");
        assert_eq!(result["supportedVersions"][0], PROTOCOL);
        assert!(result["capabilities"]["tools"].is_object());
        assert_eq!(result["_meta"][SERVER_INFO_KEY]["name"], "pokebrute");
        assert!(result["ttlMs"].as_u64().is_some());
        assert_eq!(result["cacheScope"], "public");
        let instructions = result["instructions"].as_str().unwrap();
        for refusal in [
            "no tool that edits a save",
            "no savestate frame search",
            "no cartridge upload",
            "not a claim that it is legitimate",
        ] {
            assert!(instructions.contains(refusal), "{refusal}");
        }
    }

    #[test]
    fn another_revision_and_a_missing_revision_are_refused_clearly() {
        let (server, sink) = server();
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list",
                "params": { "_meta": { VERSION_KEY: "1900-01-01", CAPABILITIES_KEY: {} } } }),
        );
        assert_eq!(reply["error"]["code"], UNSUPPORTED_VERSION);
        assert_eq!(reply["error"]["data"]["requested"], "1900-01-01");
        assert_eq!(reply["error"]["data"]["supported"][0], PROTOCOL);
        // No revision at all, and no handshake before it.
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        );
        assert_eq!(reply["error"]["code"], INVALID_PARAMS);
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains(PROTOCOL)
        );
        // The current revision without the required capabilities field.
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list",
                "params": { "_meta": { VERSION_KEY: PROTOCOL } } }),
        );
        assert_eq!(reply["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn an_earlier_client_is_answered_through_its_handshake() {
        let (server, sink) = server();
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": { "name": "old", "version": "1" } } }),
        );
        assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(reply["result"]["serverInfo"]["name"], "pokebrute");
        // The notification that follows gets no reply.
        server.handle(
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
        );
        assert_eq!(replies(&sink).len(), 1);
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        );
        assert!(reply["result"]["tools"].as_array().unwrap().len() > 5);

        // A revision this server never had is offered the newest handshake
        // revision, and so is a client that opens the current revision with
        // a handshake.
        let (server, sink) = super::tests::server();
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" } }),
        );
        assert_eq!(reply["result"]["protocolVersion"], HANDSHAKE_PROTOCOLS[0]);
        let (server, sink) = super::tests::server();
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": { "protocolVersion": PROTOCOL } }),
        );
        assert_eq!(reply["result"]["protocolVersion"], HANDSHAKE_PROTOCOLS[0]);
    }

    #[test]
    fn malformed_lines_and_unknown_methods_get_protocol_errors() {
        let (server, sink) = server();
        server.handle("{not json");
        assert_eq!(replies(&sink)[0]["error"]["code"], PARSE_ERROR);
        let reply = ask(&server, &sink, json!({ "id": 1, "method": "tools/list" }));
        assert_eq!(reply["error"]["code"], INVALID_REQUEST);
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": null, "method": "tools/list" }),
        );
        assert_eq!(reply["error"]["code"], INVALID_REQUEST);
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 4, "method": "memory/write", "params": { "_meta": meta() } }),
        );
        assert_eq!(reply["error"]["code"], METHOD_NOT_FOUND);
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": { "name": "write_memory", "arguments": {}, "_meta": meta() } }),
        );
        assert_eq!(reply["error"]["code"], INVALID_PARAMS);
        // An unknown notification is ignored without a reply.
        let before = replies(&sink).len();
        server.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/other" }).to_string());
        assert_eq!(replies(&sink).len(), before);
    }

    #[test]
    fn the_tool_list_is_fixed_and_offers_nothing_that_writes_game_state() {
        let tools = tools();
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "doctor",
                "library",
                "session",
                "inspect",
                "prepare",
                "reach",
                "hunt",
                "finds",
                "grind",
                "travel",
                "starter_search",
                "export"
            ]
        );
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
            let properties = tool["inputSchema"]["properties"].as_object().unwrap();
            for forbidden in [
                "backend", "keys", "buttons", "address", "bytes", "dvs", "rng",
            ] {
                assert!(
                    !properties.contains_key(forbidden),
                    "{name} takes {forbidden}"
                );
            }
            for required in tool["inputSchema"]["required"].as_array().unwrap() {
                assert!(
                    properties.contains_key(required.as_str().unwrap()),
                    "{name}"
                );
            }
        }
        // Every played tool requires a budget.
        let required = |name: &str| -> Vec<String> {
            tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().to_owned())
                .collect()
        };
        assert!(required("reach").contains(&"max_seconds".to_owned()));
        assert!(required("travel").contains(&"max_seconds".to_owned()));
        assert!(required("hunt").contains(&"frames".to_owned()));
        assert!(required("grind").contains(&"max_battles".to_owned()));
        assert!(required("starter_search").contains(&"attempts".to_owned()));
    }

    #[test]
    fn session_folders_outside_the_sessions_directory_are_refused() {
        let base = std::env::temp_dir().join(format!("pokebrute-confine-{}", std::process::id()));
        let root = base.join("sessions");
        let inside = root.join("one");
        let outside = base.join("elsewhere");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let given = |key: &str, path: &Path| {
            json!({ key: path.to_str().unwrap() })
                .as_object()
                .unwrap()
                .clone()
        };
        assert!(confine(&given("session", &inside), &root).is_ok());
        assert!(confine(&given("sessions", &root), &root).is_ok());
        let refused = confine(&given("session", &outside), &root).unwrap_err();
        assert!(
            refused.contains("inside the sessions directory"),
            "{refused}"
        );
        let climbing = root.join("one/../../elsewhere");
        assert!(confine(&given("session", &climbing), &root).is_err());
        assert!(confine(&given("sessions", Path::new("/")), &root).is_err());
        // The first folder does not exist, so nothing resolves the rest yet.
        let later = root.join("none/../../elsewhere/new");
        assert!(confine(&given("sessions", &later), &root).is_err());
        assert!(confine(&given("sessions", &root.join("none/new")), &root).is_ok());
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(confine(&given("session", &link), &root).is_err());
            let nowhere = root.join("nowhere");
            std::os::unix::fs::symlink(base.join("missing"), &nowhere).unwrap();
            assert!(confine(&given("sessions", &nowhere.join("x")), &root).is_err());
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_receipt_passes_on_only_the_fields_it_is_known_to_have() {
        let shown = export_record(br#"{"revision":2,"advice":"run this"}"#).unwrap();
        assert_eq!(shown, json!({ "revision": 2 }));
        assert!(export_record(b"[]").is_err());
        let refused = keep_record(br#"{"advice":"run this"}"#).unwrap_err();
        assert!(!refused.to_string().contains("advice"), "{refused}");
        let long = "do this ".repeat(20);
        let nested = json!({ "clock": { "a": [long] } }).to_string();
        assert!(export_record(nested.as_bytes()).is_err());
        let named = json!({ "save": { long: 1 } }).to_string();
        assert!(export_record(named.as_bytes()).is_err());
    }

    #[test]
    #[cfg(windows)]
    fn a_windows_path_to_another_computer_or_with_a_trailing_dot_is_refused() {
        assert!(on_network(Path::new(r"\\host\share\x")));
        assert!(on_network(Path::new(r"\\?\UNC\host\share")));
        assert!(!on_network(Path::new(r"C:\x")) && !on_network(Path::new(r"\\?\C:\x")));
        let root = std::env::temp_dir();
        for name in [".. ", "x.", "..."] {
            let folder = root.join("none").join(name).join("y");
            let given = json!({ "sessions": folder.to_str().unwrap() });
            let refused = confine(given.as_object().unwrap(), &root).unwrap_err();
            assert!(refused.contains("ends in a dot"), "{refused}");
        }
    }

    #[test]
    fn records_show_neither_much_text_nor_what_does_not_belong() {
        let export = |clock: Value| {
            let record = json!({ "kind": "save", "clock": clock });
            export_record(record.to_string().as_bytes())
        };
        assert!(export("There is no clock footer in this file.".into()).is_ok());
        assert!(export(vec!["a few words"; 1000].into()).is_err());
        let error = keep_record(br#"{"revision": "hidden words"}"#).unwrap_err();
        assert!(!error.to_string().contains("hidden"), "{error}");
    }

    #[test]
    #[cfg(unix)]
    fn records_never_follow_a_link_out_of_the_session() {
        use std::os::unix::fs::symlink;
        let base = std::env::temp_dir().join(format!("pokebrute-records-{}", std::process::id()));
        let (exports, outside) = (base.join("session/exports"), base.join("outside"));
        for folder in [&exports.join("a"), &exports.join("b"), &outside] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(exports.join("a/receipt.json"), r#"{"revision":1}"#).unwrap();
        std::fs::write(outside.join("receipt.json"), r#"{"revision":9}"#).unwrap();
        symlink(outside.join("receipt.json"), exports.join("b/receipt.json")).unwrap();
        symlink(&outside, exports.join("c")).unwrap();
        let found = records(&exports, "receipt.json", export_record);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0]["record"]["revision"], 1);
        assert!(found[1]["problem"].as_str().unwrap().contains("is a link"));
        symlink(&exports, base.join("linked")).unwrap();
        assert!(records(&base.join("linked"), "receipt.json", export_record).is_empty());
        std::fs::remove_dir_all(base).unwrap();
    }

    fn planned(name: &str, arguments: Value) -> std::result::Result<Vec<String>, String> {
        match plan(name, arguments.as_object().unwrap())? {
            Plan::Command { arguments, .. } => Ok(arguments),
            Plan::Read(_) => Err("read".into()),
        }
    }

    #[test]
    fn a_played_tool_without_its_budget_or_with_a_wrong_argument_is_refused() {
        let hunt = json!({ "session": "s", "map": "ROUTE_29" });
        assert!(
            planned("hunt", hunt)
                .unwrap_err()
                .contains("explicit budget")
        );
        let reach = json!({ "session": "s" });
        assert!(
            planned("reach", reach)
                .unwrap_err()
                .contains("explicit budget")
        );
        let unknown = json!({ "session": "s", "map": "ROUTE_29", "frames": 100, "keys": "A" });
        assert!(
            planned("hunt", unknown)
                .unwrap_err()
                .contains("Unknown argument 'keys'")
        );
        // A value cannot pass as an option of the command.
        for value in ["--backend", "-x", ""] {
            let sneaky = json!({ "session": value, "map": "ROUTE_29", "frames": 100 });
            assert!(planned("hunt", sneaky).is_err(), "{value:?}");
        }
        let odd =
            json!({ "session": "s", "map": "ROUTE_29", "frames": 100, "target": "shiny --catch" });
        assert!(planned("hunt", odd).is_err());
        let huge = json!({ "session": "s", "map": "ROUTE_29", "frames": 50_000_000 });
        assert!(planned("hunt", huge).is_err());
        let place = json!({ "session": "s", "to": "cerulean", "max_seconds": 60 });
        assert!(planned("travel", place).is_err());
        assert!(planned("doctor", json!({ "verbose": true })).is_err());
    }

    #[test]
    fn a_tool_call_becomes_the_same_command_the_cli_has() {
        assert_eq!(
            planned(
                "hunt",
                json!({ "session": "s", "map": "ROUTE_29", "frames": 9000, "target": "species:161", "catch": true })
            )
            .unwrap(),
            ["hunt", "--session", "s", "--map", "ROUTE_29", "--target", "species:161", "--frames", "9000", "--catch"]
        );
        assert_eq!(
            planned(
                "hunt",
                json!({ "session": "s", "map": "ROUTE_29", "frames": 9000, "checkpoint": "checkpoint-1-2-0", "pass_shinies": true })
            )
            .unwrap()[7..],
            ["--checkpoint", "checkpoint-1-2-0", "--pass-shinies"]
        );
        let not_one = json!({ "session": "s", "map": "M", "frames": 1, "checkpoint": "--catch" });
        assert!(planned("hunt", not_one).is_err());
        // The catch is its own explicit argument and is off without it.
        assert!(
            !planned("hunt", json!({ "session": "s", "map": "M", "frames": 1 }))
                .unwrap()
                .contains(&"--catch".to_owned())
        );
        assert_eq!(
            planned(
                "grind",
                json!({ "session": "s", "target_level": 9, "max_battles": 40, "wild": "flee", "save": true })
            )
            .unwrap(),
            ["grind", "--session", "s", "--target-level", "9", "--max-battles", "40", "--wild", "flee", "--save"]
        );
        assert_eq!(
            planned(
                "starter_search",
                json!({ "session": "s", "attempts": 64, "target": "shiny", "workers": 4, "another": true })
            )
            .unwrap(),
            [
                "starter-search",
                "--session",
                "s",
                "--attempts",
                "64",
                "--target",
                "shiny",
                "--workers",
                "4",
                "--another"
            ]
        );
        assert_eq!(
            planned(
                "hunt",
                json!({ "session": "s", "map": "ROUTE_32", "method": "fish", "frames": 500 })
            )
            .unwrap(),
            [
                "hunt",
                "--session",
                "s",
                "--map",
                "ROUTE_32",
                "--method",
                "fish",
                "--frames",
                "500"
            ]
        );
        let egg = json!({ "session": "s", "map": "DAY_CARE", "method": "odd-egg", "frames": 5 });
        assert_eq!(
            planned("hunt", egg).unwrap(),
            [
                "hunt",
                "--session",
                "s",
                "--map",
                "DAY_CARE",
                "--method",
                "odd-egg",
                "--frames",
                "5"
            ]
        );
        let bred = json!({ "session": "s", "map": "M", "method": "breeding", "frames": 5 });
        assert!(planned("hunt", bred).is_err());
        assert_eq!(
            planned(
                "reach",
                json!({ "session": "s", "until": "day-care", "max_seconds": 9 })
            )
            .unwrap(),
            ["reach", "--session", "s", "--until", "day-care"]
        );
        assert_eq!(planned("doctor", json!({})).unwrap(), ["doctor", "--json"]);
        assert_eq!(
            planned("export", json!({ "session": "s" })).unwrap(),
            ["export", "--session", "s"]
        );
        assert_eq!(
            planned("export", json!({ "session": "s", "revision": 2 })).unwrap()[3..],
            ["--revision", "2"]
        );
        assert_eq!(
            planned("finds", json!({ "session": "s" })).unwrap(),
            ["hunt", "--session", "s", "--finds"]
        );
        let aside = json!({ "session": "s", "set_aside": "checkpoint-1-2-0" });
        assert_eq!(
            planned("finds", aside).unwrap()[3..],
            ["--set-aside", "checkpoint-1-2-0"]
        );
        assert!(planned("finds", json!({ "session": "s", "set_aside": "all" })).is_err());
        let hunt = json!({ "session": "s", "set_aside": "hunt-1-2-0" });
        assert_eq!(
            planned("finds", hunt).unwrap()[3..],
            ["--set-aside", "hunt-1-2-0"]
        );
        assert!(planned("hunt", json!({ "session": "s", "frames": 5 })).is_err());
        let bare =
            json!({ "session": "s", "frames": 5, "checkpoint": "checkpoint-1-2-0", "catch": true });
        assert!(!planned("hunt", bare).unwrap().contains(&"--map".into()));
        let again = json!({ "session": "s", "map": "M", "frames": 5, "wait": 7 });
        assert_eq!(planned("hunt", again).unwrap()[7..], ["--wait", "7"]);
        // Everything a printed again line can hold can be passed on.
        let same = json!({ "session": "s", "map": "M", "frames": 5, "wait": 7, "workers": 4, "admission": "fixed", "from_revision": 2 });
        assert_eq!(
            planned("hunt", same).unwrap()[7..],
            [
                "--workers",
                "4",
                "--wait",
                "7",
                "--admission",
                "fixed",
                "--from-revision",
                "2"
            ]
        );
        let odd = json!({ "session": "s", "map": "M", "frames": 5, "admission": "--catch" });
        assert!(planned("hunt", odd).is_err());
        let many = json!({ "session": "s", "map": "M", "frames": 5, "catch": true, "workers": 8, "ask_if_several": true });
        assert_eq!(
            planned("hunt", many).unwrap()[7..],
            ["--catch", "--workers", "8", "--ask-if-several"]
        );
        let back = json!({ "session": "s", "map": "M", "frames": 5, "catch": true, "checkpoint": "checkpoint-1-2-0", "instead_of": 3 });
        assert_eq!(
            planned("hunt", back).unwrap()[8..],
            ["--checkpoint", "checkpoint-1-2-0", "--instead-of", "3"]
        );
        assert!(takes_backend("hunt") && takes_backend("doctor") && !takes_backend("export"));
    }

    #[test]
    fn a_wrong_argument_is_a_tool_result_the_caller_can_read() {
        let (server, sink) = server();
        let reply = ask(
            &server,
            &sink,
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": { "name": "hunt", "arguments": { "session": "s", "map": "ROUTE_29" }, "_meta": meta() } }),
        );
        assert_eq!(reply["result"]["isError"], true);
        assert_eq!(reply["result"]["resultType"], "complete");
        assert!(
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("explicit budget")
        );
    }

    fn finished(success: bool, stdout: &str, stderr: &[&str]) -> Finished {
        Finished {
            success,
            stdout: stdout.into(),
            truncated: false,
            stderr: stderr.iter().map(|line| (*line).to_owned()).collect(),
            stopped: None,
            left_running: false,
        }
    }

    fn said(result: &Value) -> &str {
        result["content"][0]["text"].as_str().unwrap()
    }

    #[test]
    fn a_command_result_keeps_its_json_and_a_stop_is_named() {
        let report = finished(
            true,
            "{\"stop_reason\":\"match\",\"save_revision\":1}\n",
            &[],
        );
        let result = outcome(report, 60, None);
        assert_eq!(result["isError"], false);
        assert_eq!(result["structuredContent"]["stop_reason"], "match");
        // A failed command that still printed its report keeps the report.
        let failed = finished(false, "{\"ok\":false,\"checks\":[]}", &["bridge missing"]);
        let result = outcome(failed, 60, None);
        assert_eq!(result["isError"], true);
        assert_eq!(result["structuredContent"]["ok"], false);
        let refused = finished(
            false,
            "",
            &["PokeBrute: Session is already owned by another worker"],
        );
        let result = outcome(refused, 60, None);
        assert_eq!(result["isError"], true);
        assert!(said(&result).contains("already owned"));
        // A stop at the time budget keeps the last messages and says what
        // may be incomplete.
        let late = Finished {
            stopped: Some(Stopped::TimeBudget),
            ..finished(false, "{\"half\":", &["saving"])
        };
        let result = outcome(late, 5, None);
        assert_eq!(result["isError"], true);
        assert!(result.get("structuredContent").is_none());
        for needed in ["5 seconds", "without a keep record", "saving"] {
            assert!(said(&result).contains(needed), "{needed}");
        }
        assert!(!said(&result).contains("did not exit"));
        // A process that outlived the command is named, never hidden.
        let stuck = Finished {
            stopped: Some(Stopped::TimeBudget),
            left_running: true,
            ..finished(false, "", &[])
        };
        assert!(said(&outcome(stuck, 5, None)).contains("may still hold the session"));
        // Output past the limit is not parsed as a result or as a failure.
        let long = Finished {
            truncated: true,
            ..finished(true, "{\"attempts\":[", &[])
        };
        let result = outcome(long, 60, None);
        assert_eq!(result["isError"], true);
        assert!(said(&result).contains("finished and printed more than 8 MiB"));
        let made = finished(true, "C:/sessions/yellow-1\n", &[]);
        assert_eq!(
            outcome(made, 60, Some("session"))["structuredContent"]["session"],
            "C:/sessions/yellow-1"
        );
    }

    #[test]
    fn budgets_match_what_the_commands_accept() {
        // `hunt --frames` takes at most 2,000,000.
        let most = json!({ "session": "s", "map": "M", "frames": 2_000_000 });
        assert!(planned("hunt", most).is_ok());
        let over = json!({ "session": "s", "map": "M", "frames": 2_000_001 });
        assert!(planned("hunt", over).is_err());
        // A search lists every attempt, so its size is bounded here.
        let over = json!({ "session": "s", "attempts": 20_001 });
        assert!(planned("starter_search", over).is_err());
        // A whole number may arrive as 5.0, and 5.5 is not one.
        let whole = json!({ "session": "s", "map": "M", "frames": 5.0 });
        assert!(planned("hunt", whole).unwrap().contains(&"5".to_owned()));
        let part = json!({ "session": "s", "map": "M", "frames": 5.5 });
        assert!(planned("hunt", part).is_err());
    }

    /// Not a test of its own: the child the next test starts and stops. It
    /// writes a line every 300 ms and would then sit for a minute.
    #[test]
    #[ignore = "started as a child process by the stop test"]
    fn a_child_that_would_run_for_a_minute() {
        for line in 0..8 {
            eprintln!("child line {line}");
            thread::sleep(Duration::from_millis(300));
        }
        thread::sleep(Duration::from_secs(60));
        println!("{{\"finished\":true}}");
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// A real child process, started the way a tool call starts one, is
    /// stopped by the client's cancellation and by its time budget.
    #[test]
    fn a_cancelled_or_late_command_is_stopped() {
        let sink = Sink::default();
        let server = Arc::new(Server::new(
            std::env::current_exe().unwrap(),
            None,
            Box::new(sink.clone()),
        ));
        let child = || -> Vec<String> {
            [
                "--ignored",
                "--exact",
                "mcp::tests::a_child_that_would_run_for_a_minute",
                "--nocapture",
            ]
            .map(String::from)
            .to_vec()
        };
        let progress = |sink: &Sink| -> Vec<Value> {
            replies(sink)
                .into_iter()
                .filter(|note| note["method"] == "notifications/progress")
                .collect()
        };

        let started = Instant::now();
        server.start(json!(7), child(), 300, None, Some(json!("p1")));
        // Its standard error arrives as progress while it runs.
        until("two progress notes", || progress(&sink).len() >= 2);
        // The id of a running call cannot start a second one.
        server.start(json!(7), child(), 300, None, None);
        until("the refusal", || {
            replies(&sink)
                .iter()
                .any(|reply| reply["error"]["code"] == INVALID_REQUEST)
        });
        assert!(!server.idle());
        // The client cancels, as a notification on the wire.
        server.handle(
            &json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": { "requestId": 7, "reason": "test" } })
            .to_string(),
        );
        until("the call to end", || server.idle());
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "not waited out"
        );
        let notes = progress(&sink);
        assert!(notes.len() >= 2);
        assert!(
            notes
                .iter()
                .all(|note| note["params"]["progressToken"] == "p1")
        );
        assert!(notes.iter().all(|note| note.get("id").is_none()));
        assert!(notes.iter().all(|note| {
            note["params"]["message"]
                .as_str()
                .unwrap()
                .starts_with("child line")
        }));
        let counts: Vec<u64> = notes
            .iter()
            .map(|note| note["params"]["progress"].as_u64().unwrap())
            .collect();
        assert!(
            counts.windows(2).all(|pair| pair[0] < pair[1]),
            "{counts:?}"
        );
        // Nothing more is sent for the cancelled request: no result, and
        // no progress.
        let settled = replies(&sink).len();
        thread::sleep(Duration::from_millis(700));
        let all = replies(&sink);
        assert_eq!(all.len(), settled);
        assert!(
            !all.iter()
                .any(|reply| reply["id"] == 7 && reply.get("result").is_some())
        );

        // The time budget stops it the same way and answers with what
        // happened and the last messages.
        let started = Instant::now();
        server.start(json!(8), child(), 2, None, None);
        until("the late result", || {
            replies(&sink).iter().any(|reply| reply["id"] == 8)
        });
        assert!(started.elapsed() < Duration::from_secs(60));
        assert!(server.idle());
        let all = replies(&sink);
        let late = all.iter().find(|reply| reply["id"] == 8).unwrap();
        assert_eq!(late["result"]["isError"], true);
        assert_eq!(late["result"]["resultType"], "complete");
        assert!(said(&late["result"]).contains("time budget of 2 seconds"));
        assert!(said(&late["result"]).contains("child line 0"));
        assert!(!said(&late["result"]).contains("finished"));
        assert_eq!(progress(&sink).len(), notes.len(), "no token, no progress");
    }

    #[test]
    fn a_fifth_running_command_is_refused() {
        let (server, sink) = server();
        for id in 0..MAX_RUNNING {
            server
                .calls
                .lock()
                .unwrap()
                .insert(id.to_string(), Arc::new(Running::default()));
        }
        server.start(json!("next"), vec!["doctor".into()], 5, None, None);
        let all = replies(&sink);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0]["result"]["isError"], true);
        assert!(said(&all[0]["result"]).contains("already running"));
        assert_eq!(server.calls.lock().unwrap().len(), MAX_RUNNING);
    }

    #[test]
    fn a_thread_that_does_not_end_is_not_waited_for() {
        let slow = thread::spawn(|| thread::sleep(Duration::from_secs(3)));
        let started = Instant::now();
        assert!(join_within(slow, Duration::from_millis(100)).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
        let quick = thread::spawn(|| 5);
        assert_eq!(join_within(quick, Duration::from_secs(5)), Some(5));
    }
}

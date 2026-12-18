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
use pokebrute::{Result, game, session::library};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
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

/// Played tools that may run at once. A further call is refused.
const MAX_RUNNING: usize = 4;
/// A tool that names no time budget gets this one, in seconds.
const DEFAULT_SECONDS: u64 = 3600;
const MAX_SECONDS: u64 = 86_400;
/// The most command output kept for a result.
const OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;
const LINE_LIMIT: usize = 4 * 1024 * 1024;
const RECORD_LIMIT: usize = 65_536;

const INSTRUCTIONS: &str = "PokeBrute plays the user's own Pokemon Yellow or Crystal 1.1 ROM in a local emulator. Start with doctor, then library to see the sessions. A played tool (reach, hunt, grind, travel, starter_search) needs an explicit budget, takes the session's writer lock, and is refused while a window or another worker owns the session. Every result is the JSON the command of the same name prints. Read its stop reason before the next call: a stop is a handback, not a failure to retry blindly. There is no tool that edits a save, a DV, an item, or memory, no savestate frame search, no button stream, and no cartridge upload. A kept Pokemon is a record of what was preserved, not a claim that it is legitimate or tournament legal. An unread value is unknown, never a negative.";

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
    calls: Mutex<BTreeMap<String, Arc<Running>>>,
    played: AtomicUsize,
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
            Some(value) => match value.as_u64() {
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
        played: bool,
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
const WILD: [&str; 3] = ["fight", "flee", "catch"];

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
            "Check the native bridge, a worker round trip on a generated test ROM, and the sessions directory. Reads only. Run this first.",
            true,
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
            "Crystal 1.1 only. Play from a new game or the current save to Route 29, stop on land with grass in view, and save in the game. With until poke-balls, first run the Mystery Egg errand that gives the first five Poke Balls. It does not hunt and does not seal a result.",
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
                choices(
                    p,
                    "until",
                    "Where to stop. Default: grass.",
                    &["grass", "poke-balls"],
                );
                integer(p, "max_seconds", SECONDS, 1, MAX_SECONDS);
            },
        ),
        tool(
            "hunt",
            "Hunt Crystal grass on one map",
            "Crystal 1.1 only. Walk visible grass on the named map, which the save must already be on, and return the trial log. A match stops before any further button and hands the battle back. Without catch nothing is saved and nothing is sealed. With catch, a match is followed by balls from the bag, an in-game save, and a keep record over the two revisions; it never chooses FIGHT or RUN. This plays the encounter. It is not a savestate frame search.",
            false,
            &["session", "map", "frames"],
            |p| {
                string(p, "session", SESSION);
                string(
                    p,
                    "map",
                    "Map name as the observation prints it, such as ROUTE_29.",
                );
                string(
                    p,
                    "target",
                    "shiny, perfect, species:N, or item:N. Default: shiny.",
                );
                integer(
                    p,
                    "frames",
                    "Emulated frames to play after the continue screen. This is the budget.",
                    1,
                    5_000_000,
                );
                boolean(
                    p,
                    "catch",
                    "On a match, throw balls from the bag, save in the game, and seal. Default: false.",
                );
                integer(p, "max_seconds", SECONDS, 1, MAX_SECONDS);
            },
        ),
        tool(
            "grind",
            "Raise the Yellow party lead",
            "Yellow only. The local scripted co-player battles on Route 1 until the lead reaches the target level, healing with Mom or at the Viridian Pokemon Center. The controller comes back, with the game left as it is, when the lead faints, a move that does not fit is offered, the battle budget is hit, or a catch cannot be made.",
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
            "Yellow only. Walk between Route 1, Viridian City, and its Pokemon Center. center heals there and stops at the door. The controller comes back when the lead faints or a move is offered.",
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
            "Search the starter's DVs by playing up to the choice in isolated background copies of the session, each trying a different timing. The user's save changes only with keep_best. Needs a new game (Yellow) or a save before the starter (Crystal).",
            false,
            &["session", "attempts"],
            |p| {
                string(p, "session", SESSION);
                integer(
                    p,
                    "attempts",
                    "Attempts to run. This is the budget.",
                    1,
                    1_000_000,
                );
                string(
                    p,
                    "target",
                    "ATK,DEF,SPD,SPC (0 to 15 each) or shiny. Default: best found.",
                );
                choices(
                    p,
                    "starter",
                    "Crystal starter. Default: cyndaquil.",
                    &STARTERS,
                );
                integer(p, "workers", "Parallel workers. Default: 1.", 1, 64);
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
            "Write the session's newest saved revision as a labeled cartridge save file with a receipt that names the game, its 32,768 bytes, and the clock handling. Returns the path. The application does not write a cartridge: the user carries the file to their own dumper after their own backup.",
            false,
            &["session"],
            |p| string(p, "session", SESSION),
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

/// The JSON records under `directory`, one per subdirectory, oldest name
/// first. Reads only.
fn records(directory: &Path, file: &str) -> Vec<Value> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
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
            let read = game::read_bounded(&path.join(file), RECORD_LIMIT, "record")
                .and_then(|bytes| Ok(serde_json::from_slice::<Value>(&bytes)?));
            match read {
                Ok(record) => json!({ "directory": path.display().to_string(), "record": record }),
                Err(error) => {
                    json!({ "directory": path.display().to_string(), "problem": error.to_string() })
                }
            }
        })
        .collect()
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
    let (seconds, played, line_as) = match name {
        "doctor" => {
            arguments.only(&[])?;
            push(&["doctor", "--json"]);
            (120, false, None)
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
                "keeps": records(&directory.join("keeps"), "keep.json"),
                "exports": records(&directory.join("exports"), "receipt.json"),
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
            (120, false, None)
        }
        "prepare" => {
            arguments.only(&["rom", "save", "sessions"])?;
            push(&["prepare", "--rom", arguments.required("rom")?]);
            if let Some(save) = arguments.text("save")? {
                push(&["--save", save]);
            }
            push(&["--sessions", arguments.required("sessions")?]);
            (120, false, Some("session"))
        }
        "reach" => {
            arguments.only(&["session", "starter", "until", "max_seconds"])?;
            push(&["reach", "--session", arguments.required("session")?]);
            if let Some(starter) = arguments.choice("starter", &STARTERS)? {
                push(&["--starter", starter]);
            }
            if let Some(until) = arguments.choice("until", &["grass", "poke-balls"])? {
                push(&["--until", until]);
            }
            (arguments.budget("max_seconds", 1, MAX_SECONDS)?, true, None)
        }
        "hunt" => {
            arguments.only(&["session", "map", "target", "frames", "catch", "max_seconds"])?;
            push(&["hunt", "--session", arguments.required("session")?]);
            push(&["--map", arguments.required("map")?]);
            if let Some(wanted) = arguments.text("target")? {
                push(&["--target", target(wanted)?]);
            }
            let frames = arguments.budget("frames", 1, 5_000_000)?.to_string();
            push(&["--frames", &frames]);
            if arguments.flag("catch")? {
                push(&["--catch"]);
            }
            (seconds(&arguments)?, true, None)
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
            (seconds(&arguments)?, true, None)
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
            (arguments.budget("max_seconds", 1, MAX_SECONDS)?, true, None)
        }
        "starter_search" => {
            arguments.only(&[
                "session",
                "attempts",
                "target",
                "starter",
                "workers",
                "keep_best",
                "max_seconds",
            ])?;
            push(&[
                "starter-search",
                "--session",
                arguments.required("session")?,
            ]);
            let attempts = arguments.budget("attempts", 1, 1_000_000)?.to_string();
            push(&["--attempts", &attempts]);
            if let Some(wanted) = arguments.text("target")? {
                push(&["--target", target(wanted)?]);
            }
            if let Some(starter) = arguments.choice("starter", &STARTERS)? {
                push(&["--starter", starter]);
            }
            if let Some(workers) = arguments.number("workers", 1, 64)? {
                push(&["--workers", &workers.to_string()]);
            }
            if arguments.flag("keep_best")? {
                push(&["--save", "best"]);
            }
            (seconds(&arguments)?, true, None)
        }
        "export" => {
            arguments.only(&["session"])?;
            push(&["export", "--session", arguments.required("session")?]);
            (120, false, None)
        }
        _ => unreachable!("the caller checks the tool name"),
    };
    Ok(Plan::Command {
        arguments: command,
        seconds,
        played,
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
    stderr: Vec<String>,
    stopped: Option<Stopped>,
}

impl Server {
    pub fn new(program: PathBuf, backend: Option<PathBuf>, out: Box<dyn Write + Send>) -> Self {
        Self {
            program,
            backend,
            out: Arc::new(Mutex::new(out)),
            handshake: AtomicBool::new(false),
            calls: Mutex::new(BTreeMap::new()),
            played: AtomicUsize::new(0),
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

    /// The handshake of the earlier revisions.
    fn initialize(&self, id: Value, params: &Value) -> Value {
        let requested = params.get("protocolVersion").and_then(Value::as_str);
        if requested == Some(PROTOCOL) || requested.is_none() {
            // This revision has no handshake.
            return error(
                id,
                INVALID_REQUEST,
                &format!(
                    "Protocol {PROTOCOL} has no initialize handshake: send requests with {VERSION_KEY} in _meta, or initialize with {}.",
                    HANDSHAKE_PROTOCOLS.join(" or ")
                ),
                Some(json!({ "supported": Self::supported() })),
            );
        }
        // An earlier client is offered the newest handshake revision when
        // it asks for one this server does not have.
        let version = requested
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
        let (arguments, seconds, played, line_as) = match plan(name, given) {
            Ok(Plan::Read(value)) => {
                let text = serde_json::to_string_pretty(&value).unwrap_or_default();
                self.send(&complete(id, text_result(text, Some(value), false)));
                return;
            }
            Ok(Plan::Command {
                arguments,
                seconds,
                played,
                line_as,
            }) => (arguments, seconds, played, line_as),
            // A wrong argument is the caller's to fix, so it is a tool
            // result the model can read, not a protocol error.
            Err(problem) => {
                self.send(&complete(id, refusal(problem)));
                return;
            }
        };
        if played && self.played.fetch_add(1, Ordering::SeqCst) >= MAX_RUNNING {
            self.played.fetch_sub(1, Ordering::SeqCst);
            self.send(&complete(
                id,
                refusal(format!(
                    "{MAX_RUNNING} played tools are already running. Wait for one to finish or cancel it."
                )),
            ));
            return;
        }
        let token = params
            .get("_meta")
            .and_then(|meta| meta.get("progressToken"))
            .filter(|token| token.is_string() || token.is_number())
            .cloned();
        let running = Arc::new(Running::default());
        self.calls
            .lock()
            .unwrap()
            .insert(id.to_string(), Arc::clone(&running));
        let server = Arc::clone(self);
        thread::spawn(move || {
            let finished = server.run(&arguments, seconds, &running, token);
            server.calls.lock().unwrap().remove(&id.to_string());
            if played {
                server.played.fetch_sub(1, Ordering::SeqCst);
            }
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
            let _ = std::io::copy(&mut limited.into_inner(), &mut std::io::sink());
            String::from_utf8_lossy(&text).into_owned()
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
            for line in BufReader::new(stderr).lines().map_while(|line| line.ok()) {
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
        Ok(Finished {
            success: status.is_some_and(|status| status.success()),
            stdout: reader.join().unwrap_or_default(),
            stderr: lines.join().unwrap_or_default(),
            stopped,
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

/// Turn a finished command into a tool result.
fn outcome(finished: Finished, seconds: u64, line_as: Option<&'static str>) -> Value {
    if let Some(Stopped::TimeBudget) = finished.stopped {
        return refusal(format!(
            "Stopped at the time budget of {seconds} seconds. The command and its worker were stopped. Saved revisions are as the last in-game save left them; read the session before the next step."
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
            text_result(text, Some(value), !finished.success)
        }
        None => refusal(if finished.stderr.is_empty() {
            "The command printed no result.".to_owned()
        } else {
            finished.stderr.join("\n")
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
            // Too long to be a request. Skip the rest of the line.
            let mut rest = Vec::new();
            input.read_until(b'\n', &mut rest)?;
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
    let deadline = Instant::now() + Duration::from_secs(10);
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

    fn replies(sink: &Sink) -> Vec<Value> {
        let bytes = sink.0.lock().unwrap().clone();
        String::from_utf8(bytes)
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
        // revision, and the current revision has no handshake at all.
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
        assert_eq!(reply["error"]["code"], INVALID_REQUEST);
        assert_eq!(reply["error"]["data"]["supported"][0], PROTOCOL);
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
                json!({ "session": "s", "attempts": 64, "target": "shiny", "workers": 4 })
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
                "4"
            ]
        );
        assert_eq!(planned("doctor", json!({})).unwrap(), ["doctor", "--json"]);
        assert_eq!(
            planned("export", json!({ "session": "s" })).unwrap(),
            ["export", "--session", "s"]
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

    #[test]
    fn a_command_result_keeps_its_json_and_a_stop_is_named() {
        let report = Finished {
            success: true,
            stdout: "{\"stop_reason\":\"match\",\"save_revision\":1}\n".into(),
            stderr: Vec::new(),
            stopped: None,
        };
        let result = outcome(report, 60, None);
        assert_eq!(result["isError"], false);
        assert_eq!(result["structuredContent"]["stop_reason"], "match");
        // A failed command that still printed its report keeps the report.
        let failed = Finished {
            success: false,
            stdout: "{\"ok\":false,\"checks\":[]}".into(),
            stderr: vec!["bridge missing".into()],
            stopped: None,
        };
        let result = outcome(failed, 60, None);
        assert_eq!(result["isError"], true);
        assert_eq!(result["structuredContent"]["ok"], false);
        let refused = Finished {
            success: false,
            stdout: String::new(),
            stderr: vec!["PokeBrute: Session is already owned by another worker".into()],
            stopped: None,
        };
        let result = outcome(refused, 60, None);
        assert_eq!(result["isError"], true);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("already owned")
        );
        let late = Finished {
            success: false,
            stdout: String::new(),
            stderr: Vec::new(),
            stopped: Some(Stopped::TimeBudget),
        };
        let result = outcome(late, 5, None);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("5 seconds")
        );
        let made = Finished {
            success: true,
            stdout: "C:/sessions/yellow-1\n".into(),
            stderr: Vec::new(),
            stopped: None,
        };
        assert_eq!(
            outcome(made, 60, Some("session"))["structuredContent"]["session"],
            "C:/sessions/yellow-1"
        );
    }

    /// Not a test of its own: the child the next test starts and stops.
    #[test]
    #[ignore = "started as a child process by the stop test"]
    fn a_child_that_would_run_for_a_minute() {
        eprintln!("child started");
        thread::sleep(Duration::from_secs(60));
        println!("{{\"finished\":true}}");
    }

    /// A real child process is stopped on cancel and at its time budget,
    /// and its progress lines reach the client first.
    #[test]
    fn a_cancelled_or_late_command_is_stopped() {
        let sink = Sink::default();
        let server = Server::new(
            std::env::current_exe().unwrap(),
            None,
            Box::new(sink.clone()),
        );
        let child: Vec<String> = [
            "--ignored",
            "--exact",
            "mcp::tests::a_child_that_would_run_for_a_minute",
            "--nocapture",
        ]
        .map(String::from)
        .to_vec();

        let running = Arc::new(Running::default());
        let cancel = {
            let running = Arc::clone(&running);
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(1500));
                running.cancelled.store(true, Ordering::SeqCst);
            })
        };
        let started = Instant::now();
        let finished = server.run(&child, 50, &running, Some(json!("p1"))).unwrap();
        cancel.join().unwrap();
        assert!(matches!(finished.stopped, Some(Stopped::Cancelled)));
        assert!(!finished.success);
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "not waited out"
        );
        assert!(!finished.stdout.contains("finished"));
        assert!(finished.stderr.iter().any(|line| line == "child started"));
        let notes = replies(&sink);
        let progress: Vec<&Value> = notes
            .iter()
            .filter(|note| note["method"] == "notifications/progress")
            .collect();
        assert!(!progress.is_empty(), "standard error became progress");
        assert!(
            progress
                .iter()
                .all(|note| note["params"]["progressToken"] == "p1")
        );
        assert!(progress.iter().all(|note| note.get("id").is_none()));
        let counts: Vec<u64> = progress
            .iter()
            .map(|note| note["params"]["progress"].as_u64().unwrap())
            .collect();
        assert!(counts.windows(2).all(|pair| pair[0] < pair[1]));
        // Nothing is sent for the request once it is cancelled.
        let late = Progress {
            out: Arc::new(Mutex::new(Box::new(sink.clone()))),
            token: json!("p1"),
            running: Arc::clone(&running),
            sent: Mutex::new(0),
        };
        late.note("after the cancel");
        assert_eq!(replies(&sink).len(), notes.len());

        // The time budget stops it the same way, with no token and so no
        // progress, and the result says what happened.
        let before = replies(&sink).len();
        let started = Instant::now();
        let finished = server
            .run(&child, 1, &Arc::new(Running::default()), None)
            .unwrap();
        assert!(matches!(finished.stopped, Some(Stopped::TimeBudget)));
        assert!(started.elapsed() < Duration::from_secs(30));
        assert_eq!(replies(&sink).len(), before);
        let result = outcome(finished, 1, None);
        assert_eq!(result["isError"], true);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("time budget")
        );
    }
}

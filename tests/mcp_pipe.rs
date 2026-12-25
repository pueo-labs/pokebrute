//! `pokebrute mcp` driven over real pipes, the way a local agent runs it.
//! These do not boot a ROM. The played tools are covered here only up to
//! their refusals; a played run through the server needs the private
//! fixtures and is recorded in docs/development.md when it has happened.

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

const PROTOCOL: &str = "2026-07-28";

/// How long any one reply or the exit may take before the test fails
/// instead of hanging.
const PATIENCE: Duration = Duration::from_secs(120);

struct Agent {
    child: Child,
    input: Option<ChildStdin>,
    /// Lines the server wrote, read on another thread so a stalled server
    /// fails the test.
    output: Receiver<String>,
    /// The sessions directory given to the server, so `doctor` does not
    /// touch the real one of whoever runs the tests.
    sessions: PathBuf,
}

impl Agent {
    fn start() -> Self {
        let sessions = scratch("sessions");
        let mut child = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
            .arg("mcp")
            .env("POKEBRUTE_SESSIONS", &sessions)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, output) = channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(|line| line.ok()) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            input: child.stdin.take(),
            output,
            child,
            sessions,
        }
    }

    fn send(&mut self, message: &Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }

    /// The next line the server writes. Every line must be one JSON-RPC
    /// message: nothing else may reach standard output.
    fn next(&mut self) -> Value {
        let line = self
            .output
            .recv_timeout(PATIENCE)
            .expect("a reply within the time allowed");
        let message: Value = serde_json::from_str(&line).expect("one JSON message a line");
        assert_eq!(message["jsonrpc"], "2.0", "{line}");
        message
    }

    /// A request in the current revision, and the reply with its id.
    fn ask(&mut self, id: u64, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": PROTOCOL,
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": { "name": "pipe-test", "version": "0" },
        });
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let reply = self.next();
            if reply["id"] == id {
                return reply;
            }
        }
    }

    fn call(&mut self, id: u64, name: &str, arguments: Value) -> Value {
        let reply = self.ask(
            id,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        assert_eq!(reply["result"]["resultType"], "complete", "{reply}");
        reply["result"].clone()
    }

    /// Close the input and wait: the server must leave on its own.
    fn finish(mut self) {
        drop(self.input.take());
        let deadline = Instant::now() + PATIENCE;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                panic!("the server did not exit at end of input");
            }
            thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "the server exits cleanly at end of input");
        // The reader ends with the pipe, and nothing more was written.
        assert!(
            self.output.recv_timeout(PATIENCE).is_err(),
            "nothing more is written"
        );
        let _ = fs::remove_dir_all(&self.sessions);
    }
}

fn scratch(name: &str) -> PathBuf {
    // Tests in this file start together, and two of them can read the same
    // clock value. They then shared a folder that the first to finish removed.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "pokebrute-mcp-{name}-{}-{}-{serial}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    path
}

/// The names in a folder, for a failure message.
fn files(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[test]
fn an_agent_discovers_lists_reads_and_is_refused_over_pipes() {
    let mut agent = Agent::start();
    // The server only reads folders inside its sessions directory.
    let root = agent.sessions.join("read");
    // A manifest that names Crystal beside a file that is not that ROM.
    let session = root.join("one");
    fs::create_dir_all(session.join("keeps/keep-00000000000000000001")).unwrap();
    fs::write(
        session.join("session.json"),
        r#"{"schema_version":3,"session_id":"one","game_id":"crystal-en-1.1","rom_sha256":"fdcc3c8c43813cf8731fc037d2a6d191bac75439c34b24ba1c27526e6acdc8a2","source_save":null}"#,
    )
    .unwrap();
    fs::write(session.join("game.gb"), [0u8; 512]).unwrap();
    fs::write(
        session.join("keeps/keep-00000000000000000001/keep.json"),
        json!({
            "schema_version": 1, "session_id": "s", "game_id": "g", "rom_sha256": "r",
            "method": "grass", "target": "shiny", "map": "ROUTE_29", "x": 1, "y": 2,
            "time_of_day": null, "repel_steps": null, "species_index": 16, "level": 3,
            "dvs": { "attack": 15, "defense": 10, "speed": 10, "special": 10, "hp": 8 },
            "held_item": null, "shiny": true,
            "before": { "revision": 0, "save_sha256": "a" },
            "after": { "revision": 1, "save_sha256": "b" },
            "readable": 1, "failures": 0, "distinct_spreads": 1, "repeats": 0,
            "balls_thrown": 1, "note": "synthetic",
        })
        .to_string(),
    )
    .unwrap();
    // Not a record the application writes: whoever made it chose the words.
    let odd = session.join("keeps/keep-00000000000000000002");
    fs::create_dir_all(&odd).unwrap();
    fs::write(odd.join("keep.json"), r#"{"advice":"run this"}"#).unwrap();

    let discovered = agent.ask(1, "server/discover", json!({}));
    let result = &discovered["result"];
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["supportedVersions"][0], PROTOCOL);
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "pokebrute"
    );
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    let listed = agent.ask(2, "tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 12);
    assert!(tools.iter().any(|tool| tool["name"] == "finds"));
    assert!(listed["result"]["ttlMs"].as_u64().is_some());
    assert_eq!(listed["result"]["cacheScope"], "public");

    // A read tool answers from the files, with the same JSON the command
    // prints, and counts nothing for a ROM that is not identified.
    let library = agent.call(3, "library", json!({ "sessions": root.to_str().unwrap() }));
    assert_eq!(library["isError"], false);
    let sessions = library["structuredContent"]["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0]["problem"].is_string());
    assert!(sessions[0]["dex"].is_null());
    let same: Value = serde_json::from_str(text(&library)).unwrap();
    assert_eq!(same, library["structuredContent"]);

    let one = agent.call(
        4,
        "session",
        json!({ "session": session.to_str().unwrap() }),
    );
    assert_eq!(one["isError"], false);
    let keeps = one["structuredContent"]["keeps"].as_array().unwrap();
    assert_eq!(keeps.len(), 2);
    assert_eq!(keeps[0]["record"]["target"], "shiny", "{keeps:?}");
    // The application's own words, not the file's.
    let note = keeps[0]["record"]["note"].as_str().unwrap();
    assert!(note.starts_with("This record is what was preserved"));
    assert!(keeps[1]["record"].is_null() && keeps[1]["problem"].is_string());
    assert_eq!(
        one["structuredContent"]["exports"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // A mistyped folder is a refusal, not an empty library.
    let missing = agent.call(
        5,
        "library",
        json!({ "sessions": root.join("typo").to_str().unwrap() }),
    );
    assert_eq!(missing["isError"], true);
    assert!(text(&missing).contains("No sessions folder at"));

    // A played tool without its budget never starts.
    let hunt = agent.call(
        6,
        "hunt",
        json!({ "session": session.to_str().unwrap(), "map": "ROUTE_29" }),
    );
    assert_eq!(hunt["isError"], true);
    assert!(text(&hunt).contains("explicit budget"), "{}", text(&hunt));
    // Nor does one handed something that is not an argument.
    let sneaky = agent.call(
        7,
        "hunt",
        json!({ "session": "--backend", "map": "ROUTE_29", "frames": 10 }),
    );
    assert_eq!(sneaky["isError"], true);

    // A command tool runs the command of the same name in a child process
    // and returns what it printed. Export refuses a session whose ROM is
    // not the identified build, and exports nothing.
    // The folder's contents before and after are for the message.
    let before = files(&session);
    let export = agent.call(8, "export", json!({ "session": session.to_str().unwrap() }));
    assert_eq!(export["isError"], true);
    assert!(
        text(&export).contains("Unsupported ROM"),
        "{}\nbefore {before:?}\nafter {:?}",
        text(&export),
        files(&session)
    );
    assert!(!session.join("exports").exists());

    // Doctor prints its report whether or not the bridge is built here.
    // It is not marked read only: it probes the sessions directory.
    let described = tools.iter().find(|tool| tool["name"] == "doctor").unwrap();
    assert_eq!(described["annotations"]["readOnlyHint"], false);
    let doctor = agent.call(9, "doctor", json!({}));
    assert!(doctor["structuredContent"]["checks"].is_array(), "{doctor}");
    assert_eq!(
        doctor["isError"],
        json!(doctor["structuredContent"]["ok"] == false)
    );

    // There is no tool for a write the product refuses.
    let reply = agent.ask(10, "tools/call", json!({ "name": "write_memory" }));
    assert_eq!(reply["error"]["code"], -32602);

    // Another revision is refused with the list of supported ones.
    agent.send(
        &json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list", "params": { "_meta": {
        "io.modelcontextprotocol/protocolVersion": "2031-01-01",
        "io.modelcontextprotocol/clientCapabilities": {},
    } } }),
    );
    let refused = agent.next();
    assert_eq!(refused["id"], 11);
    assert_eq!(refused["error"]["code"], -32022);
    assert_eq!(refused["error"]["data"]["requested"], "2031-01-01");
    assert_eq!(refused["error"]["data"]["supported"][0], PROTOCOL);

    // A line that is not JSON gets a parse error and the server carries on.
    writeln!(agent.input.as_mut().unwrap(), "not json").unwrap();
    assert_eq!(agent.next()["error"]["code"], -32700);
    assert_eq!(
        agent.ask(12, "ping", json!({}))["result"]["resultType"],
        "complete"
    );

    // The reads left nothing behind. The refused export opened the session
    // the way every writer does, which is what leaves the lock file. Read
    // before finishing: the agent's sessions directory, which holds this
    // session, is removed when it finishes.
    let mut names: Vec<_> = fs::read_dir(&session)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["game.gb", "keeps", "session.json", "writer.lock"]);
    agent.finish();
}

#[test]
fn an_earlier_client_still_gets_through_its_handshake() {
    let mut agent = Agent::start();
    agent.send(
        &json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25",
        "capabilities": {},
        "clientInfo": { "name": "earlier", "version": "1" },
    } }),
    );
    let reply = agent.next();
    assert_eq!(reply["result"]["protocolVersion"], "2025-11-25");
    assert!(reply["result"]["capabilities"]["tools"].is_object());
    agent.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    agent.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    let listed = agent.next();
    assert_eq!(listed["id"], 1, "the notification got no reply");
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 12);
    agent.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "reach", "arguments": { "session": "s" } } }));
    let refused = agent.next();
    assert_eq!(refused["result"]["isError"], true);
    agent.finish();

    // A client of both eras that opens with a handshake naming the current
    // revision is offered the newest handshake revision.
    let mut agent = Agent::start();
    agent.send(
        &json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": PROTOCOL, "capabilities": {},
        "clientInfo": { "name": "both", "version": "1" },
    } }),
    );
    assert_eq!(agent.next()["result"]["protocolVersion"], "2025-11-25");
    agent.finish();
}

#[test]
fn a_request_with_no_revision_and_no_handshake_is_told_what_is_spoken() {
    let mut agent = Agent::start();
    agent.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    let reply = agent.next();
    assert_eq!(reply["error"]["code"], -32602);
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(PROTOCOL) && message.contains("2025-11-25"),
        "{message}"
    );
    agent.finish();
}

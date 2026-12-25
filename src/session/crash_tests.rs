//! Power cuts at every point while the session store writes.
//!
//! The scenario runs the real store on a real directory while `durable`
//! records each file operation. From that log this rebuilds the disk states
//! POSIX allows after a power cut at any point, writes each one out, and lets
//! `Session::open` and the loaders judge it.
//!
//! The model is the strict one. A flushed file keeps its contents, but its
//! name survives for certain only once its directory is flushed. Until then
//! any subset of the creations and renames may have reached the disk, in any
//! combination, and a file that was not flushed may be empty, zeros, cut
//! short, or whole. It says nothing about bugs in a real filesystem, a drive
//! that ignores flushes, damage to data already flushed, or Windows.

use super::{
    Session, branch, branch_revision,
    durable::record::{self, Op},
    evidence::Way,
    finds::{self, Find, Kind, State},
    hunts::{self, Asked, Branch, Engine, Plan},
    keep, prepare,
    starter_result::{self, StarterCandidateParams, StarterResultReceipt},
    store,
    tests::{claim, crystal_save},
};
use crate::game::{self, Dvs, Game, Platform};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

const ENGINE: &str = "engine-a";
const STARTER: (u8, [u8; 2]) = (155, [0x93, 0x4b]);
const WILD: (u8, [u8; 2]) = (16, [0x28, 0x54]);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("pokebrute-crash-{}", store::unique_name().unwrap()));
        fs::create_dir(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Something the store reported as done. Paths are relative to the scratch
/// directory, because each state is judged in a directory of its own.
#[derive(Clone, Debug)]
enum Ack {
    Session(PathBuf),
    Revision(PathBuf, u64, Vec<u8>),
    Checkpoint(PathBuf, String),
    Export(PathBuf, Vec<u8>),
    Keep(PathBuf, keep::KeepRecord),
    Starter(PathBuf, StarterResultReceipt),
    /// A hunt's plan in the player's session, before a worker starts.
    Plan(PathBuf, Box<Plan>),
    /// An encounter whose checkpoint is on disk, in a worker's branch or in
    /// the player's session. The path is the player's session.
    Met(PathBuf, u8, Dvs),
    /// Its record was read back from the player's session.
    Found(PathBuf, Box<Find>),
    State(PathBuf, String, State),
}

/// A recorded run: the operations, and what was acknowledged after how many.
struct Run {
    base: PathBuf,
    ops: Vec<Op>,
    acks: Vec<(usize, Ack)>,
    /// The operations each `Session::open` made, and on which session.
    opens: Vec<(Range<usize>, PathBuf)>,
}

/// Runs the store on `live/` and notes each acknowledgment as it comes.
struct Recorder {
    live: PathBuf,
    acks: Vec<(usize, Ack)>,
    opens: Vec<(Range<usize>, PathBuf)>,
}

impl Recorder {
    fn new(scratch: &Scratch) -> Self {
        let live = scratch.0.join("live");
        fs::create_dir(&live).unwrap();
        record::start();
        Self {
            live,
            acks: Vec::new(),
            opens: Vec::new(),
        }
    }

    fn ack(&mut self, ack: Ack) {
        self.acks.push((record::len(), ack));
    }

    fn relative(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.live).unwrap().into()
    }

    /// A session imported from a save, in a sessions folder that is new too.
    fn prepare(&mut self, scratch: &Scratch) -> PathBuf {
        let (rom, save) = (scratch.0.join("rom.gb"), scratch.0.join("import.sav"));
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        fs::write(&save, crystal_save(&[STARTER])).unwrap();
        prepare(&rom, Some(&save), &self.live.join("data/sessions")).unwrap()
    }

    fn open(&mut self, directory: &Path) -> Session {
        let before = record::len();
        let session = Session::open(directory).unwrap();
        self.opens.push((before..record::len(), directory.into()));
        session
    }

    fn persist(&mut self, session: &mut Session, save: &[u8]) {
        let sequence = session.persist(save).unwrap();
        self.ack(Ack::Revision(
            self.relative(&session.directory),
            sequence,
            save.into(),
        ));
    }

    fn finish(self) -> Run {
        Run {
            base: self.live,
            ops: record::stop(),
            acks: self.acks,
            opens: self.opens,
        }
    }
}

fn receipt(attempts: u64) -> StarterResultReceipt {
    StarterResultReceipt::from_params(StarterCandidateParams {
        session_id: "child",
        parent_session: "parent",
        candidate_checkpoint: "checkpoint-1",
        branch_session: None,
        game: Game::Crystal,
        engine: ENGINE,
        goal: "perfect",
        delay: 42,
        dvs: Dvs::from_packed(STARTER.1),
        attempts,
        readable_attempts: attempts,
        save_revision: 1,
    })
}

/// Every kind of durable write the store makes, once, through its real code.
fn everything(scratch: &Scratch) -> Run {
    let mut run = Recorder::new(scratch);
    let parent = run.prepare(scratch);
    run.ack(Ack::Session(run.relative(&parent)));
    let mut session = run.open(&parent);
    run.persist(&mut session, &crystal_save(&[STARTER, (19, [0x11, 0x22])]));
    let caught = crystal_save(&[STARTER, WILD]);
    run.persist(&mut session, &caught);

    let (path, record) = session.seal_keep(&claim(WILD.0, WILD.1, 1)).unwrap();
    run.ack(Ack::Keep(run.relative(&path), record));
    let export = session.export(&caught).unwrap();
    run.ack(Ack::Export(run.relative(&export), caught.clone()));

    let mut state = vec![7; Platform::GameBoy.state_bytes()];
    state[..4].copy_from_slice(&Platform::GameBoy.state_magic().to_le_bytes());
    let id = session
        .checkpoint(ENGINE, 99, "found", &state, &caught)
        .unwrap();
    run.ack(Ack::Checkpoint(run.relative(&parent), id.clone()));

    // The second receipt replaces the first.
    for attempts in [1, 2] {
        session.save_starter_result(&receipt(attempts)).unwrap();
        run.ack(Ack::Starter(run.relative(&parent), receipt(attempts)));
    }

    let (child, copy) = branch(&parent, &id, parent.parent().unwrap()).unwrap();
    run.ack(Ack::Session(run.relative(&child)));
    run.ack(Ack::Checkpoint(run.relative(&child), copy));
    let mut branched = run.open(&child);
    run.persist(&mut branched, &crystal_save(&[STARTER, WILD, WILD]));
    run.finish()
}

/// A hunt with two workers that both find something: everything it writes,
/// through its real code, up to the player's decision.
fn a_hunt(scratch: &Scratch) -> Run {
    let mut run = Recorder::new(scratch);
    let parent = run.prepare(scratch);
    let home = run.relative(&parent);
    run.ack(Ack::Session(home.clone()));
    let mut session = run.open(&parent);
    run.persist(&mut session, &crystal_save(&[STARTER, (19, [0x11, 0x22])]));

    let engine = Engine {
        name: ENGINE,
        abi: 1,
        sha256: "bridge",
    };
    let asked = Asked {
        method: "grass",
        map: "ROUTE_29",
        target: "perfect",
        pass_shinies: false,
        frames: 1000,
    };
    let plan = Plan::new(&session, &engine, &asked, &[0, 1], session.revision()).unwrap();
    let plan = plan.publish(&session).unwrap();
    run.ack(Ack::Plan(home.clone(), Box::new((*plan).clone())));

    let mut state = vec![7; Platform::GameBoy.state_bytes()];
    state[..4].copy_from_slice(&Platform::GameBoy.state_magic().to_le_bytes());
    let mut kept = Vec::new();
    for (worker, met) in [(0, WILD), (1, (19, [0xaa, 0xaa]))] {
        let branch =
            branch_revision(&session, &plan.seats[worker].branch, plan.base_revision).unwrap();
        let worker_session = run.open(&branch);
        let dvs = Dvs::from_packed(met.1);
        let id = worker_session
            .checkpoint(
                ENGINE,
                99,
                &finds::label(met.0, &dvs),
                &state,
                &session.save,
            )
            .unwrap();
        run.ack(Ack::Met(home.clone(), met.0, dvs));
        // The second worker's run ends here, before its record.
        if worker == 0 {
            let find = Find {
                schema_version: finds::SCHEMA,
                session_id: plan.seats[0].branch.clone(),
                game_id: plan.game_id.clone(),
                rom_sha256: plan.rom_sha256.clone(),
                checkpoint: id.clone(),
                delay: None,
                hunt: plan.id.clone(),
                worker: 0,
                wait: 0,
                base_revision: plan.base_revision,
                base_save_sha256: plan.base_save_sha256.clone(),
                frame: 90,
                kind: Kind::Match,
                method: plan.method.clone(),
                map: plan.map.clone(),
                target: plan.target.clone(),
                frames: plan.frames,
                species_index: met.0,
                level: Some(3),
                shiny: false,
                dvs,
                held_item: None,
                memory_sha256: None,
                origin: None,
            };
            let way = Way {
                start: session.newest_save().to_vec(),
                inputs: crate::proof::Inputs::decode("0:90 1:9").unwrap(),
            };
            finds::record(&branch, &find, Some(&way)).unwrap();
            let worker = Branch {
                folder: &branch,
                plan: &plan,
                worker,
            };
            let home_copy = hunts::import(&parent, &worker, &id).unwrap();
            run.ack(Ack::Found(home.clone(), Box::new(home_copy.find().clone())));
        }
        drop(worker_session);
        let worker = Branch {
            folder: &branch,
            plan: &plan,
            worker,
        };
        let settled = hunts::settle(&parent, &worker).unwrap().finds;
        assert!(!branch.exists() && settled.len() == 1);
        run.ack(Ack::Found(
            home.clone(),
            Box::new(settled[0].find().clone()),
        ));
        kept.push(settled[0].find().checkpoint.clone());
    }
    finds::set_aside(&parent, &kept[1]).unwrap();
    run.ack(Ack::State(home.clone(), kept[1].clone(), State::SetAside));

    // The first is caught, and the other one is caught after going back.
    let base = session.newest_save().to_vec();
    let caught = |session: &mut Session, run: &mut Recorder, which: usize, met| {
        let save = crystal_save(&[STARTER, (19, [0x11, 0x22]), met]);
        finds::intend(&parent, &kept[which], session.revision()).unwrap();
        run.persist(session, &save);
        let revision = session.revision();
        finds::caught(&parent, &kept[which], revision).unwrap();
        let state = State::Caught { revision };
        run.ack(Ack::State(home.clone(), kept[which].clone(), state));
    };
    caught(&mut session, &mut run, 0, WILD);
    session.go_back(1, &base).unwrap();
    caught(&mut session, &mut run, 1, (19, [0xaa, 0xaa]));
    run.finish()
}

/// What a crash left at one path: a directory, or a file and its contents.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Directory,
    File(Rc<[u8]>),
}
type Tree = BTreeMap<PathBuf, Node>;
/// What a power cut leaves of contents that were not flushed.
type Torn = fn(&Rc<[u8]>) -> Rc<[u8]>;

struct Inode {
    directory: bool,
    data: Rc<[u8]>,
    flushed: bool,
}

/// A change to one directory: `from` goes away, `to` appears, or both.
struct Entry {
    directory: usize,
    from: Option<String>,
    to: Option<(String, usize)>,
}

/// The disk as POSIX describes it. Inode 0 is the base directory, which the
/// scenario did not create and which is durable.
struct Disk {
    inodes: Vec<Inode>,
    /// Where each inode is now, for a machine that stays up.
    paths: BTreeMap<PathBuf, usize>,
    entries: Vec<Entry>,
    durable: BTreeSet<usize>,
}

/// More changes than this waiting on one flush and the states are sampled.
const EXHAUSTIVE: usize = 10;

impl Disk {
    fn new(base: &Path) -> Self {
        Self {
            inodes: vec![Inode {
                directory: true,
                data: Rc::from([]),
                flushed: true,
            }],
            paths: BTreeMap::from([(base.into(), 0)]),
            entries: Vec::new(),
            durable: BTreeSet::new(),
        }
    }

    fn enter(&mut self, from: Option<&Path>, to: &Path, inode: usize) {
        let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
        self.entries.push(Entry {
            directory: self.paths[to.parent().unwrap()],
            from: from.map(name),
            to: Some((name(to), inode)),
        });
    }

    fn create(&mut self, path: &Path, directory: bool) {
        let inode = self.inodes.len();
        self.inodes.push(Inode {
            directory,
            data: Rc::from([]),
            flushed: false,
        });
        self.enter(None, path, inode);
        self.paths.insert(path.into(), inode);
    }

    fn apply(&mut self, op: &Op) {
        match op {
            Op::CreateDir(path) => self.create(path, true),
            Op::Create(path) => self.create(path, false),
            Op::Data(path, bytes) => {
                let inode = self.paths[path];
                self.inodes[inode].data = Rc::clone(bytes);
                self.inodes[inode].flushed = false;
            }
            Op::SyncFile(path) => {
                let inode = self.paths[path];
                self.inodes[inode].flushed = true;
            }
            Op::SyncDir(path) => {
                // The base's own parent is outside the model.
                if let Some(&directory) = self.paths.get(path) {
                    self.durable.extend(
                        (0..self.entries.len())
                            .filter(|&index| self.entries[index].directory == directory),
                    );
                }
            }
            Op::Remove(path) => {
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                self.entries.push(Entry {
                    directory: self.paths[path.parent().unwrap()],
                    from: Some(name),
                    to: None,
                });
                self.paths.retain(|known, _| !known.starts_with(path));
            }
            Op::Rename(from, to) => {
                assert_eq!(from.parent(), to.parent(), "a rename across directories");
                let inode = self.paths[from];
                self.enter(Some(from), to, inode);
                let moved: Vec<_> = self
                    .paths
                    .iter()
                    .filter(|(path, _)| path.starts_with(from))
                    .map(|(path, &inode)| (path.clone(), inode))
                    .collect();
                for (path, inode) in moved {
                    self.paths.remove(&path);
                    let rest = path.strip_prefix(from).unwrap();
                    let path = if rest.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(rest)
                    };
                    self.paths.insert(path, inode);
                }
            }
        }
    }

    /// The tree the disk holds when only these changes reached it. `torn`
    /// says what became of a file whose contents were not flushed.
    fn tree(&self, reached: &BTreeSet<usize>, torn: Torn) -> Tree {
        let mut children: BTreeMap<usize, BTreeMap<&str, usize>> = BTreeMap::new();
        for &index in reached {
            let entry = &self.entries[index];
            let names = children.entry(entry.directory).or_default();
            if let Some(from) = &entry.from {
                names.remove(from.as_str());
            }
            if let Some((name, inode)) = &entry.to {
                names.insert(name, *inode);
            }
        }
        let mut tree = Tree::new();
        let mut visit = vec![(0, PathBuf::new())];
        while let Some((directory, path)) = visit.pop() {
            for (name, &inode) in children.get(&directory).into_iter().flatten() {
                let path = path.join(name);
                let found = &self.inodes[inode];
                let node = if found.directory {
                    visit.push((inode, path.clone()));
                    Node::Directory
                } else if found.flushed {
                    Node::File(Rc::clone(&found.data))
                } else {
                    Node::File(torn(&found.data))
                };
                tree.insert(path, node);
            }
        }
        tree
    }

    /// Every tree a power cut now could leave. Returns whether that is all
    /// of them, or a sample because too many changes wait on a flush.
    fn crash(&self, trees: &mut BTreeSet<Tree>) -> bool {
        let waiting: Vec<usize> = (0..self.entries.len())
            .filter(|index| !self.durable.contains(index))
            .collect();
        let count = waiting.len();
        let exhaustive = count <= EXHAUSTIVE;
        let subsets: Vec<Vec<usize>> = if exhaustive {
            (0..1usize << count)
                .map(|bits| {
                    (0..count)
                        .filter(|index| bits & (1 << index) != 0)
                        .map(|index| waiting[index])
                        .collect()
                })
                .collect()
        } else {
            // None, each prefix, and all but one.
            (0..=count)
                .map(|length| waiting[..length].to_vec())
                .chain((0..count).map(|missing| {
                    let mut rest = waiting.clone();
                    rest.remove(missing);
                    rest
                }))
                .collect()
        };
        for subset in subsets {
            let mut reached = self.durable.clone();
            reached.extend(subset);
            let torn: [Torn; 4] = [
                Rc::clone,
                |_| Rc::from([]),
                |data| vec![0; data.len()].into(),
                |data| data[..data.len() / 2].into(),
            ];
            trees.extend(torn.map(|torn| self.tree(&reached, torn)));
        }
        exhaustive
    }
}

fn write_out(tree: &Tree, root: &Path) {
    fs::create_dir(root).unwrap();
    // A directory sorts before what is in it.
    for (path, node) in tree {
        match node {
            Node::Directory => fs::create_dir(root.join(path)).unwrap(),
            Node::File(bytes) => fs::write(root.join(path), bytes).unwrap(),
        }
    }
}

/// The names in a directory that readers treat as published.
fn published(directory: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with(".pending-"))
        .collect()
}

/// Judge one state with the code that opens it for a player. `acks` is what
/// had been acknowledged, and `all` what the whole run goes on to write.
fn judge(root: &Path, acks: &[(usize, Ack)], all: &[(usize, Ack)]) -> Result<(), String> {
    // The next hunt first brings home what an earlier one left, as the
    // command does. After that every find that was ever on disk is listed.
    let homes: BTreeSet<&PathBuf> = acks
        .iter()
        .filter_map(|(_, ack)| match ack {
            Ack::Plan(home, _) => Some(home),
            _ => None,
        })
        .collect();
    for home in homes {
        let home = root.join(home);
        let open = Session::open(&home).map_err(|error| error.to_string())?;
        let recovered = hunts::recover(&open).map_err(|error| format!("recovery: {error}"))?;
        if !recovered.branches.is_empty() || !recovered.unreadable.is_empty() {
            return Err("a worker's branch is not settled".into());
        }
        finds::reconcile(&home).map_err(|error| format!("the finds: {error}"))?;
        drop(open);
    }
    let find = |home: &PathBuf, wanted: &dyn Fn(&Find) -> bool| {
        finds::list(&root.join(home))
            .map_err(|error| format!("the finds do not list: {error}"))?
            .into_iter()
            .find(|entry| wanted(&entry.find) && entry.trouble.is_none())
            .ok_or_else(|| "a find is lost".to_owned())
    };
    let mut sessions = BTreeMap::new();
    // Every session that can be seen opens. One without a manifest was
    // never acknowledged, and is not a session.
    for name in published(&root.join("data/sessions")) {
        let path = Path::new("data/sessions").join(name);
        if root.join(&path).join("session.json").exists() {
            let session = Session::open(&root.join(&path))
                .map_err(|error| format!("a visible session does not open: {error}"))?;
            sessions.insert(path, session);
        }
    }
    let session = |path: &Path| {
        sessions
            .get(path)
            .ok_or_else(|| "an acknowledged session is gone".to_owned())
    };

    // What was acknowledged is there and is what was written.
    for (index, (_, ack)) in acks.iter().enumerate() {
        match ack {
            Ack::Session(path) => {
                session(path)?;
            }
            Ack::Revision(path, sequence, bytes) => {
                let session = session(path)?;
                let kept = session
                    .store
                    .revision(*sequence)
                    .map_err(|error| format!("acknowledged revision {sequence}: {error}"))?;
                if &kept.1 != bytes || session.revision() < *sequence {
                    return Err(format!("acknowledged revision {sequence} is not offered"));
                }
            }
            Ack::Checkpoint(path, id) => {
                session(path)?
                    .load_checkpoint(id, ENGINE)
                    .map_err(|error| format!("an acknowledged checkpoint: {error}"))?;
            }
            Ack::Plan(path, plan) => {
                let kept = hunts::load_plan(&root.join(path), &plan.id);
                if kept.ok().as_ref() != Some(plan) {
                    return Err("a hunt's plan is lost".into());
                }
            }
            Ack::Met(path, species, dvs) => {
                find(path, &|find| {
                    find.species_index == *species && find.dvs == *dvs
                })?;
            }
            Ack::Found(path, record) => {
                find(path, &|find| find == &**record)?;
            }
            Ack::State(path, id, state) => {
                let kept = find(path, &|find| &find.checkpoint == id)?;
                // It, or a later decision about the same find.
                let later = all[index..].iter().any(|(_, ack)| {
                    matches!(ack, Ack::State(_, other, later) if other == id && *later == kept.state)
                });
                if !later && kept.state != *state {
                    return Err("a find's state is lost".into());
                }
            }
            Ack::Export(path, bytes) => {
                if fs::read(root.join(path)).ok().as_ref() != Some(bytes) {
                    return Err("an acknowledged export is lost".into());
                }
            }
            Ack::Keep(path, record) => {
                let kept = fs::read(root.join(path))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<keep::KeepRecord>(&bytes).ok());
                if kept.as_ref() != Some(record) {
                    return Err("an acknowledged keep is lost".into());
                }
            }
            Ack::Starter(path, receipt) => {
                let kept = session(path)?
                    .load_starter_result()
                    .map_err(|error| format!("an acknowledged starter receipt: {error}"))?;
                // It, or the one that was being written after it.
                let later = all[index..].iter().any(
                    |(_, ack)| matches!(ack, Ack::Starter(_, later) if Some(later) == kept.as_ref()),
                );
                if !later || kept.is_some_and(|kept| kept.attempts < receipt.attempts) {
                    return Err("an acknowledged starter receipt is lost".into());
                }
            }
        }
    }

    // Whatever else is in place is whole, though nobody was told of it yet.
    for (path, session) in &mut sessions {
        let whole = |what: &str, ok: bool| {
            ok.then_some(())
                .ok_or(format!("{what} is in place but not valid"))
        };
        let directory = session.directory.clone();
        for name in published(&directory.join("revisions")) {
            let sequence = name.strip_prefix("revision-").unwrap().parse().unwrap();
            whole("a revision", session.store.revision(sequence).is_ok())?;
        }
        for id in published(&directory.join("checkpoints")) {
            whole("a checkpoint", session.load_checkpoint(&id, ENGINE).is_ok())?;
        }
        for name in published(&directory.join("exports")) {
            let export = directory.join("exports").join(name);
            let save = fs::read(export.join("save.sav")).unwrap_or_default();
            let receipt = fs::read(export.join("receipt.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .unwrap_or_default();
            whole(
                "an export",
                receipt["save"]["sha256"] == game::sha256(&save).as_str(),
            )?;
        }
        for name in published(&directory.join("keeps")) {
            let record = fs::read(directory.join("keeps").join(name).join("keep.json"));
            whole(
                "a keep",
                record
                    .is_ok_and(|bytes| serde_json::from_slice::<keep::KeepRecord>(&bytes).is_ok()),
            )?;
        }
        whole("a starter receipt", session.load_starter_result().is_ok())?;

        // Play goes on: at most a notice to accept, and then the next save.
        session
            .acknowledge_recovery_on_disk()
            .map_err(|error| format!("recovery is not accepted: {error}"))?;
        let head = session.revision();
        let next = crystal_save(&[STARTER, (21, [0x55, 0x55])]);
        match session.persist(&next) {
            Ok(sequence) if sequence > head => {}
            other => return Err(format!("{} cannot save again: {other:?}", path.display())),
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
struct Verdict {
    states: usize,
    sampled: bool,
    /// Each kind of loss, and the first operation a power cut after it hits.
    lost: BTreeMap<String, usize>,
}

/// Cut the power after every operation of a run and judge what is left.
fn replay(scratch: &Scratch, run: &Run) -> Verdict {
    search(scratch, run, 0, false)
}

/// Judge the power cuts after operation `from` and later. With `any`, one
/// loss is enough and the search stops there.
fn search(scratch: &Scratch, run: &Run, from: usize, any: bool) -> Verdict {
    // Each state stands in for what the run wrote. With that still there, a
    // session would be a copy of the one its hunts' plans name.
    let away = scratch.0.join("written");
    fs::rename(&run.base, &away).unwrap();
    let verdict = judge_all(scratch, run, from, any);
    fs::rename(&away, &run.base).unwrap();
    verdict
}

fn judge_all(scratch: &Scratch, run: &Run, from: usize, any: bool) -> Verdict {
    let mut verdict = Verdict::default();
    let mut disk = Disk::new(&run.base);
    let mut judged = BTreeSet::new();
    let root = scratch.0.join("state");
    for cut in 0..=run.ops.len() {
        if cut > 0 {
            disk.apply(&run.ops[cut - 1]);
        }
        if cut < from {
            continue;
        }
        let told = run.acks.iter().take_while(|(after, _)| *after <= cut);
        let acks = &run.acks[..told.count()];
        let mut trees = BTreeSet::new();
        verdict.sampled |= !disk.crash(&mut trees);
        for tree in trees {
            if !judged.insert((acks.len(), tree.clone())) {
                continue;
            }
            verdict.states += 1;
            write_out(&tree, &root);
            let judgment = judge(&root, acks, &run.acks);
            fs::remove_dir_all(&root).unwrap();
            if let Err(loss) = judgment {
                verdict.lost.entry(loss).or_insert(cut);
                if any {
                    return verdict;
                }
            }
        }
    }
    verdict
}

/// The run without the operations `drop` picks: what the disk would have been
/// told had the code not made them.
fn without(run: &Run, drop: impl Fn(usize, &Op) -> bool) -> Run {
    let dropped = |index: usize| drop(index, &run.ops[index]);
    Run {
        base: run.base.clone(),
        opens: Vec::new(),
        ops: (0..run.ops.len())
            .filter(|&index| !dropped(index))
            .map(|index| run.ops[index].clone())
            .collect(),
        acks: run
            .acks
            .iter()
            .map(|(after, ack)| {
                let earlier = (0..*after).filter(|&index| dropped(index)).count();
                (after - earlier, ack.clone())
            })
            .collect(),
    }
}

/// Whether the same directory is flushed again, or was before, with nothing
/// new in it and nothing acknowledged between: one of the two is enough.
fn flushed_twice(run: &Run, index: usize, directory: &Path) -> bool {
    let quiet = |first: usize, second: usize| {
        !run.acks
            .iter()
            .any(|(after, _)| (first + 1..=second).contains(after))
            && !run.ops[first..second].iter().any(|op| match op {
                Op::CreateDir(path) | Op::Create(path) | Op::Rename(_, path) | Op::Remove(path) => {
                    path.parent() == Some(directory)
                }
                _ => false,
            })
    };
    run.ops.iter().enumerate().any(|(other, op)| {
        other != index
            && matches!(op, Op::SyncDir(path) if path == directory)
            && quiet(index.min(other), index.max(other))
    })
}

/// The files on disk under `root`, without the lock, which holds nothing.
fn read_tree(root: &Path) -> Tree {
    let mut tree = Tree::new();
    let mut visit = vec![root.to_path_buf()];
    while let Some(directory) = visit.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let node = if path.is_dir() {
                visit.push(path.clone());
                Node::Directory
            } else if path.ends_with("writer.lock") {
                continue;
            } else {
                Node::File(fs::read(&path).unwrap().into())
            };
            tree.insert(path.strip_prefix(root).unwrap().into(), node);
        }
    }
    tree
}

#[test]
fn a_power_cut_at_any_point_keeps_every_acknowledged_artifact() {
    let scratch = Scratch::new();
    let run = everything(&scratch);

    // The log accounts for everything on disk, so no write escaped it.
    let mut disk = Disk::new(&run.base);
    for op in &run.ops {
        disk.apply(op);
    }
    let all = (0..disk.entries.len()).collect();
    assert_eq!(disk.tree(&all, Rc::clone), read_tree(&run.base));

    let verdict = replay(&scratch, &run);
    assert!(verdict.lost.is_empty(), "{verdict:#?}");
    // Every state the model allows was judged, and there were many.
    assert!(!verdict.sampled && verdict.states > 100, "{verdict:#?}");
}

/// The same for a hunt with workers: its plan, two finds, their copies, the
/// removal of the branches, and the decisions.
#[test]
fn a_power_cut_at_any_point_of_a_hunt_keeps_every_find() {
    let scratch = Scratch::new();
    let run = a_hunt(&scratch);
    let mut disk = Disk::new(&run.base);
    for op in &run.ops {
        disk.apply(op);
    }
    let all = (0..disk.entries.len()).collect();
    assert_eq!(disk.tree(&all, Rc::clone), read_tree(&run.base));

    let verdict = replay(&scratch, &run);
    assert!(verdict.lost.is_empty(), "{verdict:#?}");
    assert!(!verdict.sampled && verdict.states > 100, "{verdict:#?}");
}

/// Its control. Each kind of file it writes loses something when its flush
/// is left out, and so does a branch that is removed before its copy holds.
#[test]
fn leaving_out_a_flush_of_a_hunt_loses_something() {
    let scratch = Scratch::new();
    let run = a_hunt(&scratch);
    let within = |path: &Path, folder: &str| {
        path.strip_prefix(&run.base)
            .is_ok_and(|path| path.components().any(|part| part.as_os_str() == folder))
    };
    for folder in ["hunts", "finds", "checkpoints"] {
        for files in [true, false] {
            let dropped = |op: &Op| match op {
                Op::SyncFile(path) => files && within(path, folder),
                Op::SyncDir(path) => !files && within(path, folder),
                _ => false,
            };
            let missing = without(&run, |_, op| dropped(op));
            // Up to there it is the run the test above judges.
            let from = run.ops.iter().position(dropped).unwrap();
            let lost = !search(&scratch, &missing, from, true).lost.is_empty();
            assert!(lost, "{folder}, files: {files}");
        }
    }
    // The branch goes first and the copy after it.
    let aside = |path: &Path| {
        let name = path.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| name.starts_with("removing-"))
    };
    let first = run
        .ops
        .iter()
        .position(|op| matches!(op, Op::Rename(_, to) if aside(to)))
        .unwrap();
    let last = run
        .ops
        .iter()
        .position(|op| matches!(op, Op::Remove(path) if aside(path)))
        .unwrap();
    let met = run
        .acks
        .iter()
        .find(|(_, ack)| matches!(ack, Ack::Met(..)))
        .unwrap()
        .0;
    let removed: Vec<Op> = run.ops[first..=last + 1]
        .iter()
        .filter(|op| match op {
            Op::Rename(_, to) => aside(to),
            Op::Remove(path) => aside(path) || path.parent().is_some_and(aside),
            Op::SyncDir(path) => aside(path) || path.ends_with("sessions"),
            _ => false,
        })
        .cloned()
        .collect();
    let mut early = Run {
        base: run.base.clone(),
        ops: run.ops[..met].to_vec(),
        acks: run.acks.clone(),
        opens: Vec::new(),
    };
    // Nothing writes to the branch after this.
    early.ops.extend(removed);
    early.acks.retain(|(after, _)| *after <= met);
    assert!(!search(&scratch, &early, met, true).lost.is_empty());
}

/// The control: the same judge finds the loss when a flush is left out, so
/// the test above can fail.
#[test]
fn leaving_out_a_flush_loses_something() {
    let scratch = Scratch::new();
    let run = everything(&scratch);
    let lost = |run: &Run, from| !search(&scratch, run, from, true).lost.is_empty();
    assert!(lost(
        &without(&run, |_, op| matches!(op, Op::SyncDir(_))),
        0
    ));
    assert!(lost(
        &without(&run, |_, op| matches!(op, Op::SyncFile(_))),
        0
    ));

    // Then one at a time. A power cut before the missing flush is one the
    // whole run already had.
    let mut needed = 0;
    for (index, op) in run.ops.iter().enumerate() {
        let spare = match op {
            Op::SyncFile(_) => false,
            Op::SyncDir(path) => {
                // Opening flushes what a killed program may have left. This
                // run has no such kill; the next test does.
                let repair = run
                    .opens
                    .iter()
                    .any(|(during, session)| during.contains(&index) && path != session);
                repair || flushed_twice(&run, index, path)
            }
            _ => continue,
        };
        if !spare {
            let missing = without(&run, |other, _| other == index);
            assert!(lost(&missing, index), "not needed: {index} {op:?}");
            needed += 1;
        }
    }
    assert!(needed > 30, "{needed}");
}

/// A program killed between a rename and its flush leaves an entry that reads
/// back but is not durable. The next open flushes it before play goes on.
#[test]
fn a_kill_before_a_flush_is_made_good_on_the_next_open() {
    let scratch = Scratch::new();
    let mut recorder = Recorder::new(&scratch);
    let directory = recorder.prepare(&scratch);
    // Killed once the manifest is in place: nothing after that was flushed.
    let killed = record::len();
    let mut session = Session::open(&directory).unwrap();
    recorder.ack(Ack::Session(recorder.relative(&directory)));
    let first = crystal_save(&[STARTER, WILD]);
    session.persist(&first).unwrap();
    drop(session);
    // Killed again, between the revision's rename and its flush.
    let killed_again = record::len();
    let mut session = Session::open(&directory).unwrap();
    assert_eq!(session.revision(), 1);
    recorder.ack(Ack::Revision(recorder.relative(&directory), 1, first));
    recorder.persist(&mut session, &crystal_save(&[STARTER, WILD, WILD]));
    let run = recorder.finish();

    let after_rename = |end: usize| {
        let rename = run.ops[..end]
            .iter()
            .rposition(|op| matches!(op, Op::Rename(..)))
            .unwrap();
        rename + 1..end
    };
    let (first, second) = (after_rename(killed), after_rename(killed_again));
    assert!(!first.is_empty() && !second.is_empty());
    let run = without(&run, |index, _| {
        first.contains(&index) || second.contains(&index)
    });
    let verdict = replay(&scratch, &run);
    assert!(verdict.lost.is_empty(), "{verdict:#?}");
    assert!(!verdict.sampled);
}

#[test]
fn an_accepted_recovery_is_remembered_until_something_new_is_found() {
    let scratch = Scratch::new();
    let mut recorder = Recorder::new(&scratch);
    let directory = recorder.prepare(&scratch);
    record::stop();
    let first = crystal_save(&[STARTER, WILD]);
    Session::open(&directory).unwrap().persist(&first).unwrap();
    let unfinished = directory.join("revisions/.pending-cut");
    fs::create_dir(&unfinished).unwrap();
    fs::write(unfinished.join("save.sav"), b"partial").unwrap();

    // Looking changes nothing, and accepting it in memory is for one open.
    let mut session = Session::open(&directory).unwrap();
    assert_eq!(session.recovery_entries().len(), 1);
    assert_eq!(session.recovery_entries()[0].entry, ".pending-cut");
    session.acknowledge_recovery();
    drop(session);
    let mut session = Session::open(&directory).unwrap();
    assert!(session.recovery().is_some());
    assert!(
        session
            .persist(&crystal_save(&[STARTER, WILD, WILD]))
            .is_err()
    );

    session.acknowledge_recovery_on_disk().unwrap();
    assert!(session.recovery().is_none());
    drop(session);
    let mut session = Session::open(&directory).unwrap();
    assert!(session.recovery().is_none());
    assert_eq!((session.revision(), &session.save), (1, &first));
    assert_eq!(fs::read(unfinished.join("save.sav")).unwrap(), b"partial");
    assert_eq!(
        session
            .persist(&crystal_save(&[STARTER, WILD, WILD]))
            .unwrap(),
        2
    );
    drop(session);

    // Damage found later raises the notice again, for that entry alone.
    fs::write(
        directory.join("revisions/revision-00000000000000000002/save.sav"),
        b"damaged",
    )
    .unwrap();
    let mut session = Session::open(&directory).unwrap();
    assert_eq!(session.revision(), 1);
    assert_eq!(session.recovery_entries().len(), 1);
    assert_eq!(
        session.recovery_entries()[0].entry,
        "revision-00000000000000000002"
    );
    session.acknowledge_recovery_on_disk().unwrap();
    drop(session);
    assert!(Session::open(&directory).unwrap().recovery().is_none());

    // A record that does not read acknowledges nothing and hides no save.
    fs::write(directory.join("recovery-acknowledged.json"), b"{").unwrap();
    let session = Session::open(&directory).unwrap();
    assert!(session.recovery().is_some());
    assert_eq!(session.save, first);
    assert_eq!(starter_result::load(&directory).unwrap(), None);
}

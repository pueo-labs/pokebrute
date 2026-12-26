//! Handback on the generated probe ROM and the worker ownership path.
//!
//! Real game files stay out. Search workers need a commercial session, so the
//! load figure uses extra probe workers and is a receipt, not a pass/fail budget.

use pokebrute::{
    client::Client,
    control::{Control, Owner},
    game::observe::SNAPSHOT_BYTES,
    handoff::{
        Advice, Arrival, Candidate, PendingDecision, PolicyRole, admit_manual, consider,
        earns_default_control,
    },
    probe,
    protocol::{Command, Segment},
    routine,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

fn native_backend() -> PathBuf {
    if let Some(path) = std::env::var_os("POKEBRUTE_BACKEND") {
        return PathBuf::from(path);
    }
    let directory = if cfg!(windows) {
        "build/native/Release"
    } else {
        "build/native"
    };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(directory)
        .join(format!(
            "{}pokebrute_runtime{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
}

fn executable() -> &'static str {
    env!("CARGO_BIN_EXE_pokebrute")
}

/// Select, bit 2 of the probe latch. `routine` does not export this mask.
const SELECT: u8 = 4;

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

struct Probe {
    client: Client,
    control: Control,
}

impl Probe {
    fn boot(backend: &Path) -> Self {
        let mut client = Client::spawn_probe(Path::new(executable()), backend, true).unwrap();
        let mut control = Control::default();
        let reply = client
            .request(Command::Control {
                owner: Owner::Agent,
            })
            .unwrap();
        assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
        let epoch = control.transition(Owner::Agent);
        assert_eq!(reply.header.epoch, epoch);
        let mut probe = Self { client, control };
        let settled = probe.run(Owner::Agent, 0, probe::DOCTOR_FRAMES);
        assert!(settled.header.error.is_none(), "{:?}", settled.header.error);
        assert_eq!(latch(&settled.memory), (0, 0));
        probe
    }

    fn epoch(&self) -> u64 {
        self.control.epoch()
    }

    fn own(&mut self, owner: Owner) -> u64 {
        let reply = self.client.request(Command::Control { owner }).unwrap();
        assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
        let epoch = self.control.transition(owner);
        assert_eq!(reply.header.epoch, epoch);
        assert_eq!(reply.header.owner, owner);
        epoch
    }

    fn run(&mut self, owner: Owner, keys: u16, frames: u16) -> pokebrute::protocol::Reply {
        self.run_as(self.epoch(), owner, keys, frames)
    }

    fn run_as(
        &mut self,
        epoch: u64,
        owner: Owner,
        keys: u16,
        frames: u16,
    ) -> pokebrute::protocol::Reply {
        self.client
            .request(Command::Run {
                segments: vec![Segment { keys, frames }],
                epoch,
                owner,
                video: true,
                observe: true,
            })
            .unwrap()
    }

    fn handback(&mut self, requested_at: u64, now: u64) -> pokebrute::handoff::Handback {
        let handback = admit_manual(&mut self.control, requested_at, now);
        let reply = self
            .client
            .request(Command::Control {
                owner: Owner::Manual,
            })
            .unwrap();
        assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
        assert_eq!(reply.header.epoch, handback.epoch);
        assert_eq!(reply.header.owner, Owner::Manual);
        handback
    }

    fn checkpoint(&mut self) -> (String, u64) {
        let frame_before = self.run(Owner::Agent, 0, 2).header.frame;
        let saved = self
            .client
            .request(Command::Checkpoint {
                label: "paired".into(),
                epoch: self.epoch(),
                owner: Owner::Agent,
            })
            .unwrap();
        let id = saved
            .header
            .checkpoint
            .clone()
            .unwrap_or_else(|| panic!("{:?}", saved.header.error));
        (id, frame_before)
    }

    fn restore(&mut self, id: &str) -> u64 {
        let reply = self
            .client
            .request(Command::Restore {
                checkpoint: id.to_string(),
                epoch: self.epoch(),
                owner: Owner::Agent,
                instead_of: None,
            })
            .unwrap();
        assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
        // Restore advances the worker epoch and keeps the same owner.
        let epoch = self.control.transition(Owner::Agent);
        assert_eq!(reply.header.epoch, epoch);
        assert_eq!(reply.header.owner, Owner::Agent);
        reply.header.frame
    }
}

fn latch(memory: &[u8]) -> (u8, u8) {
    assert_eq!(memory.len(), pokebrute::protocol::MEMORY_BYTES);
    (
        memory[probe::KEY_LATCH],
        memory[SNAPSHOT_BYTES + probe::KEY_LATCH],
    )
}

fn assert_keys(reply: &pokebrute::protocol::Reply, keys: u8) {
    assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
    assert_eq!(latch(&reply.memory), (keys, keys));
}

#[test]
fn handback_beats_a_delayed_policy_on_the_probe_rom() {
    let backend = native_backend();
    if !backend.is_file() {
        eprintln!(
            "skipping handback test because native bridge is not built: {}",
            backend.display()
        );
        return;
    }
    let mut probe = Probe::boot(&backend);
    let scripted = Advice {
        progress: 1,
        keys: u16::from(routine::UP),
    };
    let shadow = Advice {
        progress: 5,
        keys: u16::from(routine::A),
    };

    let (checkpoint, origin) = probe.checkpoint();
    let scripted_decision = consider(
        &PendingDecision {
            role: PolicyRole::Scripted,
            epoch: probe.epoch(),
            ready_at: 0,
            deadline: 1,
            advice: scripted,
        },
        0,
    );
    let shadow_decision = consider(
        &PendingDecision {
            role: PolicyRole::Shadow,
            epoch: probe.epoch(),
            ready_at: 0,
            deadline: 1,
            advice: shadow,
        },
        0,
    );
    assert_eq!(scripted_decision.arrival, Arrival::Ready);
    assert_eq!(scripted_decision.applied_keys, u16::from(routine::UP));
    assert_eq!(shadow_decision.offered_progress, 5);
    assert_eq!(shadow_decision.applied_keys, 0);
    let first = probe.run(Owner::Agent, scripted_decision.applied_keys, 8);
    assert_keys(&first, routine::UP);
    assert_eq!(first.header.frame, origin + 8);

    let restored = probe.restore(&checkpoint);
    assert_eq!(restored, origin);
    let second = probe.run(Owner::Agent, scripted_decision.applied_keys, 8);
    assert_keys(&second, routine::UP);
    assert_eq!(second.header.frame, first.header.frame);
    assert_eq!(second.memory, first.memory);

    let idle = probe.handback(30, 30);
    assert_eq!(idle.ticks, 0);
    let manual = probe.run(Owner::Manual, u16::from(routine::START), 4);
    assert_keys(&manual, routine::START);
    let released = probe.run(Owner::Manual, 0, 4);
    assert_keys(&released, 0);

    let inflight = probe.own(Owner::Agent);
    let (late_tx, late_rx) = mpsc::channel();
    thread::spawn(move || {
        thread::sleep(std::time::Duration::from_millis(40));
        late_tx.send(inflight).unwrap();
    });
    let outstanding = consider(
        &PendingDecision {
            role: PolicyRole::Shadow,
            epoch: inflight,
            ready_at: 80,
            deadline: 90,
            advice: shadow,
        },
        30,
    );
    assert_eq!(outstanding.arrival, Arrival::Outstanding);
    let during = probe.handback(30, 30);
    assert_eq!(during.ticks, 0);
    assert!(during.epoch > idle.epoch);
    let held = probe.run(Owner::Manual, u16::from(routine::B), 4);
    assert_keys(&held, routine::B);
    let frame_after_takeover = held.header.frame;
    let stale_epoch = late_rx.recv().unwrap();
    assert_eq!(stale_epoch, inflight);
    let rejected = probe.run_as(stale_epoch, Owner::Agent, u16::from(routine::A), 4);
    assert!(
        rejected
            .header
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Rejected stale")),
        "{:?}",
        rejected.header.error
    );
    assert_eq!(rejected.header.frame, frame_after_takeover);
    assert!(rejected.memory.is_empty());
    let after = probe.run(Owner::Manual, 0, 4);
    assert_keys(&after, 0);
    assert_eq!(after.header.frame, frame_after_takeover + 4);

    let late_epoch = probe.own(Owner::Agent);
    let late = consider(
        &PendingDecision {
            role: PolicyRole::Shadow,
            epoch: late_epoch,
            ready_at: 1,
            deadline: 2,
            advice: Advice {
                progress: 9,
                keys: u16::from(routine::LEFT),
            },
        },
        5,
    );
    assert_eq!(late.arrival, Arrival::Late);
    assert!(late.fallback);
    assert_eq!(late.applied_keys, 0);
    assert_eq!(late.offered_progress, 9);
    let late_handback = probe.handback(5, 5);
    assert_eq!(late_handback.ticks, 0);
    let fallback = Advice {
        progress: scripted.progress,
        keys: u16::from(routine::RIGHT),
    };
    let missed = probe.run_as(late_epoch, Owner::Agent, fallback.keys, 4);
    assert!(
        missed
            .header
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Rejected stale")),
        "{:?}",
        missed.header.error
    );
    let fresh = probe.run(Owner::Manual, u16::from(routine::DOWN), 4);
    assert_keys(&fresh, routine::DOWN);

    assert!(earns_default_control(
        idle.ticks,
        Candidate {
            offered_progress: scripted.progress,
            handback_ticks: idle.ticks,
            deadline_misses: 0,
            presses_buttons: true,
        }
    ));
    assert!(!earns_default_control(
        idle.ticks,
        Candidate {
            offered_progress: shadow.progress,
            handback_ticks: idle.ticks,
            deadline_misses: 0,
            presses_buttons: false,
        }
    ));
    assert!(!earns_default_control(
        idle.ticks,
        Candidate {
            offered_progress: 100,
            handback_ticks: idle.ticks + 40,
            deadline_misses: 0,
            presses_buttons: true,
        }
    ));

    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = mpsc::channel();
    let mut loaders = Vec::new();
    for _ in 0..2 {
        let stop = Arc::clone(&stop);
        let ready_tx = ready_tx.clone();
        let backend = backend.clone();
        loaders.push(thread::spawn(move || {
            let mut client = Client::spawn_probe(Path::new(executable()), &backend, false).unwrap();
            let started = client
                .request(Command::Control {
                    owner: Owner::Agent,
                })
                .unwrap();
            let mut announced = false;
            while !stop.load(Ordering::Relaxed) {
                let reply = client
                    .request(Command::Run {
                        segments: vec![Segment {
                            keys: 0,
                            frames: 40,
                        }],
                        epoch: started.header.epoch,
                        owner: Owner::Agent,
                        video: false,
                        observe: false,
                    })
                    .unwrap();
                if reply.header.error.is_some() {
                    break;
                }
                if !announced {
                    announced = true;
                    ready_tx.send(()).ok();
                }
            }
            client.stop().ok();
        }));
    }
    drop(ready_tx);
    for _ in 0..2 {
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("load worker did not start");
    }
    probe.own(Owner::Agent);
    let started = Instant::now();
    let _loaded_handback = probe.handback(0, 0);
    let owner_us = started.elapsed().as_micros();
    let input_started = Instant::now();
    let loaded = probe.run(Owner::Manual, u16::from(SELECT), 4);
    let input_us = input_started.elapsed().as_micros();
    assert_keys(&loaded, SELECT);
    stop.store(true, Ordering::Relaxed);
    for loader in loaders {
        loader.join().expect("load worker");
    }
    probe.client.stop().unwrap();

    eprintln!(
        "handoff receipt host={} quality_scripted={} quality_shadow={} deadline_misses=1 fallbacks=1 idle_ticks={} outstanding_ticks={} late_ticks={} load_owner_us={} load_input_us={} load_workers=2 note=probe workers stand in for search load; a commercial ROM search was not started",
        host_name(),
        scripted.progress,
        shadow.progress,
        idle.ticks,
        during.ticks,
        late_handback.ticks,
        owner_us,
        input_us,
    );
}

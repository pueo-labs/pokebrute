//! Interleaved A/B throughput benchmark for video and headless workers. It
//! reports emulated frames per second; results depend on the host and load.

use pokebrute::{
    client::Client,
    control::Owner,
    protocol::{Command, Segment},
    session,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[test]
#[ignore = "Benchmark; requires the private Yellow fixture and built native bridge"]
fn headless_and_video_worker_throughput() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = project.join(".local/fixtures/yellow");
    let root = std::env::temp_dir().join(format!(
        "pokebrute-bench-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let directory = session::prepare(
        &fixture.join("yellow.gb"),
        Some(&fixture.join("progress.sav")),
        &root,
    )
    .unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let backend = std::env::var_os("POKEBRUTE_BACKEND")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let directory = if cfg!(windows) {
                "build/native/Release"
            } else {
                "build/native"
            };
            project.join(directory).join(format!(
                "{}pokebrute_runtime{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ))
        });
    for round in 0..3 {
        for headless in [false, true] {
            let mut client = if headless {
                Client::spawn_headless(executable, &directory, &backend)
            } else {
                Client::spawn(executable, &directory, &backend)
            }
            .unwrap();
            let epoch = client
                .request(Command::Control {
                    owner: Owner::Agent,
                })
                .unwrap()
                .header
                .epoch;
            let started = Instant::now();
            for _ in 0..10 {
                let reply = client
                    .request(Command::Run {
                        segments: vec![Segment {
                            keys: 0,
                            frames: 7200,
                        }],
                        epoch,
                        owner: Owner::Agent,
                        video: false,
                        observe: false,
                    })
                    .unwrap();
                assert!(reply.header.error.is_none());
            }
            let rate = 72_000.0 / started.elapsed().as_secs_f64();
            println!("round {round} headless={headless}: {rate:.0} frames/s");
            client.stop().unwrap();
        }
    }
    let resolved = fs::canonicalize(&root).unwrap();
    assert_eq!(
        resolved.parent(),
        Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
    );
    fs::remove_dir_all(resolved).unwrap();
}

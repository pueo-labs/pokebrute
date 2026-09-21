use crate::runtime::Runtime;
use pokebrute::{
    Result,
    control::{Control, Owner},
    protocol::{Command, Header, VERSION, write_reply},
    session::Session,
};
use std::{
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

pub fn run(session_path: &Path, backend: &Path) -> Result<()> {
    let mut session = Session::open(session_path)?;
    let mut runtime = Runtime::open(backend, &session.rom, &session.save)?;
    let mut control = Control::default();
    let mut frame = 0;
    let mut observed_save = None;
    let mut checked_frame = 0;
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    loop {
        let mut line = String::new();
        if (&mut input).take(4097).read_line(&mut line)? == 0 {
            if session.recovery().is_none() {
                session.persist(&runtime.save()?)?;
            }
            break;
        }
        if line.len() > 4096 || !line.ends_with('\n') {
            return Err("Worker command is truncated or too large".into());
        }
        let command: Command = serde_json::from_str(&line)?;
        let mut pixels = Vec::new();
        let mut export = None;
        let mut error = None;
        let mut save_error = None;
        let mut stopping = false;
        match command {
            Command::Control { owner } => {
                if owner != Owner::Paused && session.recovery().is_some() {
                    error = Some("Acknowledge recovered progress before taking control".into());
                } else {
                    control.transition(owner);
                }
            }
            Command::Step {
                frames,
                keys,
                epoch,
                owner,
            } => {
                if frames > 120 || !control.accepts(owner, epoch) {
                    error = Some(
                        "Rejected stale authority, paused state, or excessive frame budget".into(),
                    );
                } else {
                    pixels = runtime.step(keys, frames)?;
                    frame += u64::from(frames);
                    // Compare valid SRAM across at least 60 emulated frames. This
                    // avoids publishing ordinary mid-save writes as autosaves.
                    if frame - checked_frame >= 60 {
                        checked_frame = frame;
                        let bytes = runtime.save()?;
                        if pokebrute::game::inspect_yellow_save(&bytes).is_ok() {
                            if observed_save.as_ref() == Some(&bytes)
                                && let Err(reason) = session.persist(&bytes)
                            {
                                save_error = Some(reason.to_string());
                                control.transition(Owner::Paused);
                            }
                            observed_save = Some(bytes);
                        } else {
                            observed_save = None;
                        }
                    }
                }
            }
            Command::AcknowledgeRecovery => session.acknowledge_recovery(),
            Command::Export | Command::Flush | Command::Stop => {
                let stopping_requested = matches!(command, Command::Stop);
                let result = (|| -> Result<()> {
                    // Closing a recovered session without playing preserves all
                    // existing evidence and needs no new revision.
                    if stopping_requested && session.recovery().is_some() {
                        return Ok(());
                    }
                    let bytes = runtime.save()?;
                    session.persist(&bytes)?;
                    if matches!(command, Command::Export) {
                        export = Some(session.export(&bytes)?.to_string_lossy().into_owned());
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => stopping = stopping_requested,
                    Err(reason) => {
                        save_error = Some(reason.to_string());
                        control.transition(Owner::Paused);
                    }
                }
            }
        }
        write_reply(
            &mut output,
            &Header {
                protocol: VERSION,
                frame,
                epoch: control.epoch(),
                owner: control.owner(),
                title_byte: runtime.read8(0x134),
                pixel_bytes: pixels.len(),
                export,
                revision: session.revision(),
                recovery: session.recovery().map(str::to_owned),
                save_error,
                error,
            },
            &pixels,
        )?;
        if stopping {
            break;
        }
    }
    Ok(())
}

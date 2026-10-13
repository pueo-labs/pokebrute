use crate::runtime::Runtime;
use pokebrute::{
    Result,
    control::{Control, Owner},
    game::{self, observe::SNAPSHOT_BYTES},
    probe,
    protocol::{Command, Header, MAX_AUDIO_FRAMES, Reply, Segment, VERSION, write_reply},
    session::{
        Session,
        checkpoint::{self, Capture},
    },
};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

/// Worker-owned execution state for one session and one native core.
struct Worker {
    session: Session,
    runtime: Runtime,
    /// False for headless workers, which refuse pixel requests.
    video: bool,
    control: Control,
    frame: u64,
    observed_save: Option<Vec<u8>>,
    checked_frame: u64,
    audio: bool,
    /// Memory at the end of the most recent frame, when it was sampled.
    last_memory: Option<(u64, Vec<u8>)>,
    /// Transient engine state from `Mark`: state, SRAM, and frame.
    mark: Option<(Vec<u8>, Vec<u8>, u64)>,
}

#[derive(Default)]
struct Outcome {
    pixels: Vec<u8>,
    memory: Vec<u8>,
    export: Option<String>,
    checkpoint: Option<String>,
    error: Option<String>,
    save_error: Option<String>,
    stopping: bool,
}

impl Worker {
    /// Authority for state-changing commands other than frame execution.
    fn authorized(&self, owner: Owner, epoch: u64) -> bool {
        self.control.owner() == owner && self.control.epoch() == epoch
    }

    /// Adopt restored engine state at `frame`: nothing observed or planned
    /// before it applies.
    fn restored(&mut self, frame: u64, owner: Owner) {
        self.frame = frame;
        self.checked_frame = frame;
        self.observed_save = None;
        self.last_memory = None;
        self.control.transition(owner);
    }

    fn run(
        &mut self,
        segments: &[Segment],
        video: bool,
        observe: bool,
        out: &mut Outcome,
    ) -> Result<()> {
        let total = Command::schedule_frames(segments)? as usize;
        let mut keys = Vec::with_capacity(total);
        for segment in segments {
            // Opposing directions cannot be pressed together on hardware.
            let mut mask = segment.keys;
            if mask & 48 == 48 {
                mask &= !48;
            }
            if mask & 192 == 192 {
                mask &= !192;
            }
            keys.extend(std::iter::repeat_n(mask, usize::from(segment.frames)));
        }
        let start = self.frame;
        let previous = if observe && total >= 2 {
            self.runtime.run(&keys[..total - 1], false)?;
            let memory = self.runtime.read_memory()?;
            if let Some(pixels) = self.runtime.run(&keys[total - 1..], video)? {
                out.pixels = pixels;
            }
            Some(memory)
        } else {
            if let Some(pixels) = self.runtime.run(&keys, video)? {
                out.pixels = pixels;
            }
            // A one-frame observation pairs with the sample ending the prior frame.
            self.last_memory
                .take()
                .filter(|(frame, _)| observe && *frame == start)
                .map(|(_, memory)| memory)
        };
        self.frame += total as u64;
        if observe {
            let current = self.runtime.read_memory()?;
            if let Some(mut previous) = previous {
                previous.extend_from_slice(&current);
                out.memory = previous;
            }
            self.last_memory = Some((self.frame, current));
        }
        self.autosave(out);
        Ok(())
    }

    /// Compare valid SRAM across at least 60 emulated frames. This avoids
    /// publishing ordinary mid-save writes as autosaves.
    fn autosave(&mut self, out: &mut Outcome) {
        if self.frame.saturating_sub(self.checked_frame) < 60 {
            return;
        }
        self.checked_frame = self.frame;
        let bytes = match self.runtime.save() {
            Ok(bytes) => bytes,
            Err(error) => {
                out.save_error = Some(error.to_string());
                self.control.transition(Owner::Paused);
                return;
            }
        };
        if self.session.game.inspect_save(&bytes).is_ok() {
            if self.observed_save.as_ref() == Some(&bytes)
                && let Err(reason) = self.session.persist(&bytes)
            {
                out.save_error = Some(reason.to_string());
                self.control.transition(Owner::Paused);
            }
            self.observed_save = Some(bytes);
        } else {
            self.observed_save = None;
        }
    }

    fn handle(&mut self, command: Command, out: &mut Outcome) -> Result<()> {
        match command {
            Command::Control { owner } => {
                if owner != Owner::Paused && self.session.recovery().is_some() {
                    out.error = Some("Acknowledge recovered progress before taking control".into());
                } else {
                    self.control.transition(owner);
                }
            }
            Command::Step {
                frames,
                keys,
                epoch,
                owner,
            } => {
                if !self.video {
                    out.error = Some("This worker runs without video".into());
                } else if frames == 0 || frames > 120 || !self.control.accepts(owner, epoch) {
                    out.error = Some(
                        "Rejected stale authority, paused state, or excessive frame budget".into(),
                    );
                } else {
                    let segment = Segment {
                        keys,
                        frames: u16::try_from(frames)?,
                    };
                    self.run(&[segment], true, false, out)?;
                }
            }
            Command::Run {
                segments,
                epoch,
                owner,
                video,
                observe,
            } => {
                if video && !self.video {
                    out.error = Some("This worker runs without video".into());
                } else if !self.control.accepts(owner, epoch) {
                    out.error = Some("Rejected stale authority or paused state".into());
                } else if let Err(error) = Command::schedule_frames(&segments) {
                    out.error = Some(error.to_string());
                } else {
                    self.run(&segments, video, observe, out)?;
                }
            }
            Command::Checkpoint {
                label,
                epoch,
                owner,
            } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale checkpoint authority".into());
                } else {
                    let state = self.runtime.save_state()?;
                    let save = self.runtime.save()?;
                    let engine = self.runtime.engine().to_owned();
                    match self
                        .session
                        .checkpoint(&engine, self.frame, &label, &state, &save)
                    {
                        Ok(id) => out.checkpoint = Some(id),
                        Err(error) => out.save_error = Some(error.to_string()),
                    }
                }
            }
            Command::Restore {
                checkpoint,
                epoch,
                owner,
            } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale restore authority".into());
                } else {
                    let engine = self.runtime.engine().to_owned();
                    match self.session.load_checkpoint(&checkpoint, &engine) {
                        Ok(loaded) => {
                            self.runtime.load_state(&loaded.state, &loaded.save)?;
                            self.restored(loaded.receipt.frame, owner);
                            out.checkpoint = Some(checkpoint);
                        }
                        Err(error) => out.error = Some(error.to_string()),
                    }
                }
            }
            Command::Mark { epoch, owner } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale mark authority".into());
                } else {
                    let state = self.runtime.save_state()?;
                    let save = self.runtime.save()?;
                    self.mark = Some((state, save, self.frame));
                }
            }
            Command::Rewind { epoch, owner } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale rewind authority".into());
                } else if let Some((state, save, frame)) = &self.mark {
                    self.runtime.load_state(state, save)?;
                    let frame = *frame;
                    self.restored(frame, owner);
                } else {
                    out.error = Some("No mark to rewind to".into());
                }
            }
            Command::Audio { rate } => match self.runtime.configure_audio(rate) {
                Ok(()) => self.audio = rate != 0,
                Err(error) => out.error = Some(error.to_string()),
            },
            Command::AcknowledgeRecovery => self.session.acknowledge_recovery(),
            Command::Export | Command::Flush | Command::Stop => {
                let stopping = matches!(command, Command::Stop);
                let result = (|| -> Result<()> {
                    // Closing a recovered session without playing preserves all
                    // existing evidence and needs no new revision.
                    if stopping && self.session.recovery().is_some() {
                        return Ok(());
                    }
                    let bytes = self.runtime.save()?;
                    let exporting = matches!(command, Command::Export);
                    // SRAM without a checksum-valid save (a new game before its
                    // first save, or a save still being written) holds no
                    // progress to preserve; earlier revisions stay intact.
                    // Exports still require a valid save.
                    if !exporting && self.session.game.inspect_save(&bytes).is_err() {
                        return Ok(());
                    }
                    self.session.persist(&bytes)?;
                    if exporting {
                        out.export =
                            Some(self.session.export(&bytes)?.to_string_lossy().into_owned());
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => out.stopping = stopping,
                    Err(reason) => {
                        out.save_error = Some(reason.to_string());
                        self.control.transition(Owner::Paused);
                    }
                }
            }
        }
        Ok(())
    }
}

pub fn run(session_path: &Path, backend: &Path, video: bool) -> Result<()> {
    let session = Session::open(session_path)?;
    let runtime = Runtime::open(backend, &session.rom, &session.save, !video)?;
    let mut worker = Worker {
        session,
        runtime,
        video,
        control: Control::default(),
        frame: 0,
        observed_save: None,
        checked_frame: 0,
        audio: false,
        last_memory: None,
        mark: None,
    };
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    loop {
        let mut line = String::new();
        if (&mut input).take(4097).read_line(&mut line)? == 0 {
            let bytes = worker.runtime.save()?;
            if worker.session.recovery().is_none()
                && worker.session.game.inspect_save(&bytes).is_ok()
            {
                worker.session.persist(&bytes)?;
            }
            break;
        }
        if line.len() > 4096 || !line.ends_with('\n') {
            return Err("Worker command is truncated or too large".into());
        }
        let command: Command = serde_json::from_str(&line)?;
        let mut out = Outcome::default();
        worker.handle(command, &mut out)?;
        let audio = if worker.audio {
            worker.runtime.read_audio(MAX_AUDIO_FRAMES)
        } else {
            Vec::new()
        };
        let header = Header {
            protocol: VERSION,
            game_id: worker.session.game.id().into(),
            frame: worker.frame,
            epoch: worker.control.epoch(),
            owner: worker.control.owner(),
            title_byte: worker.runtime.read_rom8(0x134),
            pixel_bytes: out.pixels.len(),
            memory_bytes: out.memory.len(),
            audio_frames: audio.len() / 2,
            export: out.export,
            checkpoint: out.checkpoint,
            revision: worker.session.revision(),
            recovery: worker.session.recovery().map(str::to_owned),
            save_error: out.save_error,
            error: out.error,
        };
        let reply = Reply {
            header,
            pixels: out.pixels,
            memory: out.memory,
            audio,
        };
        write_reply(&mut output, &reply)?;
        if out.stopping {
            break;
        }
    }
    Ok(())
}

struct ProbeCleanup(PathBuf);

impl Drop for ProbeCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Boot the generated probe ROM in this process and speak the worker protocol.
/// Checkpoints land in a temporary directory that is removed on exit.
pub fn run_probe(backend: &Path, video: bool) -> Result<()> {
    let rom = probe::rom();
    let save = game::blank_save();
    let runtime = Runtime::open(backend, rom, &save, !video)?;
    let root = std::env::temp_dir().join(format!(
        "pokebrute-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir_all(&root)?;
    let _cleanup = ProbeCleanup(root.clone());
    let mut probe_worker = ProbeWorker {
        runtime,
        video,
        control: Control::default(),
        frame: 0,
        mark: None,
        checkpoints: root.join("checkpoints"),
        rom_sha256: game::sha256(rom),
    };
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    loop {
        let mut line = String::new();
        if (&mut input).take(4097).read_line(&mut line)? == 0 {
            break;
        }
        if line.len() > 4096 || !line.ends_with('\n') {
            return Err("Worker command is truncated or too large".into());
        }
        let command: Command = serde_json::from_str(&line)?;
        let mut out = Outcome::default();
        probe_worker.handle(command, &mut out)?;
        let header = Header {
            protocol: VERSION,
            game_id: "probe".into(),
            frame: probe_worker.frame,
            epoch: probe_worker.control.epoch(),
            owner: probe_worker.control.owner(),
            title_byte: probe_worker.runtime.read_rom8(0x134),
            pixel_bytes: out.pixels.len(),
            memory_bytes: out.memory.len(),
            audio_frames: 0,
            export: None,
            checkpoint: out.checkpoint,
            revision: 0,
            recovery: None,
            save_error: out.save_error,
            error: out.error,
        };
        let reply = Reply {
            header,
            pixels: out.pixels,
            memory: out.memory,
            audio: Vec::new(),
        };
        write_reply(&mut output, &reply)?;
        if out.stopping {
            break;
        }
    }
    Ok(())
}

struct ProbeWorker {
    runtime: Runtime,
    video: bool,
    control: Control,
    frame: u64,
    mark: Option<(Vec<u8>, Vec<u8>, u64)>,
    checkpoints: PathBuf,
    rom_sha256: String,
}

impl ProbeWorker {
    fn authorized(&self, owner: Owner, epoch: u64) -> bool {
        self.control.owner() == owner && self.control.epoch() == epoch
    }

    fn run_frames(
        &mut self,
        frames: usize,
        keys: u8,
        video: bool,
        observe: bool,
        out: &mut Outcome,
    ) -> Result<()> {
        let keys = vec![keys; frames];
        let previous = if observe && frames >= 2 {
            self.runtime.run(&keys[..frames - 1], false)?;
            let memory = self.runtime.read_memory()?;
            if let Some(pixels) = self.runtime.run(&keys[frames - 1..], video)? {
                out.pixels = pixels;
            }
            Some(memory)
        } else {
            if let Some(pixels) = self.runtime.run(&keys, video)? {
                out.pixels = pixels;
            }
            None
        };
        self.frame += frames as u64;
        if observe {
            let current = self.runtime.read_memory()?;
            if let Some(mut previous) = previous {
                previous.extend_from_slice(&current);
                if previous.len() == 2 * SNAPSHOT_BYTES {
                    out.memory = previous;
                }
            }
        }
        Ok(())
    }

    fn handle(&mut self, command: Command, out: &mut Outcome) -> Result<()> {
        match command {
            Command::Control { owner } => {
                self.control.transition(owner);
            }
            Command::Step {
                frames,
                keys,
                epoch,
                owner,
            } => {
                if !self.video {
                    out.error = Some("This worker runs without video".into());
                } else if frames == 0 || frames > 120 || !self.control.accepts(owner, epoch) {
                    out.error = Some(
                        "Rejected stale authority, paused state, or excessive frame budget".into(),
                    );
                } else {
                    self.run_frames(frames as usize, keys, true, false, out)?;
                }
            }
            Command::Run {
                segments,
                epoch,
                owner,
                video,
                observe,
            } => {
                if video && !self.video {
                    out.error = Some("This worker runs without video".into());
                } else if !self.control.accepts(owner, epoch) {
                    out.error = Some("Rejected stale authority or paused state".into());
                } else if let Err(error) = Command::schedule_frames(&segments) {
                    out.error = Some(error.to_string());
                } else if segments.len() != 1 {
                    out.error = Some("The probe worker accepts one input segment".into());
                } else {
                    let segment = segments[0];
                    self.run_frames(
                        usize::from(segment.frames),
                        segment.keys,
                        video,
                        observe,
                        out,
                    )?;
                }
            }
            Command::Checkpoint {
                label,
                epoch,
                owner,
            } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale checkpoint authority".into());
                } else {
                    let state = self.runtime.save_state()?;
                    let save = self.runtime.save()?;
                    let engine = self.runtime.engine().to_owned();
                    match checkpoint::create(
                        &self.checkpoints,
                        Capture {
                            session_id: "probe",
                            rom_sha256: &self.rom_sha256,
                            engine: &engine,
                            frame: self.frame,
                            label: &label,
                            save_revision: 0,
                            state: &state,
                            save: &save,
                            origin: None,
                        },
                    ) {
                        Ok(id) => out.checkpoint = Some(id),
                        Err(error) => out.error = Some(error.to_string()),
                    }
                }
            }
            Command::Restore {
                checkpoint,
                epoch,
                owner,
            } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale restore authority".into());
                } else {
                    let engine = self.runtime.engine().to_owned();
                    match checkpoint::load(
                        &self.checkpoints,
                        &checkpoint,
                        "probe",
                        &self.rom_sha256,
                        &engine,
                    ) {
                        Ok(loaded) => {
                            self.runtime.load_state(&loaded.state, &loaded.save)?;
                            self.frame = loaded.receipt.frame;
                            self.mark = None;
                            self.control.transition(owner);
                            out.checkpoint = Some(checkpoint);
                        }
                        Err(error) => out.error = Some(error.to_string()),
                    }
                }
            }
            Command::Mark { epoch, owner } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale mark authority".into());
                } else {
                    let state = self.runtime.save_state()?;
                    let save = self.runtime.save()?;
                    self.mark = Some((state, save, self.frame));
                }
            }
            Command::Rewind { epoch, owner } => {
                if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale rewind authority".into());
                } else if let Some((state, save, frame)) = &self.mark {
                    self.runtime.load_state(state, save)?;
                    self.frame = *frame;
                    self.control.transition(owner);
                } else {
                    out.error = Some("No mark to rewind to".into());
                }
            }
            Command::Stop => out.stopping = true,
            Command::Audio { .. }
            | Command::Export
            | Command::Flush
            | Command::AcknowledgeRecovery => {
                out.error = Some("The probe worker does not export or play audio".into());
            }
        }
        Ok(())
    }
}

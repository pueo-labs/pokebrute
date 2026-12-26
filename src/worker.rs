use crate::runtime::Runtime;
use pokebrute::{
    Result,
    control::{Control, Owner},
    game::{self, Platform, observe::SNAPSHOT_BYTES},
    probe,
    protocol::{
        Command, GB_KEY_MASK, Header, KEY_MASK, MAX_AUDIO_FRAMES, Reply, Segment, VERSION,
        write_ended, write_publishing, write_reply,
    },
    session::{
        Session,
        checkpoint::{self, Capture},
    },
};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) trait CoreRuntime {
    fn engine(&self) -> &str;
    fn run(&mut self, keys: &[u16], video: bool) -> Result<Option<Vec<u8>>>;
    fn configure_audio(&mut self, rate: u32) -> Result<()>;
    fn read_audio(&mut self, max_frames: usize) -> Vec<i16>;
    fn read_memory(&mut self) -> Result<Vec<u8>>;
    fn title_byte(&mut self) -> u8;
    fn save(&mut self) -> Result<Vec<u8>>;
    fn save_state(&mut self) -> Result<Vec<u8>>;
    fn load_state(&mut self, state: &[u8], save: &[u8]) -> Result<()>;
}

impl CoreRuntime for Runtime {
    fn engine(&self) -> &str {
        self.engine()
    }
    fn run(&mut self, keys: &[u16], video: bool) -> Result<Option<Vec<u8>>> {
        self.run(keys, video)
    }
    fn configure_audio(&mut self, rate: u32) -> Result<()> {
        self.configure_audio(rate)
    }
    fn read_audio(&mut self, max_frames: usize) -> Vec<i16> {
        self.read_audio(max_frames)
    }
    fn read_memory(&mut self) -> Result<Vec<u8>> {
        self.read_memory()
    }
    fn title_byte(&mut self) -> u8 {
        self.title_byte()
    }
    fn save(&mut self) -> Result<Vec<u8>> {
        self.save()
    }
    fn save_state(&mut self) -> Result<Vec<u8>> {
        self.save_state()
    }
    fn load_state(&mut self, state: &[u8], save: &[u8]) -> Result<()> {
        self.load_state(state, save)
    }
}

/// Worker-owned execution state for one session and one native core.
pub(crate) struct Worker<R: CoreRuntime = Runtime> {
    pub(crate) session: Session,
    pub(crate) runtime: R,
    /// False for headless workers, which refuse pixel requests.
    pub(crate) video: bool,
    pub(crate) control: Control,
    pub(crate) frame: u64,
    pub(crate) observed_save: Option<Vec<u8>>,
    pub(crate) checked_frame: u64,
    pub(crate) audio: bool,
    /// Memory at the end of the most recent frame, when it was sampled.
    pub(crate) last_memory: Option<(u64, Vec<u8>)>,
    /// Transient engine state from `Mark`: state, SRAM, and frame.
    /// Engine state, SRAM, frame, and the published revision when marked.
    pub(crate) mark: Option<(Vec<u8>, Vec<u8>, u64, u64)>,
}

#[derive(Default)]
pub(crate) struct Outcome {
    pub(crate) pixels: Vec<u8>,
    pub(crate) memory: Vec<u8>,
    pub(crate) export: Option<String>,
    pub(crate) checkpoint: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) save_error: Option<String>,
    pub(crate) stopping: bool,
    /// A new in-game save seen unchanged, for `publish_due` to publish.
    pub(crate) due: Option<Vec<u8>>,
}

impl<R: CoreRuntime> Worker<R> {
    pub(crate) fn new(session: Session, runtime: R, video: bool) -> Self {
        Self {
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
        }
    }

    /// Authority for state-changing commands other than frame execution.
    pub(crate) fn authorized(&self, owner: Owner, epoch: u64) -> bool {
        self.control.owner() == owner && self.control.epoch() == epoch
    }

    /// Adopt restored engine state at `frame`: nothing observed or planned
    /// before it applies.
    /// Why loading `save`, captured at published revision `revision`, would
    /// lose a save: one published since, or one the game has written that
    /// is not published yet. None when it is safe.
    ///
    /// `instead_of` is the player's explicit word that the newest revision,
    /// which it names, stays where it is and play goes on from the older one.
    fn rollback(
        &mut self,
        save: &[u8],
        revision: u64,
        what: &str,
        instead_of: Option<u64>,
    ) -> Result<Option<String>> {
        let told = instead_of == Some(self.session.revision());
        if self.session.moved_past(save, revision) && !told {
            return Ok(Some(format!(
                "The game was saved after {what} (revision {} is newer than {revision}), so going back to it would roll that save back. Nothing was restored, and the newer save is kept. Start again without a checkpoint to play on from that save, or choose a checkpoint made after it.",
                self.session.revision()
            )));
        }
        let current = self.runtime.save()?;
        let game = self.session.game;
        if game.inspect_save(&current).is_ok()
            && self.session.unpublished(&current)
            && !game.same_save_block(&current, save)
        {
            return Ok(Some(format!(
                "The game has just saved and that save is not published yet, so going back to {what} would lose it. Nothing was restored. Try again in a moment."
            )));
        }
        Ok(None)
    }

    pub(crate) fn restored(&mut self, frame: u64, owner: Owner) {
        self.frame = frame;
        self.checked_frame = frame;
        self.observed_save = None;
        self.last_memory = None;
        self.control.transition(owner);
    }

    pub(crate) fn run(
        &mut self,
        segments: &[Segment],
        video: bool,
        observe: bool,
        out: &mut Outcome,
    ) -> Result<()> {
        let total = Command::schedule_frames(segments)? as usize;
        let active_mask = match self.session.game.platform() {
            Platform::GameBoyAdvance => KEY_MASK,
            Platform::GameBoy => GB_KEY_MASK,
        };
        let mut keys = Vec::with_capacity(total);
        for segment in segments {
            // Opposing directions cannot be pressed together on hardware.
            let mut mask = segment.keys & active_mask;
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
    pub(crate) fn autosave(&mut self, out: &mut Outcome) {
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
            if self.observed_save.as_ref() == Some(&bytes) && self.session.would_publish(&bytes) {
                out.due = Some(bytes.clone());
            }
            self.observed_save = Some(bytes);
        } else {
            self.observed_save = None;
        }
    }

    /// Publish the save `autosave` found. It is separate so that the client
    /// can be told first.
    pub(crate) fn publish_due(&mut self, out: &mut Outcome) {
        if let Some(bytes) = out.due.take()
            && let Err(reason) = self.session.persist(&bytes)
        {
            out.save_error = Some(reason.to_string());
            self.control.transition(Owner::Paused);
        }
    }

    pub(crate) fn handle(&mut self, command: Command, out: &mut Outcome) -> Result<()> {
        match command {
            Command::Control { owner } => {
                if owner != Owner::Paused && self.session.recovery().is_some() {
                    out.error = Some("Acknowledge recovered progress before taking control: in the window, or with `pokebrute recover --session DIRECTORY`".into());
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
                } else if keys & !KEY_MASK != 0 {
                    out.error = Some("Rejected unsupported button bits".into());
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
                if self.session.recovery().is_some() {
                    out.error = Some("Acknowledge recovered progress before checkpointing".into());
                } else if !self.authorized(owner, epoch) {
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
                instead_of,
            } => {
                if self.session.recovery().is_some() {
                    out.error = Some("Acknowledge recovered progress before restoring".into());
                } else if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale restore authority".into());
                } else {
                    let engine = self.runtime.engine().to_owned();
                    match self.session.load_checkpoint(&checkpoint, &engine) {
                        Ok(loaded) => match self.rollback(
                            &loaded.save,
                            loaded.receipt.save_revision,
                            &format!("checkpoint {checkpoint}"),
                            instead_of,
                        )? {
                            Some(refusal) => out.error = Some(refusal),
                            None => {
                                // First, so that no later step can publish the
                                // older save over the newer one.
                                let revision = loaded.receipt.save_revision;
                                if self.session.moved_past(&loaded.save, revision)
                                    && let Err(error) = self.session.go_back(revision, &loaded.save)
                                {
                                    out.error = Some(error.to_string());
                                    return Ok(());
                                }
                                self.runtime.load_state(&loaded.state, &loaded.save)?;
                                self.mark = None;
                                self.restored(loaded.receipt.frame, owner);
                                out.checkpoint = Some(checkpoint);
                            }
                        },
                        Err(error) => out.error = Some(error.to_string()),
                    }
                }
            }
            Command::Mark { epoch, owner } => {
                if self.session.recovery().is_some() {
                    out.error = Some("Acknowledge recovered progress before marking".into());
                } else if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale mark authority".into());
                } else {
                    let state = self.runtime.save_state()?;
                    let save = self.runtime.save()?;
                    self.mark = Some((state, save, self.frame, self.session.revision()));
                }
            }
            Command::Rewind { epoch, owner } => {
                if self.session.recovery().is_some() {
                    out.error = Some("Acknowledge recovered progress before rewinding".into());
                } else if !self.authorized(owner, epoch) {
                    out.error = Some("Rejected stale rewind authority".into());
                } else if let Some((state, save, frame, revision)) = self.mark.clone() {
                    if let Some(refusal) = self.rollback(&save, revision, "the mark", None)? {
                        out.error = Some(refusal);
                    } else {
                        self.runtime.load_state(&state, &save)?;
                        self.restored(frame, owner);
                    }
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
                    if exporting
                        && game::gen3::half_written(self.session.game, &self.session.save, &bytes)
                    {
                        return Err("The game is still saving, or was stopped while it saved. Nothing was exported; save in the game and export again".into());
                    }
                    self.session.persist(&bytes)?;
                    if exporting && self.session.gone_back() {
                        return Err("The game went back to an older save and has not saved since. Save in the game first, or export a revision with `pokebrute export --revision N`".into());
                    }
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
    let open = || -> Result<Worker> {
        let session = Session::open(session_path)?;
        let platform = session.game.platform();
        let runtime = Runtime::open(backend, platform, &session.rom, &session.save, !video)?;
        Ok(Worker::new(session, runtime, video))
    };
    open()
        .and_then(|mut worker| serve(&mut worker, io::stdin().lock(), io::stdout().lock()))
        .or_else(tell_client)
}

/// End on an error, with the reason sent to the client. It says it once, so
/// it is printed here only when it could not be sent.
fn tell_client(error: Box<dyn std::error::Error + Send + Sync>) -> Result<()> {
    write_ended(&mut io::stdout().lock(), &error.to_string()).map_err(|_| error)?;
    std::process::exit(1);
}

pub(crate) fn serve<R: CoreRuntime, I: Read, O: Write>(
    worker: &mut Worker<R>,
    input: I,
    mut output: O,
) -> Result<()> {
    match serve_lines(worker, input, &mut output) {
        // End of input: keep a valid in-game save before exiting.
        Ok(true) => final_persist(worker),
        Ok(false) => Ok(()),
        // A failure still keeps the game's save, but only SRAM the autosave
        // check has seen unchanged: a failure can land while the game is
        // writing its save, or partway through loading a checkpoint. The
        // failure is what is reported.
        Err(error) => {
            if let Ok(bytes) = worker.runtime.save()
                && worker.observed_save.as_deref() == Some(bytes.as_slice())
            {
                let _ = final_persist(worker);
            }
            Err(error)
        }
    }
}

/// Publish the game's save if it is checksum-valid and the session is not
/// awaiting a recovery decision.
fn final_persist<R: CoreRuntime>(worker: &mut Worker<R>) -> Result<()> {
    let bytes = worker.runtime.save()?;
    if worker.session.recovery().is_none() && worker.session.game.inspect_save(&bytes).is_ok() {
        worker.session.persist(&bytes)?;
    }
    Ok(())
}

/// Serve commands. Ok(true) means input ended; Ok(false) a Stop.
fn serve_lines<R: CoreRuntime, I: Read, O: Write>(
    worker: &mut Worker<R>,
    input: I,
    output: &mut O,
) -> Result<bool> {
    let mut input = BufReader::new(input);
    loop {
        let mut line = String::new();
        if (&mut input).take(4097).read_line(&mut line)? == 0 {
            return Ok(true);
        }
        if line.len() > 4096 || !line.ends_with('\n') {
            return Err("Worker command is truncated or too large".into());
        }
        let command: Command = serde_json::from_str(&line)?;
        let mut out = Outcome::default();
        worker.handle(command, &mut out)?;
        if out.due.is_some() {
            write_publishing(output)?;
            worker.publish_due(&mut out);
        }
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
            title_byte: worker.runtime.title_byte(),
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
        write_reply(output, &reply)?;
        if out.stopping {
            return Ok(false);
        }
    }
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
    let runtime = Runtime::open(backend, game::Platform::GameBoy, rom, &save, !video)?;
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
            title_byte: probe_worker.runtime.title_byte(),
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
        keys: u16,
        video: bool,
        observe: bool,
        out: &mut Outcome,
    ) -> Result<()> {
        let keys = vec![keys & GB_KEY_MASK; frames];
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
                } else if keys & !KEY_MASK != 0 {
                    out.error = Some("Rejected unsupported button bits".into());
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
                ..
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

#[cfg(test)]
pub(crate) struct MockRuntime {
    pub(crate) engine: String,
    pub(crate) memory: Vec<u8>,
    pub(crate) save_bytes: Vec<u8>,
    pub(crate) state_bytes: Vec<u8>,
    pub(crate) audio_samples: Vec<i16>,
    pub(crate) rom8: u8,
    pub(crate) save_error: Option<String>,
}

#[cfg(test)]
impl CoreRuntime for MockRuntime {
    fn engine(&self) -> &str {
        &self.engine
    }
    fn run(&mut self, _keys: &[u16], video: bool) -> Result<Option<Vec<u8>>> {
        Ok(video.then(|| vec![0; pokebrute::protocol::FRAME_BYTES]))
    }
    fn configure_audio(&mut self, _rate: u32) -> Result<()> {
        Ok(())
    }
    fn read_audio(&mut self, _max_frames: usize) -> Vec<i16> {
        self.audio_samples.clone()
    }
    fn read_memory(&mut self) -> Result<Vec<u8>> {
        Ok(self.memory.clone())
    }
    fn title_byte(&mut self) -> u8 {
        self.rom8
    }
    fn save(&mut self) -> Result<Vec<u8>> {
        if let Some(err) = &self.save_error {
            return Err(err.clone().into());
        }
        Ok(self.save_bytes.clone())
    }
    fn save_state(&mut self) -> Result<Vec<u8>> {
        Ok(self.state_bytes.clone())
    }
    fn load_state(&mut self, state: &[u8], save: &[u8]) -> Result<()> {
        self.state_bytes = state.to_vec();
        self.save_bytes = save.to_vec();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_dir(prefix: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "pokebrute-worker-test-{prefix}-{}-{}-{id}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn new_mock_worker(video: bool) -> (Worker<MockRuntime>, PathBuf) {
        let dir = test_dir("worker");
        let session = Session::mock(&dir).unwrap();
        let runtime = MockRuntime {
            engine: "test-engine-v1".into(),
            memory: vec![0; SNAPSHOT_BYTES],
            save_bytes: game::make_valid_yellow_save(),
            state_bytes: vec![0; game::Platform::GameBoy.state_bytes()],
            audio_samples: Vec::new(),
            rom8: b'P',
            save_error: None,
        };
        let worker = Worker::new(session, runtime, video);
        (worker, dir)
    }

    #[test]
    fn stale_authority_rejected_for_state_changing_commands() {
        let (mut worker, dir) = new_mock_worker(true);
        // Establish agent control epoch 1.
        worker.control.transition(Owner::Agent);
        let active_epoch = worker.control.epoch();
        let stale_epoch = active_epoch + 10;

        // Step with stale epoch.
        let mut out = Outcome::default();
        worker
            .handle(
                Command::Step {
                    frames: 10,
                    keys: 0,
                    epoch: stale_epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("Rejected stale authority")
        );

        // Run with stale epoch.
        out = Outcome::default();
        worker
            .handle(
                Command::Run {
                    segments: vec![Segment {
                        keys: 0,
                        frames: 10,
                    }],
                    epoch: stale_epoch,
                    owner: Owner::Agent,
                    video: true,
                    observe: false,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("Rejected stale authority")
        );

        // Checkpoint with stale epoch.
        out = Outcome::default();
        worker
            .handle(
                Command::Checkpoint {
                    label: "chk".into(),
                    epoch: stale_epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("Rejected stale checkpoint authority")
        );

        // Restore with stale epoch.
        out = Outcome::default();
        worker
            .handle(
                Command::Restore {
                    checkpoint: "chk-id".into(),
                    epoch: stale_epoch,
                    owner: Owner::Agent,
                    instead_of: None,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("Rejected stale restore authority")
        );

        // Mark with stale epoch.
        out = Outcome::default();
        worker
            .handle(
                Command::Mark {
                    epoch: stale_epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("Rejected stale mark authority")
        );

        // Rewind with stale epoch.
        out = Outcome::default();
        worker
            .handle(
                Command::Rewind {
                    epoch: stale_epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("Rejected stale rewind authority")
        );

        // All also reject mismatched owner (e.g. Manual when active is Agent).
        out = Outcome::default();
        worker
            .handle(
                Command::Step {
                    frames: 10,
                    keys: 0,
                    epoch: active_epoch,
                    owner: Owner::Manual,
                },
                &mut out,
            )
            .unwrap();
        assert!(out.error.is_some());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn frame_budget_limits_and_headless_restrictions() {
        let (mut worker, dir) = new_mock_worker(true);
        worker.control.transition(Owner::Agent);
        let epoch = worker.control.epoch();

        // Step with 0 frames.
        let mut out = Outcome::default();
        worker
            .handle(
                Command::Step {
                    frames: 0,
                    keys: 0,
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("excessive frame budget")
        );

        // Step with > 120 frames.
        out = Outcome::default();
        worker
            .handle(
                Command::Step {
                    frames: 121,
                    keys: 0,
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(
            out.error
                .as_ref()
                .unwrap()
                .contains("excessive frame budget")
        );

        let (mut headless, hdir) = new_mock_worker(false);
        headless.control.transition(Owner::Agent);
        let hepoch = headless.control.epoch();

        // Headless rejects Step.
        out = Outcome::default();
        headless
            .handle(
                Command::Step {
                    frames: 60,
                    keys: 0,
                    epoch: hepoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(out.error.as_deref(), Some("This worker runs without video"));

        // Headless rejects Run with video: true.
        out = Outcome::default();
        headless
            .handle(
                Command::Run {
                    segments: vec![Segment {
                        keys: 0,
                        frames: 60,
                    }],
                    epoch: hepoch,
                    owner: Owner::Agent,
                    video: true,
                    observe: false,
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(out.error.as_deref(), Some("This worker runs without video"));

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(hdir);
    }

    #[test]
    fn autosave_rules_changing_sram_stable_sram_and_persist_failure() {
        let (mut worker, dir) = new_mock_worker(true);
        let valid_save1 = game::make_valid_yellow_save();
        let mut valid_save2 = valid_save1.clone();
        // Modify level in party member to make valid_save2 different but valid.
        valid_save2[0x2f34 + 33] = 6;
        let checksum = !valid_save2[0x2598..0x3523]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        valid_save2[0x3523] = checksum;

        worker.runtime.save_bytes = valid_save1.clone();
        let mut out = Outcome::default();

        // 30 frames: too soon (< 60 frames), nothing inspected.
        worker.frame = 30;
        worker.autosave(&mut out);
        assert!(worker.observed_save.is_none());
        assert_eq!(worker.session.revision(), 0);

        // Frame 60: first sample of valid_save1 recorded, not yet persisted.
        worker.frame = 60;
        worker.autosave(&mut out);
        assert_eq!(worker.observed_save.as_ref(), Some(&valid_save1));
        assert_eq!(worker.session.revision(), 0);

        // Changing SRAM before next sample: set to valid_save2.
        worker.runtime.save_bytes = valid_save2.clone();
        worker.frame = 120;
        worker.autosave(&mut out);
        // Observed save updated, but not persisted because save1 != save2.
        assert_eq!(worker.observed_save.as_ref(), Some(&valid_save2));
        assert_eq!(worker.session.revision(), 0);

        // Frame 180: stable across 60 frames! Now it persists.
        worker.frame = 180;
        worker.autosave(&mut out);
        assert_eq!(worker.session.revision(), 0);
        worker.publish_due(&mut out);
        assert_eq!(worker.session.revision(), 1);
        assert!(out.save_error.is_none());

        // Injected persist failure pauses the worker.
        worker.runtime.save_error = Some("simulated flash read failure".into());
        worker.control.transition(Owner::Agent);
        worker.frame = 240;
        worker.autosave(&mut out);
        assert_eq!(worker.control.owner(), Owner::Paused);
        assert!(
            out.save_error
                .as_ref()
                .unwrap()
                .contains("simulated flash read failure")
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mark_and_rewind_round_trip() {
        let (mut worker, dir) = new_mock_worker(true);
        worker.control.transition(Owner::Agent);
        let epoch = worker.control.epoch();

        worker.frame = 15;
        let mut out = Outcome::default();
        worker
            .handle(
                Command::Mark {
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(out.error.is_none());
        assert!(worker.mark.is_some());

        // Advance frames.
        worker.frame = 100;

        // Rewind restores frame to 15.
        out = Outcome::default();
        worker
            .handle(
                Command::Rewind {
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(out.error.is_none());
        assert_eq!(worker.frame, 15);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn serve_stream_handles_oversized_commands_and_eof_persistence() {
        let (mut worker, dir) = new_mock_worker(true);
        // An oversized line (> 4096 bytes).
        let oversized = format!("{}\n", "x".repeat(5000));
        let mut output = Vec::new();
        let err = serve(&mut worker, oversized.as_bytes(), &mut output);
        assert!(err.is_err());
        assert!(
            err.unwrap_err()
                .to_string()
                .contains("truncated or too large")
        );

        // Clean EOF persists valid save if unpersisted.
        let empty_input = b"";
        let mut out2 = Vec::new();
        serve(&mut worker, &empty_input[..], &mut out2).unwrap();
        assert_eq!(worker.session.revision(), 1);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_refuses_a_checkpoint_older_than_a_newer_save() {
        let (mut worker, dir) = new_mock_worker(false);
        worker.runtime.state_bytes[..4]
            .copy_from_slice(&game::Platform::GameBoy.state_magic().to_le_bytes());
        worker.control.transition(Owner::Agent);
        let epoch = worker.control.epoch();
        let progress = worker.runtime.save_bytes.clone();

        // A checkpoint before the game was ever saved.
        worker.runtime.save_bytes = vec![0; game::SAVE_SIZE];
        let mut out = Outcome::default();
        worker
            .handle(
                Command::Checkpoint {
                    label: "before".into(),
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        let before = out.checkpoint.expect("checkpoint id");

        // The game saves: a new revision with progress the checkpoint lacks.
        worker.runtime.save_bytes = progress.clone();
        out = Outcome::default();
        worker.handle(Command::Flush, &mut out).unwrap();
        assert_eq!(worker.session.revision(), 1);

        out = Outcome::default();
        worker
            .handle(
                Command::Restore {
                    checkpoint: before.clone(),
                    epoch,
                    owner: Owner::Agent,
                    instead_of: None,
                },
                &mut out,
            )
            .unwrap();
        let error = out.error.expect("refused");
        assert!(error.contains("roll that save back"), "{error}");
        assert_eq!(worker.runtime.save_bytes, progress);
        assert_eq!(worker.session.revision(), 1);

        // Going back on purpose names the save that is left behind. Naming
        // another one is a request from before that save.
        let back = |worker: &mut Worker<MockRuntime>, revision| {
            let mut out = Outcome::default();
            let command = Command::Restore {
                checkpoint: before.clone(),
                epoch,
                owner: Owner::Agent,
                instead_of: Some(revision),
            };
            worker.handle(command, &mut out).unwrap();
            out.error
        };
        assert!(back(&mut worker, 0).is_some());
        assert!(back(&mut worker, 2).is_some());
        assert_eq!(back(&mut worker, 1), None);
        assert_eq!(worker.runtime.save_bytes, vec![0; game::SAVE_SIZE]);
        // The older save alone is never published over the newer one, and it
        // is not exported as if it were the newest.
        worker
            .handle(Command::Flush, &mut Outcome::default())
            .unwrap();
        let mut out = Outcome::default();
        worker.handle(Command::Export, &mut out).unwrap();
        assert!(out.export.is_none() && out.save_error.is_some());
        assert_eq!(worker.session.revision(), 1);
        assert_eq!(worker.session.revision_save(1).unwrap(), progress);
        // Once the game saves what the newest revision holds, play is there
        // again, and it can be exported.
        worker.runtime.save_bytes = progress;
        let mut out = Outcome::default();
        worker.handle(Command::Export, &mut out).unwrap();
        assert!(out.export.is_some(), "{:?}", out.save_error);
        assert!(!worker.session.gone_back());
        assert_eq!(worker.session.revision(), 1);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_discards_a_write_outside_the_save_block() {
        // Crystal writes party mail when an egg is handed over, without
        // saving; going back to try again must stay allowed.
        let (mut worker, dir) = new_mock_worker(false);
        worker.runtime.state_bytes[..4]
            .copy_from_slice(&game::Platform::GameBoy.state_magic().to_le_bytes());
        worker.control.transition(Owner::Agent);
        let epoch = worker.control.epoch();
        let mut out = Outcome::default();
        worker.handle(Command::Flush, &mut out).unwrap();
        out = Outcome::default();
        worker
            .handle(
                Command::Checkpoint {
                    label: "egg".into(),
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        let egg = out.checkpoint.expect("checkpoint id");
        worker.runtime.save_bytes[0x1000] ^= 0xff;
        assert!(
            game::Game::Yellow
                .inspect_save(&worker.runtime.save_bytes)
                .is_ok()
        );
        out = Outcome::default();
        worker
            .handle(
                Command::Restore {
                    checkpoint: egg,
                    epoch,
                    owner: Owner::Agent,
                    instead_of: None,
                },
                &mut out,
            )
            .unwrap();
        assert!(out.error.is_none(), "{:?}", out.error);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rewind_and_restore_refuse_to_lose_a_save() {
        let (mut worker, dir) = new_mock_worker(false);
        worker.runtime.state_bytes[..4]
            .copy_from_slice(&game::Platform::GameBoy.state_magic().to_le_bytes());
        worker.control.transition(Owner::Agent);
        let epoch = worker.control.epoch();
        let progress = worker.runtime.save_bytes.clone();
        let agent = |worker: &mut Worker<MockRuntime>, command| {
            let mut out = Outcome::default();
            worker.handle(command, &mut out).unwrap();
            out
        };

        // Before any save: a checkpoint and a mark on blank SRAM.
        worker.runtime.save_bytes = vec![0; game::SAVE_SIZE];
        let before = agent(
            &mut worker,
            Command::Checkpoint {
                label: "before".into(),
                epoch,
                owner: Owner::Agent,
            },
        )
        .checkpoint
        .unwrap();
        agent(
            &mut worker,
            Command::Mark {
                epoch,
                owner: Owner::Agent,
            },
        );

        // The game saves; nothing is published yet.
        worker.runtime.save_bytes = progress.clone();
        let error = agent(
            &mut worker,
            Command::Restore {
                checkpoint: before.clone(),
                epoch,
                owner: Owner::Agent,
                instead_of: None,
            },
        )
        .error
        .expect("unpublished save protected");
        assert!(error.contains("not published yet"), "{error}");
        assert_eq!(worker.runtime.save_bytes, progress);

        // Once published, rewinding to the mark is refused too.
        agent(&mut worker, Command::Flush);
        assert_eq!(worker.session.revision(), 1);
        let error = agent(
            &mut worker,
            Command::Rewind {
                epoch,
                owner: Owner::Agent,
            },
        )
        .error
        .expect("published save protected");
        assert!(error.contains("roll that save back"), "{error}");
        assert_eq!(worker.runtime.save_bytes, progress);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_clears_previous_mark() {
        let (mut worker, dir) = new_mock_worker(false);
        worker.runtime.state_bytes[..4]
            .copy_from_slice(&game::Platform::GameBoy.state_magic().to_le_bytes());
        worker.control.transition(Owner::Agent);
        let epoch = worker.control.epoch();

        // Create a checkpoint at frame 5.
        worker.frame = 5;
        let mut out = Outcome::default();
        worker
            .handle(
                Command::Checkpoint {
                    label: "cp".into(),
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        let cp = out.checkpoint.expect("checkpoint id");

        // Create a mark at frame 20.
        worker.frame = 20;
        out = Outcome::default();
        worker
            .handle(
                Command::Mark {
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert!(worker.mark.is_some());

        // Restore the checkpoint; mark must be cleared.
        out = Outcome::default();
        worker
            .handle(
                Command::Restore {
                    checkpoint: cp,
                    epoch,
                    owner: Owner::Agent,
                    instead_of: None,
                },
                &mut out,
            )
            .unwrap();
        assert!(out.error.is_none());
        assert!(worker.mark.is_none());

        let new_epoch = worker.control.epoch();
        out = Outcome::default();
        worker
            .handle(
                Command::Rewind {
                    epoch: new_epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(out.error.as_deref(), Some("No mark to rewind to"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_unsupported_button_bits_and_masks_shoulder_keys_on_game_boy() {
        struct RecordingRuntime {
            seen: Vec<u16>,
            save: Vec<u8>,
        }
        impl CoreRuntime for RecordingRuntime {
            fn engine(&self) -> &str {
                "test-engine-v1"
            }
            fn run(&mut self, keys: &[u16], video: bool) -> Result<Option<Vec<u8>>> {
                self.seen.extend_from_slice(keys);
                Ok(video.then(|| vec![0; pokebrute::protocol::FRAME_BYTES]))
            }
            fn configure_audio(&mut self, _rate: u32) -> Result<()> {
                Ok(())
            }
            fn read_audio(&mut self, _max_frames: usize) -> Vec<i16> {
                Vec::new()
            }
            fn read_memory(&mut self) -> Result<Vec<u8>> {
                Ok(vec![0; SNAPSHOT_BYTES])
            }
            fn title_byte(&mut self) -> u8 {
                b'P'
            }
            fn save(&mut self) -> Result<Vec<u8>> {
                Ok(self.save.clone())
            }
            fn save_state(&mut self) -> Result<Vec<u8>> {
                Ok(vec![0; Platform::GameBoy.state_bytes()])
            }
            fn load_state(&mut self, _state: &[u8], _save: &[u8]) -> Result<()> {
                Ok(())
            }
        }

        let dir = test_dir("buttons");
        let session = Session::mock(&dir).unwrap();
        let runtime = RecordingRuntime {
            seen: Vec::new(),
            save: game::make_valid_yellow_save(),
        };
        let mut worker = Worker::new(session, runtime, true);
        let epoch = worker.control.transition(Owner::Agent);

        let mut out = Outcome::default();
        worker
            .handle(
                Command::Step {
                    frames: 1,
                    keys: 1 << 10,
                    epoch,
                    owner: Owner::Agent,
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(
            out.error.as_deref(),
            Some("Rejected unsupported button bits")
        );
        assert!(worker.runtime.seen.is_empty());

        out = Outcome::default();
        worker
            .handle(
                Command::Run {
                    segments: vec![Segment {
                        keys: 1 << 10,
                        frames: 1,
                    }],
                    epoch,
                    owner: Owner::Agent,
                    video: false,
                    observe: false,
                },
                &mut out,
            )
            .unwrap();
        assert_eq!(
            out.error.as_deref(),
            Some("Input schedule contains unsupported button bits")
        );
        assert!(worker.runtime.seen.is_empty());

        // On Game Boy, L (512) and R (256) are masked off while A (1) passes through.
        out = Outcome::default();
        worker
            .handle(
                Command::Run {
                    segments: vec![Segment {
                        keys: pokebrute::protocol::KEY_L | pokebrute::protocol::KEY_R | 1,
                        frames: 2,
                    }],
                    epoch,
                    owner: Owner::Agent,
                    video: false,
                    observe: false,
                },
                &mut out,
            )
            .unwrap();
        assert!(out.error.is_none());
        assert_eq!(worker.runtime.seen, vec![1, 1]);

        let _ = fs::remove_dir_all(dir);
    }
}

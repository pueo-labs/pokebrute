//! Deterministic playback of a proof's inputs with video, audio, pause,
//! speed control, and saved-state marker jumps.

use crate::{
    Result,
    proof::{self, Inputs, Proof},
    protocol::MAX_RUN_FRAMES,
};

/// Whether the window is playing a saved recording or a live game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackMode {
    Replay,
    Live,
}

impl PlaybackMode {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Replay => "REPLAY",
            Self::Live => "LIVE",
        }
    }
}

/// Replay speed multiplier. Normal speed (1x) is the default; faster speeds
/// are chosen by the viewer and mute audio.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReplaySpeed {
    #[default]
    X1 = 1,
    X2 = 2,
    X4 = 4,
    X8 = 8,
}

impl ReplaySpeed {
    pub fn factor(self) -> u32 {
        self as u32
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::X1 => Self::X2,
            Self::X2 => Self::X4,
            Self::X4 => Self::X8,
            Self::X8 => Self::X1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::X1 => "1x",
            Self::X2 => "2x",
            Self::X4 => "4x",
            Self::X8 => "8x",
        }
    }

    pub fn is_fast(self) -> bool {
        self != Self::X1
    }

    pub fn audio_enabled(self) -> bool {
        self == Self::X1
    }
}

/// Named frame position a viewer can jump to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub label: String,
    pub frame: u64,
}

/// Labelled skip between two frames of the original recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    pub from_frame: u64,
    pub to_frame: u64,
    pub caption: String,
}

/// Default jump markers for a proof recording.
pub fn markers_for_proof(proof: &Proof) -> Vec<Marker> {
    let mut markers = vec![Marker {
        label: "Start".into(),
        frame: 0,
    }];
    if proof.found.frame > 0 && proof.found.frame <= proof.frames {
        markers.push(Marker {
            label: "Found".into(),
            frame: proof.found.frame,
        });
    }
    if proof.frames > proof.found.frame {
        let label = if proof.saved.is_some() {
            "Saved"
        } else {
            "End"
        };
        markers.push(Marker {
            label: label.into(),
            frame: proof.frames,
        });
    }
    markers
}

/// Format a frame count as game time at 60 frames per second.
pub fn format_game_time(frames: u64) -> String {
    let secs = frames / 60;
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Caption describing how much game time a cut skipped.
pub fn cut_caption(skipped_frames: u64) -> String {
    format!("Skipped {} of game time", format_game_time(skipped_frames))
}

/// Status caption for replay playback. Always identifies REPLAY mode and real
/// game time, includes speed when faster than 1x, and never says LIVE.
pub fn status_caption(
    speed: ReplaySpeed,
    frame: u64,
    total_frames: u64,
    cut: Option<&Cut>,
) -> String {
    let current = format_game_time(frame);
    let total = format_game_time(total_frames);
    let mut caption = if speed.is_fast() {
        format!(
            "{}  |  {}  |  Game time {current} / {total}",
            PlaybackMode::Replay.badge(),
            speed.label()
        )
    } else {
        format!(
            "{}  |  Game time {current} / {total}",
            PlaybackMode::Replay.badge()
        )
    };
    if let Some(cut) = cut {
        caption.push_str("  |  ");
        caption.push_str(&cut.caption);
    }
    caption
}

/// Streaming cursor over run-length encoded proof inputs.
#[derive(Debug, Clone)]
pub struct InputCursor {
    runs: Vec<(u8, u32)>,
    run_index: usize,
    offset_in_run: u32,
    frame: u64,
    total_frames: u64,
}

impl InputCursor {
    pub fn new(inputs: &Inputs) -> Self {
        Self {
            runs: inputs.runs().to_vec(),
            run_index: 0,
            offset_in_run: 0,
            frame: 0,
            total_frames: inputs.frames(),
        }
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn total_frames(&self) -> u64 {
        self.total_frames
    }

    pub fn remaining(&self) -> u64 {
        self.total_frames.saturating_sub(self.frame)
    }

    pub fn finished(&self) -> bool {
        self.frame >= self.total_frames
    }

    /// Fill `out` with up to `max_frames` upcoming key masks and advance.
    pub fn take(&mut self, max_frames: usize, out: &mut Vec<u8>) -> usize {
        out.clear();
        let mut left = max_frames;
        while left > 0 && self.run_index < self.runs.len() {
            let (keys, run_len) = self.runs[self.run_index];
            let available = run_len - self.offset_in_run;
            let take = available.min(u32::try_from(left).unwrap_or(u32::MAX));
            out.extend(std::iter::repeat_n(keys, take as usize));
            self.offset_in_run += take;
            self.frame += u64::from(take);
            left -= take as usize;
            if self.offset_in_run >= run_len {
                self.run_index += 1;
                self.offset_in_run = 0;
            }
        }
        out.len()
    }

    /// Reposition the cursor to `target_frame`, clamped to `total_frames`.
    pub fn seek(&mut self, target_frame: u64) {
        let mut left = target_frame.min(self.total_frames);
        self.run_index = 0;
        self.offset_in_run = 0;
        self.frame = left;
        while left > 0 && self.run_index < self.runs.len() {
            let run_len = u64::from(self.runs[self.run_index].1);
            if left >= run_len {
                left -= run_len;
                self.run_index += 1;
            } else {
                self.offset_in_run = left as u32;
                left = 0;
            }
        }
    }
}

/// Captured engine state, SRAM, and optional video frame at a marker.
#[derive(Debug, Clone)]
pub struct SavedMark {
    pub label: String,
    pub frame: u64,
    pub state: Vec<u8>,
    pub save: Vec<u8>,
    pub pixels: Option<Vec<u8>>,
}

/// Emulator operations needed by `ReplaySession`.
pub trait ReplayMachine {
    fn run_frames(&mut self, keys: &[u8], video: bool) -> Result<Option<Vec<u8>>>;
    fn configure_audio(&mut self, rate: u32) -> Result<()>;
    fn read_audio(&mut self, max_frames: usize) -> Vec<i16>;
    fn read_memory(&mut self) -> Result<Vec<u8>>;
    fn read_sram(&mut self) -> Result<Vec<u8>>;
    fn save_state(&mut self) -> Result<Vec<u8>>;
    fn load_state(&mut self, state: &[u8], save: &[u8]) -> Result<()>;
    fn model(&mut self) -> Result<u8>;
}

/// Result of advancing a replay session by one step.
#[derive(Debug, Clone)]
pub struct StepOutcome {
    pub frame: u64,
    pub finished: bool,
    pub pixels: Option<Vec<u8>>,
    pub audio: Vec<i16>,
    pub reached_marker: Option<String>,
}

const MAX_AUDIO_FRAMES: usize = 4096;

/// Drives a recording from frame 0, caching saved states at markers for jumps.
pub struct ReplaySession<M: ReplayMachine> {
    machine: M,
    cursor: InputCursor,
    markers: Vec<Marker>,
    saved_marks: Vec<SavedMark>,
    scratch_keys: Vec<u8>,
}

impl<M: ReplayMachine> ReplaySession<M> {
    pub fn new(mut machine: M, inputs: &Inputs, mut markers: Vec<Marker>) -> Result<Self> {
        let total = inputs.frames();
        markers.retain(|marker| marker.frame <= total);
        markers.sort_by_key(|marker| marker.frame);
        markers.dedup_by_key(|marker| marker.frame);
        if markers.first().is_none_or(|marker| marker.frame != 0) {
            markers.insert(
                0,
                Marker {
                    label: "Start".into(),
                    frame: 0,
                },
            );
        }
        let start_mark = SavedMark {
            label: markers[0].label.clone(),
            frame: 0,
            state: machine.save_state()?,
            save: machine.read_sram()?,
            pixels: None,
        };
        Ok(Self {
            machine,
            cursor: InputCursor::new(inputs),
            markers,
            saved_marks: vec![start_mark],
            scratch_keys: Vec::new(),
        })
    }

    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    pub fn captured_frames(&self) -> Vec<u64> {
        self.saved_marks.iter().map(|mark| mark.frame).collect()
    }

    pub fn frame(&self) -> u64 {
        self.cursor.frame()
    }

    pub fn total_frames(&self) -> u64 {
        self.cursor.total_frames()
    }

    pub fn finished(&self) -> bool {
        self.cursor.finished()
    }

    pub fn machine_mut(&mut self) -> &mut M {
        &mut self.machine
    }

    fn has_saved_mark(&self, frame: u64) -> bool {
        self.saved_marks.iter().any(|mark| mark.frame == frame)
    }

    fn next_uncaptured_marker(&self, after: u64, through: u64) -> Option<Marker> {
        self.markers
            .iter()
            .find(|marker| {
                marker.frame > after
                    && marker.frame <= through
                    && !self.has_saved_mark(marker.frame)
            })
            .cloned()
    }

    fn capture_mark(&mut self, marker: &Marker, pixels: Option<Vec<u8>>) -> Result<()> {
        if self.has_saved_mark(marker.frame) {
            return Ok(());
        }
        let saved = SavedMark {
            label: marker.label.clone(),
            frame: marker.frame,
            state: self.machine.save_state()?,
            save: self.machine.read_sram()?,
            pixels,
        };
        let insert_at = self
            .saved_marks
            .partition_point(|mark| mark.frame < saved.frame);
        self.saved_marks.insert(insert_at, saved);
        Ok(())
    }

    /// Advance by up to `max_frames`, stopping on an uncaptured marker so its
    /// saved state is recorded for future jumps.
    pub fn step(&mut self, max_frames: usize, video: bool, audio: bool) -> Result<StepOutcome> {
        let cap = max_frames.min(MAX_RUN_FRAMES as usize);
        if self.cursor.finished() || cap == 0 {
            return Ok(StepOutcome {
                frame: self.cursor.frame(),
                finished: self.cursor.finished(),
                pixels: None,
                audio: Vec::new(),
                reached_marker: None,
            });
        }
        let cur = self.cursor.frame();
        let through = cur.saturating_add(cap as u64);
        let target_marker = self.next_uncaptured_marker(cur, through);
        let budget = match &target_marker {
            Some(marker) => (marker.frame - cur) as usize,
            None => cap,
        };
        self.cursor.take(budget, &mut self.scratch_keys);
        let pixels = self.machine.run_frames(&self.scratch_keys, video)?;
        let audio_samples = if audio {
            self.machine.read_audio(MAX_AUDIO_FRAMES)
        } else {
            Vec::new()
        };
        let reached_marker = if let Some(marker) = target_marker {
            self.capture_mark(&marker, pixels.clone())?;
            Some(marker.label)
        } else {
            None
        };
        Ok(StepOutcome {
            frame: self.cursor.frame(),
            finished: self.cursor.finished(),
            pixels,
            audio: audio_samples,
            reached_marker,
        })
    }

    /// Jump to `target_frame` using the latest saved marker at or before it.
    pub fn jump_to(&mut self, target_frame: u64) -> Result<Option<Vec<u8>>> {
        let target = target_frame.min(self.cursor.total_frames());
        let mark = self
            .saved_marks
            .iter()
            .rfind(|mark| mark.frame <= target)
            .ok_or("Replay session has no starting state")?
            .clone();
        self.machine.load_state(&mark.state, &mark.save)?;
        self.cursor.seek(mark.frame);
        if mark.frame == target {
            return Ok(mark.pixels);
        }
        let mut last_pixels = None;
        while self.cursor.frame() < target {
            let cur = self.cursor.frame();
            let remaining = (target - cur).min(u64::from(MAX_RUN_FRAMES));
            let through = cur + remaining;
            let next_marker = self.next_uncaptured_marker(cur, through);
            let budget = match &next_marker {
                Some(marker) => (marker.frame - cur) as usize,
                None => remaining as usize,
            };
            self.cursor.take(budget, &mut self.scratch_keys);
            let render = self.cursor.frame() == target;
            let pixels = self.machine.run_frames(&self.scratch_keys, render)?;
            if let Some(marker) = next_marker {
                self.capture_mark(&marker, pixels.clone())?;
            }
            if render {
                last_pixels = pixels;
            }
        }
        Ok(last_pixels)
    }

    /// Replay the entire input stream from frame 0 with video enabled,
    /// returning the same snapshots that `proof::compare` checks.
    pub fn replay_proof_with_video(
        &mut self,
        found_frame: u64,
        batch_frames: usize,
    ) -> Result<proof::Replayed> {
        if found_frame == 0 || found_frame > self.total_frames() {
            return Err("The find is not at a frame the inputs reach".into());
        }
        self.jump_to(0)?;
        let model = self.machine.model()?;
        let batch = batch_frames.clamp(1, MAX_RUN_FRAMES as usize);
        let run_to = |cursor: &mut InputCursor,
                      machine: &mut M,
                      keys: &mut Vec<u8>,
                      target: u64|
         -> Result<()> {
            while cursor.frame() < target {
                let step = (target - cursor.frame()).min(batch as u64) as usize;
                cursor.take(step, keys);
                machine.run_frames(keys, true)?;
            }
            Ok(())
        };
        run_to(
            &mut self.cursor,
            &mut self.machine,
            &mut self.scratch_keys,
            found_frame - 1,
        )?;
        let before = self.machine.read_memory()?;
        self.cursor.take(1, &mut self.scratch_keys);
        self.machine.run_frames(&self.scratch_keys, true)?;
        let found = self.machine.read_memory()?;
        let total = self.total_frames();
        run_to(
            &mut self.cursor,
            &mut self.machine,
            &mut self.scratch_keys,
            total,
        )?;
        let end = self.machine.read_memory()?;
        let sram = self.machine.read_sram()?;
        Ok(proof::Replayed::from_parts(before, found, end, sram, model))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::Machine;

    #[derive(Clone)]
    struct FakeMachine {
        frame: u64,
        trace: u8,
        sram: Vec<u8>,
        audio_rate: u32,
        video_calls: usize,
        loads: usize,
    }

    impl FakeMachine {
        fn new() -> Self {
            Self {
                frame: 0,
                trace: 1,
                sram: vec![0; 4],
                audio_rate: 0,
                video_calls: 0,
                loads: 0,
            }
        }
    }

    impl Machine for FakeMachine {
        fn run(&mut self, keys: &[u8]) -> Result<()> {
            self.run_frames(keys, false).map(|_| ())
        }

        fn memory(&mut self) -> Result<Vec<u8>> {
            self.read_memory()
        }

        fn sram(&mut self) -> Result<Vec<u8>> {
            self.read_sram()
        }

        fn model(&mut self) -> Result<u8> {
            ReplayMachine::model(self)
        }
    }

    impl ReplayMachine for FakeMachine {
        fn run_frames(&mut self, keys: &[u8], video: bool) -> Result<Option<Vec<u8>>> {
            for &key in keys {
                self.frame += 1;
                self.trace = self
                    .trace
                    .wrapping_mul(31)
                    .wrapping_add(key.wrapping_add(1));
                self.sram[0] = self.trace;
                self.sram[1] = self.frame as u8;
            }
            if video {
                self.video_calls += 1;
                Ok(Some(vec![self.trace, self.frame as u8, 0, 255]))
            } else {
                Ok(None)
            }
        }

        fn configure_audio(&mut self, rate: u32) -> Result<()> {
            self.audio_rate = rate;
            Ok(())
        }

        fn read_audio(&mut self, max_frames: usize) -> Vec<i16> {
            if self.audio_rate == 0 {
                return Vec::new();
            }
            let frames = max_frames.min(2);
            vec![self.frame as i16; frames * 2]
        }

        fn read_memory(&mut self) -> Result<Vec<u8>> {
            let mut mem = self.frame.to_le_bytes().to_vec();
            mem.push(self.trace);
            Ok(mem)
        }

        fn read_sram(&mut self) -> Result<Vec<u8>> {
            Ok(self.sram.clone())
        }

        fn save_state(&mut self) -> Result<Vec<u8>> {
            let mut state = self.frame.to_le_bytes().to_vec();
            state.push(self.trace);
            Ok(state)
        }

        fn load_state(&mut self, state: &[u8], save: &[u8]) -> Result<()> {
            self.loads += 1;
            self.frame = u64::from_le_bytes(state[..8].try_into().unwrap());
            self.trace = state[8];
            self.sram = save.to_vec();
            Ok(())
        }

        fn model(&mut self) -> Result<u8> {
            Ok(0x80)
        }
    }

    #[test]
    fn input_cursor_streams_and_seeks_across_runs() {
        let inputs = Inputs::decode("1:3 2:2 4:4").unwrap();
        let mut cursor = InputCursor::new(&inputs);
        let mut out = Vec::new();
        assert_eq!(cursor.total_frames(), 9);
        assert_eq!(cursor.take(4, &mut out), 4);
        assert_eq!(out, vec![1, 1, 1, 2]);
        assert_eq!(cursor.frame(), 4);
        assert_eq!(cursor.take(10, &mut out), 5);
        assert_eq!(out, vec![2, 4, 4, 4, 4]);
        assert!(cursor.finished());
        cursor.seek(3);
        assert_eq!(cursor.frame(), 3);
        assert_eq!(cursor.take(3, &mut out), 3);
        assert_eq!(out, vec![2, 2, 4]);
        cursor.seek(99);
        assert_eq!(cursor.frame(), 9);
        assert!(cursor.finished());
    }

    #[test]
    fn mode_and_captions_default_to_1x_and_never_mix_live() {
        assert_eq!(PlaybackMode::Replay.badge(), "REPLAY");
        assert_eq!(PlaybackMode::Live.badge(), "LIVE");
        let speed = ReplaySpeed::default();
        assert_eq!(speed, ReplaySpeed::X1);
        assert!(speed.audio_enabled());
        assert!(!speed.is_fast());
        assert_eq!(speed.cycle(), ReplaySpeed::X2);
        assert!(!ReplaySpeed::X2.audio_enabled());
        assert_eq!(ReplaySpeed::X8.cycle(), ReplaySpeed::X1);

        let caption_1x = status_caption(ReplaySpeed::X1, 120, 3600, None);
        assert!(caption_1x.starts_with("REPLAY"));
        assert!(caption_1x.contains("00:02 / 01:00"));
        assert!(!caption_1x.contains("LIVE"));
        assert!(!caption_1x.contains("1x"));

        let cut = Cut {
            from_frame: 120,
            to_frame: 3720,
            caption: cut_caption(3600),
        };
        let caption_fast = status_caption(ReplaySpeed::X4, 3720, 7200, Some(&cut));
        assert!(caption_fast.starts_with("REPLAY"));
        assert!(caption_fast.contains("4x"));
        assert!(caption_fast.contains("01:02 / 02:00"));
        assert!(caption_fast.contains("Skipped 01:00 of game time"));
        assert!(!caption_fast.contains("LIVE"));
        assert_eq!(format_game_time(3661 * 60), "1:01:01");
    }

    #[test]
    fn replay_session_captures_markers_and_jumps_via_saved_states() {
        let inputs = Inputs::decode("0:10 1:5 2:10").unwrap();
        let markers = vec![
            Marker {
                label: "Found".into(),
                frame: 15,
            },
            Marker {
                label: "End".into(),
                frame: 25,
            },
        ];
        let mut session = ReplaySession::new(FakeMachine::new(), &inputs, markers).unwrap();
        assert_eq!(session.captured_frames(), vec![0]);

        let step1 = session.step(12, true, false).unwrap();
        assert_eq!(step1.frame, 12);
        assert!(step1.reached_marker.is_none());

        // Step crosses frame 15 marker, so it stops cleanly at 15 and captures it.
        let step2 = session.step(8, true, false).unwrap();
        assert_eq!(step2.frame, 15);
        assert_eq!(step2.reached_marker.as_deref(), Some("Found"));
        assert_eq!(session.captured_frames(), vec![0, 15]);
        let mem_at_15 = session.machine_mut().read_memory().unwrap();

        let step3 = session.step(20, true, false).unwrap();
        assert_eq!(step3.frame, 25);
        assert!(step3.finished);
        assert_eq!(step3.reached_marker.as_deref(), Some("End"));
        assert_eq!(session.captured_frames(), vec![0, 15, 25]);

        // Jumping to captured marker restores cached pixels immediately.
        let loads_before = session.machine_mut().loads;
        let jumped = session.jump_to(15).unwrap();
        assert_eq!(session.machine_mut().loads, loads_before + 1);
        assert_eq!(jumped, step2.pixels);
        assert_eq!(session.machine_mut().read_memory().unwrap(), mem_at_15);

        // Jumping to an uncaptured frame restores nearest prior marker and advances.
        let mid = session.jump_to(20).unwrap();
        assert_eq!(session.frame(), 20);
        assert!(mid.is_some());
    }

    #[test]
    fn replay_session_video_on_matches_proof_replay_hashes() {
        let inputs = Inputs::decode("0:20 1:4 0:10 2:3").unwrap();
        let found_frame = 34;
        let expected = proof::replay(&mut FakeMachine::new(), &inputs, found_frame).unwrap();
        let mut session = ReplaySession::new(FakeMachine::new(), &inputs, Vec::new()).unwrap();
        let actual = session.replay_proof_with_video(found_frame, 7).unwrap();
        assert_eq!(actual, expected);
        assert!(session.machine_mut().video_calls > 0);
    }
}

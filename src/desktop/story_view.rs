//! Crystal story presenter and offscreen board renderer (#155).
//!
//! Pure safe Rust driven by `pokebrute::skill` (`StatePage`, `SkillChoice`,
//! `SkillMenu`) and `pokebrute::campaign` (`CampaignEvaluation`). Keeps game
//! rules strictly outside Slint UI code and never holds a UI mutex during
//! IPC or native execution.

use super::show::ShowPalette;
use pokebrute::{
    campaign::CampaignEvaluation,
    observation::{Observation, Scene},
    replay::{Marker, ReplaySpeed, cut_caption, format_game_time},
    skill::{self, Chooser, Milestone, SkillChoice, SkillContext, SkillMenu, StatePage},
};
use std::collections::BTreeSet;

/// Recorded story event kinds marked on the replay timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StoryEventKind {
    Battle,
    LevelUp,
    Badge,
    Catch,
    Loss,
    Milestone,
}

impl StoryEventKind {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Battle => "BATTLE",
            Self::LevelUp => "LEVEL",
            Self::Badge => "BADGE",
            Self::Catch => "CATCH",
            Self::Loss => "LOSS",
            Self::Milestone => "MILESTONE",
        }
    }
}

/// One marked story event tied to an exact recording frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryMarker {
    pub frame: u64,
    pub kind: StoryEventKind,
    pub label: String,
    pub detail: String,
}

impl StoryMarker {
    #[allow(dead_code)]
    pub fn to_replay_marker(&self) -> Marker {
        Marker {
            label: format!("{}: {}", self.kind.tag(), self.label),
            frame: self.frame,
        }
    }

    pub fn timeline_caption(&self) -> String {
        let time = format_game_time(self.frame);
        if self.detail.is_empty() {
            format!("[{time}] {}: {}", self.kind.tag(), self.label)
        } else {
            format!(
                "[{time}] {}: {} - {}",
                self.kind.tag(),
                self.label,
                self.detail
            )
        }
    }
}

/// Playback pacing mode for story watching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceMode {
    Fast,
    Normal,
}

/// Pacing decision derived from current map, scene, and active story event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaceDecision {
    pub mode: PaceMode,
    pub speed: ReplaySpeed,
    pub reason: String,
}

/// Paces Crystal story playback: already-seen walking runs fast (4x), while
/// battles, badges, catches, level-ups, losses, and first visits play at 1x.
#[derive(Debug, Default, Clone)]
#[allow(dead_code)]
pub struct StoryPacer {
    seen_maps: BTreeSet<String>,
    seen_scenes: BTreeSet<String>,
}

#[allow(dead_code)]
impl StoryPacer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn decide(
        &mut self,
        place: &str,
        scene: &str,
        event: Option<StoryEventKind>,
    ) -> PaceDecision {
        let map_key = place.split(" (").next().unwrap_or(place).trim();
        let first_map = !map_key.is_empty()
            && map_key != "UNKNOWN"
            && self.seen_maps.insert(map_key.to_owned());
        let first_scene =
            !scene.is_empty() && scene != "UNKNOWN" && self.seen_scenes.insert(scene.to_owned());

        if let Some(kind) = event {
            return PaceDecision {
                mode: PaceMode::Normal,
                speed: ReplaySpeed::X1,
                reason: format!("{} at 1x", kind.tag()),
            };
        }
        if scene == "UNKNOWN" || map_key == "UNKNOWN" {
            return PaceDecision {
                mode: PaceMode::Normal,
                speed: ReplaySpeed::X1,
                reason: "Unknown state plays at 1x".into(),
            };
        }
        if scene.eq_ignore_ascii_case("Battle") {
            return PaceDecision {
                mode: PaceMode::Normal,
                speed: ReplaySpeed::X1,
                reason: "Battle plays at 1x".into(),
            };
        }
        if first_map {
            return PaceDecision {
                mode: PaceMode::Normal,
                speed: ReplaySpeed::X1,
                reason: format!("First visit to {map_key}"),
            };
        }
        if first_scene {
            return PaceDecision {
                mode: PaceMode::Normal,
                speed: ReplaySpeed::X1,
                reason: format!("First {scene} scene"),
            };
        }
        PaceDecision {
            mode: PaceMode::Fast,
            speed: ReplaySpeed::X4,
            reason: "Walking (seen map)".into(),
        }
    }
}

pub fn format_status_badge(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed {
        "" | "0" => "OK".into(),
        "UNKNOWN" => "UNKNOWN".into(),
        other => other.to_owned(),
    }
}

/// Pacing multiplier helper shared between `StoryPresenter` and `tasks::watch_episode_one`.
#[allow(dead_code)]
pub fn pace_mode_label(mode: PaceMode) -> &'static str {
    match mode {
        PaceMode::Fast => "FAST",
        PaceMode::Normal => "1X",
    }
}

#[allow(dead_code)]
pub fn chooser_label(chooser: Chooser) -> &'static str {
    match chooser {
        Chooser::Script => "Script",
        Chooser::Player => "Player",
        Chooser::Model => "Model",
        Chooser::DefaultFallback => "Fallback",
    }
}

/// Display row for one party member (missing values stay `"UNKNOWN"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamDisplayRow {
    pub name: String,
    pub level: String,
    pub hp: String,
    pub status: String,
    pub moves: String,
    pub egg: bool,
}

/// Display row for one legal offered skill option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionDisplayRow {
    pub index: usize,
    pub label: String,
    pub risk: String,
    pub why_now: String,
    pub chosen: bool,
    pub chooser: Option<String>,
}

/// Immutable story presentation snapshot pushed to the window or renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorySnapshot {
    pub title: String,
    pub is_demo: bool,
    pub goal_title: String,
    pub campaign_progress: Option<String>,
    pub place: String,
    pub scene: String,
    pub badges: String,
    pub money: String,
    pub team: Vec<TeamDisplayRow>,
    pub last_result: String,
    pub losses_line: String,
    pub chooser_label: String,
    pub choice_rationale: String,
    pub options: Vec<OptionDisplayRow>,
    pub timeline: Vec<StoryMarker>,
    pub pace: PaceDecision,
    pub skipped_caption: Option<String>,
}

/// Stateful presenter turning skill state pages and campaign evaluations into
/// `StorySnapshot`s ready for Slint properties or offscreen rendering.
#[derive(Debug, Default, Clone)]
#[allow(dead_code)]
pub struct StoryPresenter {
    pacer: StoryPacer,
    timeline: Vec<StoryMarker>,
    last_badges: Option<u8>,
    last_party_len: Option<usize>,
    last_lead_level: Option<u8>,
    last_in_battle: bool,
}

impl StoryPresenter {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Update the live presenter from a real game observation, recording
    /// timeline transitions (battle, badge, catch, level up) and producing a
    /// live `StorySnapshot` (`is_demo == false`).
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn update_from_observation(
        &mut self,
        observation: &Observation,
        goal: Milestone,
        context: &SkillContext,
        menu: &SkillMenu,
        choice: Option<&SkillChoice>,
        campaign: Option<&CampaignEvaluation>,
        episode: u8,
        skipped_frames: u64,
    ) -> StorySnapshot {
        let mut active_event = None;
        let frame = observation.frame;
        let in_battle = observation.scene == Scene::Battle;
        if in_battle && !self.last_in_battle {
            let label = observation
                .battle
                .as_ref()
                .and_then(|b| b.opponent.species.clone())
                .unwrap_or_else(|| "Battle".into());
            self.record_marker(StoryMarker {
                frame,
                kind: StoryEventKind::Battle,
                label,
                detail: "Entered battle".into(),
            });
            active_event = Some(StoryEventKind::Battle);
        }
        self.last_in_battle = in_battle;

        if let Some(badges) = observation.player.as_ref().map(|p| p.badges) {
            if let Some(prev) = self.last_badges
                && badges.count_ones() > prev.count_ones()
            {
                self.record_marker(StoryMarker {
                    frame,
                    kind: StoryEventKind::Badge,
                    label: format!("Badge #{}", badges.count_ones()),
                    detail: format!("Mask {badges:#04x}"),
                });
                active_event = Some(StoryEventKind::Badge);
            }
            self.last_badges = Some(badges);
        }

        if let Some(party) = observation.party.as_ref() {
            if let Some(prev_len) = self.last_party_len
                && party.len() > prev_len
            {
                let species = party
                    .last()
                    .and_then(|m| m.species.clone())
                    .unwrap_or_else(|| "Pokemon".into());
                self.record_marker(StoryMarker {
                    frame,
                    kind: StoryEventKind::Catch,
                    label: species,
                    detail: format!("Party size {}", party.len()),
                });
                active_event = Some(StoryEventKind::Catch);
            }
            self.last_party_len = Some(party.len());
            if let Some(lead) = party.first() {
                if let Some(prev_lvl) = self.last_lead_level
                    && lead.level > prev_lvl
                {
                    let species = lead.species.clone().unwrap_or_else(|| "Lead".into());
                    self.record_marker(StoryMarker {
                        frame,
                        kind: StoryEventKind::LevelUp,
                        label: format!("{species} Lv {}", lead.level),
                        detail: format!("Up from Lv {prev_lvl}"),
                    });
                    active_event = Some(StoryEventKind::LevelUp);
                }
                self.last_lead_level = Some(lead.level);
            }
        }

        let page = skill::build_state_page(goal, observation, context, menu);
        let mut snap = self.snapshot(
            &page,
            choice,
            Some(menu),
            campaign,
            episode,
            active_event,
            skipped_frames,
        );
        snap.title = "Crystal Story View (LIVE)".into();
        snap.is_demo = false;
        snap
    }

    #[allow(dead_code)]
    pub fn record_marker(&mut self, marker: StoryMarker) {
        self.timeline.push(marker);
        self.timeline.sort_by_key(|m| (m.frame, m.kind));
    }

    #[allow(dead_code)]
    pub fn timeline(&self) -> &[StoryMarker] {
        &self.timeline
    }

    #[allow(dead_code)]
    pub fn replay_markers(&self) -> Vec<Marker> {
        self.timeline
            .iter()
            .map(StoryMarker::to_replay_marker)
            .collect()
    }

    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn snapshot(
        &mut self,
        page: &StatePage,
        choice: Option<&SkillChoice>,
        menu: Option<&SkillMenu>,
        campaign: Option<&CampaignEvaluation>,
        episode: u8,
        active_event: Option<StoryEventKind>,
        skipped_frames: u64,
    ) -> StorySnapshot {
        let pace = self.pacer.decide(&page.place, &page.scene, active_event);
        let team = page
            .team
            .iter()
            .map(|member| TeamDisplayRow {
                name: member.species.clone(),
                level: member.level.clone(),
                hp: member.hp.clone(),
                status: format_status_badge(&member.status),
                moves: member.moves.join(", "),
                egg: member.egg,
            })
            .collect();

        let (chosen_label, chosen_by, choice_rationale) = match choice {
            Some(c) => (
                Some(format!("{:?}", c.skill)),
                chooser_label(c.chooser).to_owned(),
                c.rationale.clone(),
            ),
            None => (None, "Waiting".to_owned(), String::new()),
        };

        let options = if let Some(menu) = menu {
            menu.offered
                .iter()
                .enumerate()
                .map(|(index, offer)| {
                    let label = format!("{:?}", offer.skill);
                    let chosen = chosen_label.as_deref() == Some(label.as_str());
                    OptionDisplayRow {
                        index,
                        label,
                        risk: offer.risk.to_string(),
                        why_now: offer.why_now.clone(),
                        chosen,
                        chooser: chosen.then(|| chosen_by.clone()),
                    }
                })
                .collect()
        } else {
            page.options
                .iter()
                .enumerate()
                .map(|(index, label)| OptionDisplayRow {
                    index,
                    label: label.clone(),
                    risk: "unknown".into(),
                    why_now: String::new(),
                    chosen: false,
                    chooser: None,
                })
                .collect()
        };

        let campaign_progress = campaign.map(|eval| {
            format!(
                "Episode {episode}: {} done, {} pending, {} unknown",
                eval.done_count, eval.pending_count, eval.unknown_count
            )
        });
        let last_result = page
            .last_results
            .last()
            .cloned()
            .unwrap_or_else(|| "None yet".into());
        let losses_line = format!("Losses: {} (always visible)", page.losses);
        let skipped_caption = (skipped_frames > 0).then(|| cut_caption(skipped_frames));

        StorySnapshot {
            title: "Crystal Story View".into(),
            is_demo: false,
            goal_title: format!("Goal: {}", page.goal),
            campaign_progress,
            place: page.place.clone(),
            scene: page.scene.clone(),
            badges: page.badges.clone(),
            money: page.money.clone(),
            team,
            last_result,
            losses_line,
            chooser_label: chosen_by,
            choice_rationale,
            options,
            timeline: self.timeline.clone(),
            pace,
            skipped_caption,
        }
    }

    /// Clearly labelled synthetic Crystal Episode 1 demo snapshot for UI
    /// preview when no live story session is attached.
    pub fn demo_snapshot() -> StorySnapshot {
        StorySnapshot {
            title: "Crystal Story View (DEMO DATA)".into(),
            is_demo: true,
            goal_title: "Goal: Hive Badge (Azalea Gym)".into(),
            campaign_progress: Some("Episode 1: 4 done, 3 pending, 0 unknown".into()),
            place: "AZALEA_TOWN (15, 11)".into(),
            scene: "Overworld".into(),
            badges: "0x01 (Zephyr)".into(),
            money: "1,420".into(),
            team: vec![
                TeamDisplayRow {
                    name: "Quilava".into(),
                    level: "19".into(),
                    hp: "48 / 55".into(),
                    status: "OK".into(),
                    moves: "Ember, Smokescreen, Quick Attack, Leer".into(),
                    egg: false,
                },
                TeamDisplayRow {
                    name: "Geodude".into(),
                    level: "11".into(),
                    hp: "31 / 31".into(),
                    status: "OK".into(),
                    moves: "Tackle, Defense Curl, Mud-Slap, Rock Throw".into(),
                    egg: false,
                },
                TeamDisplayRow {
                    name: "Egg".into(),
                    level: "-".into(),
                    hp: "-".into(),
                    status: "OK".into(),
                    moves: String::new(),
                    egg: true,
                },
            ],
            last_result: "Cleared Slowpoke Well (2,914 frames)".into(),
            losses_line: "Losses: 1 (Bugsy Scyther attempt 1, visible)".into(),
            chooser_label: "Script".into(),
            choice_rationale: "Heal before Azalea Gym after 1 blackout.".into(),
            options: vec![
                OptionDisplayRow {
                    index: 0,
                    label: "HealAtCenter".into(),
                    risk: "low".into(),
                    why_now: "Lead HP below 90% after Slowpoke Well.".into(),
                    chosen: true,
                    chooser: Some("Script".into()),
                },
                OptionDisplayRow {
                    index: 1,
                    label: "ChallengeGym(Azalea)".into(),
                    risk: "medium".into(),
                    why_now: "Slowpoke Well cleared; Bugsy unlocked.".into(),
                    chosen: false,
                    chooser: None,
                },
                OptionDisplayRow {
                    index: 2,
                    label: "TrainLevels(Route33)".into(),
                    risk: "low".into(),
                    why_now: "Optional XP before rematch.".into(),
                    chosen: false,
                    chooser: None,
                },
            ],
            timeline: vec![
                StoryMarker {
                    frame: 12_400,
                    kind: StoryEventKind::Badge,
                    label: "Zephyr Badge".into(),
                    detail: "Violet Gym cleared".into(),
                },
                StoryMarker {
                    frame: 38_100,
                    kind: StoryEventKind::Catch,
                    label: "Geodude".into(),
                    detail: "Dark Cave Lv 4".into(),
                },
                StoryMarker {
                    frame: 52_600,
                    kind: StoryEventKind::LevelUp,
                    label: "Quilava Lv 14".into(),
                    detail: "Evolved from Cyndaquil".into(),
                },
                StoryMarker {
                    frame: 71_920,
                    kind: StoryEventKind::Loss,
                    label: "Blackout".into(),
                    detail: "Azalea Gym Scyther".into(),
                },
                StoryMarker {
                    frame: 75_100,
                    kind: StoryEventKind::Battle,
                    label: "Rival Silver".into(),
                    detail: "Azalea exit battle".into(),
                },
                StoryMarker {
                    frame: 78_340,
                    kind: StoryEventKind::Milestone,
                    label: "Slowpoke Well".into(),
                    detail: "Team Rocket cleared".into(),
                },
            ],
            pace: PaceDecision {
                mode: PaceMode::Normal,
                speed: ReplaySpeed::X1,
                reason: "First visit to AZALEA_TOWN".into(),
            },
            skipped_caption: Some(cut_caption(14_220)),
        }
    }
}

/// Minimal safe-Rust RGBA8 canvas with integer drawing and a crisp 5x7 ASCII
/// bitmap font shared with `fanout_view`.
pub(crate) struct Canvas {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<u8>,
}

impl Canvas {
    pub(crate) fn new(width: u32, height: u32, bg: [u8; 4]) -> Self {
        let count = (width as usize) * (height as usize);
        let mut pixels = Vec::with_capacity(count * 4);
        for _ in 0..count {
            pixels.extend_from_slice(&bg);
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    pub(crate) fn put_pixel(&mut self, x: i32, y: i32, color: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let off = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        self.pixels[off..off + 4].copy_from_slice(&color);
    }

    pub(crate) fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: [u8; 4]) {
        let x_end = x.saturating_add(w).min(self.width);
        let y_end = y.saturating_add(h).min(self.height);
        for py in y.min(self.height)..y_end {
            let row = (py as usize) * (self.width as usize) * 4;
            for px in x.min(self.width)..x_end {
                let off = row + (px as usize) * 4;
                self.pixels[off..off + 4].copy_from_slice(&color);
            }
        }
    }

    pub(crate) fn stroke_rect(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        thick: u32,
        color: [u8; 4],
    ) {
        if w == 0 || h == 0 || thick == 0 {
            return;
        }
        let t = thick.min(w).min(h);
        self.fill_rect(x, y, w, t, color);
        self.fill_rect(x, y + h - t, w, t, color);
        self.fill_rect(x, y, t, h, color);
        self.fill_rect(x + w - t, y, t, h, color);
    }

    pub(crate) fn fill_card(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        fill: [u8; 4],
        border: [u8; 4],
    ) {
        self.fill_rect(x, y, w, h, fill);
        self.stroke_rect(x, y, w, h, 2, border);
    }

    pub(crate) fn draw_line(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        thickness: i32,
        color: [u8; 4],
    ) {
        let mut x = x0;
        let mut y = y0;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let r = (thickness - 1).max(0);
        loop {
            for oy in -r..=r {
                for ox in -r..=r {
                    self.put_pixel(x + ox, y + oy, color);
                }
            }
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    pub(crate) fn draw_dashed_hline(
        &mut self,
        x0: u32,
        x1: u32,
        y: u32,
        dash_gap: (u32, u32),
        thick: u32,
        color: [u8; 4],
    ) {
        let (dash, gap) = dash_gap;
        let mut x = x0;
        while x < x1 {
            let seg = dash.min(x1 - x);
            self.fill_rect(x, y, seg, thick, color);
            x = x.saturating_add(dash + gap);
        }
    }

    pub(crate) fn draw_bar(
        &mut self,
        rect: (u32, u32, u32, u32),
        frac: f32,
        track: [u8; 4],
        fill: [u8; 4],
    ) {
        let (x, y, w, h) = rect;
        self.fill_rect(x, y, w, h, track);
        let filled = ((w as f32) * frac.clamp(0.0, 1.0)).round() as u32;
        if filled > 0 {
            self.fill_rect(x, y, filled.min(w), h, fill);
        }
    }

    pub(crate) fn draw_text(
        &mut self,
        x: u32,
        y: u32,
        scale: u32,
        color: [u8; 4],
        text: &str,
        max_chars: usize,
    ) {
        let s = scale.max(1);
        let step = 6 * s;
        let mut cx = x;
        for ch in text.chars().take(max_chars) {
            let glyph = glyph_5x7(ch);
            for (row_idx, bits) in glyph.iter().enumerate() {
                for col in 0..5u32 {
                    if (bits >> (4 - col)) & 1 == 1 {
                        self.fill_rect(cx + col * s, y + (row_idx as u32) * s, s, s, color);
                    }
                }
            }
            cx = cx.saturating_add(step);
            if cx >= self.width {
                break;
            }
        }
    }

    pub(crate) fn into_rgba(self) -> Vec<u8> {
        self.pixels
    }
}

/// Crisp 5x7 uppercase/ASCII bitmap glyphs (uppercase folds lowercase neatly
/// for compact legibility on 1280x720 boards).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x10, 0x1E, 0x01, 0x01, 0x1E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        ';' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08],
        _ => [0x00; 7],
    }
}

/// Render a high-contrast 1280x720 (or scaled) Crystal story board with goal,
/// team, pacing badge, offered options, who chose, visible losses, and
/// timeline markers. Uses geometric layout only (zero game frames/sprites).
pub fn render_story_board(
    snapshot: &StorySnapshot,
    width: u32,
    height: u32,
    palette: &ShowPalette,
) -> Vec<u8> {
    let bg = palette.background;
    let card = [19, 29, 32, 255];
    let card_hi = [26, 44, 58, 255];
    let line = [46, 62, 66, 255];
    let text = [244, 240, 223, 255];
    let dim = [148, 168, 170, 255];
    let accent = palette.best;
    let info = palette.near_miss;
    let good = palette.hit;
    let warn = [232, 166, 92, 255];
    let loss = [217, 83, 79, 255];

    let mut c = Canvas::new(width, height, bg);
    let pad = 24u32;

    // Header bar
    c.fill_card(pad, pad, width - pad * 2, 74, card, line);
    c.fill_rect(pad + 14, pad + 14, 6, 46, accent);
    c.draw_text(pad + 32, pad + 14, 3, text, &snapshot.title, 44);
    c.draw_text(pad + 32, pad + 46, 2, accent, &snapshot.goal_title, 48);

    // Pace pill on top right
    let pace_color = if snapshot.pace.mode == PaceMode::Fast {
        warn
    } else {
        info
    };
    let pill_w = 240u32;
    let pill_x = width - pad - pill_w - 14;
    c.fill_card(pill_x, pad + 14, pill_w, 46, card_hi, pace_color);
    c.draw_text(
        pill_x + 14,
        pad + 20,
        2,
        pace_color,
        &format!("PACE: {}", snapshot.pace.speed.label()),
        16,
    );
    c.draw_text(pill_x + 14, pad + 40, 1, dim, &snapshot.pace.reason, 36);

    // Left column: state + team
    let body_y = pad + 90;
    let left_w = (width - pad * 3) / 2;
    let right_x = pad * 2 + left_w;
    let right_w = width - pad - right_x;

    // State card
    c.fill_card(pad, body_y, left_w, 166, card, line);
    c.draw_text(pad + 16, body_y + 14, 2, dim, "STATE PAGE", 20);
    if let Some(progress) = &snapshot.campaign_progress {
        c.draw_text(pad + 16, body_y + 38, 2, good, progress, 46);
    }
    c.draw_text(
        pad + 16,
        body_y + 66,
        2,
        text,
        &format!("PLACE: {}", snapshot.place),
        46,
    );
    c.draw_text(
        pad + 16,
        body_y + 92,
        2,
        text,
        &format!("SCENE: {} | BADGES: {}", snapshot.scene, snapshot.badges),
        46,
    );
    c.draw_text(
        pad + 16,
        body_y + 114,
        2,
        text,
        &format!("MONEY: {}", snapshot.money),
        24,
    );
    c.draw_text(
        pad + 16,
        body_y + 132,
        1,
        dim,
        &format!("LAST: {}", snapshot.last_result),
        88,
    );
    c.draw_text(pad + 16, body_y + 146, 2, loss, &snapshot.losses_line, 46);

    // Team card
    let team_y = body_y + 182;
    let team_h = 224u32;
    c.fill_card(pad, team_y, left_w, team_h, card, line);
    c.draw_text(pad + 16, team_y + 14, 2, dim, "TEAM", 16);
    for (idx, member) in snapshot.team.iter().take(4).enumerate() {
        let ry = team_y + 42 + (idx as u32) * 44;
        c.fill_card(pad + 14, ry, left_w - 28, 38, bg, line);
        let headline = if member.egg {
            "EGG".to_owned()
        } else {
            format!(
                "{} LV {} HP {} {}",
                member.name,
                member.level,
                member.hp,
                format_status_badge(&member.status)
            )
        };
        c.draw_text(pad + 24, ry + 7, 2, text, &headline, 44);
        if !member.moves.is_empty() {
            c.draw_text(pad + 24, ry + 25, 1, dim, &member.moves, 86);
        }
    }

    // Right column: offered options + who chose
    let opt_h = 406u32;
    c.fill_card(right_x, body_y, right_w, opt_h, card, line);
    c.draw_text(right_x + 16, body_y + 14, 2, dim, "LEGAL OPTIONS", 24);
    let who = format!("CHOSEN BY: {}", snapshot.chooser_label);
    c.draw_text(right_x + right_w - 240, body_y + 14, 2, accent, &who, 22);
    if !snapshot.choice_rationale.is_empty() {
        c.draw_text(
            right_x + 16,
            body_y + 40,
            1,
            dim,
            &format!("WHY: {}", snapshot.choice_rationale),
            88,
        );
    }

    for (idx, opt) in snapshot.options.iter().take(5).enumerate() {
        let oy = body_y + 66 + (idx as u32) * 62;
        let border = if opt.chosen { accent } else { line };
        let fill = if opt.chosen { card_hi } else { bg };
        c.fill_card(right_x + 14, oy, right_w - 28, 52, fill, border);
        let clean_label: String = opt
            .label
            .chars()
            .filter(|ch| !matches!(ch, '{' | '}' | '"'))
            .collect();
        let tag = if let Some(ch) = &opt.chooser {
            format!("{clean_label} [CHOSEN: {ch}]")
        } else {
            clean_label
        };
        let (title_scale, title_max) = if tag.len() > 42 { (1, 86) } else { (2, 44) };
        c.draw_text(
            right_x + 26,
            oy + if title_scale == 1 { 12 } else { 10 },
            title_scale,
            if opt.chosen { accent } else { text },
            &tag,
            title_max,
        );
        let detail = if opt.why_now.is_empty() {
            format!("RISK: {}", opt.risk)
        } else {
            format!("RISK: {} | {}", opt.risk, opt.why_now)
        };
        c.draw_text(right_x + 26, oy + 32, 1, dim, &detail, 84);
    }

    // Bottom bar: timeline markers + skipped time
    let tl_y = body_y + 422;
    let tl_h = height.saturating_sub(tl_y + pad);
    c.fill_card(pad, tl_y, width - pad * 2, tl_h, card, line);
    c.draw_text(pad + 16, tl_y + 12, 2, dim, "TIMELINE MARKERS", 26);
    if let Some(skipped) = &snapshot.skipped_caption {
        c.draw_text(pad + 320, tl_y + 12, 2, warn, skipped, 52);
    }
    let track_x = pad + 24;
    let track_w = width - pad * 2 - 48;
    let track_y = tl_y + 52;
    c.fill_rect(track_x, track_y, track_w, 4, line);
    let max_frame = snapshot
        .timeline
        .iter()
        .map(|m| m.frame)
        .max()
        .unwrap_or(1)
        .max(1);
    let col_w = (width - pad * 2 - 40) / 2;
    for (idx, marker) in snapshot.timeline.iter().take(6).enumerate() {
        let color = match marker.kind {
            StoryEventKind::Badge => accent,
            StoryEventKind::Catch => good,
            StoryEventKind::LevelUp => info,
            StoryEventKind::Loss => loss,
            StoryEventKind::Battle | StoryEventKind::Milestone => warn,
        };
        let frac = marker.frame as f32 / max_frame as f32;
        let mx = track_x + ((track_w as f32) * frac.clamp(0.0, 1.0)) as u32;
        c.fill_rect(mx.saturating_sub(5), track_y - 5, 10, 14, color);
        let col = (idx / 3) as u32;
        let row = (idx % 3) as u32;
        let lx = pad + 18 + col * col_w;
        let ly = tl_y + 74 + row * 22;
        if ly + 14 < tl_y + tl_h {
            c.fill_rect(lx, ly + 1, 9, 9, color);
            c.draw_text(lx + 15, ly + 1, 1, text, &marker.timeline_caption(), 92);
        }
    }

    c.into_rgba()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::theme::ThemeKind;
    use pokebrute::skill::{Milestone, OfferedSkill, Risk, Skill, SkillMenu, VisibleMember};

    fn sample_page(place: &str, scene: &str, losses: &str) -> StatePage {
        StatePage {
            goal: Milestone::HiveBadge,
            scene: scene.into(),
            place: place.into(),
            badges: "0x01".into(),
            money: "1000".into(),
            team: vec![VisibleMember {
                species: "Quilava".into(),
                level: "UNKNOWN".into(),
                hp: "40/50".into(),
                status: "OK".into(),
                moves: vec!["Ember".into()],
                egg: false,
            }],
            team_state: "1 member".into(),
            bag_poke_balls: "UNKNOWN".into(),
            bag_old_rod: "no".into(),
            opponent: None,
            losses: losses.into(),
            last_results: vec!["Reached Azalea".into()],
            options: vec!["Heal".into()],
        }
    }

    #[test]
    fn pacer_runs_seen_walking_fast_and_battles_or_firsts_at_1x() {
        let mut pacer = StoryPacer::new();
        let first = pacer.decide("ROUTE_33 (4, 5)", "Overworld", None);
        assert_eq!(first.speed, ReplaySpeed::X1);

        let seen = pacer.decide("ROUTE_33 (5, 5)", "Overworld", None);
        assert_eq!(seen.speed, ReplaySpeed::X4);
        assert_eq!(seen.mode, PaceMode::Fast);

        let battle = pacer.decide("ROUTE_33 (6, 5)", "Battle", None);
        assert_eq!(battle.speed, ReplaySpeed::X1);

        let loss = pacer.decide("ROUTE_33 (6, 5)", "Overworld", Some(StoryEventKind::Loss));
        assert_eq!(loss.speed, ReplaySpeed::X1);

        let unknown = pacer.decide("UNKNOWN", "Overworld", None);
        assert_eq!(unknown.speed, ReplaySpeed::X1);
    }

    #[test]
    fn presenter_preserves_unknown_shows_losses_and_marks_chooser() {
        let mut presenter = StoryPresenter::new();
        presenter.record_marker(StoryMarker {
            frame: 5_000,
            kind: StoryEventKind::Loss,
            label: "Blackout".into(),
            detail: "Scyther".into(),
        });
        presenter.record_marker(StoryMarker {
            frame: 1_200,
            kind: StoryEventKind::Badge,
            label: "Zephyr Badge".into(),
            detail: "Falkner".into(),
        });

        let page = sample_page("AZALEA_TOWN (10, 10)", "Overworld", "1");
        let menu = SkillMenu {
            offered: vec![OfferedSkill {
                skill: Skill::Heal,
                targets: Vec::new(),
                why_now: "Low HP".into(),
                cost: pokebrute::skill::CostEstimate {
                    frames_estimate: None,
                    label: "short".into(),
                },
                risk: Risk::Low,
                is_default: true,
            }],
            unavailable: Vec::new(),
        };
        let choice = SkillChoice {
            skill: Skill::Heal,
            targets: Vec::new(),
            chooser: Chooser::Player,
            rationale: "Safety first".into(),
        };

        let snap = presenter.snapshot(&page, Some(&choice), Some(&menu), None, 1, None, 600);
        assert_eq!(snap.team[0].level, "UNKNOWN");
        assert_eq!(snap.team[0].status, "OK");
        assert_eq!(format_status_badge("0"), "OK");
        assert_eq!(format_status_badge("PSN"), "PSN");
        assert_eq!(format_status_badge("UNKNOWN"), "UNKNOWN");
        assert_eq!(pace_mode_label(PaceMode::Fast), "FAST");
        assert!(snap.losses_line.contains('1'));
        assert_eq!(snap.chooser_label, "Player");
        assert!(snap.options[0].chosen);
        assert_eq!(snap.options[0].chooser.as_deref(), Some("Player"));
        assert!(snap.skipped_caption.is_some());
        assert_eq!(snap.timeline[0].kind, StoryEventKind::Badge);
        assert_eq!(snap.timeline[1].kind, StoryEventKind::Loss);

        let rgba = render_story_board(&snap, 1280, 720, &ShowPalette::for_theme(ThemeKind::Night));
        assert_eq!(rgba.len(), 1280 * 720 * 4);
    }

    #[test]
    #[ignore = "Writes a synthetic preview PPM to POKEBRUTE_STORY_PREVIEW"]
    fn render_story_preview_offscreen() {
        let out = std::env::var("POKEBRUTE_STORY_PREVIEW")
            .unwrap_or_else(|_| "story-view-preview.ppm".into());
        let snap = StoryPresenter::demo_snapshot();
        let rgba = render_story_board(&snap, 1280, 720, &ShowPalette::for_theme(ThemeKind::Night));
        let mut ppm = "P6\n1280 720\n255\n".to_string().into_bytes();
        ppm.reserve(1280 * 720 * 3);
        for px in rgba.as_chunks::<4>().0 {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(out, ppm).unwrap();
    }

    #[test]
    #[ignore = "Writes a synthetic live-story preview PPM to POKEBRUTE_LIVE_STORY_PREVIEW"]
    fn render_live_episode_story_offscreen() {
        use pokebrute::game::Dvs;
        use pokebrute::observation::{
            Location, Moves, Observation, Player, Pokemon, Policy, Scene, Stats,
        };
        let out = std::env::var("POKEBRUTE_LIVE_STORY_PREVIEW")
            .unwrap_or_else(|_| "wave5-episode-story-live.ppm".into());
        let make_mon = |idx: u8, name: &str, lvl: u8, hp: u16, max_hp: u16| Pokemon {
            species_index: idx,
            species: Some(name.into()),
            nickname: None,
            level: lvl,
            hp,
            max_hp,
            status: 0,
            dvs: Dvs {
                hp: 0,
                attack: 15,
                defense: 10,
                speed: 10,
                special: 10,
            },
            moves: Moves {
                ids: [52, 108, 0, 0],
                pp: [25, 20, 0, 0],
            },
            stats: Stats {
                attack: 30,
                defense: 28,
                speed: 34,
                special: 32,
                special_defense: None,
            },
            experience: None,
            shiny: Some(true),
            held_item: None,
            egg: false,
        };
        let base = |frame: u64, map: &str, badges: u8, party: Vec<Pokemon>| Observation {
            schema_version: pokebrute::observation::SCHEMA_VERSION,
            game_id: pokebrute::game::Game::Crystal.id().into(),
            policy: Policy::MemoryAssisted,
            frame,
            scene: Scene::Overworld,
            location: Some(Location {
                map_group: Some(15),
                map_id: 1,
                map: Some(map.into()),
                x: 10,
                y: 8,
            }),
            player: Some(Player {
                name: "KRIS".into(),
                trainer_id: 101,
                money: 2500,
                badges,
            }),
            party: Some(party),
            battle: None,
            screen_text: None,
            menu: None,
            map_view: None,
            unknown: std::collections::BTreeMap::new(),
            time_of_day: None,
            repel_steps: None,
            encounter_kind: None,
            bug_contest: None,
            area: None,
            travel: None,
            grass_swarm: None,
            rate_music: None,
            towns_visited: None,
            registered_item: None,
            fish_swarm: None,
            facing: None,
            story: None,
            story_facts: None,
            pockets: None,
            bag: None,
        };
        let ctx = SkillContext::default();
        let mut presenter = StoryPresenter::new();
        let obs1 = base(
            12_000,
            "ROUTE_33",
            0,
            vec![make_mon(155, "Cyndaquil", 12, 34, 34)],
        );
        let m1 = skill::inspect_skills(&obs1, &ctx, Some(Milestone::HiveBadge));
        let _ = presenter.update_from_observation(
            &obs1,
            Milestone::HiveBadge,
            &ctx,
            &m1,
            None,
            None,
            1,
            0,
        );
        let obs2 = base(
            48_000,
            "ROUTE_33",
            1,
            vec![
                make_mon(156, "Quilava", 18, 48, 55),
                make_mon(74, "Geodude", 10, 29, 29),
            ],
        );
        let m2 = skill::inspect_skills(&obs2, &ctx, Some(Milestone::HiveBadge));
        let c2 = skill::choose_skill(Milestone::HiveBadge, &obs2, &ctx.memory, &m2.offered);
        let snap = presenter.update_from_observation(
            &obs2,
            Milestone::HiveBadge,
            &ctx,
            &m2,
            c2.as_ref(),
            None,
            1,
            18_000,
        );
        assert!(!snap.is_demo);
        let rgba = render_story_board(&snap, 1280, 720, &ShowPalette::for_theme(ThemeKind::Night));
        let mut ppm = "P6\n1280 720\n255\n".to_string().into_bytes();
        ppm.reserve(1280 * 720 * 3);
        for px in rgba.as_chunks::<4>().0 {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(out, ppm).unwrap();
    }
}

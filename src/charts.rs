//! Charts and tables over saved starter-search reports.
//!
//! Each chart is a static SVG drawn from the reports alone, so the figures in
//! `docs/hunt-analysis.md` can be drawn again from the same reports. The
//! numbers behind every chart are also written to `summary.json` and to a
//! Markdown table, so no figure is the only record of its data.

use std::collections::HashMap;
use std::fmt::Write as _;

use serde::Serialize;

use crate::game::Dvs;
use crate::search::{Report, Target};
use crate::stats::{SHINY_ODDS, STRONGEST_SHINY_ODDS};

/// Distinct four-DV combinations.
const COMBINATIONS: usize = 65_536;
/// Seconds per attempt when soft resetting by hand: boot, skip the intro,
/// load, walk to the ball, pick it, and check the summary. The middle of the
/// 30 to 60 seconds a person needs.
pub const HAND_SECONDS_PER_ATTEMPT: f64 = 45.0;

// Reference palette, light mode (one static image needs one mode).
const SURFACE: &str = "#ffffff";
const TEXT: &str = "#191919";
const TEXT_SECONDARY: &str = "#666666";
const GRID: &str = "#e6e6e6";
const AXIS: &str = "#bdbdbd";
const SERIES_1: &str = "#257de0";
const SERIES_2: &str = "#f47230";
const FONT: &str = "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif";

/// One hunt, reduced to what the charts and tables show.
#[derive(Debug, Clone, Serialize)]
pub struct HuntSummary {
    pub label: String,
    pub game_id: String,
    pub target: Option<Target>,
    /// Share of the 65,536 DV combinations that meet the target.
    pub target_odds: Option<f64>,
    pub target_met: bool,
    pub completed: usize,
    pub workers: u32,
    pub elapsed_seconds: f64,
    pub attempts_per_second: f64,
    pub frames_per_attempt: f64,
    /// Attempts until the first DVs that met the target, counting that one.
    pub found_at: Option<u32>,
    /// Chance that fair dice meet the target within `found_at` attempts:
    /// low is lucky, high is unlucky, 0.5 is typical.
    pub chance_by_then: Option<f64>,
    /// Attempts fair dice need on average to meet the target.
    pub expected_attempts: Option<f64>,
    /// Hours the same number of attempts takes by hand.
    pub hand_hours: f64,
    /// How many times faster than by hand, from the measured rate.
    pub speedup: f64,
    /// Count of each DV value 0 to 15, for Attack, Defense, Speed, Special.
    pub dv_counts: [[u32; 16]; 4],
    /// Combinations seen exactly 1, 2, 3, and 4 or more times.
    pub repeat_profile: [u32; 4],
    /// The same, expected for fair dice (Poisson occupancy).
    pub expected_repeat_profile: [f64; 4],
    /// How many equally likely combinations would give the distinct count
    /// seen. 65,536 means every combination is reachable and even.
    pub effective_combinations: Option<f64>,
    /// Repeated outcomes measured over those expected for fair dice: 1.0 is
    /// fair, above 1.0 means some combinations come up more often.
    pub repeat_ratio: Option<f64>,
    /// The range of that ratio that fair dice land in 95 percent of the time.
    pub fair_repeat_range: Option<(f64, f64)>,
    /// Average time to meet the target at the measured rate, in seconds.
    pub expected_seconds: Option<f64>,
}

/// Reduce a report to its summary.
pub fn summarize(label: &str, report: &Report) -> HuntSummary {
    let rolled: Vec<(u32, Dvs)> = report
        .attempts
        .iter()
        .filter_map(|attempt| attempt.dvs.map(|dvs| (attempt.index, dvs)))
        .collect();
    let n = rolled.len();
    let elapsed_seconds = report.elapsed_ms as f64 / 1000.0;
    let rate = if elapsed_seconds > 0.0 {
        n as f64 / elapsed_seconds
    } else {
        0.0
    };
    let target_odds = report.target.map(|target| odds(&target));
    let found_at = report.target.and_then(|target| {
        rolled
            .iter()
            .filter(|(_, dvs)| target.met(dvs))
            .map(|(index, _)| index + 1)
            .min()
    });
    // In a resumed run the find took the attempts of the earlier runs too.
    let found_at = report
        .ledger
        .as_ref()
        .map_or(found_at, |ledger| ledger.cumulative.first_met);
    let chance_by_then = match (target_odds, found_at) {
        (Some(p), Some(found)) if p > 0.0 => Some(1.0 - (1.0 - p).powf(f64::from(found))),
        _ => None,
    };
    let mut dv_counts = [[0u32; 16]; 4];
    let mut seen: HashMap<u16, u32> = HashMap::new();
    for (_, dvs) in &rolled {
        let values = [dvs.attack, dvs.defense, dvs.speed, dvs.special];
        for (stat, value) in values.iter().enumerate() {
            dv_counts[stat][usize::from(value & 15)] += 1;
        }
        *seen.entry(key(dvs)).or_default() += 1;
    }
    let mut repeat_profile = [0u32; 4];
    for count in seen.values() {
        repeat_profile[(*count as usize).clamp(1, 4) - 1] += 1;
    }
    let hand_hours = n as f64 * HAND_SECONDS_PER_ATTEMPT / 3600.0;
    let (repeat_ratio, fair_repeat_range) = repeat_ratio(n, seen.len());
    let expected_attempts = target_odds.filter(|p| *p > 0.0).map(|p| 1.0 / p);
    HuntSummary {
        label: label.to_owned(),
        game_id: report.game_id.clone(),
        target: report.target,
        target_odds,
        target_met: report.target_met,
        completed: n,
        workers: report.workers,
        elapsed_seconds,
        attempts_per_second: rate,
        frames_per_attempt: if n > 0 {
            report.frames as f64 / n as f64
        } else {
            0.0
        },
        found_at,
        chance_by_then,
        expected_attempts,
        expected_seconds: expected_attempts
            .filter(|_| rate > 0.0)
            .map(|attempts| attempts / rate),
        repeat_ratio,
        fair_repeat_range,
        hand_hours,
        speedup: rate * HAND_SECONDS_PER_ATTEMPT,
        dv_counts,
        repeat_profile,
        expected_repeat_profile: expected_repeats(n),
        effective_combinations: effective_combinations(n, seen.len()),
    }
}

fn key(dvs: &Dvs) -> u16 {
    (u16::from(dvs.attack & 15) << 12)
        | (u16::from(dvs.defense & 15) << 8)
        | (u16::from(dvs.speed & 15) << 4)
        | u16::from(dvs.special & 15)
}

/// Share of all DV combinations that meet a target, counted exactly.
pub fn odds(target: &Target) -> f64 {
    let met = (0..=u16::MAX)
        .filter(|packed| {
            let bytes = packed.to_be_bytes();
            target.met(&Dvs::from_packed(bytes))
        })
        .count();
    met as f64 / COMBINATIONS as f64
}

/// Combinations expected to be seen exactly 1, 2, 3, and 4 or more times in
/// `n` fair draws from 65,536.
pub fn expected_repeats(n: usize) -> [f64; 4] {
    let k = COMBINATIONS as f64;
    let lambda = n as f64 / k;
    let poisson = |j: u32| {
        let factorial: f64 = (1..=j).map(f64::from).product();
        k * (-lambda).exp() * lambda.powi(j as i32) / factorial
    };
    let (one, two, three) = (poisson(1), poisson(2), poisson(3));
    let any = k * (1.0 - (-lambda).exp());
    [one, two, three, (any - one - two - three).max(0.0)]
}

/// Repeated outcomes over the fair-dice expectation, and the 95 percent
/// range of that ratio for fair dice (occupancy mean and variance).
pub fn repeat_ratio(n: usize, distinct: usize) -> (Option<f64>, Option<(f64, f64)>) {
    if n < 1000 {
        return (None, None);
    }
    let k = COMBINATIONS as f64;
    let draws = n as f64;
    let miss = (1.0 - 1.0 / k).powf(draws);
    let expected_distinct = k * (1.0 - miss);
    let variance =
        (k * (k - 1.0) * (1.0 - 2.0 / k).powf(draws) + k * miss - k * k * miss * miss).max(0.0);
    let expected = draws - expected_distinct;
    if expected <= 0.0 {
        return (None, None);
    }
    let spread = 1.96 * variance.sqrt();
    (
        Some((draws - distinct as f64) / expected),
        Some((
            (expected - spread) / expected,
            (expected + spread) / expected,
        )),
    )
}

/// Solve `K (1 - (1 - 1/K)^n) = distinct` for K by bisection. None when the
/// sample is too small to say, or every draw was distinct.
pub fn effective_combinations(n: usize, distinct: usize) -> Option<f64> {
    if n < 1000 || distinct >= n {
        return None;
    }
    let n = n as f64;
    let distinct = distinct as f64;
    let expected = |k: f64| k * (1.0 - (1.0 - 1.0 / k).powf(n));
    let (mut low, mut high) = (distinct, 1.0e9);
    for _ in 0..200 {
        let middle = (low + high) / 2.0;
        if expected(middle) < distinct {
            low = middle;
        } else {
            high = middle;
        }
    }
    Some((low + high) / 2.0)
}

/// A named SVG file.
pub struct Chart {
    pub name: String,
    pub svg: String,
}

/// Every chart for a set of hunts.
pub fn draw(hunts: &[HuntSummary]) -> Vec<Chart> {
    let mut charts = vec![
        Chart {
            name: "time-to-target.svg".into(),
            svg: time_to_target(hunts),
        },
        Chart {
            name: "luck.svg".into(),
            svg: luck(hunts),
        },
        Chart {
            name: "speed.svg".into(),
            svg: speed(hunts),
        },
        Chart {
            name: "repeats.svg".into(),
            svg: repeats(hunts),
        },
    ];
    for hunt in hunts.iter().filter(|hunt| hunt.completed >= 5000) {
        // Labels that differ only in case or signs give the same file name.
        // Each hunt keeps its own file, the later ones with a number.
        let base = match slug(&hunt.label) {
            slug if slug.is_empty() => "dvs-hunt".to_owned(),
            slug => format!("dvs-{slug}"),
        };
        let name = (1u32..)
            .map(|nth| match nth {
                1 => format!("{base}.svg"),
                _ => format!("{base}-{nth}.svg"),
            })
            .find(|name| charts.iter().all(|chart| chart.name != *name))
            .unwrap_or_default();
        charts.push(Chart {
            name,
            svg: dv_distribution(hunt),
        });
    }
    charts
}

/// A file name from a label.
pub fn slug(label: &str) -> String {
    let mut slug = String::new();
    for character in label.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_owned()
}

/// A Markdown table of the summaries.
pub fn table(hunts: &[HuntSummary]) -> String {
    let mut out = String::from(
        "| Hunt | Target | Odds | Found at | Average | Luck | Attempts | Time | Rate | Average time | By hand | Faster | Reachable combinations | Repeats vs fair |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for hunt in hunts {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {:.1}/s | {} | {} | {}x | {} | {} |",
            hunt.label,
            hunt.target.map_or_else(|| "best".to_owned(), target_text),
            hunt.target_odds.map_or_else(
                || "-".to_owned(),
                |p| format!("1 in {}", thousands((1.0 / p).round()))
            ),
            hunt.found_at.map_or_else(
                || "not found".to_owned(),
                |found| thousands(f64::from(found))
            ),
            hunt.expected_attempts
                .map_or_else(|| "-".to_owned(), |e| thousands(e.round())),
            hunt.chance_by_then
                .map_or_else(|| "-".to_owned(), |c| format!("{:.0}%", c * 100.0)),
            thousands(hunt.completed as f64),
            duration(hunt.elapsed_seconds),
            hunt.attempts_per_second,
            hunt.expected_seconds
                .map_or_else(|| "-".to_owned(), duration),
            duration(hunt.hand_hours * 3600.0),
            thousands(hunt.speedup.round()),
            hunt.effective_combinations
                .map_or_else(|| "-".to_owned(), |k| thousands(k.round())),
            match (hunt.repeat_ratio, hunt.fair_repeat_range) {
                (Some(ratio), Some((low, high))) => format!(
                    "{:.0}% (fair {:.0} to {:.0}%)",
                    ratio * 100.0,
                    low * 100.0,
                    high * 100.0
                ),
                _ => "-".to_owned(),
            },
        );
    }
    out
}

fn target_text(target: Target) -> String {
    if target.shiny && [target.attack, target.defense, target.speed, target.special] == [0; 4] {
        return "any shiny".to_owned();
    }
    format!(
        "{}{}/{}/{}/{}",
        if target.shiny { "shiny " } else { "" },
        target.attack,
        target.defense,
        target.speed,
        target.special
    )
}

/// 12345.0 -> "12,345".
pub fn thousands(value: f64) -> String {
    let digits = format!("{:.0}", value.abs());
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0.0 { format!("-{out}") } else { out }
}

/// Seconds as "45 s", "12 min", "3.4 h", or "5.2 days".
pub fn duration(seconds: f64) -> String {
    if seconds < 120.0 {
        format!("{seconds:.0} s")
    } else if seconds < 7200.0 {
        format!("{:.0} min", seconds / 60.0)
    } else if seconds < 172_800.0 {
        format!("{:.1} h", seconds / 3600.0)
    } else {
        format!("{:.1} days", seconds / 86_400.0)
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A round step for an axis from 0 to `max` with about `ticks` divisions.
fn nice_step(max: f64, ticks: f64) -> f64 {
    let raw = (max / ticks).max(f64::MIN_POSITIVE);
    let power = 10f64.powf(raw.log10().floor());
    let fraction = raw / power;
    let nice = if fraction <= 1.0 {
        1.0
    } else if fraction <= 2.0 {
        2.0
    } else if fraction <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * power
}

fn short_number(value: f64) -> String {
    if value >= 1000.0 && value % 1000.0 == 0.0 {
        format!("{}k", thousands(value / 1000.0))
    } else {
        thousands(value)
    }
}

struct Canvas {
    width: f64,
    height: f64,
    body: String,
}

impl Canvas {
    fn new(width: f64, height: f64, title: &str, subtitle: &str) -> Self {
        let mut canvas = Self {
            width,
            height,
            body: String::new(),
        };
        canvas.text(24.0, 32.0, title, 17.0, TEXT, "start", "600");
        canvas.text(24.0, 54.0, subtitle, 13.0, TEXT_SECONDARY, "start", "400");
        canvas
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        x: f64,
        y: f64,
        text: &str,
        size: f64,
        fill: &str,
        anchor: &str,
        weight: &str,
    ) {
        let _ = writeln!(
            self.body,
            r#"<text x="{x:.1}" y="{y:.1}" font-size="{size}" fill="{fill}" text-anchor="{anchor}" font-weight="{weight}">{}</text>"#,
            escape(text)
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn line(
        &mut self,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        stroke: &str,
        width: f64,
        dash: Option<&str>,
    ) {
        let dash = dash.map_or_else(String::new, |d| format!(r#" stroke-dasharray="{d}""#));
        let _ = writeln!(
            self.body,
            r#"<line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{stroke}" stroke-width="{width}"{dash}/>"#
        );
    }

    /// A bar from the baseline with its data end rounded (4 px).
    fn bar(&mut self, x: f64, y: f64, width: f64, height: f64, horizontal: bool, fill: &str) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let path = if horizontal {
            let r = 4f64.min(width / 2.0).min(height / 2.0);
            format!(
                "M{x:.1},{y:.1}H{:.1}A{r:.1},{r:.1} 0 0 1 {:.1},{:.1}V{:.1}A{r:.1},{r:.1} 0 0 1 {:.1},{:.1}H{x:.1}Z",
                x + width - r,
                x + width,
                y + r,
                y + height - r,
                x + width - r,
                y + height
            )
        } else {
            let r = 4f64.min(width / 2.0).min(height / 2.0);
            let bottom = y + height;
            format!(
                "M{x:.1},{bottom:.1}V{:.1}A{r:.1},{r:.1} 0 0 1 {:.1},{y:.1}H{:.1}A{r:.1},{r:.1} 0 0 1 {:.1},{:.1}V{bottom:.1}Z",
                y + r,
                x + r,
                x + width - r,
                x + width,
                y + r
            )
        };
        let _ = writeln!(self.body, r#"<path d="{path}" fill="{fill}"/>"#);
    }

    fn dot(&mut self, x: f64, y: f64, fill: &str) {
        let _ = writeln!(
            self.body,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="5" fill="{fill}" stroke="{SURFACE}" stroke-width="2"/>"#
        );
    }

    fn legend(&mut self, x: f64, y: f64, entries: &[(&str, &str)]) {
        let mut cursor = x;
        for (label, color) in entries {
            let _ = writeln!(
                self.body,
                r#"<rect x="{cursor:.1}" y="{:.1}" width="12" height="12" rx="3" fill="{color}"/>"#,
                y - 10.0
            );
            self.text(cursor + 18.0, y, label, 12.0, TEXT, "start", "400");
            cursor += 18.0 + 7.0 * label.len() as f64 + 20.0;
        }
    }

    fn finish(self, description: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" font-family="{FONT}" role="img" aria-label="{d}">
<title>{d}</title>
<rect width="{w}" height="{h}" rx="8" fill="{SURFACE}"/>
{body}</svg>
"#,
            w = self.width,
            h = self.height,
            d = escape(description),
            body = self.body
        )
    }
}

/// Chance of having met a target by attempt n, for any shiny and for the
/// perfect targets, with each hunt marked where it met its target.
/// Left margin for charts that name each hunt beside its row: room for the
/// longest label at 12 px, and never less than 250.
fn label_margin(hunts: &[HuntSummary]) -> f64 {
    let longest = hunts
        .iter()
        .map(|hunt| hunt.label.chars().count())
        .max()
        .unwrap_or(0);
    (24.0 + 6.6 * longest as f64).max(250.0)
}

fn time_to_target(hunts: &[HuntSummary]) -> String {
    let (width, height) = (760.0, 420.0);
    let (left, right, top, bottom) = (64.0, 150.0, 88.0, 56.0);
    let plot_w = width - left - right;
    let plot_h = height - top - bottom;
    let furthest = hunts
        .iter()
        .filter_map(|hunt| hunt.found_at)
        .map(f64::from)
        .fold(40_000.0, f64::max);
    let step = nice_step(furthest * 1.15, 6.0);
    let x_max = (furthest * 1.15 / step).ceil() * step;
    let x = |attempts: f64| left + attempts / x_max * plot_w;
    let y = |chance: f64| top + (1.0 - chance) * plot_h;
    let mut canvas = Canvas::new(
        width,
        height,
        "How long a hunt takes: the chance of a hit by each attempt",
        "Curves are fair-dice odds. Dots mark where each real hunt met its target.",
    );
    for tick in 0..=4 {
        let chance = f64::from(tick) * 0.25;
        canvas.line(left, y(chance), left + plot_w, y(chance), GRID, 1.0, None);
        canvas.text(
            left - 8.0,
            y(chance) + 4.0,
            &format!("{:.0}%", chance * 100.0),
            12.0,
            TEXT_SECONDARY,
            "end",
            "400",
        );
    }
    let mut tick = 0.0;
    while tick <= x_max + 0.5 {
        canvas.text(
            x(tick),
            top + plot_h + 20.0,
            &short_number(tick),
            12.0,
            TEXT_SECONDARY,
            "middle",
            "400",
        );
        tick += step;
    }
    canvas.line(
        left,
        top + plot_h,
        left + plot_w,
        top + plot_h,
        AXIS,
        1.0,
        None,
    );
    canvas.text(
        left + plot_w / 2.0,
        height - 14.0,
        "Attempts",
        12.0,
        TEXT_SECONDARY,
        "middle",
        "400",
    );
    let curves = [
        ("Any shiny, 1 in 8,192", SHINY_ODDS, SERIES_1),
        ("Perfect, 1 in 65,536", STRONGEST_SHINY_ODDS, SERIES_2),
    ];
    // The curves can end at the same height; their labels then stack.
    let mut last_label_y: Option<f64> = None;
    for (label, p, color) in curves {
        let mut path = String::new();
        for i in 0..=200 {
            let attempts = x_max * f64::from(i) / 200.0;
            let chance = 1.0 - (1.0 - p).powf(attempts);
            let _ = write!(
                path,
                "{}{:.1},{:.1}",
                if i == 0 { "M" } else { "L" },
                x(attempts),
                y(chance)
            );
        }
        let _ = writeln!(
            canvas.body,
            r#"<path d="{path}" fill="none" stroke="{color}" stroke-width="2" stroke-linejoin="round"/>"#
        );
        let end = 1.0 - (1.0 - p).powf(x_max);
        let mut label_y = y(end) + 4.0;
        if let Some(previous) = last_label_y
            && (label_y - previous).abs() < 16.0
        {
            label_y = previous + 16.0;
        }
        last_label_y = Some(label_y);
        canvas.text(
            left + plot_w + 8.0,
            label_y,
            label,
            12.0,
            TEXT,
            "start",
            "400",
        );
    }
    // Each hunt's dot sits on the curve for its odds. Labels go to the right,
    // moved down when they would overlap the one above.
    let mut placed: Vec<(f64, f64, f64)> = Vec::new();
    let mut marks: Vec<&HuntSummary> = hunts
        .iter()
        .filter(|hunt| hunt.found_at.is_some() && hunt.target_odds.is_some())
        .collect();
    marks.sort_by(|a, b| {
        b.chance_by_then
            .partial_cmp(&a.chance_by_then)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for hunt in marks {
        let (Some(found), Some(p)) = (hunt.found_at, hunt.target_odds) else {
            continue;
        };
        let p_curve = if (p - SHINY_ODDS).abs() < (p - STRONGEST_SHINY_ODDS).abs() {
            SHINY_ODDS
        } else {
            STRONGEST_SHINY_ODDS
        };
        let color = if p_curve == SHINY_ODDS {
            SERIES_1
        } else {
            SERIES_2
        };
        let cx = x(f64::from(found));
        let cy = y(1.0 - (1.0 - p_curve).powf(f64::from(found)));
        canvas.dot(cx, cy, color);
        // Labels go right of the dot, or left when they would run past the
        // plot, and move down while they overlap one already placed.
        let label_w = 6.8 * hunt.label.chars().count() as f64;
        let (start, anchor, label_x) = if cx + 9.0 + label_w > left + plot_w {
            (cx - 9.0 - label_w, "end", cx - 9.0)
        } else {
            (cx + 9.0, "start", cx + 9.0)
        };
        let mut label_y = cy - 8.0;
        while placed.iter().any(|(px, pw, py)| {
            start < px + pw && *px < start + label_w && (label_y - py).abs() < 15.0
        }) {
            label_y += 15.0;
        }
        placed.push((start, label_w, label_y));
        canvas.text(label_x, label_y, &hunt.label, 12.0, TEXT, anchor, "400");
    }
    canvas.finish("Chance of meeting a target by attempt count, with each hunt's result")
}

/// Each hunt's luck: the chance fair dice would have met its target by the
/// time it did. Half of all hunts land left of 50 percent.
fn luck(hunts: &[HuntSummary]) -> String {
    let rows: Vec<&HuntSummary> = hunts
        .iter()
        .filter(|hunt| hunt.chance_by_then.is_some())
        .collect();
    let left = label_margin(hunts);
    let (width, right, top) = (760.0 - 250.0 + left, 40.0, 92.0);
    let row_h = 30.0;
    let height = top + row_h * rows.len().max(1) as f64 + 56.0;
    let plot_w = width - left - right;
    let x = |chance: f64| left + chance * plot_w;
    let mut canvas = Canvas::new(
        width,
        height,
        "How lucky each hunt was",
        "Chance that fair dice hit the target by the attempt where the hunt did. Left of 50% is luckier than typical.",
    );
    let plot_bottom = top + row_h * rows.len().max(1) as f64;
    for tick in 0..=4 {
        let chance = f64::from(tick) * 0.25;
        let dash = (tick == 2).then_some("4 4");
        canvas.line(
            x(chance),
            top - 8.0,
            x(chance),
            plot_bottom,
            if tick == 2 { AXIS } else { GRID },
            1.0,
            dash,
        );
        canvas.text(
            x(chance),
            plot_bottom + 20.0,
            &format!("{:.0}%", chance * 100.0),
            12.0,
            TEXT_SECONDARY,
            "middle",
            "400",
        );
    }
    canvas.text(
        x(0.5),
        height - 12.0,
        "Typical",
        12.0,
        TEXT_SECONDARY,
        "middle",
        "400",
    );
    for (row, hunt) in rows.iter().enumerate() {
        let cy = top + row_h * row as f64 + row_h / 2.0;
        let chance = hunt.chance_by_then.unwrap_or_default();
        canvas.text(left - 12.0, cy + 4.0, &hunt.label, 12.0, TEXT, "end", "400");
        canvas.line(left, cy, x(chance), cy, GRID, 2.0, None);
        canvas.dot(x(chance), cy, SERIES_1);
        canvas.text(
            x(chance) + 10.0,
            cy + 4.0,
            &format!("{:.0}%", chance * 100.0),
            12.0,
            TEXT_SECONDARY,
            "start",
            "400",
        );
    }
    canvas.finish("Luck of each hunt as the chance of a hit by then")
}

/// Attempts per second for each hunt.
fn speed(hunts: &[HuntSummary]) -> String {
    let left = label_margin(hunts);
    let (width, right, top) = (760.0 - 250.0 + left, 70.0, 88.0);
    let row_h = 30.0;
    let height = top + row_h * hunts.len().max(1) as f64 + 44.0;
    let plot_w = width - left - right;
    let fastest = hunts
        .iter()
        .map(|hunt| hunt.attempts_per_second)
        .fold(1.0, f64::max);
    let step = nice_step(fastest * 1.1, 4.0);
    let x_max = (fastest * 1.1 / step).ceil() * step;
    let x = |rate: f64| left + rate / x_max * plot_w;
    let mut canvas = Canvas::new(
        width,
        height,
        "Attempts per second",
        "12 game workers on one PC. By hand, one attempt takes about 45 seconds.",
    );
    let plot_bottom = top + row_h * hunts.len().max(1) as f64;
    let mut tick = 0.0;
    while tick <= x_max + 0.01 {
        canvas.line(x(tick), top - 6.0, x(tick), plot_bottom, GRID, 1.0, None);
        canvas.text(
            x(tick),
            plot_bottom + 18.0,
            &thousands(tick),
            12.0,
            TEXT_SECONDARY,
            "middle",
            "400",
        );
        tick += step;
    }
    for (row, hunt) in hunts.iter().enumerate() {
        let y = top + row_h * row as f64;
        canvas.text(
            left - 12.0,
            y + row_h / 2.0 + 4.0,
            &hunt.label,
            12.0,
            TEXT,
            "end",
            "400",
        );
        canvas.bar(
            left,
            y + 7.0,
            x(hunt.attempts_per_second) - left,
            row_h - 14.0,
            true,
            SERIES_1,
        );
        canvas.text(
            x(hunt.attempts_per_second) + 8.0,
            y + row_h / 2.0 + 4.0,
            &format!("{:.1}", hunt.attempts_per_second),
            12.0,
            TEXT,
            "start",
            "400",
        );
    }
    canvas.line(left, top - 6.0, left, plot_bottom, AXIS, 1.0, None);
    canvas.finish("Attempts per second for each hunt")
}

/// Repeated DV outcomes over what fair dice give, with the range fair dice
/// land in. A dot right of its band means some combinations are favored.
fn repeats(hunts: &[HuntSummary]) -> String {
    let rows: Vec<&HuntSummary> = hunts
        .iter()
        .filter(|hunt| hunt.repeat_ratio.is_some() && hunt.fair_repeat_range.is_some())
        .collect();
    let left = label_margin(hunts);
    let (width, right, top) = (760.0 - 250.0 + left, 60.0, 104.0);
    let row_h = 30.0;
    let plot_bottom = top + row_h * rows.len().max(1) as f64;
    let height = plot_bottom + 56.0;
    let plot_w = width - left - right;
    let highest = rows
        .iter()
        .flat_map(|hunt| {
            [
                hunt.repeat_ratio.unwrap_or(1.0),
                hunt.fair_repeat_range.map_or(1.0, |r| r.1),
            ]
        })
        .fold(1.2, f64::max);
    let lowest = rows
        .iter()
        .flat_map(|hunt| {
            [
                hunt.repeat_ratio.unwrap_or(1.0),
                hunt.fair_repeat_range.map_or(1.0, |r| r.0),
            ]
        })
        .fold(0.8, f64::min);
    let (x_min, x_max) = (
        (lowest * 10.0).floor() / 10.0,
        (highest * 10.0).ceil() / 10.0,
    );
    let x = |ratio: f64| left + (ratio - x_min) / (x_max - x_min) * plot_w;
    let mut canvas = Canvas::new(
        width,
        height,
        "Repeated DVs, measured against fair dice",
        "100% is exactly as many repeats as fair dice. The gray band is where fair dice land 95% of the time.",
    );
    canvas.legend(
        left,
        82.0,
        &[("Measured", SERIES_1), ("Fair-dice range", GRID)],
    );
    let mut tick = x_min;
    while tick <= x_max + 1e-9 {
        let major = (tick - 1.0).abs() < 1e-9;
        canvas.line(
            x(tick),
            top - 6.0,
            x(tick),
            plot_bottom,
            if major { AXIS } else { GRID },
            1.0,
            major.then_some("4 4"),
        );
        canvas.text(
            x(tick),
            plot_bottom + 18.0,
            &format!("{:.0}%", tick * 100.0),
            12.0,
            TEXT_SECONDARY,
            "middle",
            "400",
        );
        tick += 0.1;
    }
    canvas.text(
        left + plot_w / 2.0,
        height - 12.0,
        "Repeats, as a share of the fair-dice count",
        12.0,
        TEXT_SECONDARY,
        "middle",
        "400",
    );
    for (row, hunt) in rows.iter().enumerate() {
        let cy = top + row_h * row as f64 + row_h / 2.0;
        let (low, high) = hunt.fair_repeat_range.unwrap_or((1.0, 1.0));
        let ratio = hunt.repeat_ratio.unwrap_or(1.0);
        canvas.text(left - 12.0, cy + 4.0, &hunt.label, 12.0, TEXT, "end", "400");
        let _ = writeln!(
            canvas.body,
            r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="12" rx="4" fill="{GRID}"/>"#,
            x(low),
            cy - 6.0,
            (x(high) - x(low)).max(1.0)
        );
        canvas.dot(x(ratio), cy, SERIES_1);
        canvas.text(
            x(ratio.max(high)) + 10.0,
            cy + 4.0,
            &format!("{:.0}%", ratio * 100.0),
            12.0,
            TEXT,
            "start",
            "400",
        );
    }
    canvas
        .finish("Repeated DV outcomes as a share of the fair-dice expectation, with the fair range")
}

/// How often each value 0 to 15 came up for each DV, against the even share.
fn dv_distribution(hunt: &HuntSummary) -> String {
    let (width, height) = (760.0, 440.0);
    let names = ["Attack", "Defense", "Speed", "Special"];
    let mut canvas = Canvas::new(
        width,
        height,
        &format!("{}: how often each DV value came up", hunt.label),
        &format!(
            "{} attempts. The dashed line is the even share, 1 in 16 each.",
            thousands(hunt.completed as f64)
        ),
    );
    let even = hunt.completed as f64 / 16.0;
    let most = hunt
        .dv_counts
        .iter()
        .flat_map(|counts| counts.iter())
        .map(|count| f64::from(*count))
        .fold(even, f64::max);
    let step = nice_step(most, 3.0);
    let y_max = (most / step).ceil() * step;
    let (panel_w, panel_h) = (310.0, 130.0);
    for (stat, name) in names.iter().enumerate() {
        let left = 64.0 + (stat % 2) as f64 * (panel_w + 50.0);
        let top = 96.0 + (stat / 2) as f64 * (panel_h + 54.0);
        let y = |count: f64| top + (1.0 - count / y_max) * panel_h;
        canvas.text(left, top - 10.0, name, 13.0, TEXT, "start", "600");
        let mut tick = 0.0;
        while tick <= y_max + 0.5 {
            canvas.line(left, y(tick), left + panel_w, y(tick), GRID, 1.0, None);
            canvas.text(
                left - 6.0,
                y(tick) + 4.0,
                &short_number(tick),
                11.0,
                TEXT_SECONDARY,
                "end",
                "400",
            );
            tick += step;
        }
        let slot = panel_w / 16.0;
        for (value, count) in hunt.dv_counts[stat].iter().enumerate() {
            let count = f64::from(*count);
            let bx = left + slot * value as f64 + 1.0;
            canvas.bar(
                bx,
                y(count),
                slot - 2.0,
                top + panel_h - y(count),
                false,
                SERIES_1,
            );
            if value % 5 == 0 || value == 15 {
                canvas.text(
                    bx + (slot - 2.0) / 2.0,
                    top + panel_h + 15.0,
                    &value.to_string(),
                    11.0,
                    TEXT_SECONDARY,
                    "middle",
                    "400",
                );
            }
        }
        canvas.line(
            left,
            y(even),
            left + panel_w,
            y(even),
            TEXT,
            1.0,
            Some("5 4"),
        );
        canvas.line(
            left,
            top + panel_h,
            left + panel_w,
            top + panel_h,
            AXIS,
            1.0,
            None,
        );
    }
    canvas.finish(&format!("Counts of each DV value in {}", hunt.label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_odds_match_the_known_shiny_odds() {
        let shiny = Target::parse("shiny").unwrap();
        assert!((odds(&shiny) - SHINY_ODDS).abs() < 1e-12);
        let strongest = Target::parse("shiny:15,10,10,10").unwrap();
        assert!((odds(&strongest) - STRONGEST_SHINY_ODDS).abs() < 1e-12);
        let perfect = Target::parse("15,15,15,15").unwrap();
        assert!((odds(&perfect) - 1.0 / 65_536.0).abs() < 1e-12);
    }

    #[test]
    fn expected_repeats_account_for_every_draw() {
        let n = 50_000;
        let profile = expected_repeats(n);
        let distinct: f64 = profile.iter().sum();
        let k = COMBINATIONS as f64;
        let exact = k * (1.0 - (1.0 - 1.0 / k).powf(n as f64));
        assert!((distinct - exact).abs() / exact < 1e-3);
        assert!(profile[0] > profile[1] && profile[1] > profile[2]);
    }

    #[test]
    fn effective_combinations_recover_the_size_of_a_fair_space() {
        let k = 65_536.0f64;
        let n = 40_000usize;
        let distinct = (k * (1.0 - (1.0 - 1.0 / k).powf(n as f64))).round() as usize;
        let estimate = effective_combinations(n, distinct).unwrap();
        assert!((estimate - k).abs() / k < 0.01, "{estimate}");
        assert!(effective_combinations(100, 90).is_none());
        assert!(effective_combinations(5000, 5000).is_none());
    }

    #[test]
    fn numbers_read_as_people_write_them() {
        assert_eq!(thousands(1234567.0), "1,234,567");
        assert_eq!(thousands(12.0), "12");
        assert_eq!(duration(45.0), "45 s");
        assert_eq!(duration(600.0), "10 min");
        assert_eq!(duration(36_000.0), "10.0 h");
        assert_eq!(slug("Crystal Cyndaquil (shiny)"), "crystal-cyndaquil-shiny");
        assert_eq!(nice_step(9_000.0, 4.0), 5_000.0);
    }

    #[test]
    fn charts_are_well_formed_svg() {
        let dvs = |a, d, s, c| Dvs::from_packed([(a << 4) | d, (s << 4) | c]);
        let attempts: Vec<crate::search::Attempt> = (0..6000u32)
            .map(|index| crate::search::Attempt {
                index,
                delay: index,
                dvs: Some(if index == 4000 {
                    dvs(2, 10, 10, 10)
                } else {
                    dvs(
                        (index % 16) as u8,
                        ((index / 16) % 16) as u8,
                        ((index / 7) % 16) as u8,
                        ((index / 3) % 16) as u8,
                    )
                }),
                failure: None,
            })
            .collect();
        let report: Report = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "game_id": "crystal-en-1.1", "policy": "p",
            "base_checkpoint": "c", "target": {"attack": 0, "defense": 0, "speed": 0, "special": 0, "shiny": true},
            "target_met": true, "stop_reason": "target met", "workers": 12,
            "attempts": attempts, "completed": 6000, "distinct_outcomes": 0,
            "duplicate_outcomes": 0, "best": null, "frames": 2_400_000, "elapsed_ms": 100_000
        }))
        .unwrap();
        let hunt = summarize("Test & <hunt>", &report);
        assert!(hunt.found_at.is_some_and(|found| found <= 4001));
        assert!(hunt.chance_by_then.is_some());
        assert_eq!(hunt.dv_counts[0].iter().sum::<u32>(), 6000);
        let charts = draw(std::slice::from_ref(&hunt));
        assert_eq!(charts.len(), 5);
        for chart in &charts {
            assert!(chart.svg.starts_with("<svg "), "{}", chart.name);
            assert!(chart.svg.trim_end().ends_with("</svg>"), "{}", chart.name);
            assert!(
                !chart.svg.contains("NaN") && !chart.svg.contains("inf"),
                "{}",
                chart.name
            );
            assert!(!chart.svg.contains("<hunt>"), "{}", chart.name);
        }
        assert!(table(std::slice::from_ref(&hunt)).contains("| Test & <hunt> | any shiny |"));

        // Labels that give the same file name still get a file each.
        let labeled = |label: &str| summarize(label, &report);
        let names: Vec<_> =
            draw(&["Red 1", "red-1", "red 1 2", "RED:1", "\u{e9}", "?"].map(labeled))
                .into_iter()
                .skip(4)
                .map(|chart| chart.name)
                .collect();
        assert_eq!(
            names,
            [
                "dvs-red-1.svg",
                "dvs-red-1-2.svg",
                "dvs-red-1-2-2.svg",
                "dvs-red-1-3.svg",
                "dvs-hunt.svg",
                "dvs-hunt-2.svg"
            ]
        );
    }
}

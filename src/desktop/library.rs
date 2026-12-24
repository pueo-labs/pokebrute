//! The words on the Library screen. It shows what the published revisions
//! hold and how to take a save to a cartridge. It offers nothing that
//! changes a save.

use pokebrute::session::library::{Dex, Library, SessionView, age};
use std::{path::Path, time::SystemTime};

/// What the Library screen shows: lines about this game, then one titled
/// row for every session in the folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    pub dex: Vec<String>,
    pub saves: Vec<(String, String)>,
}

/// How a save gets to a cartridge. The application takes no part in the
/// transfer itself.
pub const CARTRIDGE: [&str; 5] = [
    "This window does not write to a cartridge and never saves onto one. You carry the file yourself, or with a GB Operator run pokebrute cart-write, which backs up the cartridge's save first and reads the result back.",
    "1. In your dumper's own software, back up the save that is on the cartridge now. For a GB Operator that is Epilogue Playback.",
    "2. Choose Export saved progress in More. The export is a save.sav with a receipt that names the game, its length (32,768 bytes, or 131,072 bytes for a Game Boy Advance game), and what happened to any clock data. Clock data from an imported save stays on the source backup and is left out of this file.",
    "3. In the dumper's software, upload that save.sav. The upload replaces the save on the cartridge.",
    "A checkpoint is the emulator's state, not a cartridge save. It is never the file to upload.",
];

fn list(numbers: &[u8], noun: &str) -> String {
    let names: Vec<String> = numbers
        .iter()
        .map(|number| format!("{noun} {number}"))
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// "This build supports play and export. Not here: co-play (reason)."
fn build_line(session: &SessionView) -> Option<String> {
    let names = |available: bool| -> Vec<String> {
        session
            .capabilities
            .iter()
            .filter(|entry| entry.available == available)
            .map(|entry| {
                if available && !entry.window {
                    format!("{} (command line only)", entry.name)
                } else if available {
                    entry.name.to_owned()
                } else {
                    format!("{} ({})", entry.name, entry.note.trim_end_matches('.'))
                }
            })
            .collect()
    };
    let (can, cannot) = (names(true), names(false));
    if can.is_empty() && cannot.is_empty() {
        return None;
    }
    let mut line = format!("This build supports {}.", can.join(", "));
    if !cannot.is_empty() {
        line.push_str(&format!(" Not here: {}.", cannot.join("; ")));
    }
    Some(line)
}

fn dex_lines(game: &str, dex: &Dex, written: Option<u64>, now: SystemTime) -> Vec<String> {
    let partial = if dex.complete {
        ""
    } else {
        ", in the boxes that were read"
    };
    let mut lines = Vec::new();
    if dex.newer_unread > 0 {
        lines.push(format!(
            "{} could not be read, so these counts are older than the newest save.",
            match dex.newer_unread {
                1 => "The newest saved revision".to_owned(),
                count => format!("The {count} newest saved revisions"),
            }
        ));
    }
    lines.push(format!(
        "Held {}: {} of {} species{partial}.",
        if dex.newer_unread > 0 {
            format!("at revision {}", dex.revision)
        } else {
            "now".to_owned()
        },
        dex.held.len(),
        dex.species_total,
    ));
    lines.push(if dex.shiny_read {
        format!("Shiny species held: {}{partial}.", dex.shiny.len())
    } else if dex.held.is_empty() {
        "Shiny species held: none to read yet.".into()
    } else {
        format!("{game} has no shiny Pokémon, so none is counted and none is ruled out.")
    });
    lines.push(format!(
        "The game's own Pokédex marks {} owned.",
        dex.owned.len()
    ));
    if dex.eggs > 0 {
        lines.push(format!(
            "{} {}, not counted as a species.",
            dex.eggs,
            if dex.eggs == 1 { "egg" } else { "eggs" }
        ));
    }
    if dex.unnamed > 0 {
        lines.push(format!(
            "{} in the party {} no Pokédex entry and is not counted as a species.",
            dex.unnamed,
            if dex.unnamed == 1 { "has" } else { "have" }
        ));
    }
    if !dex.complete {
        let unread = if dex.boxes_unread.len() > 4 {
            format!("{} boxes", dex.boxes_unread.len())
        } else {
            let text = list(&dex.boxes_unread, "box");
            let mut letters = text.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().chain(letters).collect())
                .unwrap_or_default()
        };
        lines.push(format!(
            "{unread} could not be read. A species missing here may still be held."
        ));
    }
    lines.push(format!(
        "Counted from saved revision {}, {}.",
        dex.revision,
        age(written, now)
    ));
    lines
}

fn row(
    session: &SessionView,
    mine: bool,
    now: SystemTime,
    place: fn(&str) -> String,
) -> (String, String) {
    let folder = Path::new(&session.directory)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let newest = session
        .revisions
        .iter()
        .rev()
        .find(|revision| revision.problem.is_none());
    let mut title: Vec<String> = vec![session.game.clone().unwrap_or(folder)];
    if let Some(revision) = newest {
        title.extend(revision.player.clone());
        title.extend(revision.location.as_deref().map(place));
    }
    let mut title = title.join("  \u{b7}  ");
    if mine {
        title.push_str("  (this game)");
    }
    let detail = match (&session.problem, newest) {
        (Some(problem), _) => format!("Not counted: {problem}"),
        (None, None) if session.revisions.is_empty() => {
            "No saved revision yet. Save inside the game and it is listed here.".into()
        }
        (None, None) => "No saved revision could be read, so nothing is counted.".into(),
        (None, Some(revision)) => {
            let mut team: Vec<String> = revision
                .party
                .iter()
                .map(|member| {
                    format!(
                        "{}{} Lv {}",
                        if member.shiny == Some(true) {
                            "Shiny "
                        } else {
                            ""
                        },
                        member.species,
                        member.level
                    )
                })
                .collect();
            if let Some(party) = revision
                .gen3_party
                .as_ref()
                .filter(|party| !party.is_empty())
            {
                team.push(gen3_line(party));
            }
            let unread = |newer: bool| {
                session
                    .revisions
                    .iter()
                    .filter(|other| {
                        other.problem.is_some() && (other.sequence > revision.sequence) == newer
                    })
                    .count()
            };
            let note = |count: usize, kind: &str| match count {
                0 => String::new(),
                1 => format!(" 1 {kind} revision could not be read."),
                count => format!(" {count} {kind} revisions could not be read."),
            };
            format!(
                "{}. Saved revision {}, {}.{}{}{}",
                if team.is_empty() {
                    "No Pokémon in the party".to_owned()
                } else {
                    team.join(", ")
                },
                revision.sequence,
                age(revision.written_unix, now),
                note(unread(true), "newer"),
                note(unread(false), "older"),
                if revision.damaged_slot {
                    format!(" {DAMAGED_SLOT}")
                } else {
                    String::new()
                },
            )
        }
    };
    (title, detail)
}

/// Said wherever a Gen 3 save with a damaged slot is shown.
pub const DAMAGED_SLOT: &str = "One of this save's two slots is damaged. The game goes on from the other one, which may be older.";

/// A Gen 3 party in a few words. Species names are not listed yet.
pub fn gen3_line(party: &[pokebrute::game::gen3::Gen3Member]) -> String {
    let levels: Vec<String> = party
        .iter()
        .map(|member| member.level.to_string())
        .collect();
    let shiny = match party.iter().filter(|member| member.shiny).count() {
        0 => String::new(),
        shiny => format!(", {shiny} shiny"),
    };
    format!(
        "{} Pok\u{e9}mon, Lv {}{shiny}",
        party.len(),
        levels.join("/")
    )
}

/// The screen's text for `library`, with `current` the directory of the
/// session this window plays.
pub fn shown(
    library: &Library,
    current: &Path,
    now: SystemTime,
    place: fn(&str) -> String,
) -> Shown {
    let is_mine = |session: &SessionView| Path::new(&session.directory) == current;
    let mine = library.sessions.iter().find(|session| is_mine(session));
    let mut dex = match mine {
        None => vec!["This game's folder was not found among the saved games.".into()],
        Some(session) => match (&session.problem, &session.dex) {
            (Some(problem), _) => vec![format!("Not counted: {problem}")],
            (None, None) if session.revisions.is_empty() => vec![
                "No saved revision yet. Save inside the game, and what it holds is counted here."
                    .into(),
            ],
            (None, None)
                if session
                    .revisions
                    .iter()
                    .any(|revision| revision.gen3_party.is_some()) =>
            {
                vec![format!(
                    "What a {} save holds is not counted yet. Its saves are kept below.",
                    session.game.as_deref().unwrap_or("Gen 3")
                )]
            }
            (None, None) => vec![
                "No saved revision could be read, so nothing is counted. That is unknown, not empty."
                    .into(),
            ],
            (None, Some(dex)) => dex_lines(
                session.game.as_deref().unwrap_or("This game"),
                dex,
                session
                    .revisions
                    .iter()
                    .find(|revision| revision.sequence == dex.revision)
                    .and_then(|revision| revision.written_unix),
                now,
            ),
        },
    };
    dex.extend(mine.and_then(build_line));
    let mut sessions: Vec<&SessionView> = library.sessions.iter().collect();
    // This game first, then the rest in folder order.
    sessions.sort_by_key(|session| !is_mine(session));
    Shown {
        dex,
        saves: sessions
            .into_iter()
            .map(|session| row(session, is_mine(session), now, place))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pokebrute::{
        game::{
            Dvs,
            collection::{Held, Place},
        },
        session::library::{RevisionView, SCHEMA_VERSION},
    };
    use std::time::{Duration, UNIX_EPOCH};

    fn held(dex: u8, species: &str, shiny: Option<bool>) -> Held {
        Held {
            dex,
            species: species.into(),
            level: 8,
            dvs: Dvs::from_packed([0x11, 0x11]),
            shiny,
            place: Place::Party,
        }
    }

    fn session(directory: &str, game: &str) -> SessionView {
        SessionView {
            directory: directory.into(),
            session_id: Some(directory.into()),
            game_id: None,
            game: Some(game.into()),
            capabilities: Vec::new(),
            parent_session_id: None,
            problem: None,
            unfinished: 0,
            created_unix: None,
            imported: None,
            recovery: Vec::new(),
            revisions: Vec::new(),
            dex: None,
        }
    }

    fn revision(sequence: u64, party: Vec<Held>) -> RevisionView {
        RevisionView {
            sequence,
            written_unix: Some(1_000_000 - 7200),
            save_sha256: None,
            player: Some("GOLD".into()),
            location: Some("ROUTE_29".into()),
            party,
            gen3_party: None,
            damaged_slot: false,
            problem: None,
        }
    }

    fn upper(map: &str) -> String {
        map.replace('_', " ")
    }

    const NOW: Duration = Duration::from_secs(1_000_000);

    #[test]
    fn the_screen_counts_this_game_and_says_which_revision() {
        let mut crystal = session("s/crystal", "Crystal");
        crystal.capabilities = pokebrute::game::Game::Crystal.capabilities().to_vec();
        crystal.revisions = vec![revision(
            2,
            vec![
                held(155, "Cyndaquil", Some(true)),
                held(161, "Sentret", Some(false)),
            ],
        )];
        crystal.dex = Some(Dex {
            revision: 2,
            species_total: 251,
            held: vec![16, 155, 161],
            shiny: vec![155],
            shiny_read: true,
            owned: vec![155, 161],
            eggs: 1,
            boxes_unread: Vec::new(),
            complete: true,
            unnamed: 0,
            newer_unread: 0,
        });
        let other = session("s/yellow", "Yellow");
        let library = Library {
            schema_version: SCHEMA_VERSION,
            root: "s".into(),
            sessions: vec![other, crystal],
        };
        let shown = shown(&library, Path::new("s/crystal"), UNIX_EPOCH + NOW, upper);
        assert_eq!(
            shown.dex,
            vec![
                "Held now: 3 of 251 species.",
                "Shiny species held: 1.",
                "The game's own Pokédex marks 2 owned.",
                "1 egg, not counted as a species.",
                "Counted from saved revision 2, 2 hours ago.",
                "This build supports play, co-play (command line only), starter search, shiny hunt, export.",
            ]
        );
        // This game is listed first.
        assert_eq!(
            shown.saves[0],
            (
                "Crystal  \u{b7}  GOLD  \u{b7}  ROUTE 29  (this game)".into(),
                "Shiny Cyndaquil Lv 8, Sentret Lv 8. Saved revision 2, 2 hours ago.".into()
            )
        );
        assert_eq!(
            shown.saves[1],
            (
                "Yellow".into(),
                "No saved revision yet. Save inside the game and it is listed here.".into()
            )
        );
    }

    #[test]
    fn unknown_is_never_shown_as_none() {
        let mut yellow = session("s/yellow", "Yellow");
        yellow.revisions = vec![revision(1, vec![held(25, "Pikachu", None)])];
        yellow.dex = Some(Dex {
            revision: 1,
            species_total: 151,
            held: vec![25],
            shiny: Vec::new(),
            shiny_read: false,
            owned: vec![25],
            eggs: 0,
            boxes_unread: vec![3, 9],
            complete: false,
            unnamed: 0,
            newer_unread: 0,
        });
        let mut broken = session("s/broken", "Crystal");
        broken.problem = Some("Session ROM differs from its manifest".into());
        let mut unreadable = session("s/unreadable", "Crystal");
        unreadable.revisions = vec![RevisionView {
            problem: Some("Revision fingerprint does not match its receipt".into()),
            ..revision(1, Vec::new())
        }];
        let library = Library {
            schema_version: SCHEMA_VERSION,
            root: "s".into(),
            sessions: vec![broken, unreadable, yellow],
        };
        let shown = shown(&library, Path::new("s/yellow"), UNIX_EPOCH + NOW, upper);
        assert_eq!(
            shown.dex,
            vec![
                "Held now: 1 of 151 species, in the boxes that were read.",
                "Yellow has no shiny Pokémon, so none is counted and none is ruled out.",
                "The game's own Pokédex marks 1 owned.",
                "Box 3 and box 9 could not be read. A species missing here may still be held.",
                "Counted from saved revision 1, 2 hours ago.",
            ]
        );
        assert_eq!(
            shown.saves[1].1,
            "Not counted: Session ROM differs from its manifest"
        );
        assert_eq!(
            shown.saves[2].1,
            "No saved revision could be read, so nothing is counted."
        );
        // A window whose session is not in the folder says so.
        let lost = super::shown(&library, Path::new("elsewhere"), UNIX_EPOCH + NOW, upper);
        assert_eq!(lost.dex.len(), 1);
        // This game with revisions that could not be read is not "none yet".
        let mine = super::shown(&library, Path::new("s/unreadable"), UNIX_EPOCH + NOW, upper);
        assert_eq!(
            mine.dex,
            vec![
                "No saved revision could be read, so nothing is counted. That is unknown, not empty."
            ]
        );
    }

    #[test]
    fn a_count_behind_the_newest_save_or_short_of_a_box_says_so() {
        let mut crystal = session("s/crystal", "Crystal");
        crystal.revisions = vec![
            RevisionView {
                problem: Some("Revision fingerprint does not match its receipt".into()),
                ..revision(1, Vec::new())
            },
            revision(2, vec![held(155, "Cyndaquil", Some(false))]),
            RevisionView {
                problem: Some("Invalid Crystal party record 1".into()),
                ..revision(3, Vec::new())
            },
        ];
        crystal.dex = Some(Dex {
            revision: 2,
            species_total: 251,
            held: vec![155],
            shiny: Vec::new(),
            shiny_read: true,
            owned: vec![155],
            eggs: 0,
            boxes_unread: vec![3],
            complete: false,
            unnamed: 1,
            newer_unread: 1,
        });
        let library = Library {
            schema_version: SCHEMA_VERSION,
            root: "s".into(),
            sessions: vec![crystal],
        };
        let shown = shown(&library, Path::new("s/crystal"), UNIX_EPOCH + NOW, upper);
        assert_eq!(
            shown.dex,
            vec![
                "The newest saved revision could not be read, so these counts are older than the newest save.",
                "Held at revision 2: 1 of 251 species, in the boxes that were read.",
                "Shiny species held: 0, in the boxes that were read.",
                "The game's own Pokédex marks 1 owned.",
                "1 in the party has no Pokédex entry and is not counted as a species.",
                "Box 3 could not be read. A species missing here may still be held.",
                "Counted from saved revision 2, 2 hours ago.",
            ]
        );
        assert_eq!(
            shown.saves[0].1,
            "Cyndaquil Lv 8. Saved revision 2, 2 hours ago. 1 newer revision could not be read. 1 older revision could not be read."
        );
    }

    #[test]
    fn the_cartridge_steps_say_what_the_issue_requires() {
        let text = CARTRIDGE.join(" ");
        for needed in [
            "does not write to a cartridge",
            "cart-write",
            "back up",
            "32,768 bytes",
            "left out",
            "replaces the save on the cartridge",
            "never the file to upload",
        ] {
            assert!(text.contains(needed), "{needed}");
        }
    }
}

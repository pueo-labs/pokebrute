//! Synthetic Yellow observations and a scripted driver for unit tests. None
//! of this is gameplay: a test built on it shows a decision, not a run.

use std::collections::{BTreeMap, VecDeque};

use crate::{
    Result,
    game::Dvs,
    observation::{
        Bag, Battle, BattleKind, ItemCount, Location, Menu, Moves, Observation, Pokemon, Policy,
        SCHEMA_VERSION, Scene, Stats,
    },
    protocol::Segment,
    routine::Driver,
};

pub(crate) fn mon(species_index: u8, packed: [u8; 2], hp: u16) -> Pokemon {
    Pokemon {
        species_index,
        species: Some("Pidgey".into()),
        nickname: None,
        level: 3,
        hp,
        max_hp: 20,
        status: 0,
        dvs: Dvs::from_packed(packed),
        moves: Moves {
            ids: [33, 0, 0, 0],
            pp: [35, 0, 0, 0],
        },
        stats: Stats {
            attack: 6,
            defense: 6,
            speed: 6,
            special: 6,
            special_defense: None,
        },
        experience: None,
        shiny: None,
        held_item: None,
        egg: false,
    }
}

/// The overworld on Route 1 with a party and a bag of Poke Balls.
pub(crate) fn overworld(party: Vec<Pokemon>, poke_balls: u8) -> Observation {
    Observation {
        schema_version: SCHEMA_VERSION,
        game_id: "yellow-en-canonical".into(),
        policy: Policy::MemoryAssisted,
        frame: 0,
        scene: Scene::Overworld,
        location: Some(Location {
            map_group: None,
            map_id: 0x0c,
            map: Some("ROUTE_1".into()),
            x: 10,
            y: 6,
        }),
        player: None,
        party: Some(party),
        battle: None,
        screen_text: None,
        menu: None,
        map_view: None,
        unknown: BTreeMap::new(),
        time_of_day: None,
        repel_steps: None,
        encounter_kind: None,
        bug_contest: None,
        area: None,
        towns_visited: Some(0b11),
        registered_item: None,
        fish_swarm: None,
        facing: None,
        story: None,
        story_facts: None,
        pockets: None,
        bag: Some(Bag {
            balls: (poke_balls > 0)
                .then_some(ItemCount {
                    item: 0x04,
                    count: poke_balls,
                })
                .into_iter()
                .collect(),
            key_items: Vec::new(),
        }),
        travel: None,
        grass_swarm: None,
        rate_music: None,
    }
}

/// A wild battle against `wild`, with these screen rows. A row holding the
/// cursor mark becomes the menu.
pub(crate) fn battle(base: &Observation, wild: Pokemon, rows: &[&str]) -> Observation {
    let mut observation = base.clone();
    let lead = observation
        .party
        .as_ref()
        .and_then(|party| party.first())
        .cloned()
        .unwrap_or_else(|| mon(25, [0x11, 0x11], 20));
    observation.scene = Scene::Battle;
    observation.battle = Some(Battle {
        kind: BattleKind::Wild,
        player: lead,
        opponent: wild,
    });
    observation.screen_text = Some(rows.iter().map(|row| (*row).to_string()).collect());
    observation.menu = rows.iter().find(|row| row.contains('▶')).map(|row| Menu {
        cursor_line: row.trim().to_string(),
        current_item: 1,
        max_item: 0,
    });
    observation
}

/// Plays back observations and records every button. When the script runs
/// out it repeats `rest`.
pub(crate) struct Script {
    pub frames: u64,
    pub next: VecDeque<Observation>,
    pub rest: Observation,
    pub presses: Vec<u8>,
}

impl Script {
    pub(crate) fn new(frames: impl IntoIterator<Item = Observation>, rest: Observation) -> Self {
        Self {
            frames: 0,
            next: frames.into_iter().collect(),
            rest,
            presses: Vec::new(),
        }
    }
}

impl Driver for Script {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        for segment in segments {
            self.frames += u64::from(segment.frames);
            if segment.keys != 0 {
                self.presses.push(u8::try_from(segment.keys).unwrap());
            }
        }
        Ok(self.next.pop_front().unwrap_or_else(|| self.rest.clone()))
    }

    fn frames(&self) -> u64 {
        self.frames
    }
}

/// A temporary directory removed at the end of the test.
pub(crate) struct Scratch(pub(crate) std::path::PathBuf);

impl Scratch {
    pub(crate) fn new(name: &str) -> Self {
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "pokebrute-{name}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

//! Whole-map walking for adapters that report `Observation::area`.
//!
//! `routine::navigate_to` plans inside the ten by nine steps around the
//! player. That is enough for a room. A route needs the whole map: `plan`
//! finds the cheapest path across it, prefers land over grass, and can end by
//! stepping across a map edge onto a connected map. Nothing here presses A or
//! B. A battle, a script, or a text box is returned to the caller.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::{
    Result,
    observation::{AREA_BORDER, Observation, Scene},
    protocol::Segment,
    routine::{DOWN, Driver, LEFT, RIGHT, UP},
};

/// Where a walk ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    /// Stand on this map coordinate.
    Tile(u8, u8),
    /// Step off the map in this direction (`UP`, `DOWN`, `LEFT`, or `RIGHT`)
    /// onto a connected map.
    Edge(u8),
}

/// A map as the game names it: the group when the game has groups, and the id.
pub type MapKey = (Option<u8>, u8);

/// Cost of one step onto grass. Land costs 1, so grass is crossed only when
/// the way around is much longer.
const GRASS_COST: u32 = 8;
/// Failed presses from one tile in one direction before that tile is treated
/// as blocked. The first press can only turn the player.
const REFUSE_AFTER: u8 = 3;
/// Failed presses in a row before the walk gives up.
const STALL_LIMIT: u32 = 40;
/// Waits for a path to open before the walk fails. A person walking through
/// a corridor closes it for a few steps and then moves on.
const PATH_WAITS: u32 = 12;
const PATH_WAIT_FRAMES: u16 = 32;

const MOVES: [(i32, i32, u8); 4] = [(0, -1, UP), (0, 1, DOWN), (-1, 0, LEFT), (1, 0, RIGHT)];

pub fn map_key(observation: &Observation) -> Option<MapKey> {
    observation
        .location
        .as_ref()
        .map(|location| (location.map_group, location.map_id))
}

fn cell(area: &[String], x: i32, y: i32) -> u8 {
    let (column, row) = (x + AREA_BORDER, y + AREA_BORDER);
    if column < 0 || row < 0 {
        return b'#';
    }
    area.get(row as usize)
        .and_then(|line| line.as_bytes().get(column as usize))
        .copied()
        .unwrap_or(b'#')
}

fn size(area: &[String]) -> (i32, i32) {
    let rows = area.len() as i32 - 2 * AREA_BORDER;
    let columns = area.first().map_or(0, |row| row.len()) as i32 - 2 * AREA_BORDER;
    (columns.max(0), rows.max(0))
}

/// The first step toward `goal` that keeps off `blocked` and the people
/// remembered. When memory closes every way, the walk goes to look again
/// without it: the person may have moved on.
fn plan_around(
    area: &[String],
    from: (i32, i32),
    goal: Goal,
    blocked: &[(i32, i32)],
    people: &[(i32, i32)],
) -> Option<u8> {
    let closed: Vec<(i32, i32)> = blocked.iter().chain(people).copied().collect();
    plan(area, from, goal, &closed).or_else(|| plan(area, from, goal, blocked))
}

/// The first direction of the cheapest path from `from` to the goal.
///
/// Steps stay inside the map and on land or grass. `blocked` tiles are never
/// entered, and that includes a border tile an edge goal would leave by. An
/// edge goal ends with one step from an edge tile onto a border
/// tile that is land or grass, which is where a connected map begins. None
/// means there is no such path, or the player already stands on the goal.
pub fn plan(area: &[String], from: (i32, i32), goal: Goal, blocked: &[(i32, i32)]) -> Option<u8> {
    let (width, height) = size(area);
    if width == 0 || height == 0 {
        return None;
    }
    let inside = |x: i32, y: i32| (0..width).contains(&x) && (0..height).contains(&y);
    if !inside(from.0, from.1) {
        return None;
    }
    let open = |x: i32, y: i32| matches!(cell(area, x, y), b'.' | b',');
    let index = |x: i32, y: i32| (y * width + x) as usize;
    let mut best = vec![u32::MAX; (width * height) as usize];
    let mut first = vec![0u8; (width * height) as usize];
    let mut queue = BinaryHeap::new();
    best[index(from.0, from.1)] = 0;
    queue.push(Reverse((0u32, from.0, from.1)));
    while let Some(Reverse((cost, x, y))) = queue.pop() {
        if cost > best[index(x, y)] {
            continue;
        }
        let here = first[index(x, y)];
        match goal {
            Goal::Tile(gx, gy) if (x, y) == (i32::from(gx), i32::from(gy)) => {
                return (here != 0).then_some(here);
            }
            Goal::Edge(direction) => {
                let (dx, dy) = delta(direction);
                let (nx, ny) = (x + dx, y + dy);
                if !inside(nx, ny) && open(nx, ny) && !blocked.contains(&(nx, ny)) {
                    return Some(if here == 0 { direction } else { here });
                }
            }
            Goal::Tile(..) => {}
        }
        for (dx, dy, key) in MOVES {
            let (nx, ny) = (x + dx, y + dy);
            if !inside(nx, ny) || !open(nx, ny) || blocked.contains(&(nx, ny)) {
                continue;
            }
            let step = if cell(area, nx, ny) == b',' {
                GRASS_COST
            } else {
                1
            };
            let next = cost + step;
            if next < best[index(nx, ny)] {
                best[index(nx, ny)] = next;
                first[index(nx, ny)] = if here == 0 { key } else { here };
                queue.push(Reverse((next, nx, ny)));
            }
        }
    }
    None
}

/// Keep the people this walk has seen. The game only tracks people near
/// the screen, so a person who blocks a corridor drops off the map a few
/// steps away and the corridor looks open again. Inside the screen the map
/// is believed. Outside it, a tile where someone stood stays closed.
fn recall(people: &mut Vec<(i32, i32)>, area: &[String], here: (i32, i32)) {
    // The screen shows four tiles left and up of the player, five right,
    // and four down.
    let on_screen = |tile: (i32, i32)| {
        (-4..=5).contains(&(tile.0 - here.0)) && (-4..=4).contains(&(tile.1 - here.1))
    };
    people.retain(|&tile| !on_screen(tile));
    for dy in -4..=4 {
        for dx in -4..=5 {
            let tile = (here.0 + dx, here.1 + dy);
            if cell(area, tile.0, tile.1) == b'o' {
                people.push(tile);
            }
        }
    }
}

fn delta(direction: u8) -> (i32, i32) {
    match direction {
        UP => (0, -1),
        DOWN => (0, 1),
        LEFT => (-1, 0),
        _ => (1, 0),
    }
}

/// A short press and the rest of one step. A step takes 16 frames and moves
/// the coordinates at its end; holding longer would start a second step.
pub fn tap(driver: &mut impl Driver, keys: u8) -> Result<Observation> {
    driver.run(&[
        Segment {
            keys: u16::from(keys),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 20,
        },
    ])
}

fn settling(observation: &Observation) -> bool {
    observation.scene == Scene::OutsideMap
        || observation.scene == Scene::Unknown
        || observation.location.is_none()
}

/// Walk on `map` toward the goal.
///
/// Returns when the player stands on a tile goal, when the map changes, or
/// when the scene is a battle, a script, or text. The caller decides what to
/// do with those. `avoid` tiles are never entered, which is how a route keeps
/// out of a trainer's line of sight. Waits a short while when a person stands
/// in the only way through. Fails when no path opens, when the player cannot
/// move, or when the frame budget ends.
pub fn walk(
    driver: &mut impl Driver,
    map: MapKey,
    goal: Goal,
    avoid: &[(u8, u8)],
    budget: u64,
) -> Result<Observation> {
    let limit = driver.frames().saturating_add(budget);
    let mut blocked: Vec<(i32, i32)> = avoid
        .iter()
        .map(|&(x, y)| (i32::from(x), i32::from(y)))
        .collect();
    let mut attempts: Vec<((i32, i32), u8, u8)> = Vec::new();
    let mut people: Vec<(i32, i32)> = Vec::new();
    let mut stalls = 0u32;
    let mut waits = 0u32;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    loop {
        if driver.frames() >= limit {
            return Err(format!(
                "Walk to {goal:?} on map {map:?} ran out of frames at {:?}",
                observation
                    .location
                    .as_ref()
                    .map(|location| (location.x, location.y))
            )
            .into());
        }
        if settling(&observation) {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        }
        if map_key(&observation) != Some(map) || observation.scene != Scene::Overworld {
            return Ok(observation);
        }
        let Some(here) = observation
            .location
            .as_ref()
            .map(|location| (i32::from(location.x), i32::from(location.y)))
        else {
            continue;
        };
        if let Goal::Tile(x, y) = goal
            && here == (i32::from(x), i32::from(y))
        {
            return Ok(observation);
        }
        let Some(area) = observation.area.as_ref() else {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        };
        recall(&mut people, area, here);
        let Some(direction) = plan_around(area, here, goal, &blocked, &people) else {
            waits += 1;
            if waits > PATH_WAITS {
                return Err(format!("No path to {goal:?} on map {map:?} from {here:?}").into());
            }
            observation = driver.run(&[Segment {
                keys: 0,
                frames: PATH_WAIT_FRAMES,
            }])?;
            continue;
        };
        waits = 0;
        let next = tap(driver, direction)?;
        let moved = next
            .location
            .as_ref()
            .is_none_or(|location| (i32::from(location.x), i32::from(location.y)) != here)
            || map_key(&next) != Some(map);
        if next.scene == Scene::Overworld && !moved {
            stalls += 1;
            if stalls > STALL_LIMIT {
                return Err(format!("Walk to {goal:?} on map {map:?} is stuck at {here:?}").into());
            }
            let entry = attempts
                .iter_mut()
                .find(|(tile, key, _)| *tile == here && *key == direction);
            let count = match entry {
                Some((_, _, count)) => {
                    *count += 1;
                    *count
                }
                None => {
                    attempts.push((here, direction, 1));
                    1
                }
            };
            let (dx, dy) = delta(direction);
            let tile = (here.0 + dx, here.1 + dy);
            if count >= REFUSE_AFTER && !blocked.contains(&tile) {
                blocked.push(tile);
            }
        } else {
            stalls = 0;
        }
        observation = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map of `rows` wrapped in a wall border, with `edge` painted over it.
    fn area(rows: &[&str], edge: &[(i32, i32, u8)]) -> Vec<String> {
        let width = rows[0].len() + 2 * AREA_BORDER as usize;
        let mut grid = vec![vec![b'#'; width]; rows.len() + 2 * AREA_BORDER as usize];
        for (y, row) in rows.iter().enumerate() {
            for (x, mark) in row.bytes().enumerate() {
                grid[y + AREA_BORDER as usize][x + AREA_BORDER as usize] = mark;
            }
        }
        for &(x, y, mark) in edge {
            grid[(y + AREA_BORDER) as usize][(x + AREA_BORDER) as usize] = mark;
        }
        grid.into_iter()
            .map(|row| String::from_utf8(row).unwrap())
            .collect()
    }

    #[test]
    fn a_path_goes_around_a_wall_the_local_view_would_stall_on() {
        let map = area(&["....", ".##.", ".#..", ".#.."], &[]);
        // The target is two steps right of the start, behind the wall.
        assert_eq!(plan(&map, (0, 3), Goal::Tile(2, 3), &[]), Some(UP));
        assert_eq!(plan(&map, (2, 3), Goal::Tile(2, 3), &[]), None);
    }

    #[test]
    fn land_is_preferred_to_grass_until_the_detour_is_long() {
        let short = area(&[".,.", "..."], &[]);
        assert_eq!(plan(&short, (0, 0), Goal::Tile(2, 0), &[]), Some(DOWN));
        let only_grass = area(&[".,."], &[]);
        assert_eq!(
            plan(&only_grass, (0, 0), Goal::Tile(2, 0), &[]),
            Some(RIGHT)
        );
    }

    #[test]
    fn an_edge_goal_needs_land_beyond_the_edge() {
        // The border is wall except one tile above column 2.
        let map = area(&["...", "..."], &[(2, -1, b'.')]);
        assert_eq!(plan(&map, (0, 0), Goal::Edge(UP), &[]), Some(RIGHT));
        assert_eq!(plan(&map, (2, 0), Goal::Edge(UP), &[]), Some(UP));
        assert_eq!(plan(&map, (0, 1), Goal::Edge(LEFT), &[]), None);
    }

    #[test]
    fn a_person_who_dropped_off_the_map_still_closes_the_tile() {
        // A corridor ten tiles long with someone at its far end.
        let near = area(&[".........o"], &[]);
        let mut people = Vec::new();
        // On screen from (5, 0): remembered.
        recall(&mut people, &near, (5, 0));
        assert_eq!(people, vec![(9, 0)]);
        // The game stops tracking the person once the player is far away.
        // The map shows the tile open, and the memory keeps it closed.
        let far = area(&[".........."], &[]);
        recall(&mut people, &far, (0, 0));
        assert_eq!(people, vec![(9, 0)]);
        assert_eq!(plan(&far, (0, 0), Goal::Tile(9, 0), &people), None);
        // With no other way, the walk goes to look without the memory,
        // and a tile the caller closed stays closed.
        assert_eq!(
            plan_around(&far, (0, 0), Goal::Tile(9, 0), &[], &people),
            Some(RIGHT)
        );
        assert_eq!(
            plan_around(&far, (0, 0), Goal::Tile(9, 0), &[(4, 0)], &people),
            None
        );
        // A way around a remembered person is taken first.
        let wide = area(&["..........", ".........."], &[]);
        assert_eq!(
            plan_around(&wide, (0, 0), Goal::Tile(2, 0), &[], &[(1, 0)]),
            Some(DOWN)
        );
        // Back on screen and gone: the tile opens.
        recall(&mut people, &far, (5, 0));
        assert!(people.is_empty());
        assert_eq!(plan(&far, (5, 0), Goal::Tile(9, 0), &people), Some(RIGHT));
    }

    #[test]
    fn blocked_tiles_and_sprites_are_not_entered() {
        let map = area(&["...", ".o.", "..."], &[]);
        assert_eq!(plan(&map, (1, 0), Goal::Tile(1, 2), &[(0, 1)]), Some(RIGHT));
        let walled = area(&[".#."], &[]);
        assert_eq!(plan(&walled, (0, 0), Goal::Tile(2, 0), &[]), None);
    }

    /// A grid the walker can be driven across without an emulator.
    struct World {
        area: Vec<String>,
        at: (i32, i32),
        map: u8,
        /// Tiles the map shows as land that the game refuses to enter.
        invisible: Vec<(i32, i32)>,
        frames: u64,
        taps: Vec<u8>,
        /// A sprite tile that becomes land once this many frames have run.
        clears_at: Option<((i32, i32), u64)>,
    }

    impl World {
        fn observation(&mut self) -> Observation {
            if let Some(((x, y), at)) = self.clears_at
                && self.frames >= at
            {
                let row = (y + AREA_BORDER) as usize;
                let column = (x + AREA_BORDER) as usize;
                self.area[row].replace_range(column..=column, ".");
                self.clears_at = None;
            }
            use crate::observation::{Location, Policy, SCHEMA_VERSION};
            Observation {
                schema_version: SCHEMA_VERSION,
                game_id: "crystal-en-1.1".into(),
                policy: Policy::MemoryAssisted,
                frame: self.frames,
                scene: Scene::Overworld,
                location: Some(Location {
                    map_group: Some(24),
                    map_id: self.map,
                    map: None,
                    x: self.at.0 as u8,
                    y: self.at.1 as u8,
                }),
                player: None,
                party: None,
                battle: None,
                screen_text: None,
                menu: None,
                map_view: None,
                unknown: Default::default(),
                time_of_day: None,
                repel_steps: None,
                encounter_kind: None,
                bug_contest: None,
                area: Some(self.area.clone()),
                bag: None,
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
            }
        }
    }

    impl Driver for World {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            for segment in segments {
                self.frames += u64::from(segment.frames);
                if segment.keys == 0 {
                    continue;
                }
                self.taps.push(u8::try_from(segment.keys).unwrap());
                let (dx, dy) = delta(u8::try_from(segment.keys).unwrap());
                let next = (self.at.0 + dx, self.at.1 + dy);
                let (width, height) = size(&self.area);
                let inside = (0..width).contains(&next.0) && (0..height).contains(&next.1);
                let open = matches!(cell(&self.area, next.0, next.1), b'.' | b',');
                if open && !self.invisible.contains(&next) {
                    if inside {
                        self.at = next;
                    } else {
                        // Across the edge: the next map, at its own coordinates.
                        self.map += 1;
                        self.at = (0, 0);
                    }
                }
            }
            Ok(self.observation())
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    fn world(rows: &[&str], edge: &[(i32, i32, u8)], at: (i32, i32)) -> World {
        World {
            area: area(rows, edge),
            at,
            map: 3,
            invisible: Vec::new(),
            frames: 0,
            taps: Vec::new(),
            clears_at: None,
        }
    }

    #[test]
    fn a_walk_reaches_a_tile_and_presses_only_directions() {
        let mut world = world(&["....", ".##.", ".#..", ".#.."], &[], (0, 3));
        let end = walk(&mut world, (Some(24), 3), Goal::Tile(2, 3), &[], 10_000).unwrap();
        assert_eq!(map_key(&end), Some((Some(24), 3)));
        assert_eq!(world.at, (2, 3));
        assert!(
            world
                .taps
                .iter()
                .all(|key| [UP, DOWN, LEFT, RIGHT].contains(key))
        );
    }

    #[test]
    fn a_walk_across_an_edge_returns_on_the_next_map() {
        let mut world = world(&["...", "..."], &[(2, -1, b'.')], (0, 1));
        let end = walk(&mut world, (Some(24), 3), Goal::Edge(UP), &[], 10_000).unwrap();
        assert_eq!(map_key(&end), Some((Some(24), 4)));
    }

    #[test]
    fn a_tile_the_game_refuses_is_walked_around() {
        // The straight line is open on the map and closed in the game.
        let mut world = world(&["...", "...", "..."], &[], (0, 1));
        world.invisible = vec![(1, 1)];
        walk(&mut world, (Some(24), 3), Goal::Tile(2, 1), &[], 10_000).unwrap();
        assert_eq!(world.at, (2, 1));
    }

    #[test]
    fn an_edge_exit_the_game_refuses_is_not_planned_again() {
        let map = area(&["...", "..."], &[(0, -1, b'.'), (2, -1, b'.')]);
        assert_eq!(plan(&map, (0, 0), Goal::Edge(UP), &[]), Some(UP));
        assert_eq!(plan(&map, (0, 0), Goal::Edge(UP), &[(0, -1)]), Some(RIGHT));
        assert_eq!(
            plan(&map, (0, 0), Goal::Edge(UP), &[(0, -1), (2, -1)]),
            None
        );

        // The nearer exit is open on the map and closed in the game.
        let mut world = world(&["...", "..."], &[(0, -1, b'.'), (2, -1, b'.')], (0, 0));
        world.invisible = vec![(0, -1)];
        let end = walk(&mut world, (Some(24), 3), Goal::Edge(UP), &[], 10_000).unwrap();
        assert_eq!(map_key(&end), Some((Some(24), 4)));
    }

    #[test]
    fn a_walk_waits_for_a_person_to_leave_the_only_way_through() {
        let mut world = world(&[".o."], &[], (0, 0));
        world.clears_at = Some(((1, 0), 100));
        walk(&mut world, (Some(24), 3), Goal::Tile(2, 0), &[], 10_000).unwrap();
        assert_eq!(world.at, (2, 0));
    }

    #[test]
    fn a_walk_with_no_path_or_no_frames_is_an_error_not_a_loop() {
        let mut walled = world(&[".#."], &[], (0, 0));
        let error = walk(&mut walled, (Some(24), 3), Goal::Tile(2, 0), &[], 10_000).unwrap_err();
        assert!(error.to_string().contains("No path"));
        assert!(walled.taps.is_empty());

        let mut far = world(&["........"], &[], (0, 0));
        let error = walk(&mut far, (Some(24), 3), Goal::Tile(7, 0), &[], 30).unwrap_err();
        assert!(error.to_string().contains("ran out of frames"));
    }

    #[test]
    fn avoided_tiles_are_never_stepped_on() {
        let mut world = world(&["...", "...", "..."], &[], (0, 1));
        walk(
            &mut world,
            (Some(24), 3),
            Goal::Tile(2, 1),
            &[(1, 1)],
            10_000,
        )
        .unwrap();
        assert_eq!(world.at, (2, 1));
        // Four steps around instead of two straight through.
        assert_eq!(world.taps.len(), 4);
    }
}

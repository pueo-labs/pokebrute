//! Real Crystal 1.1 ROM verification of `pokebrute::world`.
//!
//! Uses `POKEBRUTE_CRYSTAL_ROM` if set, otherwise
//! `.local/fixtures/crystal/crystal.gbc`. Never modifies the fixture file.

use pokebrute::{
    game::methods,
    world::{Capabilities, MapKey, WorldGraph, WorldStep},
};
use std::{fs, path::PathBuf};

fn crystal_rom_path() -> PathBuf {
    std::env::var_os("POKEBRUTE_CRYSTAL_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc")
        })
}

fn map_name(key: MapKey) -> &'static str {
    methods::map_name(key.group, key.map_id).unwrap_or("UNKNOWN")
}

fn print_route(label: &str, steps: &[WorldStep]) {
    println!("{label}: {} steps", steps.len());
    for step in steps {
        match step {
            WorldStep::CrossEdge {
                from,
                direction,
                to,
            } => {
                println!(
                    "  edge {} {:?} -> {}",
                    map_name(*from),
                    direction,
                    map_name(*to)
                );
            }
            WorldStep::UseWarp {
                from,
                tile,
                to,
                landing,
            } => {
                println!(
                    "  warp {} {:?} -> {} {:?}",
                    map_name(*from),
                    tile,
                    map_name(*to),
                    landing
                );
            }
        }
    }
}

#[test]
#[ignore = "Requires the private Crystal 1.1 ROM fixture"]
fn parses_entire_crystal_world_and_plans_known_routes() {
    let rom = fs::read(crystal_rom_path()).expect("read Crystal 1.1 ROM");
    let graph = WorldGraph::from_crystal_rom(&rom).expect("parse Crystal 1.1 world graph");

    // Every map in Johto and Kanto parses cleanly with valid dimensions and destinations.
    assert_eq!(graph.map_count(), methods::crystal_maps().len());
    assert_eq!(graph.map_count(), 388);
    assert!(graph.warp_count() > 1_000);
    assert!(graph.connection_count() > 100);

    for node in graph.maps() {
        assert!(node.name.is_some(), "unnamed map {:?}", node.key);
        assert!(node.width_blocks > 0 && node.height_blocks > 0);
        assert_eq!(
            node.collisions.len(),
            usize::from(node.tile_width()) * usize::from(node.tile_height()),
            "collision grid size mismatch on {:?}",
            node.name
        );
        for connection in &node.connections {
            assert!(
                graph.map(connection.dest_map).is_some(),
                "dangling connection on {:?}",
                node.name
            );
        }
        for warp in &node.warps {
            assert!(
                warp.x < node.tile_width() && warp.y < node.tile_height(),
                "out-of-bounds warp on {:?}",
                node.name
            );
            assert!(
                graph.map(warp.dest_map).is_some(),
                "dangling warp on {:?}",
                node.name
            );
            if warp.dynamic {
                assert_eq!(warp.dest_xy, None);
            } else {
                assert!(
                    warp.dest_xy.is_some(),
                    "unresolved static warp {} on {:?}",
                    warp.warp_id,
                    node.name
                );
            }
        }
    }

    let open_all = graph.open_connection_count(&Capabilities::all());
    let open_walk = graph.open_connection_count(&Capabilities::none());
    println!(
        "Crystal 1.1 world summary: maps={}, warps={}, connections={}, open_walk={}, open_all={}",
        graph.map_count(),
        graph.warp_count(),
        graph.connection_count(),
        open_walk,
        open_all
    );

    // 1. NEW_BARK_TOWN -> ELMS_LAB must use warp (6, 3).
    let to_lab = graph
        .plan_route_by_name("NEW_BARK_TOWN", "ELMS_LAB", Capabilities::none())
        .expect("NEW_BARK_TOWN -> ELMS_LAB");
    print_route("NEW_BARK_TOWN -> ELMS_LAB", &to_lab);
    assert_eq!(to_lab.len(), 1);
    assert!(matches!(
        to_lab[0],
        WorldStep::UseWarp {
            tile: (6, 3),
            landing: Some((4, 11)),
            ..
        }
    ));

    // 2. ILEX_FOREST -> AZALEA_POKECENTER_1F must leave via (3, 42) or (3, 43).
    let to_azalea_pc = graph
        .plan_route_by_name("ILEX_FOREST", "AZALEA_POKECENTER_1F", Capabilities::none())
        .expect("ILEX_FOREST -> AZALEA_POKECENTER_1F");
    print_route("ILEX_FOREST -> AZALEA_POKECENTER_1F", &to_azalea_pc);
    assert!(matches!(
        to_azalea_pc[0],
        WorldStep::UseWarp {
            tile: (3, 42) | (3, 43),
            ..
        }
    ));

    // 3. NEW_BARK_TOWN -> VIOLET_GYM -> AZALEA_GYM -> GOLDENROD_CITY (no HM moves).
    let nbt_to_violet = graph
        .plan_route_by_name("NEW_BARK_TOWN", "VIOLET_GYM", Capabilities::none())
        .expect("NEW_BARK_TOWN -> VIOLET_GYM");
    let violet_to_azalea = graph
        .plan_route_by_name("VIOLET_GYM", "AZALEA_GYM", Capabilities::none())
        .expect("VIOLET_GYM -> AZALEA_GYM");
    let azalea_to_goldenrod = graph
        .plan_route_by_name("AZALEA_GYM", "GOLDENROD_CITY", Capabilities::none())
        .expect("AZALEA_GYM -> GOLDENROD_CITY");
    let azalea_to_goldenrod_with_cut = graph
        .plan_route_by_name(
            "AZALEA_GYM",
            "GOLDENROD_CITY",
            Capabilities {
                cut: true,
                ..Capabilities::none()
            },
        )
        .expect("AZALEA_GYM -> GOLDENROD_CITY with cut");
    print_route("NEW_BARK_TOWN -> VIOLET_GYM", &nbt_to_violet);
    print_route("VIOLET_GYM -> AZALEA_GYM", &violet_to_azalea);
    print_route("AZALEA_GYM -> GOLDENROD_CITY (no HM)", &azalea_to_goldenrod);
    print_route(
        "AZALEA_GYM -> GOLDENROD_CITY (cut)",
        &azalea_to_goldenrod_with_cut,
    );
    assert!(
        azalea_to_goldenrod_with_cut.len() < azalea_to_goldenrod.len(),
        "Cut should unlock the shorter Ilex Forest path"
    );
    let ilex = MapKey::from(methods::map_key("ILEX_FOREST").unwrap());
    assert!(
        azalea_to_goldenrod_with_cut
            .iter()
            .any(|step| matches!(step, WorldStep::UseWarp { to, .. } if *to == ilex))
    );

    // 4. GOLDENROD_CITY -> INDIGO_PLATEAU_POKECENTER_1F with Magnet Train
    //    closed requires Surf + Waterfall (through Tohjo Falls).
    let saffron_train = MapKey::from(methods::map_key("SAFFRON_MAGNET_TRAIN_STATION").unwrap());
    let mut no_hm = Capabilities::none();
    no_hm.blocked_maps.insert(saffron_train);
    assert_eq!(
        graph.plan_route_by_name("GOLDENROD_CITY", "INDIGO_PLATEAU_POKECENTER_1F", no_hm),
        None
    );
    let mut surf_only = Capabilities {
        surf: true,
        ..Capabilities::none()
    };
    surf_only.blocked_maps.insert(saffron_train);
    assert_eq!(
        graph.plan_route_by_name("GOLDENROD_CITY", "INDIGO_PLATEAU_POKECENTER_1F", surf_only),
        None,
        "Tohjo Falls should require Waterfall when Magnet Train is closed"
    );
    let mut league_caps = Capabilities {
        surf: true,
        waterfall: true,
        ..Capabilities::none()
    };
    league_caps.blocked_maps.insert(saffron_train);
    let goldenrod_to_indigo = graph
        .plan_route_by_name(
            "GOLDENROD_CITY",
            "INDIGO_PLATEAU_POKECENTER_1F",
            league_caps,
        )
        .expect("GOLDENROD_CITY -> INDIGO_PLATEAU_POKECENTER_1F");
    print_route(
        "GOLDENROD_CITY -> INDIGO_PLATEAU_POKECENTER_1F",
        &goldenrod_to_indigo,
    );

    let tohjo = MapKey::from(methods::map_key("TOHJO_FALLS").unwrap());
    assert!(
        goldenrod_to_indigo
            .iter()
            .any(|step| matches!(step, WorldStep::UseWarp { to, .. } if *to == tohjo)),
        "expected route to pass through TOHJO_FALLS"
    );
}

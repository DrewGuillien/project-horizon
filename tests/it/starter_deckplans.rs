//! Integration tests validating authored `aegis_mule_mk1` and `helios_gladius_mk1`
//! continuous `ShipDeckplan` definitions (`ADR-004`, `ADR-013`, Issue #116).

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    AllowedMountKind, DoorPortalKind, GridPos, GridSize, MountKind, PersistentId, RoomKind,
    ShipDeckplan, ShipPowerPolicy, Submodule, SubmoduleCategory, WeaponRole, point_in_polygon,
    point_to_segment_distance, polygon_signed_area,
};
use project_horizon::resources::{
    DataRegistry, DeckplanSubmoduleDef, FootprintShapeDef, ShipDeckplanDef, SimClock,
};
use project_horizon::systems::{
    DeckplanPowerState, SimPlugin, SubmodulePowerState, deckplan_submodule_power_state,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::f64::consts::PI;

fn load_starter_registry() -> DataRegistry {
    DataRegistry::load_from_dir("assets/data")
        .expect("starter assets/data RON catalogs should load and pass all #122 invariants")
}

fn def_to_runtime_deckplan(def: &ShipDeckplanDef) -> ShipDeckplan {
    ShipDeckplan {
        hull_polygon: def.hull_polygon.clone(),
        rooms: def.rooms.clone(),
        walls: def.walls.clone(),
        doors: def.doors.clone(),
        conduit_nodes: def.conduit_nodes.clone(),
        conduit_segments: def.conduit_segments.clone(),
        fire_nodes: Vec::new(),
        breach_nodes: Vec::new(),
        scar_nodes: Vec::new(),
    }
}

fn bounding_box(poly: &[[f32; 2]]) -> ([f32; 2], [f32; 2]) {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &[x, y] in poly {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    ([min_x, min_y], [max_x, max_y])
}

fn count_non_axis_aligned_edges(poly: &[[f32; 2]]) -> usize {
    let n = poly.len();
    (0..n)
        .filter(|&i| {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            (a[0] - b[0]).abs() > 1e-3 && (a[1] - b[1]).abs() > 1e-3
        })
        .count()
}

fn count_non_axis_aligned_walls(def: &ShipDeckplanDef) -> usize {
    def.walls
        .iter()
        .filter(|w| (w.p0[0] - w.p1[0]).abs() > 1e-3 && (w.p0[1] - w.p1[1]).abs() > 1e-3)
        .count()
}

fn convex_polygons_strictly_overlap(a: &[[f32; 2]], b: &[[f32; 2]]) -> bool {
    for poly in [a, b] {
        let n = poly.len();
        for i in 0..n {
            let p0 = poly[i];
            let p1 = poly[(i + 1) % n];
            let nx = f64::from(-(p1[1] - p0[1]));
            let ny = f64::from(p1[0] - p0[0]);
            let len = (nx * nx + ny * ny).sqrt();
            if len <= 1e-9 {
                continue;
            }
            let (nx, ny) = (nx / len, ny / len);
            let mut a_min = f64::INFINITY;
            let mut a_max = f64::NEG_INFINITY;
            for v in a {
                let d = f64::from(v[0]) * nx + f64::from(v[1]) * ny;
                a_min = a_min.min(d);
                a_max = a_max.max(d);
            }
            let mut b_min = f64::INFINITY;
            let mut b_max = f64::NEG_INFINITY;
            for v in b {
                let d = f64::from(v[0]) * nx + f64::from(v[1]) * ny;
                b_min = b_min.min(d);
                b_max = b_max.max(d);
            }
            if a_max <= b_min + 1e-3 || b_max <= a_min + 1e-3 {
                return false;
            }
        }
    }
    true
}

enum Shape2D {
    Poly(Vec<[f32; 2]>),
    Circle([f32; 2], f32),
}

fn submodule_shape(sub: &DeckplanSubmoduleDef) -> Shape2D {
    match sub.footprint {
        FootprintShapeDef::Circle { radius } => Shape2D::Circle(sub.pos, radius),
        FootprintShapeDef::Rect { width, height } => {
            let rad = f64::from(sub.rotation_deg) * PI / 180.0;
            let (s, c) = rad.sin_cos();
            let hw = f64::from(width) * 0.5;
            let hh = f64::from(height) * 0.5;
            let corners = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
                .into_iter()
                .map(|(dx, dy)| {
                    [
                        (f64::from(sub.pos[0]) + dx * c - dy * s) as f32,
                        (f64::from(sub.pos[1]) + dx * s + dy * c) as f32,
                    ]
                })
                .collect();
            Shape2D::Poly(corners)
        }
    }
}

fn shapes_overlap(a: &Shape2D, b: &Shape2D) -> bool {
    match (a, b) {
        (Shape2D::Circle(ca, ra), Shape2D::Circle(cb, rb)) => {
            let dist = f64::from(ca[0] - cb[0]).hypot(f64::from(ca[1] - cb[1]));
            dist < f64::from(ra + rb) - 1e-3
        }
        (Shape2D::Poly(pa), Shape2D::Poly(pb)) => convex_polygons_strictly_overlap(pa, pb),
        (Shape2D::Circle(c, r), Shape2D::Poly(p)) | (Shape2D::Poly(p), Shape2D::Circle(c, r)) => {
            if point_in_polygon(*c, p) {
                return true;
            }
            (0..p.len())
                .any(|i| point_to_segment_distance(*c, p[i], p[(i + 1) % p.len()]) < *r - 1e-3)
        }
    }
}

fn reachable_rooms_from(def: &ShipDeckplanDef, start: PersistentId) -> BTreeSet<u64> {
    let mut adj: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for room in &def.rooms {
        adj.entry(room.id.0).or_default();
    }
    for door in &def.doors {
        if door.door_open
            && let Some(room_b) = door.room_b
        {
            adj.entry(door.room_a.0).or_default().push(room_b.0);
            adj.entry(room_b.0).or_default().push(door.room_a.0);
        }
    }
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    visited.insert(start.0);
    queue.push_back(start.0);
    while let Some(u) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&u) {
            for &v in neighbors {
                if visited.insert(v) {
                    queue.push_back(v);
                }
            }
        }
    }
    visited
}

fn spawn_deckplan_ship_with_submodules(
    app: &mut App,
    registry: &DataRegistry,
    hull_id: &str,
    ship_pid: PersistentId,
) -> (
    Entity,
    Vec<(PersistentId, Entity, String, SubmoduleCategory)>,
) {
    let hull = registry.hull(hull_id).expect("hull exists");
    let def = hull.deckplan.as_ref().expect("hull has deckplan");
    let ship = app
        .world_mut()
        .spawn((
            ship_pid,
            def_to_runtime_deckplan(def),
            ShipPowerPolicy::default(),
        ))
        .id();

    let mut spawned = Vec::with_capacity(def.submodules.len());
    for entry in &def.submodules {
        let sub_def = registry
            .submodule(&entry.submodule_id)
            .expect("submodule def exists");
        let ent = app
            .world_mut()
            .spawn((
                entry.id,
                Submodule {
                    def_id: sub_def.id.clone(),
                    display_name: sub_def.display_name.clone(),
                    manufacturer_id: sub_def.manufacturer_id.clone(),
                    category: sub_def.category,
                    ship_id: ship_pid,
                    grid_pos: GridPos(0, 0),
                    footprint: GridSize {
                        width: 1,
                        height: 1,
                    },
                    power_output_mw: sub_def.power_output_mw,
                    power_draw_mw: sub_def.power_draw_mw,
                    gas_generation: sub_def.gas_generation.clone(),
                    gas_scrubbing: sub_def.gas_scrubbing.clone(),
                    supports_automation: sub_def.supports_automation,
                    hardpoint_id: entry.hardpoint_id.clone(),
                    active: true,
                    power_shed: false,
                    health: 100.0,
                    thermal: Default::default(),
                },
            ))
            .id();
        spawned.push((entry.id, ent, sub_def.id.clone(), sub_def.category));
    }

    (ship, spawned)
}

fn setup_headless_sim_app(registry: DataRegistry) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));
    app.insert_resource(registry);
    let fixed_dt = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_dt));
    app.update();
    app
}

fn assert_deckplan_geometry_and_reachability(registry: &DataRegistry, hull_id: &str) {
    let hull = registry.hull(hull_id).expect("hull exists");
    let def = hull.deckplan.as_ref().expect("deckplan must be Some");

    // Non-rectangular hull & angled walls.
    assert!(
        def.hull_polygon.len() > 4,
        "{hull_id} hull_polygon must be non-rectangular (>4 vertices), got {}",
        def.hull_polygon.len()
    );
    let hull_area = polygon_signed_area(&def.hull_polygon);
    assert!(hull_area > 0.0, "{hull_id} hull_polygon must be CCW");
    assert!(
        count_non_axis_aligned_edges(&def.hull_polygon) >= 4,
        "{hull_id} hull_polygon must include angled edges"
    );
    assert!(
        count_non_axis_aligned_walls(def) >= 4,
        "{hull_id} walls must include angled non-axis-aligned structural segments"
    );

    // Exact room tiling, zero room overlap, 100% O2 starter atmosphere (ADR-004).
    let room_area_sum: f32 = def.rooms.iter().map(|r| r.area()).sum();
    assert!(
        (room_area_sum - hull_area).abs() <= 1.0,
        "{hull_id} rooms should tile hull cleanly (sum={room_area_sum}, hull={hull_area})"
    );
    assert!(
        def.rooms.iter().any(|r| r.kind == RoomKind::Corridor),
        "{hull_id} must contain at least one Corridor room"
    );
    assert!(
        def.rooms
            .iter()
            .any(|r| r.polygon.len() > 4 || count_non_axis_aligned_edges(&r.polygon) > 0),
        "{hull_id} must contain angled non-rectangular rooms"
    );
    for room in &def.rooms {
        assert!(
            (room.gas_pct("oxygen") - 100.0).abs() <= f32::EPSILON,
            "{hull_id} room `{}` must start at 100% O2 per ADR-004 (got {})",
            room.name,
            room.gas_pct("oxygen")
        );
    }
    for i in 0..def.rooms.len() {
        for j in (i + 1)..def.rooms.len() {
            assert!(
                !convex_polygons_strictly_overlap(&def.rooms[i].polygon, &def.rooms[j].polygon),
                "{hull_id} rooms `{}` and `{}` overlap",
                def.rooms[i].name,
                def.rooms[j].name
            );
        }
    }

    // Airlock presence and full room reachability via open portals from every room.
    assert!(
        def.doors
            .iter()
            .any(|d| d.kind == DoorPortalKind::Airlock && d.room_b.is_none()),
        "{hull_id} must include an exterior Airlock portal"
    );
    for start_room in &def.rooms {
        let reachable = reachable_rooms_from(def, start_room.id);
        assert_eq!(
            reachable.len(),
            def.rooms.len(),
            "{hull_id} has unreachable rooms starting from `{}`",
            start_room.name
        );
    }

    // Zero submodule footprint overlap, containment in room, clear station_anchor.
    let shapes: Vec<_> = def
        .submodules
        .iter()
        .map(|s| (s, submodule_shape(s)))
        .collect();
    for (sub, shape) in &shapes {
        let room_id = sub
            .room_id
            .expect("starter submodule declares enclosing room_id");
        let room = def
            .rooms
            .iter()
            .find(|r| r.id == room_id)
            .expect("room_id exists");
        match shape {
            Shape2D::Poly(corners) => {
                for &c in corners {
                    assert!(
                        point_in_polygon(c, &room.polygon),
                        "{hull_id} submodule `{}` corner ({}, {}) outside room `{}`",
                        sub.submodule_id,
                        c[0],
                        c[1],
                        room.name
                    );
                }
            }
            Shape2D::Circle(center, radius) => {
                assert!(point_in_polygon(*center, &room.polygon));
                for k in 0..room.polygon.len() {
                    let dist = point_to_segment_distance(
                        *center,
                        room.polygon[k],
                        room.polygon[(k + 1) % room.polygon.len()],
                    );
                    assert!(
                        dist >= *radius - 1e-2,
                        "{hull_id} submodule `{}` circle radius {radius} clips room `{}` wall (dist={dist})",
                        sub.submodule_id,
                        room.name
                    );
                }
            }
        }
        if let Some(anchor) = sub.station_anchor {
            assert!(
                point_in_polygon(anchor, &room.polygon),
                "{hull_id} station_anchor for `{}` outside room `{}`",
                sub.submodule_id,
                room.name
            );
            let inside_own = match shape {
                Shape2D::Poly(corners) => point_in_polygon(anchor, corners),
                Shape2D::Circle(c, r) => {
                    f64::from(anchor[0] - c[0]).hypot(f64::from(anchor[1] - c[1]))
                        < f64::from(*r) - 1e-2
                }
            };
            assert!(
                !inside_own,
                "{hull_id} station_anchor for `{}` overlaps its own footprint",
                sub.submodule_id
            );
        }
    }
    for i in 0..shapes.len() {
        for j in (i + 1)..shapes.len() {
            assert!(
                !shapes_overlap(&shapes[i].1, &shapes[j].1),
                "{hull_id} submodules `{}` and `{}` overlap",
                shapes[i].0.submodule_id,
                shapes[j].0.submodule_id
            );
        }
    }

    // RON & bincode round-trip parity.
    let encoded_ron = ron::to_string(def).expect("RON encode");
    let decoded_ron: ShipDeckplanDef = ron::from_str(&encoded_ron).expect("RON decode");
    assert_eq!(&decoded_ron, def, "{hull_id} RON round-trip mismatch");

    let cfg = bincode::config::standard();
    let bytes = bincode::serde::encode_to_vec(def, cfg).expect("bincode encode");
    let (decoded_bin, consumed): (ShipDeckplanDef, usize) =
        bincode::serde::decode_from_slice(&bytes, cfg).expect("bincode decode");
    assert_eq!(consumed, bytes.len());
    assert_eq!(&decoded_bin, def, "{hull_id} bincode round-trip mismatch");
}

#[test]
fn starter_deckplans_load_validate_and_show_distinct_manufacturer_silhouettes() {
    let registry = load_starter_registry();
    assert_deckplan_geometry_and_reachability(&registry, "aegis_mule_mk1");
    assert_deckplan_geometry_and_reachability(&registry, "helios_gladius_mk1");

    let aegis = registry
        .hull("aegis_mule_mk1")
        .expect("aegis hull")
        .deckplan
        .as_ref()
        .expect("aegis deckplan");
    let helios = registry
        .hull("helios_gladius_mk1")
        .expect("helios hull")
        .deckplan
        .as_ref()
        .expect("helios deckplan");

    // Distinct manufacturer silhouettes.
    assert_ne!(
        aegis.hull_polygon.len(),
        helios.hull_polygon.len(),
        "Aegis and Helios should have distinct hull vertex counts"
    );
    let (a_min, a_max) = bounding_box(&aegis.hull_polygon);
    let (h_min, h_max) = bounding_box(&helios.hull_polygon);
    let a_len = a_max[0] - a_min[0];
    let h_len = h_max[0] - h_min[0];
    let a_wid = a_max[1] - a_min[1];
    let h_wid = h_max[1] - h_min[1];
    assert!(
        h_len > a_len,
        "Helios gunship should be longer than Aegis courier"
    );
    assert!(
        h_wid > a_wid,
        "Helios gunship should be wider than Aegis courier"
    );

    // Distinct conduit topologies: Aegis has redundant open-rail loops (edges > nodes),
    // whereas Helios uses a compact armored central bus tree (edges < nodes).
    assert!(
        aegis.conduit_segments.len() > aegis.conduit_nodes.len(),
        "Aegis open-rail network must contain redundant conduit loops"
    );
    assert!(
        helios.conduit_segments.len() < helios.conduit_nodes.len(),
        "Helios central armored plasma bus should be a compact tree topology"
    );

    // Helios reinforced reactor core bulkheads exceed standard interior armor & integrity.
    let reactor_room = helios
        .rooms
        .iter()
        .find(|r| r.name.contains("Reactor Core"))
        .expect("Helios has Reactor Core room");
    let reactor_sub = helios
        .submodules
        .iter()
        .find(|s| s.submodule_id == "helios_reactor_m2")
        .expect("Helios reactor submodule");
    assert_eq!(reactor_sub.room_id, Some(reactor_room.id));
    let min_x = reactor_room
        .polygon
        .iter()
        .map(|p| p[0])
        .fold(f32::INFINITY, f32::min);
    let max_x = reactor_room
        .polygon
        .iter()
        .map(|p| p[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = reactor_room
        .polygon
        .iter()
        .map(|p| p[1])
        .fold(f32::INFINITY, f32::min);
    let max_y = reactor_room
        .polygon
        .iter()
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max);
    let reactor_walls: Vec<_> = helios
        .walls
        .iter()
        .filter(|w| {
            !w.is_exterior
                && w.p0[0] >= min_x - 1e-2
                && w.p1[0] >= min_x - 1e-2
                && w.p0[0] <= max_x + 1e-2
                && w.p1[0] <= max_x + 1e-2
                && w.p0[1] >= min_y - 1e-2
                && w.p1[1] >= min_y - 1e-2
                && w.p0[1] <= max_y + 1e-2
                && w.p1[1] <= max_y + 1e-2
        })
        .collect();
    assert!(
        !reactor_walls.is_empty(),
        "Reactor Core must have interior bulkhead walls"
    );
    let std_interior_armor = helios
        .walls
        .iter()
        .filter(|w| !w.is_exterior)
        .map(|w| w.armor)
        .fold(f32::INFINITY, f32::min);
    assert!(
        reactor_walls.iter().all(|w| w.armor > std_interior_armor),
        "Helios Reactor Core bulkheads must be reinforced above standard interior armor"
    );
}

#[test]
fn starter_weapon_mounts_and_mandatory_stations_match_spec() {
    let registry = load_starter_registry();

    // Aegis Mule Mk.I: Port + Starboard Fixed cannons + 1 Dorsal 360° Turret + FireControl + Helm.
    let aegis = registry
        .hull("aegis_mule_mk1")
        .expect("aegis hull")
        .deckplan
        .as_ref()
        .expect("aegis deckplan");
    let aegis_hp: HashMap<_, _> = aegis
        .hardpoints
        .iter()
        .map(|h| (h.id.as_str(), h))
        .collect();
    assert_eq!(
        aegis_hp["hp_port_cannon"].allowed_mounts,
        AllowedMountKind::Fixed
    );
    assert!(
        aegis_hp["hp_port_cannon"].pos[1] > 0.0,
        "port cannon on +Y side"
    );
    assert_eq!(
        aegis_hp["hp_starboard_cannon"].allowed_mounts,
        AllowedMountKind::Fixed
    );
    assert!(
        aegis_hp["hp_starboard_cannon"].pos[1] < 0.0,
        "starboard cannon on -Y side"
    );
    assert_eq!(
        aegis_hp["hp_dorsal_turret"].allowed_mounts,
        AllowedMountKind::Turret
    );
    assert!((aegis_hp["hp_dorsal_turret"].max_swivel_arc_deg - 360.0).abs() <= f32::EPSILON);
    assert!(
        aegis
            .submodules
            .iter()
            .any(|s| s.submodule_id == "aegis_fire_control_console" && s.station_anchor.is_some())
    );
    assert!(
        aegis
            .submodules
            .iter()
            .any(|s| s.submodule_id == "aegis_helm_console" && s.station_anchor.is_some())
    );

    // Helios Gladius Mk.I: overlapping Turrets + forward Fixed finisher + PointDefense turret + FireControl + Helm.
    let helios = registry
        .hull("helios_gladius_mk1")
        .expect("helios hull")
        .deckplan
        .as_ref()
        .expect("helios deckplan");
    let helios_hp: HashMap<_, _> = helios
        .hardpoints
        .iter()
        .map(|h| (h.id.as_str(), h))
        .collect();
    assert_eq!(
        helios_hp["hp_port_turret"].allowed_mounts,
        AllowedMountKind::Turret
    );
    assert_eq!(
        helios_hp["hp_starboard_turret"].allowed_mounts,
        AllowedMountKind::Turret
    );
    assert!(helios_hp["hp_port_turret"].max_swivel_arc_deg >= 180.0);
    assert!(helios_hp["hp_starboard_turret"].max_swivel_arc_deg >= 180.0);
    assert_eq!(
        helios_hp["hp_nose_finisher"].allowed_mounts,
        AllowedMountKind::Fixed
    );
    assert!(
        helios_hp["hp_nose_finisher"].pos[0] > 300.0,
        "nose finisher sits at prow"
    );
    assert_eq!(
        helios_hp["hp_pd_turret"].allowed_mounts,
        AllowedMountKind::Turret
    );
    assert!((helios_hp["hp_pd_turret"].max_swivel_arc_deg - 360.0).abs() <= f32::EPSILON);

    let pd_sub = helios
        .submodules
        .iter()
        .find(|s| s.hardpoint_id.as_deref() == Some("hp_pd_turret"))
        .expect("PD turret bound");
    let pd_spec = registry
        .submodule(&pd_sub.submodule_id)
        .expect("PD def")
        .weapon_spec
        .as_ref()
        .expect("weapon spec");
    assert_eq!(pd_spec.mount_kind, MountKind::Turret);
    assert_eq!(pd_spec.weapon_role, WeaponRole::PointDefense);

    let finisher_sub = helios
        .submodules
        .iter()
        .find(|s| s.hardpoint_id.as_deref() == Some("hp_nose_finisher"))
        .expect("finisher bound");
    let finisher_spec = registry
        .submodule(&finisher_sub.submodule_id)
        .expect("finisher def")
        .weapon_spec
        .as_ref()
        .expect("weapon spec");
    assert_eq!(finisher_spec.mount_kind, MountKind::Fixed);
    assert!(
        helios
            .submodules
            .iter()
            .any(|s| s.submodule_id == "helios_fire_control_console" && s.station_anchor.is_some())
    );
    assert!(
        helios
            .submodules
            .iter()
            .any(|s| s.submodule_id == "helios_helm_console" && s.station_anchor.is_some())
    );
}

#[test]
fn starter_deckplans_power_all_submodules_and_aegis_survives_single_conduit_sever() {
    let registry = load_starter_registry();
    let mut app = setup_headless_sim_app(registry.clone());

    let (aegis_ship, aegis_subs) =
        spawn_deckplan_ship_with_submodules(&mut app, &registry, "aegis_mule_mk1", PersistentId(1));
    let (helios_ship, helios_subs) = spawn_deckplan_ship_with_submodules(
        &mut app,
        &registry,
        "helios_gladius_mk1",
        PersistentId(2),
    );

    app.update();

    for (label, ship, subs) in [
        ("aegis_mule_mk1", aegis_ship, &aegis_subs),
        ("helios_gladius_mk1", helios_ship, &helios_subs),
    ] {
        let power = app
            .world()
            .get::<DeckplanPowerState>(ship)
            .expect("DeckplanPowerState inserted");
        assert!(
            power.summary.shed_submodules.is_empty()
                && power.summary.total_supply_mw >= power.summary.total_demand_mw,
            "{label} factory loadout should not brown out (supply={}, demand={}, shed={:?})",
            power.summary.total_supply_mw,
            power.summary.total_demand_mw,
            power.summary.shed_submodules
        );
        for &(sub_pid, ent, ref def_id, _) in subs {
            let sub = app.world().get::<Submodule>(ent).expect("submodule");
            assert_eq!(
                deckplan_submodule_power_state(power, sub_pid, sub),
                SubmodulePowerState::Powered,
                "{label} submodule `{def_id}` ({sub_pid:?}) must be powered"
            );
        }
    }

    // Verify Aegis-Vanguard open-rail redundancy: severing any single conduit segment leaves
    // every submodule powered!
    let aegis_seg_ids: Vec<PersistentId> = app
        .world()
        .get::<ShipDeckplan>(aegis_ship)
        .expect("aegis deckplan")
        .conduit_segments
        .iter()
        .map(|s| s.id)
        .collect();
    for seg_id in aegis_seg_ids {
        app.world_mut()
            .get_mut::<ShipDeckplan>(aegis_ship)
            .expect("deckplan")
            .sever_conduit_segment(seg_id);
        app.update();

        let power = app
            .world()
            .get::<DeckplanPowerState>(aegis_ship)
            .expect("DeckplanPowerState");
        for &(sub_pid, _, ref def_id, _) in &aegis_subs {
            assert!(
                power.is_submodule_powered(sub_pid),
                "Aegis open-rail redundancy failed: severing {seg_id:?} cut power to `{def_id}`"
            );
        }

        app.world_mut()
            .get_mut::<ShipDeckplan>(aegis_ship)
            .expect("deckplan")
            .repair_conduit_segment(seg_id);
        app.update();
    }
}

#[test]
fn starter_deckplans_step_atmosphere_deterministically_across_sim_speeds() {
    let registry = load_starter_registry();

    let run_with_speed = |hull_id: &str, speed: u8, ticks: usize| -> Vec<(PersistentId, f32)> {
        let mut app = setup_headless_sim_app(registry.clone());
        let def = registry
            .hull(hull_id)
            .expect("hull")
            .deckplan
            .as_ref()
            .expect("deckplan");
        let mut dp = def_to_runtime_deckplan(def);
        // Seed a realistic partial-O2 gradient in room 0 to exercise cross-portal diffusion.
        dp.rooms[0].set_gas_pct("oxygen", 60.0);
        let ship = app.world_mut().spawn((PersistentId(10), dp)).id();
        {
            let mut clock = app.world_mut().resource_mut::<SimClock>();
            clock.paused = false;
            clock.speed_multiplier = speed;
        }
        for _ in 0..ticks {
            app.update();
        }
        app.world()
            .get::<ShipDeckplan>(ship)
            .expect("deckplan")
            .rooms
            .iter()
            .map(|r| (r.id, r.gas_pct("oxygen")))
            .collect()
    };

    for hull_id in ["aegis_mule_mk1", "helios_gladius_mk1"] {
        let r1 = run_with_speed(hull_id, 1, 16);
        let r4 = run_with_speed(hull_id, 4, 4);
        let r16 = run_with_speed(hull_id, 16, 1);

        assert_eq!(r1.len(), r4.len());
        assert_eq!(r1.len(), r16.len());
        for i in 0..r1.len() {
            assert_eq!(r1[i].0, r4[i].0);
            assert_eq!(r1[i].0, r16[i].0);
            assert!(
                (r1[i].1 - r4[i].1).abs() <= 1e-4,
                "{hull_id} room {:?} 1x vs 4x O2 mismatch: {} vs {}",
                r1[i].0,
                r1[i].1,
                r4[i].1
            );
            assert!(
                (r1[i].1 - r16[i].1).abs() <= 1e-4,
                "{hull_id} room {:?} 1x vs 16x O2 mismatch: {} vs {}",
                r1[i].0,
                r1[i].1,
                r16[i].1
            );
            assert!(
                r1[i].1 > 60.0 && r1[i].1 <= 100.0,
                "{hull_id} room {:?} O2 should stay in (60, 100], got {}",
                r1[i].0,
                r1[i].1
            );
        }
        assert!(
            r1[0].1 > 60.0 && r1[0].1 < 100.0,
            "{hull_id} seeded room 0 should have diffused upward from 60%, got {}",
            r1[0].1
        );
        assert!(
            r1[1..].iter().any(|(_, o2)| *o2 < 100.0),
            "{hull_id} adjacent rooms should receive diffused deficit from room 0"
        );
    }
}

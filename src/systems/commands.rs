//! Decoupled player and playtester command messages applied by `SimPlugin`.
//!
//! Presentation and UI systems under `src/ui/` emit these `Message` types without
//! mutating `SimClock` or `ShipInteriorGrid` directly (ADR-002).

use crate::components::{
    BezierFlightPlan, BezierSegment, CrewExertion, CrewLocation, CrewMember, CrewOrder, FacingMode,
    GridPos, PersistentId, ShipInteriorGrid, SpaceTransform, SpaceVelocity, Submodule, TileKind,
};
use crate::resources::{DataRegistry, SimClock, SpeciesDef};
use crate::systems::crew::{
    CrewSimConfig, compute_crew_order_path_for_species, resolve_station_target_tile_for_species,
};
use crate::systems::space_physics::{
    build_c1_bezier_segments_from_waypoints, enforce_c1_continuity_on_segments, is_mannable_station,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// System set in `Update` where `SimPlugin` applies queued player/playtester commands.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimCommandSet {
    Apply,
}

/// Player command message to control `SimClock` tactical pause and time compression.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetSimClock {
    /// Toggles `SimClock::paused`.
    TogglePause,
    /// Explicitly sets `SimClock::paused`.
    SetPaused(bool),
    /// Sets `SimClock::speed_multiplier` (`1`, `4`, or `16`) and optionally unpauses.
    SetSpeed { multiplier: u8, unpause: bool },
}

/// Player command message to open or seal a `BulkheadDoor` or `Airlock` tile.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToggleDoor {
    pub ship_entity: Entity,
    pub tile: GridPos,
}

/// Player command message to assign a direct `CrewOrder` to a specific `CrewMember`.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct AssignCrewOrder {
    pub crew_entity: Entity,
    pub order: CrewOrder,
}

/// Waypoint target and desired speed used to construct a `C1`-continuous Bezier flight plan.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct BezierWaypoint {
    pub pos: [f32; 2],
    pub target_speed: f32,
}

/// Route specification passed to `SetBezierFlightPlan`.
#[derive(Debug, Clone, PartialEq)]
pub enum BezierRouteSpec {
    /// Generates `C1`-continuous chained cubic Bezier segments from ship pose/velocity through waypoints.
    Waypoints(Vec<BezierWaypoint>),
    /// Uses explicit cubic Bezier segments (e.g., dragged control handles), enforcing `C1` entry & joint continuity.
    Segments(Vec<BezierSegment>),
}

/// Player command message to plot or update a ship's `BezierFlightPlan` (`ADR-006`).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct SetBezierFlightPlan {
    pub ship_entity: Entity,
    pub route: BezierRouteSpec,
    pub facing_mode: FacingMode,
}

impl SetBezierFlightPlan {
    /// Creates a `SetBezierFlightPlan` command from world-space waypoints and speed targets.
    pub fn from_waypoints(
        ship_entity: Entity,
        waypoints: Vec<BezierWaypoint>,
        facing_mode: FacingMode,
    ) -> Self {
        Self {
            ship_entity,
            route: BezierRouteSpec::Waypoints(waypoints),
            facing_mode,
        }
    }

    /// Creates a `SetBezierFlightPlan` command from explicit `BezierSegment`s.
    pub fn from_segments(
        ship_entity: Entity,
        segments: Vec<BezierSegment>,
        facing_mode: FacingMode,
    ) -> Self {
        Self {
            ship_entity,
            route: BezierRouteSpec::Segments(segments),
            facing_mode,
        }
    }
}

/// Player command message to abort and clear a ship's active `BezierFlightPlan` (`ADR-006`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearBezierFlightPlan {
    pub ship_entity: Entity,
}

/// Playtester hazard manipulation actions gated behind the `dev-tools` feature.
#[cfg(feature = "dev-tools")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevHazardAction {
    /// Injects a hull breach (`breach_severity = 1.0`) or clears an existing breach (`0.0`).
    ToggleBreach,
    /// Ignites a fire (`fire_intensity = 65.0`) on permeable tiles or extinguishes it (`0.0`).
    ToggleFire,
    /// Severs or restores a power conduit on conduit-capable tiles.
    ToggleConduit,
    /// Adjusts concentration of `gas_id` by `delta_pct` (`[-100, 100]`) on pressurized tiles.
    AdjustGas { gas_id: String, delta_pct: i16 },
    /// Vents all gases on a pressurized tile down to vacuum (`0%`).
    VentTileGases,
    /// Clears breaches and fires, restores conduits, and restores breathable O2 on the tile.
    ClearTileHazards,
}

/// Playtester command message targeting a specific `ShipTile` (`dev-tools` feature).
#[cfg(feature = "dev-tools")]
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct DevHazardCommand {
    pub ship_entity: Entity,
    pub tile: GridPos,
    pub action: DevHazardAction,
}

/// Returns `true` if a `TileKind` has an operable door/hatch (`BulkheadDoor` or `Airlock`).
#[inline]
pub fn tile_has_door(kind: TileKind) -> bool {
    matches!(kind, TileKind::BulkheadDoor | TileKind::Airlock)
}

/// Returns `true` if a `TileKind` carries a physical power conduit slot.
#[inline]
pub const fn tile_has_conduit(kind: TileKind) -> bool {
    kind.supports_conduit()
}

/// Applies a single `SetSimClock` command to `clock`.
///
/// Only valid RTwP multipliers (`1`, `4`, `16`) are accepted.
pub fn apply_set_sim_clock(clock: &mut SimClock, cmd: SetSimClock) {
    match cmd {
        SetSimClock::TogglePause => {
            clock.paused = !clock.paused;
        }
        SetSimClock::SetPaused(paused) => {
            clock.paused = paused;
        }
        SetSimClock::SetSpeed {
            multiplier,
            unpause,
        } => {
            if matches!(multiplier, 1 | 4 | 16) {
                clock.speed_multiplier = multiplier;
                if unpause {
                    clock.paused = false;
                }
            }
        }
    }
}

/// Applies a `ToggleDoor` command to `grid` at `pos`, returning `true` if a door toggled.
pub fn apply_toggle_door(grid: &mut ShipInteriorGrid, pos: GridPos) -> bool {
    let Some(tile) = grid.get_mut(pos.x(), pos.y()) else {
        return false;
    };
    if !tile_has_door(tile.kind) {
        return false;
    }
    tile.door_open = !tile.door_open;
    true
}

/// Applies a `DevHazardAction` to `grid` at `pos`, returning `true` if the tile was modified.
#[cfg(feature = "dev-tools")]
pub fn apply_dev_hazard_action(
    grid: &mut ShipInteriorGrid,
    pos: GridPos,
    action: &DevHazardAction,
) -> bool {
    let Some(tile) = grid.get_mut(pos.x(), pos.y()) else {
        return false;
    };

    let is_pressurized = tile.kind.is_pressurized();

    match action {
        DevHazardAction::ToggleBreach => {
            tile.breach_severity = if tile.breach_severity > 0.0 { 0.0 } else { 1.0 };
            true
        }
        DevHazardAction::ToggleFire => {
            if !is_pressurized {
                return false;
            }
            tile.fire_intensity = if tile.fire_intensity > 0.0 { 0.0 } else { 65.0 };
            true
        }
        DevHazardAction::ToggleConduit => {
            if !tile_has_conduit(tile.kind) {
                return false;
            }
            tile.conduit_intact = !tile.conduit_intact;
            true
        }
        DevHazardAction::AdjustGas { gas_id, delta_pct } => {
            if !is_pressurized || gas_id.trim().is_empty() {
                return false;
            }
            let current = tile.gas_pct(gas_id);
            tile.set_gas_pct(gas_id, current + f32::from(*delta_pct));
            true
        }
        DevHazardAction::VentTileGases => {
            if !is_pressurized {
                return false;
            }
            tile.gases.clear();
            true
        }
        DevHazardAction::ClearTileHazards => {
            tile.breach_severity = 0.0;
            tile.fire_intensity = 0.0;
            if tile_has_conduit(tile.kind) {
                tile.conduit_intact = true;
            }
            if is_pressurized {
                tile.gases.clear();
                tile.set_gas_pct("oxygen", 100.0);
            }
            true
        }
    }
}

/// Consumes `SetSimClock` messages and updates the authoritative `SimClock` resource.
pub fn apply_clock_commands_system(
    mut commands: MessageReader<SetSimClock>,
    mut clock: ResMut<SimClock>,
) {
    for &cmd in commands.read() {
        apply_set_sim_clock(&mut clock, cmd);
    }
}

/// Consumes `ToggleDoor` messages and updates matching `ShipInteriorGrid` door tiles.
pub fn apply_door_commands_system(
    mut commands: MessageReader<ToggleDoor>,
    mut grids: Query<&mut ShipInteriorGrid>,
) {
    for cmd in commands.read() {
        if let Ok(mut grid) = grids.get_mut(cmd.ship_entity) {
            apply_toggle_door(&mut grid, cmd.tile);
        }
    }
}

/// Consumes `DevHazardCommand` messages (`dev-tools`) and applies playtester hazard mutations.
#[cfg(feature = "dev-tools")]
pub fn apply_dev_hazard_commands_system(
    mut commands: MessageReader<DevHazardCommand>,
    mut grids: Query<&mut ShipInteriorGrid>,
) {
    for cmd in commands.read() {
        if let Ok(mut grid) = grids.get_mut(cmd.ship_entity) {
            apply_dev_hazard_action(&mut grid, cmd.tile, &cmd.action);
        }
    }
}

/// Applies an `AssignCrewOrder` command to a living `CrewMember` on `grid` using `species`
/// hazard rules and optional ship `submodules` for `ManStation`, immediately updating
/// `current_order` and precomputing `loc.path` even while `SimClock.paused == true`.
#[allow(clippy::too_many_arguments)]
pub fn apply_assign_crew_order_with_stations(
    grid: &ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &mut CrewLocation,
    exertion: &mut CrewExertion,
    order: &CrewOrder,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    submodules: &[(&PersistentId, &Submodule)],
) -> bool {
    if !member.health.is_finite() || member.health <= 0.0 {
        return false;
    }

    match *order {
        CrewOrder::FollowDepartmentStance => {
            member.current_order = CrewOrder::FollowDepartmentStance;
            loc.path.clear();
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            *exertion = CrewExertion::Idle;
            true
        }
        CrewOrder::MoveToTile { x, y }
        | CrewOrder::RepairTile { x, y }
        | CrewOrder::FightFire { x, y } => {
            if grid.index(x, y).is_none() {
                return false;
            }
            member.current_order = order.clone();
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            loc.path = compute_crew_order_path_for_species(grid, loc.tile, order, config, species)
                .unwrap_or_default();
            true
        }
        CrewOrder::TreatPatient(patient_id) => {
            member.current_order = CrewOrder::TreatPatient(patient_id);
            loc.path.clear();
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            true
        }
        CrewOrder::ManStation(station_id) => {
            let Some((_, sub)) = submodules
                .iter()
                .find(|(pid, s)| **pid == station_id && s.ship_id == loc.ship_id)
            else {
                return false;
            };
            if !is_mannable_station(sub.category) || !sub.health.is_finite() || sub.health <= 0.0 {
                return false;
            }
            let Some((_target, path)) =
                resolve_station_target_tile_for_species(grid, loc.tile, sub, config, species)
            else {
                return false;
            };
            member.current_order = CrewOrder::ManStation(station_id);
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            loc.path = path;
            true
        }
    }
}

/// Applies an `AssignCrewOrder` command to a living `CrewMember` on `grid` using `species`
/// hazard rules, immediately updating `current_order` and precomputing `loc.path` so paths
/// render cleanly even while `SimClock.paused == true`.
pub fn apply_assign_crew_order_for_species(
    grid: &ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &mut CrewLocation,
    exertion: &mut CrewExertion,
    order: &CrewOrder,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> bool {
    apply_assign_crew_order_with_stations(grid, member, loc, exertion, order, config, species, &[])
}

/// Applies an `AssignCrewOrder` command to a living `CrewMember` on `grid`,
/// immediately updating `current_order` and precomputing `loc.path` so paths
/// render cleanly even while `SimClock.paused == true`.
pub fn apply_assign_crew_order(
    grid: &ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &mut CrewLocation,
    exertion: &mut CrewExertion,
    order: &CrewOrder,
    config: &CrewSimConfig,
) -> bool {
    apply_assign_crew_order_for_species(grid, member, loc, exertion, order, config, None)
}

/// Consumes `AssignCrewOrder` messages and updates matching `CrewMember` and `CrewLocation` state.
pub fn apply_assign_crew_order_system(
    mut commands: MessageReader<AssignCrewOrder>,
    config: Res<CrewSimConfig>,
    registry: Option<Res<DataRegistry>>,
    ships: Query<(&PersistentId, &ShipInteriorGrid)>,
    submodules: Query<(&PersistentId, &Submodule)>,
    mut crew: Query<(&mut CrewMember, &mut CrewLocation, &mut CrewExertion)>,
) {
    let all_subs: Vec<(&PersistentId, &Submodule)> = submodules.iter().collect();
    for cmd in commands.read() {
        let Ok((mut member, mut loc, mut exertion)) = crew.get_mut(cmd.crew_entity) else {
            continue;
        };
        let Some((_, grid)) = ships.iter().find(|(pid, _)| **pid == loc.ship_id) else {
            continue;
        };
        let species = registry
            .as_deref()
            .and_then(|r| r.species(&member.species_id));
        apply_assign_crew_order_with_stations(
            grid,
            &mut member,
            &mut loc,
            &mut exertion,
            &cmd.order,
            &config,
            species,
            &all_subs,
        );
    }
}

/// Applies a `SetBezierFlightPlan` command to a ship's `BezierFlightPlan` using its current pose/velocity.
pub fn apply_set_bezier_flight_plan(
    transform: &SpaceTransform,
    velocity: &SpaceVelocity,
    plan: &mut BezierFlightPlan,
    cmd: &SetBezierFlightPlan,
) -> bool {
    let start_pos = [transform.x as f32, transform.y as f32];
    let current_vel = [velocity.vx, velocity.vy];
    let segments = match &cmd.route {
        BezierRouteSpec::Waypoints(waypoints) => build_c1_bezier_segments_from_waypoints(
            start_pos,
            current_vel,
            transform.rotation,
            waypoints,
        ),
        BezierRouteSpec::Segments(segments) => {
            enforce_c1_continuity_on_segments(start_pos, current_vel, transform.rotation, segments)
        }
    };

    plan.facing_mode = cmd.facing_mode;
    if segments.is_empty() {
        plan.clear();
        return false;
    }

    plan.segments = segments;
    plan.active_segment = 0;
    plan.segment_t = 0.0;
    true
}

/// Clears a ship's `BezierFlightPlan`.
pub fn apply_clear_bezier_flight_plan(plan: &mut BezierFlightPlan) {
    plan.clear();
}

/// Consumes `SetBezierFlightPlan` and `ClearBezierFlightPlan` messages in `SimCommandSet::Apply`.
pub fn apply_bezier_flight_plan_commands_system(
    mut set_cmds: MessageReader<SetBezierFlightPlan>,
    mut clear_cmds: MessageReader<ClearBezierFlightPlan>,
    mut ships: Query<(&SpaceTransform, &SpaceVelocity, &mut BezierFlightPlan)>,
) {
    for cmd in set_cmds.read() {
        if let Ok((transform, velocity, mut plan)) = ships.get_mut(cmd.ship_entity) {
            apply_set_bezier_flight_plan(transform, velocity, &mut plan, cmd);
        }
    }
    for cmd in clear_cmds.read() {
        if let Ok((_, _, mut plan)) = ships.get_mut(cmd.ship_entity) {
            apply_clear_bezier_flight_plan(&mut plan);
        }
    }
}

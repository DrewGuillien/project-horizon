//! Decoupled player and playtester command messages applied by `SimPlugin`.
//!
//! Presentation and UI systems under `src/ui/` emit these `Message` types without
//! mutating `SimClock` or `ShipInteriorGrid` directly (ADR-002).

use crate::components::{
    BezierFlightPlan, BezierSegment, CombatTargetState, CrewExertion, CrewLocation, CrewMember,
    CrewOrder, FacingMode, GridPos, PersistentId, PowerPolicyPreset, PowerPriorityOverride,
    ShipDeckplan, ShipInteriorGrid, ShipPowerPolicy, SpaceTransform, SpaceVelocity, Submodule,
    SubmoduleCategory, TileKind, WeaponFiringMode, WeaponHardpointState,
};
#[cfg(feature = "dev-tools")]
use crate::components::{Projectile, ShipHull, TargetDrone, ThermalState};
use crate::resources::{DataRegistry, SimClock, SpeciesDef};
#[cfg(feature = "dev-tools")]
use crate::resources::{PersistentIdGenerator, SubmoduleDef};
#[cfg(feature = "dev-tools")]
use crate::systems::atmosphere::valid_grid_dimensions;
use crate::systems::crew::{
    CrewSimConfig, compute_crew_order_path_for_species, resolve_station_target_tile_for_species,
};
use crate::systems::deckplan_power::{DeckplanPowerState, recompute_deckplan_power_budget};
use crate::systems::power::recompute_ship_power_budget;
use crate::systems::space_physics::{
    build_c1_bezier_segments_from_waypoints, enforce_c1_continuity_on_segments_with_options,
    is_mannable_station,
};
#[cfg(feature = "dev-tools")]
use crate::systems::spawner::{spawn_drone, spawn_ship_with_details, spawn_starter_crew_for_hull};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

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
    /// When `true` and using `BezierRouteSpec::Segments`, preserves `segments[1].c1`
    /// without mirroring it from `segments[0].c2` so a locked incoming handle cannot
    /// whip the active curve backward when the outgoing handle is edited.
    pub decouple_first_joint: bool,
    /// When `true` and using `BezierRouteSpec::Segments`, aligns outgoing `c1` direction
    /// collinearly (`G1`) while preserving independent forward/backward handle lengths.
    pub preserve_handle_lengths: bool,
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
            decouple_first_joint: false,
            preserve_handle_lengths: false,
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
            decouple_first_joint: false,
            preserve_handle_lengths: false,
        }
    }

    /// Creates a `SetBezierFlightPlan` command from explicit `BezierSegment`s with
    /// the joint between `segments[0]` and `segments[1]` decoupled (`segments[1].c1`
    /// is not overwritten by mirroring `segments[0].c2`).
    pub fn from_segments_decoupled(
        ship_entity: Entity,
        segments: Vec<BezierSegment>,
        facing_mode: FacingMode,
    ) -> Self {
        Self {
            ship_entity,
            route: BezierRouteSpec::Segments(segments),
            facing_mode,
            decouple_first_joint: true,
            preserve_handle_lengths: false,
        }
    }

    /// Creates a `SetBezierFlightPlan` command with collinear `G1` direction continuity
    /// and independent forward/backward handle lengths.
    pub fn from_segments_g1(
        ship_entity: Entity,
        segments: Vec<BezierSegment>,
        facing_mode: FacingMode,
        decouple_first_joint: bool,
    ) -> Self {
        Self {
            ship_entity,
            route: BezierRouteSpec::Segments(segments),
            facing_mode,
            decouple_first_joint,
            preserve_handle_lengths: true,
        }
    }
}

/// Player command message to abort and clear a ship's active `BezierFlightPlan` (`ADR-006`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearBezierFlightPlan {
    pub ship_entity: Entity,
}

/// Player command message to select or clear a ship's primary combat target (`ADR-007`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectCombatTarget {
    pub ship_entity: Entity,
    pub target_id: Option<PersistentId>,
}

/// Player command message to update a weapon hardpoint's `WeaponFiringMode` (`ADR-007`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetWeaponFiringMode {
    pub submodule_id: PersistentId,
    pub firing_mode: WeaponFiringMode,
}

/// Player command message to update a ship's `ShipPowerPolicy` (`ADR-002`).
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub enum SetPowerPolicy {
    /// Applies a macro power-priority preset, optionally clearing per-submodule overrides.
    ApplyPreset {
        ship_entity: Entity,
        preset: PowerPolicyPreset,
        clear_overrides: bool,
    },
    /// Replaces the category-level priority ordering (`Custom` preset).
    SetCategoryOrder {
        ship_entity: Entity,
        category_order: Vec<SubmoduleCategory>,
    },
    /// Sets or clears a per-submodule priority override (`None` restores category default).
    SetSubmoduleOverride {
        ship_entity: Entity,
        submodule_id: PersistentId,
        priority: Option<PowerPriorityOverride>,
    },
    /// Clears all per-submodule priority overrides on the ship.
    ClearOverrides { ship_entity: Entity },
}

/// Player command message to toggle or set a submodule's manual breaker (`Submodule.active`) (`ADR-002`).
///
/// Separate from MW load-shedding (`Submodule.power_shed`); turning a redundant breaker off
/// frees MW for other submodules on the same reactor island.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleSubmodulePower {
    /// Flips `Submodule.active`.
    Toggle { submodule_id: PersistentId },
    /// Explicitly sets `Submodule.active`.
    SetActive {
        submodule_id: PersistentId,
        active: bool,
    },
}

/// Player or system command message to sever or repair a `ConduitSegment` on a `ShipDeckplan` (`ADR-013`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetConduitSegmentIntact {
    /// Marks the specified conduit segment severed (`intact = false`).
    Sever {
        ship_entity: Entity,
        segment_id: PersistentId,
    },
    /// Marks the specified conduit segment intact (`intact = true`).
    Repair {
        ship_entity: Entity,
        segment_id: PersistentId,
    },
}

impl SetConduitSegmentIntact {
    /// Returns `(ship_entity, segment_id, desired_intact)`.
    #[inline]
    pub const fn parts(self) -> (Entity, PersistentId, bool) {
        match self {
            Self::Sever {
                ship_entity,
                segment_id,
            } => (ship_entity, segment_id, false),
            Self::Repair {
                ship_entity,
                segment_id,
            } => (ship_entity, segment_id, true),
        }
    }
}

/// Playtester command message to spawn a `TargetDrone` from `drones.ron` (`dev-tools` feature).
#[cfg(feature = "dev-tools")]
#[derive(Message, Debug, Clone, PartialEq)]
pub struct DevSpawnDroneCommand {
    pub drone_def_id: String,
    pub position: [f64; 2],
    pub rotation: f32,
}

/// Playtester command message to despawn all active `TargetDrone`s (`dev-tools` feature).
#[cfg(feature = "dev-tools")]
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DevClearDronesCommand;

/// Playtester command message to switch the active player ship hull cleanly (`dev-tools` feature).
#[cfg(feature = "dev-tools")]
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct DevSwitchShipHullCommand {
    pub hull_id: String,
}

/// Catalog `SubmoduleDef` ID injected by `DevToggleCrossBrandMismatchCommand` on non-Helios hulls.
///
/// Uses a real `helios_dynamics` module with `non_matching_penalty.extra_heat_multiplier: 1.20`
/// so toggling it exercises the live `1.20x` thermal penalty and inspector readout without altering
/// balanced factory loadouts in `assets/data/hulls.ron`.
#[cfg(feature = "dev-tools")]
pub const DEV_MISMATCH_SUBMODULE_ID: &str = "helios_thruster_m1";

/// Catalog `SubmoduleDef` ID injected by `DevToggleBusAdapterCommand` when no `BusAdapter` exists.
#[cfg(feature = "dev-tools")]
pub const DEV_BUS_ADAPTER_SUBMODULE_ID: &str = "bus_adapter_universal";

/// Marker component identifying a temporary cross-brand mismatch `Submodule` spawned by `dev-tools`.
#[cfg(feature = "dev-tools")]
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevTestMismatchSubmodule;

/// Marker component identifying a temporary `BusAdapter` `Submodule` spawned by `dev-tools`.
#[cfg(feature = "dev-tools")]
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevTestBusAdapterSubmodule;

/// Playtester command message toggling a `1.20x` cross-brand mismatch module (`dev-tools` feature).
#[cfg(feature = "dev-tools")]
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DevToggleCrossBrandMismatchCommand {
    pub ship_entity: Option<Entity>,
    pub preferred_tile: Option<GridPos>,
}

/// Playtester command message toggling a `BusAdapter` on the active ship (`dev-tools` feature).
///
/// Removes a `dev-tools`-injected adapter if present, flips `active` on a pre-existing non-dev
/// `BusAdapter`, or spawns `bus_adapter_universal` on a free pressurized floor tile otherwise.
#[cfg(feature = "dev-tools")]
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DevToggleBusAdapterCommand {
    pub ship_entity: Option<Entity>,
    pub preferred_tile: Option<GridPos>,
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
    /// Leaves persistent `deep_scar_level` and `scar_stress` untouched (drydock overhaul only).
    ClearTileHazards,
    /// Increments persistent `deep_scar_level` by 1 (clamped to `MAX_DEEP_SCAR_LEVEL`),
    /// clamping `integrity` to the new `effective_max_integrity()`.
    IncrementDeepScar,
    /// Resets persistent `deep_scar_level = 0` and `scar_stress = 0.0` (simulates drydock overhaul).
    ClearDeepScar,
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
        DevHazardAction::IncrementDeepScar => {
            let prev_integrity = tile.integrity;
            let increased = tile.apply_deep_scar_increment(1);
            increased || tile.integrity.to_bits() != prev_integrity.to_bits()
        }
        DevHazardAction::ClearDeepScar => {
            let changed = tile.deep_scar_level > 0 || tile.scar_stress != 0.0;
            tile.deep_scar_level = 0;
            tile.scar_stress = 0.0;
            changed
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

/// Consumes `DevHazardCommand` messages (`dev-tools`) and applies playtester hazard mutations,
/// immediately recomputing ship power budgets when a conduit is cut or restored so paused (`0x`)
/// updates take effect on the same frame.
#[cfg(feature = "dev-tools")]
pub fn apply_dev_hazard_commands_system(
    mut commands: MessageReader<DevHazardCommand>,
    mut ships: Query<(
        Option<&PersistentId>,
        &mut ShipInteriorGrid,
        Option<&ShipPowerPolicy>,
    )>,
    mut submodules: Query<(&PersistentId, &mut Submodule)>,
) {
    let mut dirty_ships: HashSet<Entity> = HashSet::new();

    for cmd in commands.read() {
        let Ok((_, mut grid, _)) = ships.get_mut(cmd.ship_entity) else {
            continue;
        };
        let conduit_action = matches!(
            cmd.action,
            DevHazardAction::ToggleConduit | DevHazardAction::ClearTileHazards
        );
        let prev_conduit = conduit_action
            .then(|| {
                grid.get(cmd.tile.x(), cmd.tile.y())
                    .map(|t| t.conduit_intact)
            })
            .flatten();
        if apply_dev_hazard_action(&mut grid, cmd.tile, &cmd.action)
            && let Some(was_intact) = prev_conduit
            && grid
                .get(cmd.tile.x(), cmd.tile.y())
                .is_some_and(|t| t.conduit_intact != was_intact)
        {
            dirty_ships.insert(cmd.ship_entity);
        }
    }

    if dirty_ships.is_empty() {
        return;
    }

    let default_policy = ShipPowerPolicy::default();
    let mut all_subs: Vec<(PersistentId, Mut<'_, Submodule>)> = submodules
        .iter_mut()
        .map(|(pid, sub)| (*pid, sub))
        .collect();
    all_subs.sort_by_key(|(pid, _)| pid.0);

    let mut dirty_ship_list: Vec<Entity> = dirty_ships.into_iter().collect();
    dirty_ship_list.sort_unstable();

    for ship_ent in dirty_ship_list {
        let Ok((ship_pid_opt, mut grid, policy_opt)) = ships.get_mut(ship_ent) else {
            continue;
        };
        let ship_pid = ship_pid_opt.copied();
        let policy = policy_opt.unwrap_or(&default_policy);
        let mut ship_subs: Vec<(PersistentId, &mut Submodule)> = all_subs
            .iter_mut()
            .filter_map(|(pid, sub)| {
                (ship_pid == Some(sub.ship_id)).then_some((*pid, sub.as_mut()))
            })
            .collect();
        recompute_ship_power_budget(&mut grid, ship_pid, policy, &mut ship_subs);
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
        BezierRouteSpec::Segments(segments) => enforce_c1_continuity_on_segments_with_options(
            start_pos,
            current_vel,
            transform.rotation,
            segments,
            cmd.decouple_first_joint,
            cmd.preserve_handle_lengths,
        ),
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

/// Updates `CombatTargetState.selected_target` for a ship.
pub fn apply_select_combat_target(
    combat_state: &mut CombatTargetState,
    target_id: Option<PersistentId>,
) {
    combat_state.selected_target = target_id;
}

/// Consumes `SelectCombatTarget` messages in `SimCommandSet::Apply`.
pub fn apply_combat_target_commands_system(
    mut cmds: MessageReader<SelectCombatTarget>,
    mut ships: Query<&mut CombatTargetState>,
) {
    for cmd in cmds.read() {
        if let Ok(mut state) = ships.get_mut(cmd.ship_entity) {
            apply_select_combat_target(&mut state, cmd.target_id);
        }
    }
}

/// Updates `WeaponHardpointState.firing_mode` for a weapon submodule.
pub fn apply_set_weapon_firing_mode(
    weapon_state: &mut WeaponHardpointState,
    firing_mode: WeaponFiringMode,
) {
    weapon_state.firing_mode = firing_mode;
}

/// Consumes `SetWeaponFiringMode` messages in `SimCommandSet::Apply`.
pub fn apply_weapon_firing_mode_commands_system(
    mut cmds: MessageReader<SetWeaponFiringMode>,
    mut weapons: Query<(&PersistentId, &mut WeaponHardpointState)>,
) {
    for cmd in cmds.read() {
        for (pid, mut state) in &mut weapons {
            if *pid == cmd.submodule_id {
                apply_set_weapon_firing_mode(&mut state, cmd.firing_mode);
            }
        }
    }
}

/// Applies a `SetPowerPolicy` command to `policy`, returning `true` if `policy` changed.
pub fn apply_set_power_policy(policy: &mut ShipPowerPolicy, cmd: &SetPowerPolicy) -> bool {
    match cmd {
        SetPowerPolicy::ApplyPreset {
            preset,
            clear_overrides,
            ..
        } => {
            let mut changed = false;
            if *preset != PowerPolicyPreset::Custom {
                let next_order = preset.category_order();
                if policy.preset != *preset || policy.category_order != next_order {
                    policy.preset = *preset;
                    policy.category_order = next_order;
                    changed = true;
                }
            }
            if *clear_overrides && !policy.submodule_overrides.is_empty() {
                policy.submodule_overrides.clear();
                changed = true;
            }
            changed
        }
        SetPowerPolicy::SetCategoryOrder { category_order, .. } => {
            if category_order.is_empty() {
                return false;
            }
            let mut deduped = Vec::with_capacity(category_order.len());
            for &cat in category_order {
                if !deduped.contains(&cat) {
                    deduped.push(cat);
                }
            }
            let changed =
                policy.preset != PowerPolicyPreset::Custom || policy.category_order != deduped;
            if changed {
                policy.preset = PowerPolicyPreset::Custom;
                policy.category_order = deduped;
            }
            changed
        }
        SetPowerPolicy::SetSubmoduleOverride {
            submodule_id,
            priority,
            ..
        } => policy.set_override(*submodule_id, *priority),
        SetPowerPolicy::ClearOverrides { .. } => {
            let had_any = !policy.submodule_overrides.is_empty();
            policy.submodule_overrides.clear();
            had_any
        }
    }
}

/// Applies a `ToggleSubmodulePower` command to `sub`, returning `true` if `sub.active` changed.
pub fn apply_toggle_submodule_power(sub: &mut Submodule, cmd: ToggleSubmodulePower) -> bool {
    let next_active = match cmd {
        ToggleSubmodulePower::Toggle { .. } => !sub.active,
        ToggleSubmodulePower::SetActive { active, .. } => active,
    };
    if sub.active != next_active {
        sub.active = next_active;
        true
    } else {
        false
    }
}

/// Applies a `SetConduitSegmentIntact` command to `deckplan`, returning `true` if the segment
/// existed and its `intact` state changed.
pub fn apply_set_conduit_segment_intact(
    deckplan: &mut ShipDeckplan,
    cmd: SetConduitSegmentIntact,
) -> bool {
    let (_, segment_id, intact) = cmd.parts();
    deckplan.set_conduit_segment_intact(segment_id, intact)
}

type PowerCommandShipQuery<'a> = (
    Entity,
    &'a PersistentId,
    Option<&'a mut ShipInteriorGrid>,
    Option<&'a mut ShipDeckplan>,
    Option<&'a mut DeckplanPowerState>,
    Option<&'a mut ShipPowerPolicy>,
);

/// Consumes `SetPowerPolicy`, `ToggleSubmodulePower`, and `SetConduitSegmentIntact` messages in
/// `SimCommandSet::Apply` and immediately recomputes MW budgets for affected ships (`ShipInteriorGrid`
/// and `ShipDeckplan`) so paused (`0x`) updates take effect right away.
#[allow(clippy::too_many_arguments)]
pub fn apply_power_commands_system(
    mut commands: Commands,
    mut policy_cmds: MessageReader<SetPowerPolicy>,
    mut toggle_cmds: MessageReader<ToggleSubmodulePower>,
    mut conduit_cmds: MessageReader<SetConduitSegmentIntact>,
    mut ships: Query<PowerCommandShipQuery<'_>>,
    mut submodules: Query<(&PersistentId, &mut Submodule)>,
) {
    let mut dirty_ships: HashSet<PersistentId> = HashSet::new();
    let default_policy = ShipPowerPolicy::default();

    for cmd in policy_cmds.read() {
        let ship_entity = match cmd {
            SetPowerPolicy::ApplyPreset { ship_entity, .. }
            | SetPowerPolicy::SetCategoryOrder { ship_entity, .. }
            | SetPowerPolicy::SetSubmoduleOverride { ship_entity, .. }
            | SetPowerPolicy::ClearOverrides { ship_entity } => *ship_entity,
        };
        let Ok((_, &ship_pid, _, _, _, Some(mut policy))) = ships.get_mut(ship_entity) else {
            continue;
        };
        if let SetPowerPolicy::SetSubmoduleOverride { submodule_id, .. } = cmd {
            let belongs_to_ship = submodules
                .iter()
                .any(|(pid, sub)| *pid == *submodule_id && sub.ship_id == ship_pid);
            if !belongs_to_ship {
                continue;
            }
        }
        if apply_set_power_policy(&mut policy, cmd) {
            dirty_ships.insert(ship_pid);
        }
    }

    for &cmd in toggle_cmds.read() {
        let target_id = match cmd {
            ToggleSubmodulePower::Toggle { submodule_id }
            | ToggleSubmodulePower::SetActive { submodule_id, .. } => submodule_id,
        };
        for (pid, mut sub) in &mut submodules {
            if *pid == target_id && apply_toggle_submodule_power(&mut sub, cmd) {
                dirty_ships.insert(sub.ship_id);
            }
        }
    }

    for &cmd in conduit_cmds.read() {
        let (ship_entity, segment_id, intact) = cmd.parts();
        let Ok((_, &ship_pid, _, Some(mut deckplan), _, _)) = ships.get_mut(ship_entity) else {
            continue;
        };
        // Check read-only before mutating so no-op sever/repair commands do not trigger Changed.
        let Some(current_intact) = deckplan.conduit_segment_intact(segment_id) else {
            continue;
        };
        if current_intact == intact {
            continue;
        }
        if apply_set_conduit_segment_intact(&mut deckplan, cmd) {
            dirty_ships.insert(ship_pid);
        }
    }

    if dirty_ships.is_empty() {
        return;
    }

    let mut all_subs: Vec<(PersistentId, Mut<'_, Submodule>)> = submodules
        .iter_mut()
        .map(|(pid, sub)| (*pid, sub))
        .collect();
    all_subs.sort_by_key(|(pid, _)| pid.0);

    for (ship_ent, ship_pid, grid_opt, deckplan_opt, state_opt, policy_opt) in &mut ships {
        if !dirty_ships.contains(ship_pid) {
            continue;
        }
        let policy = policy_opt.as_deref().unwrap_or(&default_policy);
        let mut ship_subs: Vec<(PersistentId, &mut Submodule)> = all_subs
            .iter_mut()
            .filter_map(|(pid, sub)| (sub.ship_id == *ship_pid).then_some((*pid, sub.as_mut())))
            .collect();
        if let Some(mut grid) = grid_opt {
            recompute_ship_power_budget(&mut grid, Some(*ship_pid), policy, &mut ship_subs);
        }
        if let Some(deckplan) = deckplan_opt {
            let next_state =
                recompute_deckplan_power_budget(&deckplan, Some(*ship_pid), policy, &mut ship_subs);
            match state_opt {
                Some(mut state_mut) => {
                    if *state_mut != next_state {
                        *state_mut = next_state;
                    }
                }
                None => {
                    commands.entity(ship_ent).insert(next_state);
                }
            }
        }
    }
}

/// Consumes `DevSpawnDroneCommand` messages (`dev-tools`) and spawns drones from `DataRegistry`.
#[cfg(feature = "dev-tools")]
pub fn apply_dev_spawn_drone_commands_system(
    mut commands: Commands,
    mut cmds: MessageReader<DevSpawnDroneCommand>,
    registry: Option<Res<DataRegistry>>,
    mut id_gen: ResMut<PersistentIdGenerator>,
) {
    let Some(registry) = registry.as_deref() else {
        return;
    };
    for cmd in cmds.read() {
        if let Err(err) = spawn_drone(
            &mut commands,
            registry,
            &cmd.drone_def_id,
            cmd.position,
            cmd.rotation,
            &mut id_gen,
        ) {
            warn!("DevSpawnDroneCommand failed: {err}");
        }
    }
}

/// Consumes `DevClearDronesCommand` messages (`dev-tools`) and despawns all `TargetDrone` entities.
#[cfg(feature = "dev-tools")]
pub fn apply_dev_clear_drones_commands_system(
    mut commands: Commands,
    mut cmds: MessageReader<DevClearDronesCommand>,
    drones: Query<Entity, With<TargetDrone>>,
    mut ships: Query<&mut CombatTargetState, With<ShipHull>>,
    drone_pids: Query<&PersistentId, With<TargetDrone>>,
) {
    if cmds.read().count() == 0 {
        return;
    }
    let cleared_pids: Vec<PersistentId> = drone_pids.iter().copied().collect();
    for entity in &drones {
        commands.entity(entity).despawn();
    }
    for mut target_state in &mut ships {
        if let Some(sel) = target_state.selected_target
            && cleared_pids.contains(&sel)
        {
            target_state.selected_target = None;
        }
    }
}

/// Consumes `DevSwitchShipHullCommand` messages (`dev-tools`) and replaces the player ship hull cleanly.
#[cfg(feature = "dev-tools")]
#[allow(clippy::too_many_arguments)]
pub fn apply_dev_switch_ship_hull_commands_system(
    mut commands: Commands,
    mut cmds: MessageReader<DevSwitchShipHullCommand>,
    registry: Option<Res<DataRegistry>>,
    crew_config: Option<Res<CrewSimConfig>>,
    mut id_gen: ResMut<PersistentIdGenerator>,
    ships: Query<(Entity, Option<&SpaceTransform>), With<ShipHull>>,
    submodules: Query<Entity, With<Submodule>>,
    crew: Query<Entity, With<CrewMember>>,
    projectiles: Query<Entity, With<Projectile>>,
) {
    let Some(last_cmd) = cmds.read().last() else {
        return;
    };
    let Some(registry) = registry.as_deref() else {
        return;
    };
    if registry.hull(&last_cmd.hull_id).is_none() {
        warn!(
            "DevSwitchShipHullCommand ignored: unknown hull `{}`",
            last_cmd.hull_id
        );
        return;
    }

    let preserved_pose = ships
        .iter()
        .next()
        .and_then(|(_, tf)| tf.copied())
        .unwrap_or_default();

    for entity in &ships {
        commands.entity(entity.0).despawn();
    }
    for entity in &submodules {
        commands.entity(entity).despawn();
    }
    for entity in &crew {
        commands.entity(entity).despawn();
    }
    for entity in &projectiles {
        commands.entity(entity).despawn();
    }

    match spawn_ship_with_details(
        &mut commands,
        registry,
        &last_cmd.hull_id,
        preserved_pose,
        &mut id_gen,
    ) {
        Ok((_ship_ent, ship_pid, grid)) => {
            spawn_starter_crew_for_hull(
                &mut commands,
                registry,
                crew_config.as_deref(),
                ship_pid,
                &last_cmd.hull_id,
                &grid,
                &mut id_gen,
            );
        }
        Err(err) => {
            warn!("DevSwitchShipHullCommand failed: {err}");
        }
    }
}

/// Returns `true` if `pos` is an unoccupied `TileKind::Floor` tile meeting optional conduit/power criteria.
#[cfg(feature = "dev-tools")]
fn is_free_floor_candidate(
    grid: &ShipInteriorGrid,
    pos: GridPos,
    require_powered_intact: bool,
    require_conduit_intact: bool,
) -> bool {
    let Some(tile) = grid.get(pos.x(), pos.y()) else {
        return false;
    };
    if tile.kind != TileKind::Floor || tile.submodule_id.is_some() {
        return false;
    }
    if require_powered_intact
        && (!tile.power_connected || !tile.conduit_intact || tile.breach_severity > 0.0)
    {
        return false;
    }
    if require_conduit_intact && !tile.conduit_intact {
        return false;
    }
    true
}

/// Resolves the `SubmoduleDef` used by `DevToggleCrossBrandMismatchCommand` if it produces a
/// genuine non-exempt cross-brand mismatch on `hull`.
///
/// Returns `None` when `registry` is unavailable, `DEV_MISMATCH_SUBMODULE_ID` is missing, its
/// manufacturer has `cross_brand_penalty_exempt: true`, or it matches `hull.manufacturer_id`.
#[cfg(feature = "dev-tools")]
pub fn dev_mismatch_submodule_def<'a>(
    registry: Option<&'a DataRegistry>,
    hull: &ShipHull,
) -> Option<&'a SubmoduleDef> {
    let registry = registry?;
    let sub_def = registry.submodule(DEV_MISMATCH_SUBMODULE_ID)?;
    let is_exempt = registry
        .manufacturer(&sub_def.manufacturer_id)
        .is_some_and(|m| m.cross_brand_penalty_exempt);
    (!is_exempt && sub_def.manufacturer_id != hull.manufacturer_id).then_some(sub_def)
}

/// Selects a deterministic unoccupied pressurized `Floor` tile for a `1x1` `dev-tools` submodule.
///
/// Prefers `preferred_tile` when free and conduit-intact, then powered/intact/unbreached floor
/// tiles, then conduit-intact floor tiles, and finally any unoccupied floor tile.
#[cfg(feature = "dev-tools")]
pub fn find_free_pressurized_floor_tile(
    grid: &ShipInteriorGrid,
    preferred_tile: Option<GridPos>,
) -> Option<GridPos> {
    let _ = valid_grid_dimensions(grid)?;

    if let Some(pos) = preferred_tile
        && is_free_floor_candidate(grid, pos, false, true)
    {
        return Some(pos);
    }

    for (req_powered, req_conduit) in [(true, true), (false, true), (false, false)] {
        for y in 0..grid.height {
            for x in 0..grid.width {
                let pos = GridPos(x, y);
                if is_free_floor_candidate(grid, pos, req_powered, req_conduit) {
                    return Some(pos);
                }
            }
        }
    }

    None
}

#[cfg(feature = "dev-tools")]
fn build_dev_submodule(def: &SubmoduleDef, ship_pid: PersistentId, grid_pos: GridPos) -> Submodule {
    Submodule {
        def_id: def.id.clone(),
        display_name: def.display_name.clone(),
        manufacturer_id: def.manufacturer_id.clone(),
        category: def.category,
        ship_id: ship_pid,
        grid_pos,
        footprint: def.footprint,
        power_output_mw: def.power_output_mw,
        power_draw_mw: def.power_draw_mw,
        gas_generation: def.gas_generation.clone(),
        gas_scrubbing: def.gas_scrubbing.clone(),
        supports_automation: def.supports_automation,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: ThermalState::default(),
    }
}

#[cfg(feature = "dev-tools")]
fn clear_submodule_tile_links(grid: &mut ShipInteriorGrid, sub_pid: PersistentId) {
    for tile in &mut grid.tiles {
        if tile.submodule_id == Some(sub_pid) {
            tile.submodule_id = None;
        }
    }
}

/// Consumes `DevToggleCrossBrandMismatchCommand` messages (`dev-tools`) and injects or removes
/// a real non-exempt `helios_thruster_m1` (`1.20x` extra heat) on the active non-Helios hull.
#[cfg(feature = "dev-tools")]
#[allow(clippy::too_many_arguments)]
pub fn apply_dev_toggle_cross_brand_mismatch_commands_system(
    mut commands: Commands,
    mut cmds: MessageReader<DevToggleCrossBrandMismatchCommand>,
    registry: Option<Res<DataRegistry>>,
    mut id_gen: ResMut<PersistentIdGenerator>,
    mut ships: Query<(Entity, &PersistentId, &ShipHull, &mut ShipInteriorGrid)>,
    dev_mismatches: Query<(Entity, &PersistentId, &Submodule), With<DevTestMismatchSubmodule>>,
) {
    let buffered: Vec<DevToggleCrossBrandMismatchCommand> = cmds.read().copied().collect();
    if buffered.is_empty() {
        return;
    }

    let mut active_by_ship: std::collections::HashMap<PersistentId, Vec<(Entity, PersistentId)>> =
        std::collections::HashMap::new();
    for (ent, pid, sub) in &dev_mismatches {
        active_by_ship
            .entry(sub.ship_id)
            .or_default()
            .push((ent, *pid));
    }

    for cmd in buffered {
        let target_ship_ent = cmd
            .ship_entity
            .filter(|&e| ships.get(e).is_ok())
            .or_else(|| ships.iter().next().map(|(e, _, _, _)| e));
        let Some(ship_ent) = target_ship_ent else {
            continue;
        };
        let Ok((_, &ship_pid, hull, mut grid)) = ships.get_mut(ship_ent) else {
            continue;
        };

        let existing = active_by_ship.remove(&ship_pid).unwrap_or_default();
        if !existing.is_empty() {
            for (sub_ent, sub_pid) in existing {
                clear_submodule_tile_links(&mut grid, sub_pid);
                commands.entity(sub_ent).despawn();
            }
            continue;
        }

        let Some(sub_def) = dev_mismatch_submodule_def(registry.as_deref(), hull) else {
            if registry.is_none() {
                warn!("DevToggleCrossBrandMismatchCommand ignored: DataRegistry unavailable");
            } else {
                warn!(
                    "DevToggleCrossBrandMismatchCommand ignored: `{DEV_MISMATCH_SUBMODULE_ID}` does not produce a non-exempt mismatch on hull `{}` (`{}`)",
                    hull.hull_id, hull.manufacturer_id
                );
            }
            continue;
        };
        let Some(pos) = find_free_pressurized_floor_tile(&grid, cmd.preferred_tile) else {
            warn!(
                "DevToggleCrossBrandMismatchCommand ignored: no free pressurized floor tile on `{}`",
                hull.hull_id
            );
            continue;
        };

        let sub_pid = id_gen.allocate();
        if let Some(tile) = grid.get_mut(pos.x(), pos.y()) {
            tile.submodule_id = Some(sub_pid);
        }
        let sub = build_dev_submodule(sub_def, ship_pid, pos);
        let spawned_ent = commands
            .spawn((sub_pid, sub, DevTestMismatchSubmodule))
            .id();
        active_by_ship
            .entry(ship_pid)
            .or_default()
            .push((spawned_ent, sub_pid));
    }
}

/// Consumes `DevToggleBusAdapterCommand` messages (`dev-tools`) to install/remove a universal
/// `BusAdapter` (or toggle `active` on a pre-existing non-dev `BusAdapter`) on the active ship.
#[cfg(feature = "dev-tools")]
#[allow(clippy::too_many_arguments)]
pub fn apply_dev_toggle_bus_adapter_commands_system(
    mut commands: Commands,
    mut cmds: MessageReader<DevToggleBusAdapterCommand>,
    registry: Option<Res<DataRegistry>>,
    mut id_gen: ResMut<PersistentIdGenerator>,
    mut ships: Query<(Entity, &PersistentId, &mut ShipInteriorGrid), With<ShipHull>>,
    mut bus_adapters: Query<(
        Entity,
        &PersistentId,
        &mut Submodule,
        Has<DevTestBusAdapterSubmodule>,
    )>,
) {
    let buffered: Vec<DevToggleBusAdapterCommand> = cmds.read().copied().collect();
    if buffered.is_empty() {
        return;
    }

    let mut spawned_dev_by_ship: std::collections::HashMap<
        PersistentId,
        Vec<(Entity, PersistentId)>,
    > = std::collections::HashMap::new();
    for (ent, pid, sub, is_dev) in &bus_adapters {
        if is_dev && sub.category == SubmoduleCategory::BusAdapter {
            spawned_dev_by_ship
                .entry(sub.ship_id)
                .or_default()
                .push((ent, *pid));
        }
    }

    for cmd in buffered {
        let target_ship_ent = cmd
            .ship_entity
            .filter(|&e| ships.get(e).is_ok())
            .or_else(|| ships.iter().next().map(|(e, _, _)| e));
        let Some(ship_ent) = target_ship_ent else {
            continue;
        };
        let Ok((_, &ship_pid, mut grid)) = ships.get_mut(ship_ent) else {
            continue;
        };

        let existing_dev = spawned_dev_by_ship.remove(&ship_pid).unwrap_or_default();
        if !existing_dev.is_empty() {
            for (sub_ent, sub_pid) in existing_dev {
                clear_submodule_tile_links(&mut grid, sub_pid);
                commands.entity(sub_ent).despawn();
            }
            continue;
        }

        let mut toggled_existing = false;
        for (_, _, mut sub, is_dev) in &mut bus_adapters {
            if !is_dev && sub.ship_id == ship_pid && sub.category == SubmoduleCategory::BusAdapter {
                sub.active = !sub.active;
                toggled_existing = true;
            }
        }
        if toggled_existing {
            continue;
        }

        let Some(registry) = registry.as_deref() else {
            warn!("DevToggleBusAdapterCommand ignored: DataRegistry unavailable");
            continue;
        };
        let Some(adapter_def) = registry.submodule(DEV_BUS_ADAPTER_SUBMODULE_ID) else {
            warn!(
                "DevToggleBusAdapterCommand ignored: missing submodule `{DEV_BUS_ADAPTER_SUBMODULE_ID}`"
            );
            continue;
        };
        let Some(pos) = find_free_pressurized_floor_tile(&grid, cmd.preferred_tile) else {
            warn!(
                "DevToggleBusAdapterCommand ignored: no free pressurized floor tile on ship {:?}",
                ship_pid
            );
            continue;
        };

        let sub_pid = id_gen.allocate();
        if let Some(tile) = grid.get_mut(pos.x(), pos.y()) {
            tile.submodule_id = Some(sub_pid);
        }
        let sub = build_dev_submodule(adapter_def, ship_pid, pos);
        let spawned_ent = commands
            .spawn((sub_pid, sub, DevTestBusAdapterSubmodule))
            .id();
        spawned_dev_by_ship
            .entry(ship_pid)
            .or_default()
            .push((spawned_ent, sub_pid));
    }
}

//! Startup catalog loading and ship grid spawning systems.

use crate::components::{
    BASE_CREW_MAX_HEALTH, BezierFlightPlan, CrewExertion, CrewLocation, CrewMember, CrewOrder,
    CrewRank, Department, GridPos, HardpointMount, PersistentId, ShipHull, ShipInteriorGrid,
    ShipTile, SkillType, SpaceTransform, SpaceVelocity, Submodule, TileKind,
};
use crate::resources::{DataRegistry, PersistentIdGenerator};
use crate::systems::atmosphere::valid_grid_dimensions;
use crate::systems::crew::{CrewSimConfig, resolve_crew_modifiers};
use bevy::prelude::*;
use std::collections::HashMap;
use std::fmt;

/// Default starter player hull ID spawned on startup if no ship exists yet.
pub const STARTER_HULL_ID: &str = "aegis_mule_mk1";

/// Number of starter crew members spawned onto the starter courier vessel.
pub const STARTER_CREW_COUNT: usize = 5;

/// Errors returned by `spawn_ship` without panicking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnShipError {
    HullNotFound {
        hull_id: String,
    },
    SubmoduleNotFound {
        hull_id: String,
        submodule_id: String,
    },
    InvalidLayout {
        hull_id: String,
        reason: String,
    },
}

impl fmt::Display for SpawnShipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HullNotFound { hull_id } => {
                write!(f, "hull `{hull_id}` not found in DataRegistry")
            }
            Self::SubmoduleNotFound {
                hull_id,
                submodule_id,
            } => write!(
                f,
                "hull `{hull_id}` references missing submodule `{submodule_id}`"
            ),
            Self::InvalidLayout { hull_id, reason } => {
                write!(f, "hull `{hull_id}` has invalid grid layout: {reason}")
            }
        }
    }
}

impl std::error::Error for SpawnShipError {}

/// Spawns a ship entity with `PersistentId`, `ShipHull`, `ShipInteriorGrid`, and all
/// `PersistentId`-linked factory-loadout `Submodule` entities.
pub fn spawn_ship(
    commands: &mut Commands,
    registry: &DataRegistry,
    hull_id: &str,
    id_gen: &mut PersistentIdGenerator,
) -> Result<Entity, SpawnShipError> {
    let hull_def = registry
        .hull(hull_id)
        .ok_or_else(|| SpawnShipError::HullNotFound {
            hull_id: hull_id.to_string(),
        })?;

    let width = hull_def.grid_size.width;
    let height = hull_def.grid_size.height;
    let total_tiles = usize::from(width) * usize::from(height);
    let mut tiles = Vec::with_capacity(total_tiles);

    for (y, row) in hull_def.layout.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            let kind =
                TileKind::from_layout_char(ch).ok_or_else(|| SpawnShipError::InvalidLayout {
                    hull_id: hull_def.id.clone(),
                    reason: format!("unknown layout symbol `{ch}` at ({x}, {y})"),
                })?;
            tiles.push(default_tile_for_kind(kind));
        }
    }

    if tiles.len() != total_tiles {
        return Err(SpawnShipError::InvalidLayout {
            hull_id: hull_def.id.clone(),
            reason: format!("expected {total_tiles} tiles, built {}", tiles.len()),
        });
    }

    let mut grid = ShipInteriorGrid {
        width,
        height,
        tiles,
    };
    let ship_pid = id_gen.allocate();

    let mut spawned_submodules = Vec::with_capacity(hull_def.factory_loadout.len());
    for entry in &hull_def.factory_loadout {
        let sub_def = registry.submodule(&entry.submodule_id).ok_or_else(|| {
            SpawnShipError::SubmoduleNotFound {
                hull_id: hull_def.id.clone(),
                submodule_id: entry.submodule_id.clone(),
            }
        })?;

        let sub_pid = id_gen.allocate();
        let end_x = entry.grid_pos.x().saturating_add(sub_def.footprint.width);
        let end_y = entry.grid_pos.y().saturating_add(sub_def.footprint.height);

        for ty in entry.grid_pos.y()..end_y {
            for tx in entry.grid_pos.x()..end_x {
                let tile = grid
                    .get_mut(tx, ty)
                    .ok_or_else(|| SpawnShipError::InvalidLayout {
                        hull_id: hull_def.id.clone(),
                        reason: format!(
                            "submodule `{}` tile ({tx}, {ty}) out of bounds",
                            sub_def.id
                        ),
                    })?;
                tile.submodule_id = Some(sub_pid);
            }
        }

        spawned_submodules.push((
            sub_pid,
            Submodule {
                def_id: sub_def.id.clone(),
                display_name: sub_def.display_name.clone(),
                manufacturer_id: sub_def.manufacturer_id.clone(),
                category: sub_def.category,
                ship_id: ship_pid,
                grid_pos: entry.grid_pos,
                footprint: sub_def.footprint,
                power_output_mw: sub_def.power_output_mw,
                power_draw_mw: sub_def.power_draw_mw,
                gas_generation: sub_def.gas_generation.clone(),
                gas_scrubbing: sub_def.gas_scrubbing.clone(),
                supports_automation: sub_def.supports_automation,
                hardpoint_id: entry.hardpoint_id.clone(),
                active: true,
                health: 100.0,
            },
        ));
    }

    for sub_bundle in spawned_submodules {
        commands.spawn(sub_bundle);
    }

    let hardpoints = hull_def
        .hardpoints
        .iter()
        .map(|hp| HardpointMount {
            id: hp.id.clone(),
            slot_type: hp.slot_type,
            grid_pos: hp.grid_pos,
            mount_facing_deg: hp.mount_facing_deg,
            max_swivel_arc_deg: hp.max_swivel_arc_deg,
            allowed_mounts: hp.allowed_mounts,
        })
        .collect();

    let ship_entity = commands
        .spawn((
            ship_pid,
            ShipHull {
                hull_id: hull_def.id.clone(),
                display_name: hull_def.display_name.clone(),
                manufacturer_id: hull_def.manufacturer_id.clone(),
                hull_class: hull_def.hull_class,
                base_hull_hp: hull_def.base_hull_hp,
                current_hull_hp: hull_def.base_hull_hp,
                mass_tons: hull_def.mass_tons,
                hardpoints,
            },
            grid,
            SpaceTransform::default(),
            SpaceVelocity::default(),
            BezierFlightPlan::default(),
        ))
        .id();

    Ok(ship_entity)
}

fn default_tile_for_kind(kind: TileKind) -> ShipTile {
    let is_pressurized = matches!(
        kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
    );
    let has_conduit = kind.supports_conduit();
    let door_open = matches!(kind, TileKind::BulkheadDoor);
    let mut gases = HashMap::new();
    if is_pressurized {
        gases.insert("oxygen".to_string(), 100.0);
    }

    ShipTile {
        kind,
        door_open,
        gases,
        fire_intensity: 0.0,
        power_connected: false,
        conduit_intact: has_conduit,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
    }
}

/// Startup system that loads and validates the RON data catalog into `DataRegistry` if absent.
pub fn load_catalog_startup_system(mut commands: Commands, existing: Option<Res<DataRegistry>>) {
    if existing.is_some() {
        return;
    }
    match DataRegistry::load_default() {
        Ok(registry) => {
            commands.insert_resource(registry);
        }
        Err(err) => {
            error!("Failed to load starter RON catalog: {err}");
        }
    }
}

/// Startup system that spawns the starter `aegis_mule_mk1` vessel if no ship grid exists yet.
pub fn spawn_starter_ship_startup_system(
    mut commands: Commands,
    registry: Option<Res<DataRegistry>>,
    existing_ships: Query<(), With<ShipInteriorGrid>>,
    mut id_gen: ResMut<PersistentIdGenerator>,
) {
    if !existing_ships.is_empty() {
        return;
    }
    let Some(registry) = registry.as_deref() else {
        error!("Skipping starter ship spawn: DataRegistry resource is unavailable");
        return;
    };
    if let Err(err) = spawn_ship(&mut commands, registry, STARTER_HULL_ID, &mut id_gen) {
        error!("Failed to spawn starter ship `{STARTER_HULL_ID}`: {err}");
    }
}

struct StarterCrewBlueprint {
    name: &'static str,
    species_id: &'static str,
    department: Department,
    rank: CrewRank,
    primary_skill: SkillType,
    primary_skill_level: f32,
    preferred_tile: GridPos,
    mentored_by_index: Option<usize>,
}

const STARTER_CREW_ROSTER: [StarterCrewBlueprint; STARTER_CREW_COUNT] = [
    StarterCrewBlueprint {
        name: "Cmdr. Elena Vance",
        species_id: "human",
        department: Department::Helm,
        rank: CrewRank::SeniorOfficer,
        primary_skill: SkillType::Piloting,
        primary_skill_level: 3.0,
        preferred_tile: GridPos(8, 1),
        mentored_by_index: None,
    },
    StarterCrewBlueprint {
        name: "Chief Marcus Cole",
        species_id: "human",
        department: Department::Engineering,
        rank: CrewRank::SeniorOfficer,
        primary_skill: SkillType::Engineering,
        primary_skill_level: 3.0,
        preferred_tile: GridPos(1, 2),
        mentored_by_index: None,
    },
    StarterCrewBlueprint {
        name: "Spec. Kira Sato",
        species_id: "human",
        department: Department::Gunnery,
        rank: CrewRank::Specialist,
        primary_skill: SkillType::Gunnery,
        primary_skill_level: 2.0,
        preferred_tile: GridPos(8, 2),
        mentored_by_index: None,
    },
    StarterCrewBlueprint {
        name: "Spec. Devon Reyes",
        species_id: "human",
        department: Department::Medbay,
        rank: CrewRank::Specialist,
        primary_skill: SkillType::Medicine,
        primary_skill_level: 2.0,
        preferred_tile: GridPos(6, 1),
        mentored_by_index: None,
    },
    StarterCrewBlueprint {
        name: "Apprentice Tobi Okafor",
        species_id: "human",
        department: Department::Logistics,
        rank: CrewRank::Junior,
        primary_skill: SkillType::Logistics,
        primary_skill_level: 1.0,
        preferred_tile: GridPos(6, 3),
        mentored_by_index: Some(1),
    },
];

fn is_spawnable_floor(grid: &ShipInteriorGrid, pos: GridPos) -> bool {
    grid.get(pos.x(), pos.y())
        .is_some_and(|t| matches!(t.kind, TileKind::Floor | TileKind::Corridor))
}

fn resolve_spawn_tile(grid: &ShipInteriorGrid, preferred: GridPos) -> Option<GridPos> {
    if is_spawnable_floor(grid, preferred) {
        return Some(preferred);
    }
    let (width, height) = valid_grid_dimensions(grid)?;
    for y in 0..height {
        for x in 0..width {
            let candidate = GridPos(x as u16, y as u16);
            if is_spawnable_floor(grid, candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Spawns the 5-person starter courier `CrewMember` roster onto `ship_pid`'s `ShipInteriorGrid`.
pub fn spawn_starter_crew(
    commands: &mut Commands,
    registry: Option<&DataRegistry>,
    crew_config: Option<&CrewSimConfig>,
    ship_pid: PersistentId,
    grid: &ShipInteriorGrid,
    id_gen: &mut PersistentIdGenerator,
) -> Vec<Entity> {
    if valid_grid_dimensions(grid).is_none() {
        return Vec::new();
    }

    let mut allocated_pids = Vec::with_capacity(STARTER_CREW_ROSTER.len());
    for _ in 0..STARTER_CREW_ROSTER.len() {
        allocated_pids.push(id_gen.allocate());
    }

    let empty_traits = HashMap::new();
    let trait_catalog = crew_config.map_or(&empty_traits, |cfg| &cfg.trait_modifiers);

    let mut spawned = Vec::with_capacity(STARTER_CREW_ROSTER.len());
    for (idx, spec) in STARTER_CREW_ROSTER.iter().enumerate() {
        let Some(tile) = resolve_spawn_tile(grid, spec.preferred_tile) else {
            continue;
        };
        let mut skills = HashMap::new();
        skills.insert(spec.primary_skill, spec.primary_skill_level);
        let mentor_id = spec
            .mentored_by_index
            .and_then(|mentor_idx| allocated_pids.get(mentor_idx).copied());

        let species_def = registry.and_then(|r| r.species(spec.species_id));
        let traits = species_def
            .map(|s| s.default_traits.clone())
            .unwrap_or_default();
        let modifiers = resolve_crew_modifiers(species_def, &traits, trait_catalog);
        let max_health = (BASE_CREW_MAX_HEALTH * modifiers.max_health_mult).max(1.0);

        let entity = commands
            .spawn((
                allocated_pids[idx],
                CrewMember {
                    name: spec.name.to_string(),
                    species_id: spec.species_id.to_string(),
                    department: spec.department,
                    rank: spec.rank,
                    mentor_id,
                    skills,
                    traits,
                    health: max_health,
                    max_health,
                    morale: 85.0,
                    fatigue: 0.0,
                    current_order: CrewOrder::FollowDepartmentStance,
                },
                CrewLocation {
                    ship_id: ship_pid,
                    tile,
                    move_progress: 0.0,
                    path: Vec::new(),
                    work_progress: 0.0,
                },
                CrewExertion::Idle,
            ))
            .id();
        spawned.push(entity);
    }

    spawned
}

/// Startup system that spawns the 5 starter crew members onto the starter ship if no crew exist yet.
pub fn spawn_starter_crew_startup_system(
    mut commands: Commands,
    registry: Option<Res<DataRegistry>>,
    crew_config: Option<Res<CrewSimConfig>>,
    existing_crew: Query<(), With<CrewMember>>,
    ships: Query<(&PersistentId, &ShipInteriorGrid)>,
    mut id_gen: ResMut<PersistentIdGenerator>,
) {
    if !existing_crew.is_empty() {
        return;
    }
    let Some((ship_pid, grid)) = ships.iter().next() else {
        return;
    };
    spawn_starter_crew(
        &mut commands,
        registry.as_deref(),
        crew_config.as_deref(),
        *ship_pid,
        grid,
        &mut id_gen,
    );
}

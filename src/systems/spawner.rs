//! Startup catalog loading and ship grid spawning systems.

use crate::components::{
    HardpointMount, ShipHull, ShipInteriorGrid, ShipTile, Submodule, TileKind,
};
use crate::resources::{DataRegistry, PersistentIdGenerator};
use bevy::prelude::*;
use std::fmt;

/// Default starter player hull ID spawned on startup if no ship exists yet.
pub const STARTER_HULL_ID: &str = "aegis_mule_mk1";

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
                oxygen_generation_per_sec: sub_def.oxygen_generation_per_sec,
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
        ))
        .id();

    Ok(ship_entity)
}

fn default_tile_for_kind(kind: TileKind) -> ShipTile {
    let is_pressurized = matches!(
        kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
    );
    let has_conduit = matches!(
        kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Hardpoint
    );
    let door_open = matches!(kind, TileKind::BulkheadDoor);

    ShipTile {
        kind,
        door_open,
        oxygen_pct: if is_pressurized { 100.0 } else { 0.0 },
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

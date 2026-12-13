//! Procedural, colorblind-safe 2D ship interior and submodule renderer.
//!
//! All systems in this module read authoritative `ShipHull`, `ShipInteriorGrid`,
//! and `Submodule` components immutably without mutating simulation state.

use crate::components::{
    GridPos, GridSize, HardpointMount, HardpointSlotType, PersistentId, ShipHull, ShipInteriorGrid,
    ShipTile, Submodule, SubmoduleCategory, TileKind,
};
use crate::ui::camera::CameraRig;
use crate::ui::hull_cutaway::{
    CUTAWAY_HIDE_THRESHOLD, HullCutawayMaterial, HullRoofLayer, build_hull_roof_mesh,
    hull_livery_colors,
};
use bevy::prelude::*;
use std::collections::HashMap;

/// World-space side length of one `ShipInteriorGrid` tile at orthographic `scale = 1.0`.
pub const TILE_SIZE: f32 = 48.0;

const Z_UNDER_HULL: f32 = 0.0;
const Z_TILE_BASE: f32 = 1.0;
const Z_TILE_DETAIL: f32 = 2.0;
const Z_CONDUIT: f32 = 2.4;
const Z_DOOR_LEAF: f32 = 2.8;
const Z_SUBMODULE: f32 = 3.2;
const Z_HAZARD_OVERLAY: f32 = 4.0;
const Z_HULL_ROOF: f32 = 10.0;

/// Distinct procedural shape/silhouette categories for ship interior tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileSilhouette {
    ArmoredWall,
    RoomDeck,
    TransitCorridor,
    BulkheadDoorOpen,
    BulkheadDoorClosed,
    AirlockHatchOpen,
    AirlockHatchClosed,
    HardpointPylon(HardpointSlotType),
}

/// Distinct procedural shape/silhouette categories for installed submodules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleSilhouette {
    ReactorCore,
    LifeSupportScrubber,
    MedbayCross,
    ThrusterNozzle,
    ShieldEmitter,
    WeaponTurret,
    CargoPallet,
    BusAdapterBridge,
    JumpDriveRing,
}

/// Conduit visual status derived from `ShipTile` power and conduit flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConduitState {
    None,
    Unpowered,
    Powered,
    Severed,
}

/// Pure, testable visual specification for a single `ShipTile`.
#[derive(Debug, Clone, PartialEq)]
pub struct TileVisualSpec {
    pub silhouette: TileSilhouette,
    pub base_color: Color,
    pub detail_color: Color,
    pub accent_color: Color,
    pub conduit_state: ConduitState,
    pub low_o2: bool,
    pub on_fire: bool,
    pub breached: bool,
    pub has_deep_scar: bool,
}

/// Pure, testable visual specification for an installed `Submodule`.
#[derive(Debug, Clone, PartialEq)]
pub struct SubmoduleVisualSpec {
    pub silhouette: SubmoduleSilhouette,
    pub chassis_color: Color,
    pub trim_color: Color,
    pub icon_color: Color,
    pub active: bool,
}

/// Colorblind-safe Okabe-Ito-inspired palette constants.
pub mod palette {
    use bevy::prelude::Color;

    pub const UNDER_HULL: Color = Color::srgb(0.06, 0.08, 0.11);
    pub const WALL_BASE: Color = Color::srgb(0.17, 0.21, 0.27);
    pub const WALL_BEVEL: Color = Color::srgb(0.27, 0.33, 0.41);
    pub const WALL_BRACE: Color = Color::srgb(0.38, 0.45, 0.55);

    pub const FLOOR_BASE: Color = Color::srgb(0.11, 0.14, 0.19);
    pub const FLOOR_MARK: Color = Color::srgb(0.18, 0.23, 0.30);

    pub const CORRIDOR_MARGIN: Color = Color::srgb(0.08, 0.10, 0.14);
    pub const CORRIDOR_DECK: Color = Color::srgb(0.20, 0.27, 0.36);
    pub const CORRIDOR_RAIL: Color = Color::srgb(0.34, 0.71, 0.91); // Sky blue #56B4E9

    pub const DOOR_FRAME: Color = Color::srgb(0.22, 0.27, 0.34);
    pub const DOOR_OPEN_LEAF: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const DOOR_OPEN_SEAL: Color = Color::srgb(0.00, 0.62, 0.45); // Teal #009E73
    pub const DOOR_CLOSED_LEAF: Color = Color::srgb(0.84, 0.37, 0.00); // Vermilion #D55E00
    pub const DOOR_LOCK_BAR: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const AIRLOCK_COLLAR: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const AIRLOCK_BODY: Color = Color::srgb(0.16, 0.22, 0.29);

    pub const HARDPOINT_BASE: Color = Color::srgb(0.20, 0.25, 0.32);
    pub const HARDPOINT_THRUSTER: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const HARDPOINT_WEAPON: Color = Color::srgb(0.90, 0.62, 0.00); // Amber #E69F00
    pub const HARDPOINT_UTILITY: Color = Color::srgb(0.00, 0.62, 0.45);

    pub const CONDUIT_POWERED: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const CONDUIT_UNPOWERED: Color = Color::srgb(0.32, 0.38, 0.47);
    pub const CONDUIT_SEVERED: Color = Color::srgb(0.84, 0.37, 0.00);

    pub const HAZARD_LOW_O2: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const HAZARD_FIRE: Color = Color::srgb(0.84, 0.37, 0.00);
    pub const HAZARD_BREACH: Color = Color::srgb(0.80, 0.47, 0.65); // Reddish purple #CC79A7
    pub const DEEP_SCAR: Color = Color::srgb(0.90, 0.62, 0.00);

    pub const SUB_CHASSIS: Color = Color::srgb(0.13, 0.16, 0.22);
    pub const SUB_INACTIVE_TINT: Color = Color::srgb(0.35, 0.38, 0.44);
}

/// Computes the local ship-space center `(x, y)` of tile `(x, y)` in a `width x height` grid.
/// Row `y = 0` maps to the top (`+Y`) of the ship and `x = 0` maps to the stern (`-X`).
pub fn grid_to_local_center(x: u16, y: u16, width: u16, height: u16, tile_size: f32) -> Vec2 {
    let w = f32::from(width);
    let h = f32::from(height);
    Vec2::new(
        (f32::from(x) - (w - 1.0) * 0.5) * tile_size,
        ((h - 1.0) * 0.5 - f32::from(y)) * tile_size,
    )
}

/// Computes the local ship-space center of a multi-tile `Submodule` footprint.
pub fn submodule_to_local_center(
    pos: GridPos,
    footprint: GridSize,
    grid_width: u16,
    grid_height: u16,
    tile_size: f32,
) -> Vec2 {
    let top_left = grid_to_local_center(pos.x(), pos.y(), grid_width, grid_height, tile_size);
    let end_x = pos.x().saturating_add(footprint.width.saturating_sub(1));
    let end_y = pos.y().saturating_add(footprint.height.saturating_sub(1));
    let bottom_right = grid_to_local_center(end_x, end_y, grid_width, grid_height, tile_size);
    (top_left + bottom_right) * 0.5
}

/// Derives the pure visual specification (silhouette, colors, conduit, and hazard cues) for a tile.
pub fn tile_visual_spec(tile: &ShipTile, hardpoint: Option<&HardpointMount>) -> TileVisualSpec {
    let (silhouette, base_color, detail_color, accent_color) = match tile.kind {
        TileKind::HullWall => (
            TileSilhouette::ArmoredWall,
            palette::WALL_BASE,
            palette::WALL_BEVEL,
            palette::WALL_BRACE,
        ),
        TileKind::Floor => (
            TileSilhouette::RoomDeck,
            palette::FLOOR_BASE,
            palette::FLOOR_MARK,
            palette::FLOOR_MARK,
        ),
        TileKind::Corridor => (
            TileSilhouette::TransitCorridor,
            palette::CORRIDOR_MARGIN,
            palette::CORRIDOR_DECK,
            palette::CORRIDOR_RAIL,
        ),
        TileKind::BulkheadDoor => {
            if tile.door_open {
                (
                    TileSilhouette::BulkheadDoorOpen,
                    palette::DOOR_FRAME,
                    palette::DOOR_OPEN_LEAF,
                    palette::DOOR_OPEN_SEAL,
                )
            } else {
                (
                    TileSilhouette::BulkheadDoorClosed,
                    palette::DOOR_FRAME,
                    palette::DOOR_CLOSED_LEAF,
                    palette::DOOR_LOCK_BAR,
                )
            }
        }
        TileKind::Airlock => {
            if tile.door_open {
                (
                    TileSilhouette::AirlockHatchOpen,
                    palette::AIRLOCK_BODY,
                    palette::AIRLOCK_COLLAR,
                    palette::DOOR_OPEN_SEAL,
                )
            } else {
                (
                    TileSilhouette::AirlockHatchClosed,
                    palette::AIRLOCK_BODY,
                    palette::AIRLOCK_COLLAR,
                    palette::DOOR_CLOSED_LEAF,
                )
            }
        }
        TileKind::Hardpoint => {
            let slot = hardpoint
                .map(|hp| hp.slot_type)
                .unwrap_or(HardpointSlotType::UtilityPod);
            let accent = match slot {
                HardpointSlotType::MainThruster => palette::HARDPOINT_THRUSTER,
                HardpointSlotType::SmallWeapon | HardpointSlotType::MediumWeapon => {
                    palette::HARDPOINT_WEAPON
                }
                HardpointSlotType::UtilityPod => palette::HARDPOINT_UTILITY,
            };
            (
                TileSilhouette::HardpointPylon(slot),
                palette::HARDPOINT_BASE,
                palette::WALL_BEVEL,
                accent,
            )
        }
    };

    let has_conduit_slot = matches!(
        tile.kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Hardpoint
    );
    let conduit_state = if !has_conduit_slot {
        ConduitState::None
    } else if !tile.conduit_intact {
        ConduitState::Severed
    } else if tile.power_connected {
        ConduitState::Powered
    } else {
        ConduitState::Unpowered
    };

    let is_pressurized_kind = matches!(
        tile.kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
    );

    TileVisualSpec {
        silhouette,
        base_color,
        detail_color,
        accent_color,
        conduit_state,
        low_o2: is_pressurized_kind && tile.oxygen_pct < 50.0,
        on_fire: tile.fire_intensity > 0.0,
        breached: tile.breach_severity > 0.0,
        has_deep_scar: tile.deep_scar_level > 0,
    }
}

/// Derives the pure visual specification (silhouette and corporate trim) for an installed `Submodule`.
pub fn submodule_visual_spec(sub: &Submodule) -> SubmoduleVisualSpec {
    let silhouette = match sub.category {
        SubmoduleCategory::Reactor => SubmoduleSilhouette::ReactorCore,
        SubmoduleCategory::LifeSupport => SubmoduleSilhouette::LifeSupportScrubber,
        SubmoduleCategory::Medbay => SubmoduleSilhouette::MedbayCross,
        SubmoduleCategory::Thruster => SubmoduleSilhouette::ThrusterNozzle,
        SubmoduleCategory::Shield => SubmoduleSilhouette::ShieldEmitter,
        SubmoduleCategory::Weapon => SubmoduleSilhouette::WeaponTurret,
        SubmoduleCategory::CargoBay => SubmoduleSilhouette::CargoPallet,
        SubmoduleCategory::BusAdapter => SubmoduleSilhouette::BusAdapterBridge,
        SubmoduleCategory::JumpDrive => SubmoduleSilhouette::JumpDriveRing,
    };

    let (_, trim_color) = hull_livery_colors(&sub.manufacturer_id);
    let active_icon = match sub.category {
        SubmoduleCategory::Reactor => Color::srgb(0.34, 0.71, 0.91),
        SubmoduleCategory::LifeSupport => Color::srgb(0.00, 0.62, 0.45),
        SubmoduleCategory::Medbay => Color::srgb(0.95, 0.95, 0.95),
        SubmoduleCategory::Thruster => Color::srgb(0.34, 0.71, 0.91),
        SubmoduleCategory::Shield => Color::srgb(0.34, 0.71, 0.91),
        SubmoduleCategory::Weapon => Color::srgb(0.90, 0.62, 0.00),
        SubmoduleCategory::CargoBay => Color::srgb(0.90, 0.62, 0.00),
        SubmoduleCategory::BusAdapter => Color::srgb(0.94, 0.89, 0.26),
        SubmoduleCategory::JumpDrive => Color::srgb(0.80, 0.47, 0.65),
    };

    SubmoduleVisualSpec {
        silhouette,
        chassis_color: palette::SUB_CHASSIS,
        trim_color: if sub.active {
            trim_color
        } else {
            palette::SUB_INACTIVE_TINT
        },
        icon_color: if sub.active {
            active_icon
        } else {
            palette::SUB_INACTIVE_TINT
        },
        active: sub.active,
    }
}

/// Shared procedural 2D mesh and colorblind-safe material cache for ship rendering.
#[derive(Resource, Clone)]
pub struct ShipRenderAssets {
    pub unit_square: Handle<Mesh>,
    pub octagon: Handle<Mesh>,
    pub hexagon: Handle<Mesh>,
    pub circle: Handle<Mesh>,
    pub annulus: Handle<Mesh>,
    pub rhombus: Handle<Mesh>,
    pub triangle_left: Handle<Mesh>,
    pub triangle_right: Handle<Mesh>,

    pub under_hull_mat: Handle<ColorMaterial>,
    pub wall_base_mat: Handle<ColorMaterial>,
    pub wall_bevel_mat: Handle<ColorMaterial>,
    pub wall_brace_mat: Handle<ColorMaterial>,
    pub floor_base_mat: Handle<ColorMaterial>,
    pub floor_mark_mat: Handle<ColorMaterial>,
    pub corridor_margin_mat: Handle<ColorMaterial>,
    pub corridor_deck_mat: Handle<ColorMaterial>,
    pub corridor_rail_mat: Handle<ColorMaterial>,
    pub door_frame_mat: Handle<ColorMaterial>,
    pub door_open_leaf_mat: Handle<ColorMaterial>,
    pub door_open_seal_mat: Handle<ColorMaterial>,
    pub door_closed_leaf_mat: Handle<ColorMaterial>,
    pub door_lock_bar_mat: Handle<ColorMaterial>,
    pub airlock_collar_mat: Handle<ColorMaterial>,
    pub airlock_body_mat: Handle<ColorMaterial>,
    pub hardpoint_base_mat: Handle<ColorMaterial>,
    pub hardpoint_thruster_mat: Handle<ColorMaterial>,
    pub hardpoint_weapon_mat: Handle<ColorMaterial>,
    pub hardpoint_utility_mat: Handle<ColorMaterial>,
    pub conduit_powered_mat: Handle<ColorMaterial>,
    pub conduit_unpowered_mat: Handle<ColorMaterial>,
    pub conduit_severed_mat: Handle<ColorMaterial>,
    pub hazard_low_o2_mat: Handle<ColorMaterial>,
    pub hazard_fire_mat: Handle<ColorMaterial>,
    pub hazard_breach_mat: Handle<ColorMaterial>,
    pub deep_scar_mat: Handle<ColorMaterial>,
    pub sub_chassis_mat: Handle<ColorMaterial>,
}

impl FromWorld for ShipRenderAssets {
    fn from_world(world: &mut World) -> Self {
        let (
            unit_square,
            octagon,
            hexagon,
            circle,
            annulus,
            rhombus,
            triangle_left,
            triangle_right,
        ) = {
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            (
                meshes.add(Rectangle::new(1.0, 1.0)),
                meshes.add(RegularPolygon::new(0.5, 8)),
                meshes.add(RegularPolygon::new(0.5, 6)),
                meshes.add(Circle::new(0.5)),
                meshes.add(Annulus::new(0.30, 0.50)),
                meshes.add(Rhombus::new(1.0, 1.0)),
                meshes.add(Triangle2d::new(
                    Vec2::new(-0.5, 0.0),
                    Vec2::new(0.5, -0.45),
                    Vec2::new(0.5, 0.45),
                )),
                meshes.add(Triangle2d::new(
                    Vec2::new(0.5, 0.0),
                    Vec2::new(-0.5, 0.45),
                    Vec2::new(-0.5, -0.45),
                )),
            )
        };

        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            unit_square,
            octagon,
            hexagon,
            circle,
            annulus,
            rhombus,
            triangle_left,
            triangle_right,
            under_hull_mat: materials.add(ColorMaterial::from_color(palette::UNDER_HULL)),
            wall_base_mat: materials.add(ColorMaterial::from_color(palette::WALL_BASE)),
            wall_bevel_mat: materials.add(ColorMaterial::from_color(palette::WALL_BEVEL)),
            wall_brace_mat: materials.add(ColorMaterial::from_color(palette::WALL_BRACE)),
            floor_base_mat: materials.add(ColorMaterial::from_color(palette::FLOOR_BASE)),
            floor_mark_mat: materials.add(ColorMaterial::from_color(palette::FLOOR_MARK)),
            corridor_margin_mat: materials.add(ColorMaterial::from_color(palette::CORRIDOR_MARGIN)),
            corridor_deck_mat: materials.add(ColorMaterial::from_color(palette::CORRIDOR_DECK)),
            corridor_rail_mat: materials.add(ColorMaterial::from_color(palette::CORRIDOR_RAIL)),
            door_frame_mat: materials.add(ColorMaterial::from_color(palette::DOOR_FRAME)),
            door_open_leaf_mat: materials.add(ColorMaterial::from_color(palette::DOOR_OPEN_LEAF)),
            door_open_seal_mat: materials.add(ColorMaterial::from_color(palette::DOOR_OPEN_SEAL)),
            door_closed_leaf_mat: materials
                .add(ColorMaterial::from_color(palette::DOOR_CLOSED_LEAF)),
            door_lock_bar_mat: materials.add(ColorMaterial::from_color(palette::DOOR_LOCK_BAR)),
            airlock_collar_mat: materials.add(ColorMaterial::from_color(palette::AIRLOCK_COLLAR)),
            airlock_body_mat: materials.add(ColorMaterial::from_color(palette::AIRLOCK_BODY)),
            hardpoint_base_mat: materials.add(ColorMaterial::from_color(palette::HARDPOINT_BASE)),
            hardpoint_thruster_mat: materials
                .add(ColorMaterial::from_color(palette::HARDPOINT_THRUSTER)),
            hardpoint_weapon_mat: materials
                .add(ColorMaterial::from_color(palette::HARDPOINT_WEAPON)),
            hardpoint_utility_mat: materials
                .add(ColorMaterial::from_color(palette::HARDPOINT_UTILITY)),
            conduit_powered_mat: materials.add(ColorMaterial::from_color(palette::CONDUIT_POWERED)),
            conduit_unpowered_mat: materials
                .add(ColorMaterial::from_color(palette::CONDUIT_UNPOWERED)),
            conduit_severed_mat: materials.add(ColorMaterial::from_color(palette::CONDUIT_SEVERED)),
            hazard_low_o2_mat: materials.add(ColorMaterial::from_color(palette::HAZARD_LOW_O2)),
            hazard_fire_mat: materials.add(ColorMaterial::from_color(palette::HAZARD_FIRE)),
            hazard_breach_mat: materials.add(ColorMaterial::from_color(palette::HAZARD_BREACH)),
            deep_scar_mat: materials.add(ColorMaterial::from_color(palette::DEEP_SCAR)),
            sub_chassis_mat: materials.add(ColorMaterial::from_color(palette::SUB_CHASSIS)),
        }
    }
}

/// Tracks rendered ship visual roots and submodule visual entities.
#[derive(Resource, Default, Debug)]
pub struct RenderedShipRegistry {
    pub ships: HashMap<Entity, Entity>,
    pub ship_pid_to_root: HashMap<PersistentId, Entity>,
    pub submodules: HashMap<Entity, Entity>,
}

/// Visual root entity for a rendered ship, storing per-tile reactive visual entity handles.
#[derive(Component, Debug)]
pub struct ShipVisualRoot {
    pub ship_entity: Entity,
    pub ship_pid: PersistentId,
    pub tile_slots: Vec<TileVisualSlot>,
}

/// Child visual entity handles for a single `ShipTile` that react to simulation updates.
#[derive(Debug, Clone)]
pub struct TileVisualSlot {
    pub open_parts: Vec<Entity>,
    pub closed_parts: Vec<Entity>,
    pub conduit: Option<Entity>,
    pub conduit_severed_parts: Vec<Entity>,
    pub low_o2_badge: Entity,
    pub fire_badge: Entity,
    pub breach_badge: Entity,
    pub scar_badge: Entity,
}

/// Marker component for an installed `Submodule`'s visual root entity.
#[derive(Component, Debug, Clone, Copy)]
pub struct SubmoduleVisualRoot {
    pub submodule_entity: Entity,
}

/// Read-only query item for syncing ship visuals from authoritative simulation state.
type ShipVisualQueryItem<'a> = (
    Entity,
    &'a PersistentId,
    &'a ShipHull,
    &'a ShipInteriorGrid,
    Option<&'a Transform>,
);

/// Spawns or updates ship interior, hardpoint, hazard, and cutaway roof visuals (read-only on sim).
#[allow(clippy::too_many_arguments)]
pub fn sync_ship_visuals_system(
    mut commands: Commands,
    assets: Res<ShipRenderAssets>,
    rig: Res<CameraRig>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut cutaway_materials: ResMut<Assets<HullCutawayMaterial>>,
    mut registry: ResMut<RenderedShipRegistry>,
    new_or_untracked_ships: Query<ShipVisualQueryItem<'_>, Without<ShipVisualRoot>>,
    changed_ships: Query<(Entity, &ShipHull, &ShipInteriorGrid), Changed<ShipInteriorGrid>>,
    mut root_queries: Query<(&mut ShipVisualRoot, &mut Transform), Without<ShipInteriorGrid>>,
    mut visibility_query: Query<&mut Visibility>,
    mut material_query: Query<&mut MeshMaterial2d<ColorMaterial>>,
    mut removed_ships: RemovedComponents<ShipInteriorGrid>,
) {
    // 1. Clean up visuals for despawned ships.
    for removed_entity in removed_ships.read() {
        if let Some(root_entity) = registry.ships.remove(&removed_entity) {
            registry
                .ship_pid_to_root
                .retain(|_, &mut r| r != root_entity);
            commands.entity(root_entity).despawn();
        }
    }

    // 2. Spawn visual hierarchies for any ship entity not yet tracked.
    for (ship_entity, ship_pid, hull, grid, ship_transform) in &new_or_untracked_ships {
        if let Some(&root_entity) = registry.ships.get(&ship_entity) {
            if let Some(transform) = ship_transform
                && let Ok((_, mut root_transform)) = root_queries.get_mut(root_entity)
            {
                *root_transform = *transform;
            }
            continue;
        }
        let root_entity = spawn_ship_visual_hierarchy(
            &mut commands,
            &assets,
            &mut meshes,
            &mut cutaway_materials,
            ship_entity,
            *ship_pid,
            hull,
            grid,
            ship_transform.copied().unwrap_or_default(),
            rig.cutaway_alpha,
        );
        registry.ships.insert(ship_entity, root_entity);
        registry.ship_pid_to_root.insert(*ship_pid, root_entity);
    }

    // 3. Incrementally update reactive tile slots when `ShipInteriorGrid` changes.
    for (ship_entity, hull, grid) in &changed_ships {
        let Some(&root_entity) = registry.ships.get(&ship_entity) else {
            continue;
        };
        let Ok((visual_root, _)) = root_queries.get_mut(root_entity) else {
            continue;
        };

        for (idx, (tile, slot)) in grid
            .tiles
            .iter()
            .zip(visual_root.tile_slots.iter())
            .enumerate()
        {
            let x = (idx % usize::from(grid.width.max(1))) as u16;
            let y = (idx / usize::from(grid.width.max(1))) as u16;
            let hp = hull.hardpoints.iter().find(|h| h.grid_pos == GridPos(x, y));
            let spec = tile_visual_spec(tile, hp);

            set_entities_visibility(&mut visibility_query, &slot.open_parts, tile.door_open);
            set_entities_visibility(&mut visibility_query, &slot.closed_parts, !tile.door_open);

            let is_severed = spec.conduit_state == ConduitState::Severed;
            if let Some(conduit_e) = slot.conduit {
                set_badge_visibility(&mut visibility_query, conduit_e, !is_severed);
                if let Ok(mut mat) = material_query.get_mut(conduit_e) {
                    mat.0 = match spec.conduit_state {
                        ConduitState::Powered => assets.conduit_powered_mat.clone(),
                        ConduitState::Unpowered => assets.conduit_unpowered_mat.clone(),
                        ConduitState::Severed | ConduitState::None => {
                            assets.conduit_unpowered_mat.clone()
                        }
                    };
                }
            }
            set_entities_visibility(
                &mut visibility_query,
                &slot.conduit_severed_parts,
                is_severed,
            );

            set_badge_visibility(&mut visibility_query, slot.low_o2_badge, spec.low_o2);
            set_badge_visibility(&mut visibility_query, slot.fire_badge, spec.on_fire);
            set_badge_visibility(&mut visibility_query, slot.breach_badge, spec.breached);
            set_badge_visibility(&mut visibility_query, slot.scar_badge, spec.has_deep_scar);
        }
    }
}

fn visibility_from_bool(visible: bool) -> Visibility {
    if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

fn set_entities_visibility(
    visibility_query: &mut Query<&mut Visibility>,
    entities: &[Entity],
    visible: bool,
) {
    let target = visibility_from_bool(visible);
    for &entity in entities {
        if let Ok(mut vis) = visibility_query.get_mut(entity) {
            *vis = target;
        }
    }
}

fn set_badge_visibility(
    visibility_query: &mut Query<&mut Visibility>,
    entity: Entity,
    visible: bool,
) {
    if let Ok(mut vis) = visibility_query.get_mut(entity) {
        *vis = visibility_from_bool(visible);
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_ship_visual_hierarchy(
    commands: &mut Commands,
    assets: &ShipRenderAssets,
    meshes: &mut Assets<Mesh>,
    cutaway_materials: &mut Assets<HullCutawayMaterial>,
    ship_entity: Entity,
    ship_pid: PersistentId,
    hull: &ShipHull,
    grid: &ShipInteriorGrid,
    initial_transform: Transform,
    cutaway_alpha: f32,
) -> Entity {
    let total_w = f32::from(grid.width) * TILE_SIZE;
    let total_h = f32::from(grid.height) * TILE_SIZE;

    let roof_mesh = meshes.add(build_hull_roof_mesh(grid, TILE_SIZE));
    let roof_mat = cutaway_materials.add(HullCutawayMaterial::for_ship(hull, grid, cutaway_alpha));
    let roof_visibility = if cutaway_alpha <= CUTAWAY_HIDE_THRESHOLD {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };

    let mut tile_slots = Vec::with_capacity(grid.tiles.len());

    let root_entity = commands
        .spawn((initial_transform, Visibility::default()))
        .with_children(|parent| {
            // Under-hull silhouette plate.
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.under_hull_mat.clone()),
                Transform::from_xyz(0.0, 0.0, Z_UNDER_HULL).with_scale(Vec3::new(
                    total_w + 6.0,
                    total_h + 6.0,
                    1.0,
                )),
            ));

            // Exterior hull roof layer driven by `hull_cutaway.wgsl`.
            parent.spawn((
                HullRoofLayer { ship_entity },
                Mesh2d(roof_mesh),
                MeshMaterial2d(roof_mat),
                Transform::from_xyz(0.0, 0.0, Z_HULL_ROOF),
                roof_visibility,
            ));

            // Individual interior tiles + distinct procedural silhouettes + hazard badges.
            for y in 0..grid.height {
                for x in 0..grid.width {
                    let Some(tile) = grid.get(x, y) else {
                        continue;
                    };
                    let center = grid_to_local_center(x, y, grid.width, grid.height, TILE_SIZE);
                    let hp = hull.hardpoints.iter().find(|h| h.grid_pos == GridPos(x, y));
                    let spec = tile_visual_spec(tile, hp);
                    let slot = spawn_tile_visuals(parent, assets, center, tile, &spec);
                    tile_slots.push(slot);
                }
            }
        })
        .id();

    commands.entity(root_entity).insert(ShipVisualRoot {
        ship_entity,
        ship_pid,
        tile_slots,
    });

    root_entity
}

fn spawn_tile_visuals(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    center: Vec2,
    tile: &ShipTile,
    spec: &TileVisualSpec,
) -> TileVisualSlot {
    let mut open_parts = Vec::new();
    let mut closed_parts = Vec::new();

    // Base & silhouette geometry per TileSilhouette.
    match spec.silhouette {
        TileSilhouette::ArmoredWall => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.wall_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE)
                    .with_scale(Vec3::new(TILE_SIZE, TILE_SIZE, 1.0)),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.wall_bevel_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL).with_scale(Vec3::new(
                    TILE_SIZE - 10.0,
                    TILE_SIZE - 10.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(assets.wall_brace_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                    .with_scale(Vec3::new(14.0, 14.0, 1.0)),
            ));
        }
        TileSilhouette::RoomDeck => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.floor_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 3.0,
                    TILE_SIZE - 3.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.floor_mark_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL)
                    .with_scale(Vec3::new(16.0, 16.0, 1.0)),
            ));
        }
        TileSilhouette::TransitCorridor => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.corridor_margin_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.corridor_deck_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL).with_scale(Vec3::new(
                    TILE_SIZE - 4.0,
                    TILE_SIZE * 0.54,
                    1.0,
                )),
            ));
            // Twin high-contrast guide rails differentiating corridors from Floor rooms.
            for offset_y in [-11.0_f32, 11.0_f32] {
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.corridor_rail_mat.clone()),
                    Transform::from_xyz(center.x, center.y + offset_y, Z_TILE_DETAIL + 0.1)
                        .with_scale(Vec3::new(TILE_SIZE - 8.0, 2.5, 1.0)),
                ));
            }
        }
        TileSilhouette::BulkheadDoorOpen | TileSilhouette::BulkheadDoorClosed => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.floor_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            // Heavy doorway jambs.
            for offset_x in [-19.0_f32, 19.0_f32] {
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.door_frame_mat.clone()),
                    Transform::from_xyz(center.x + offset_x, center.y, Z_TILE_DETAIL)
                        .with_scale(Vec3::new(8.0, TILE_SIZE - 2.0, 1.0)),
                ));
            }

            let open_vis = if tile.door_open {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            let closed_vis = if tile.door_open {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };

            // Open state: retracted side door leaves + open passage ring.
            for offset_x in [-13.5_f32, 13.5_f32] {
                open_parts.push(
                    parent
                        .spawn((
                            Mesh2d(assets.unit_square.clone()),
                            MeshMaterial2d(assets.door_open_leaf_mat.clone()),
                            Transform::from_xyz(center.x + offset_x, center.y, Z_DOOR_LEAF)
                                .with_scale(Vec3::new(5.0, 32.0, 1.0)),
                            open_vis,
                        ))
                        .id(),
                );
            }
            open_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.door_open_seal_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(14.0, 14.0, 1.0)),
                        open_vis,
                    ))
                    .id(),
            );

            // Closed state: interlocking blast barrier + lock bar + diamond seal.
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.door_closed_leaf_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(32.0, 20.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.door_lock_bar_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF + 0.1)
                            .with_scale(Vec3::new(32.0, 4.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.rhombus.clone()),
                        MeshMaterial2d(assets.door_lock_bar_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF + 0.2)
                            .with_scale(Vec3::new(10.0, 10.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
        }
        TileSilhouette::AirlockHatchOpen | TileSilhouette::AirlockHatchClosed => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.airlock_body_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            // Distinct octagonal yellow docking collar.
            parent.spawn((
                Mesh2d(assets.octagon.clone()),
                MeshMaterial2d(assets.airlock_collar_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL)
                    .with_scale(Vec3::new(38.0, 38.0, 1.0)),
            ));
            parent.spawn((
                Mesh2d(assets.octagon.clone()),
                MeshMaterial2d(assets.airlock_body_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                    .with_scale(Vec3::new(30.0, 30.0, 1.0)),
            ));

            let open_vis = if tile.door_open {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            let closed_vis = if tile.door_open {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };

            open_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.door_open_seal_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(20.0, 20.0, 1.0)),
                        open_vis,
                    ))
                    .id(),
            );
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.octagon.clone()),
                        MeshMaterial2d(assets.door_closed_leaf_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(22.0, 22.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
        }
        TileSilhouette::HardpointPylon(slot_type) => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.hardpoint_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.hexagon.clone()),
                MeshMaterial2d(assets.wall_bevel_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL)
                    .with_scale(Vec3::new(38.0, 38.0, 1.0)),
            ));

            match slot_type {
                HardpointSlotType::MainThruster => {
                    // Flared stern-facing engine bell nozzle.
                    parent.spawn((
                        Mesh2d(assets.triangle_right.clone()),
                        MeshMaterial2d(assets.hardpoint_thruster_mat.clone()),
                        Transform::from_xyz(center.x - 4.0, center.y, Z_TILE_DETAIL + 0.1)
                            .with_scale(Vec3::new(24.0, 26.0, 1.0)),
                    ));
                }
                HardpointSlotType::SmallWeapon | HardpointSlotType::MediumWeapon => {
                    // Turret ring + forward gun barrel.
                    let barrel_len = if slot_type == HardpointSlotType::MediumWeapon {
                        22.0
                    } else {
                        16.0
                    };
                    parent.spawn((
                        Mesh2d(assets.circle.clone()),
                        MeshMaterial2d(assets.hardpoint_weapon_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                            .with_scale(Vec3::new(18.0, 18.0, 1.0)),
                    ));
                    parent.spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.hardpoint_weapon_mat.clone()),
                        Transform::from_xyz(
                            center.x + barrel_len * 0.45,
                            center.y,
                            Z_TILE_DETAIL + 0.2,
                        )
                        .with_scale(Vec3::new(barrel_len, 6.0, 1.0)),
                    ));
                }
                HardpointSlotType::UtilityPod => {
                    parent.spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.hardpoint_utility_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                            .with_scale(Vec3::new(22.0, 22.0, 1.0)),
                    ));
                }
            }
        }
    }

    // Conduit indicator strip at bottom-left of tile for powered/unpowered status,
    // replaced by an X-shaped break marker (non-color silhouette) when severed.
    let mut conduit_severed_parts = Vec::new();
    let conduit = if spec.conduit_state != ConduitState::None {
        let is_severed = spec.conduit_state == ConduitState::Severed;
        let mat = match spec.conduit_state {
            ConduitState::Powered => assets.conduit_powered_mat.clone(),
            ConduitState::Unpowered | ConduitState::Severed | ConduitState::None => {
                assets.conduit_unpowered_mat.clone()
            }
        };
        let conduit_center = Vec2::new(center.x - 14.0, center.y - 16.0);
        let intact_entity = parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(mat),
                Transform::from_xyz(conduit_center.x, conduit_center.y, Z_CONDUIT)
                    .with_scale(Vec3::new(12.0, 3.5, 1.0)),
                visibility_from_bool(!is_severed),
            ))
            .id();

        for angle in [std::f32::consts::FRAC_PI_4, -std::f32::consts::FRAC_PI_4] {
            conduit_severed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.conduit_severed_mat.clone()),
                        Transform::from_xyz(conduit_center.x, conduit_center.y, Z_CONDUIT + 0.1)
                            .with_rotation(Quat::from_rotation_z(angle))
                            .with_scale(Vec3::new(10.0, 2.5, 1.0)),
                        visibility_from_bool(is_severed),
                    ))
                    .id(),
            );
        }

        Some(intact_entity)
    } else {
        None
    };

    // Colorblind-safe shape+color hazard & Deep Scar overlays.
    let low_o2_badge = parent
        .spawn((
            Mesh2d(assets.triangle_left.clone()),
            MeshMaterial2d(assets.hazard_low_o2_mat.clone()),
            Transform::from_xyz(center.x - 14.0, center.y + 14.0, Z_HAZARD_OVERLAY)
                .with_scale(Vec3::new(10.0, 10.0, 1.0)),
            visibility_from_bool(spec.low_o2),
        ))
        .id();

    let fire_badge = parent
        .spawn((
            Mesh2d(assets.rhombus.clone()),
            MeshMaterial2d(assets.hazard_fire_mat.clone()),
            Transform::from_xyz(center.x + 14.0, center.y + 14.0, Z_HAZARD_OVERLAY)
                .with_scale(Vec3::new(12.0, 14.0, 1.0)),
            visibility_from_bool(spec.on_fire),
        ))
        .id();

    let breach_badge = parent
        .spawn((
            Mesh2d(assets.annulus.clone()),
            MeshMaterial2d(assets.hazard_breach_mat.clone()),
            Transform::from_xyz(center.x + 14.0, center.y - 14.0, Z_HAZARD_OVERLAY)
                .with_scale(Vec3::new(12.0, 12.0, 1.0)),
            visibility_from_bool(spec.breached),
        ))
        .id();

    let scar_badge = parent
        .spawn((
            Mesh2d(assets.unit_square.clone()),
            MeshMaterial2d(assets.deep_scar_mat.clone()),
            Transform::from_xyz(center.x, center.y, Z_HAZARD_OVERLAY + 0.1)
                .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4))
                .with_scale(Vec3::new(TILE_SIZE * 0.72, 3.5, 1.0)),
            visibility_from_bool(spec.has_deep_scar),
        ))
        .id();

    TileVisualSlot {
        open_parts,
        closed_parts,
        conduit,
        conduit_severed_parts,
        low_o2_badge,
        fire_badge,
        breach_badge,
        scar_badge,
    }
}

/// Spawns and maintains `Submodule` footprint overlays linked to their parent ship via `PersistentId`.
pub fn sync_submodule_visuals_system(
    mut commands: Commands,
    assets: Res<ShipRenderAssets>,
    mut color_materials: ResMut<Assets<ColorMaterial>>,
    mut registry: ResMut<RenderedShipRegistry>,
    ships: Query<&ShipInteriorGrid>,
    submodules: Query<(Entity, &Submodule)>,
    mut removed_submodules: RemovedComponents<Submodule>,
) {
    for removed_entity in removed_submodules.read() {
        if let Some(vis_root) = registry.submodules.remove(&removed_entity) {
            commands.entity(vis_root).despawn();
        }
    }

    for (sub_entity, sub) in &submodules {
        if registry.submodules.contains_key(&sub_entity) {
            continue;
        }
        let Some(&ship_root) = registry.ship_pid_to_root.get(&sub.ship_id) else {
            continue;
        };
        let Some(ship_entity) = registry
            .ships
            .iter()
            .find_map(|(&ship_e, &root_e)| (root_e == ship_root).then_some(ship_e))
        else {
            continue;
        };
        let Ok(grid) = ships.get(ship_entity) else {
            continue;
        };

        let center = submodule_to_local_center(
            sub.grid_pos,
            sub.footprint,
            grid.width,
            grid.height,
            TILE_SIZE,
        );
        let footprint_w = f32::from(sub.footprint.width) * TILE_SIZE - 8.0;
        let footprint_h = f32::from(sub.footprint.height) * TILE_SIZE - 8.0;
        let spec = submodule_visual_spec(sub);

        let trim_mat = color_materials.add(ColorMaterial::from_color(spec.trim_color));
        let icon_mat = color_materials.add(ColorMaterial::from_color(spec.icon_color));

        let vis_root = commands
            .spawn((
                SubmoduleVisualRoot {
                    submodule_entity: sub_entity,
                },
                ChildOf(ship_root),
                Transform::from_xyz(center.x, center.y, Z_SUBMODULE),
                Visibility::default(),
            ))
            .with_children(|parent| {
                // Outer manufacturer-trimmed border plate.
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(trim_mat),
                    Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(
                        footprint_w,
                        footprint_h,
                        1.0,
                    )),
                ));
                // Inner dark equipment chassis.
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.sub_chassis_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, 0.1).with_scale(Vec3::new(
                        (footprint_w - 6.0).max(8.0),
                        (footprint_h - 6.0).max(8.0),
                        1.0,
                    )),
                ));

                spawn_submodule_icon(
                    parent,
                    &assets,
                    icon_mat,
                    spec.silhouette,
                    footprint_w.min(footprint_h),
                );
            })
            .id();

        registry.submodules.insert(sub_entity, vis_root);
    }
}

fn spawn_submodule_icon(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    icon_mat: Handle<ColorMaterial>,
    silhouette: SubmoduleSilhouette,
    min_dim: f32,
) {
    let icon_size = (min_dim * 0.58).max(12.0);
    match silhouette {
        SubmoduleSilhouette::ReactorCore => {
            parent.spawn((
                Mesh2d(assets.annulus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(icon_size, icon_size, 1.0)),
            ));
            parent.spawn((
                Mesh2d(assets.hexagon.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.48,
                    icon_size * 0.48,
                    1.0,
                )),
            ));
        }
        SubmoduleSilhouette::LifeSupportScrubber => {
            for offset_x in [-icon_size * 0.24, icon_size * 0.24] {
                parent.spawn((
                    Mesh2d(assets.circle.clone()),
                    MeshMaterial2d(icon_mat.clone()),
                    Transform::from_xyz(offset_x, 0.0, 0.2).with_scale(Vec3::new(
                        icon_size * 0.42,
                        icon_size * 0.42,
                        1.0,
                    )),
                ));
            }
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.72,
                    3.0,
                    1.0,
                )),
            ));
        }
        SubmoduleSilhouette::MedbayCross => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.75,
                    icon_size * 0.26,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.26,
                    icon_size * 0.75,
                    1.0,
                )),
            ));
        }
        SubmoduleSilhouette::CargoPallet => {
            for offset_y in [-icon_size * 0.26, 0.0, icon_size * 0.26] {
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(icon_mat.clone()),
                    Transform::from_xyz(0.0, offset_y, 0.2).with_scale(Vec3::new(
                        icon_size * 0.85,
                        icon_size * 0.16,
                        1.0,
                    )),
                ));
            }
        }
        SubmoduleSilhouette::BusAdapterBridge => {
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.65,
                    icon_size * 0.65,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.95,
                    3.5,
                    1.0,
                )),
            ));
        }
        SubmoduleSilhouette::ThrusterNozzle => {
            parent.spawn((
                Mesh2d(assets.triangle_right.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.8,
                    icon_size * 0.8,
                    1.0,
                )),
            ));
        }
        SubmoduleSilhouette::ShieldEmitter => {
            parent.spawn((
                Mesh2d(assets.annulus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.9,
                    icon_size * 0.9,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.circle.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.35,
                    icon_size * 0.35,
                    1.0,
                )),
            ));
        }
        SubmoduleSilhouette::WeaponTurret => {
            parent.spawn((
                Mesh2d(assets.circle.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(-icon_size * 0.12, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.55,
                    icon_size * 0.55,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(icon_size * 0.22, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.55,
                    icon_size * 0.2,
                    1.0,
                )),
            ));
        }
        SubmoduleSilhouette::JumpDriveRing => {
            parent.spawn((
                Mesh2d(assets.octagon.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.9,
                    icon_size * 0.9,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(assets.sub_chassis_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.45,
                    icon_size * 0.45,
                    1.0,
                )),
            ));
        }
    }
}

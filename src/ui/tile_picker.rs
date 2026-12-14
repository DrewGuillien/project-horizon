//! World-space `ShipTile` pointer picking, selection state, and diegetic tile reticles.
//!
//! Reads authoritative `ShipInteriorGrid` and `Transform` immutably and emits
//! `ToggleDoor` commands without mutating simulation state directly.

use crate::components::{GridPos, ShipInteriorGrid};
use crate::systems::{ToggleDoor, tile_has_door};
use crate::ui::camera::{CameraRig, MainCamera};
use crate::ui::crew_ui::SelectedCrewState;
use crate::ui::ship_view::{ShipRenderAssets, TILE_SIZE, grid_to_local_center};
use bevy::ecs::system::SystemParam;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::Pressed;
use bevy::ui_widgets::Button;
use bevy::window::PrimaryWindow;

const Z_HOVER_RETICLE: f32 = 4.6;
const Z_SELECT_RETICLE: f32 = 4.8;

/// Identifies a specific tile on a specific ship entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileTarget {
    pub ship_entity: Entity,
    pub pos: GridPos,
}

/// Presentation-only state tracking the currently hovered and selected `ShipTile`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedTileState {
    pub hovered: Option<TileTarget>,
    pub selected: Option<TileTarget>,
}

/// Marker component placed on HUD panels/buttons that should block world-space tile picking.
#[derive(Component, Default, Debug, Clone, Copy)]
pub struct HudInputBlocker;

/// Shared `SystemParam` checking whether pointer input is blocked by a visible `HudInputBlocker`
/// or an actively pressed HUD `Button`.
#[derive(SystemParam)]
pub struct HudPointerBlockers<'w, 's> {
    hud_blockers: Query<'w, 's, (&'static Hovered, Option<&'static Node>), With<HudInputBlocker>>,
    pressed_buttons: Query<'w, 's, (), (With<Button>, With<Pressed>)>,
}

impl HudPointerBlockers<'_, '_> {
    /// Returns `true` when the pointer is hovering a visible `HudInputBlocker` or pressing a HUD button.
    pub fn is_blocked(&self) -> bool {
        self.hud_blockers.iter().any(|(h, node)| {
            let visible = node.is_none_or(|n| n.display != Display::None);
            visible && h.get()
        }) || !self.pressed_buttons.is_empty()
    }
}

/// Marker component for the world-space hover reticle root.
#[derive(Component, Debug, Clone, Copy)]
pub struct TileHoverReticle;

/// Marker component for the world-space selection reticle root.
#[derive(Component, Debug, Clone, Copy)]
pub struct TileSelectionReticle;

/// Converts logical cursor coordinates `(x, y)` in a window of size `viewport_logical_size`
/// into 2D world space for an orthographic `Camera2d` centered at `camera_pos` with `camera_scale`.
pub fn logical_cursor_to_world_2d(
    cursor_logical: Vec2,
    viewport_logical_size: Vec2,
    camera_pos: Vec2,
    camera_scale: f32,
) -> Option<Vec2> {
    if !cursor_logical.is_finite()
        || !viewport_logical_size.is_finite()
        || !camera_pos.is_finite()
        || !camera_scale.is_finite()
        || viewport_logical_size.x <= 0.0
        || viewport_logical_size.y <= 0.0
        || camera_scale <= 0.0
    {
        return None;
    }
    let offset_from_center = Vec2::new(
        cursor_logical.x - viewport_logical_size.x * 0.5,
        viewport_logical_size.y * 0.5 - cursor_logical.y,
    );
    Some(camera_pos + offset_from_center * camera_scale)
}

/// Maps a 2D world-space coordinate into a `GridPos` within a ship grid, or `None` if outside.
pub fn world_to_ship_grid_pos(
    world_pos: Vec2,
    ship_transform: &Transform,
    width: u16,
    height: u16,
    tile_size: f32,
) -> Option<GridPos> {
    if width == 0
        || height == 0
        || !tile_size.is_finite()
        || tile_size <= 0.0
        || !world_pos.is_finite()
    {
        return None;
    }

    let inv_matrix = ship_transform.to_matrix().inverse();
    let local_pos = inv_matrix
        .transform_point3(world_pos.extend(ship_transform.translation.z))
        .truncate();
    if !local_pos.is_finite() {
        return None;
    }

    let half_w = f32::from(width) * tile_size * 0.5;
    let half_h = f32::from(height) * tile_size * 0.5;
    let fx = (local_pos.x + half_w) / tile_size;
    let fy = (half_h - local_pos.y) / tile_size;
    if !fx.is_finite() || !fy.is_finite() || fx < 0.0 || fy < 0.0 {
        return None;
    }

    let gx = fx.floor() as u32;
    let gy = fy.floor() as u32;
    if gx < u32::from(width) && gy < u32::from(height) {
        Some(GridPos(gx as u16, gy as u16))
    } else {
        None
    }
}

/// Finds the first `ShipTile` at `world_pos` across all ship entities.
pub fn pick_tile_at_world_pos<'a>(
    world_pos: Vec2,
    ships: impl Iterator<Item = (Entity, &'a ShipInteriorGrid, Option<&'a Transform>)>,
) -> Option<TileTarget> {
    for (ship_entity, grid, maybe_transform) in ships {
        let transform = maybe_transform.copied().unwrap_or_default();
        if let Some(pos) =
            world_to_ship_grid_pos(world_pos, &transform, grid.width, grid.height, TILE_SIZE)
        {
            return Some(TileTarget { ship_entity, pos });
        }
    }
    None
}

/// Updates `SelectedTileState` from mouse cursor position and left clicks, emitting `ToggleDoor`
/// when clicking an already-selected `BulkheadDoor` or `Airlock` tile.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn tile_pointer_picking_system(
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &Transform, &GlobalTransform), With<MainCamera>>,
    rig: Res<CameraRig>,
    ships: Query<(Entity, &ShipInteriorGrid, Option<&Transform>)>,
    hud_blockers: HudPointerBlockers,
    selected_crew: Option<Res<SelectedCrewState>>,
    mut selected_state: ResMut<SelectedTileState>,
    mut door_writer: MessageWriter<ToggleDoor>,
) {
    // Clear stale selection if the ship entity or coordinates no longer exist.
    if let Some(current) = selected_state.selected {
        let valid = ships
            .get(current.ship_entity)
            .ok()
            .and_then(|(_, grid, _)| grid.get(current.pos.x(), current.pos.y()))
            .is_some();
        if !valid {
            selected_state.selected = None;
        }
    }

    if hud_blockers.is_blocked() {
        selected_state.hovered = None;
        return;
    }

    let Ok(window) = windows.single() else {
        selected_state.hovered = None;
        return;
    };
    let Some(cursor_logical) = window.cursor_position() else {
        selected_state.hovered = None;
        return;
    };

    let Ok((camera, cam_transform, cam_global)) = cameras.single() else {
        selected_state.hovered = None;
        return;
    };

    let world_pos = camera
        .viewport_to_world_2d(cam_global, cursor_logical)
        .ok()
        .or_else(|| {
            logical_cursor_to_world_2d(
                cursor_logical,
                Vec2::new(window.width(), window.height()),
                cam_transform.translation.truncate(),
                rig.current_scale,
            )
        });

    let Some(world_pos) = world_pos else {
        selected_state.hovered = None;
        return;
    };

    let hovered_target = pick_tile_at_world_pos(world_pos, ships.iter());
    selected_state.hovered = hovered_target;

    let left_click_consumed = selected_crew.is_some_and(|c| c.consumed_left_click);
    if mouse_buttons.just_pressed(MouseButton::Left) && !left_click_consumed {
        if let Some(target) = hovered_target {
            let already_selected = selected_state.selected == Some(target);
            selected_state.selected = Some(target);

            if already_selected
                && let Ok((_, grid, _)) = ships.get(target.ship_entity)
                && let Some(tile) = grid.get(target.pos.x(), target.pos.y())
                && tile_has_door(tile.kind)
            {
                door_writer.write(ToggleDoor {
                    ship_entity: target.ship_entity,
                    tile: target.pos,
                });
            }
        } else {
            selected_state.selected = None;
        }
    }
}

type ShipGridTransformQuery<'w, 's> = Query<
    'w,
    's,
    (&'static ShipInteriorGrid, Option<&'static Transform>),
    (Without<TileHoverReticle>, Without<TileSelectionReticle>),
>;

type ReticleQuery<'w, 's, M, Other> =
    Query<'w, 's, (&'static mut Transform, &'static mut Visibility), (With<M>, Without<Other>)>;

/// Spawns and updates hollow diegetic tile hover & selection reticles in world space.
#[allow(clippy::too_many_arguments)]
pub fn sync_tile_reticles_system(
    mut commands: Commands,
    assets: Res<ShipRenderAssets>,
    mut color_materials: ResMut<Assets<ColorMaterial>>,
    selected_state: Res<SelectedTileState>,
    ships: ShipGridTransformQuery<'_, '_>,
    mut hover_reticle: ReticleQuery<'_, '_, TileHoverReticle, TileSelectionReticle>,
    mut select_reticle: ReticleQuery<'_, '_, TileSelectionReticle, TileHoverReticle>,
) {
    if hover_reticle.is_empty() {
        let hover_mat = color_materials.add(ColorMaterial::from_color(Color::srgba(
            0.34, 0.71, 0.91, 0.90,
        )));
        spawn_hollow_reticle(
            &mut commands,
            TileHoverReticle,
            assets.unit_square.clone(),
            hover_mat,
            Z_HOVER_RETICLE,
            2.0,
            TILE_SIZE - 2.0,
        );
    }

    if select_reticle.is_empty() {
        let select_mat =
            color_materials.add(ColorMaterial::from_color(Color::srgb(0.94, 0.89, 0.26)));
        spawn_hollow_reticle(
            &mut commands,
            TileSelectionReticle,
            assets.unit_square.clone(),
            select_mat,
            Z_SELECT_RETICLE,
            3.5,
            TILE_SIZE,
        );
    }

    update_reticle_transform(
        &ships,
        selected_state.hovered,
        Z_HOVER_RETICLE,
        &mut hover_reticle,
    );
    update_reticle_transform(
        &ships,
        selected_state.selected,
        Z_SELECT_RETICLE,
        &mut select_reticle,
    );
}

fn spawn_hollow_reticle<M: Component>(
    commands: &mut Commands,
    marker: M,
    quad: Handle<Mesh>,
    mat: Handle<ColorMaterial>,
    z: f32,
    thickness: f32,
    box_size: f32,
) {
    let half = (box_size - thickness) * 0.5;
    commands
        .spawn((marker, Transform::from_xyz(0.0, 0.0, z), Visibility::Hidden))
        .with_children(|parent| {
            // Top & bottom borders
            for sign_y in [-1.0_f32, 1.0_f32] {
                parent.spawn((
                    Mesh2d(quad.clone()),
                    MeshMaterial2d(mat.clone()),
                    Transform::from_xyz(0.0, sign_y * half, 0.0)
                        .with_scale(Vec3::new(box_size, thickness, 1.0)),
                ));
            }
            // Left & right borders
            for sign_x in [-1.0_f32, 1.0_f32] {
                parent.spawn((
                    Mesh2d(quad.clone()),
                    MeshMaterial2d(mat.clone()),
                    Transform::from_xyz(sign_x * half, 0.0, 0.0).with_scale(Vec3::new(
                        thickness,
                        (box_size - thickness * 2.0).max(1.0),
                        1.0,
                    )),
                ));
            }
        });
}

fn update_reticle_transform<M: Component, Other: Component>(
    ships: &ShipGridTransformQuery<'_, '_>,
    target: Option<TileTarget>,
    z: f32,
    reticle_query: &mut ReticleQuery<'_, '_, M, Other>,
) {
    let Some(target) = target else {
        for (_, mut vis) in reticle_query.iter_mut() {
            *vis = Visibility::Hidden;
        }
        return;
    };

    let Ok((grid, maybe_ship_transform)) = ships.get(target.ship_entity) else {
        for (_, mut vis) in reticle_query.iter_mut() {
            *vis = Visibility::Hidden;
        }
        return;
    };

    if grid.get(target.pos.x(), target.pos.y()).is_none() {
        for (_, mut vis) in reticle_query.iter_mut() {
            *vis = Visibility::Hidden;
        }
        return;
    }

    let local = grid_to_local_center(
        target.pos.x(),
        target.pos.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    let ship_transform = maybe_ship_transform.copied().unwrap_or_default();
    let world_center = ship_transform
        .to_matrix()
        .transform_point3(local.extend(0.0));

    for (mut transform, mut vis) in reticle_query.iter_mut() {
        transform.translation = Vec3::new(world_center.x, world_center.y, z);
        transform.rotation = ship_transform.rotation;
        *vis = Visibility::Visible;
    }
}

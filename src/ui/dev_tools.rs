//! `dev-tools` playtester hazard control palette and hotkeys.
//!
//! Strictly decoupled from simulation mutation: reads `ShipInteriorGrid` and
//! `SelectedTileState` immutably and emits `ToggleDoor` / `DevHazardCommand` messages.

use crate::components::{
    CrewLocation, CrewMember, MAX_DEEP_SCAR_LEVEL, PersistentId, ShipHull, ShipInteriorGrid,
    ShipTile, SpaceTransform, Submodule, SubmoduleCategory, TargetDrone, WeaponHardpointState,
};
use crate::resources::{DataRegistry, GasDef};
use crate::systems::{
    DevClearDronesCommand, DevHazardAction, DevHazardCommand, DevSpawnDroneCommand,
    DevSwitchShipHullCommand, DevTestBusAdapterSubmodule, DevTestMismatchSubmodule,
    DevToggleBusAdapterCommand, DevToggleCrossBrandMismatchCommand, ToggleDoor,
    dev_mismatch_submodule_def, tile_has_conduit, tile_has_door,
};
use crate::ui::hud::hud_palette;
use crate::ui::overlays::{gas_abbreviation, resolve_tile_and_submodule_telemetry};
use crate::ui::tile_picker::{HudInputBlocker, SelectedTileState, TileTarget};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};
use std::collections::HashMap;
use std::f32::consts::PI;

pub use crate::ui::overlays::format_tile_telemetry;

/// Controls whether the `dev-tools` playtester drawer is expanded.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevToolsState {
    pub palette_open: bool,
}

impl Default for DevToolsState {
    fn default() -> Self {
        Self { palette_open: true }
    }
}

/// Identifies each clickable playtester action button in the `dev-tools` palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevPaletteAction {
    ToggleDoor,
    ToggleBreach,
    ToggleFire,
    ToggleConduit,
    VentGases,
    ClearHazards,
    IncrementDeepScar,
    ClearDeepScar,
}

/// Result of pressing a playtester tile-action hotkey (`Shift+O`, `Shift+B`, `Shift+F`, `Shift+P`, `Shift+G`, `Shift+V`, `Shift+X`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevHotkeyAction {
    Door(ToggleDoor),
    Hazard(DevHazardCommand),
}

/// Maps playtester hotkeys (`Shift+O`, `Shift+B`, `Shift+F`, `Shift+P`, `Shift+G`, `Shift+V`, `Shift+X`) to decoupled tile command messages.
pub fn dev_hotkey_command(
    keys: &ButtonInput<KeyCode>,
    target: TileTarget,
) -> Option<DevHotkeyAction> {
    let shift_held = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    if !shift_held {
        return None;
    }

    if keys.just_pressed(KeyCode::KeyO) {
        Some(DevHotkeyAction::Door(ToggleDoor {
            ship_entity: target.ship_entity,
            tile: target.pos,
        }))
    } else if keys.just_pressed(KeyCode::KeyB) {
        Some(DevHotkeyAction::Hazard(DevHazardCommand {
            ship_entity: target.ship_entity,
            tile: target.pos,
            action: DevHazardAction::ToggleBreach,
        }))
    } else if keys.just_pressed(KeyCode::KeyF) {
        Some(DevHotkeyAction::Hazard(DevHazardCommand {
            ship_entity: target.ship_entity,
            tile: target.pos,
            action: DevHazardAction::ToggleFire,
        }))
    } else if keys.just_pressed(KeyCode::KeyP) {
        Some(DevHotkeyAction::Hazard(DevHazardCommand {
            ship_entity: target.ship_entity,
            tile: target.pos,
            action: DevHazardAction::ToggleConduit,
        }))
    } else if keys.just_pressed(KeyCode::KeyG) {
        Some(DevHotkeyAction::Hazard(DevHazardCommand {
            ship_entity: target.ship_entity,
            tile: target.pos,
            action: DevHazardAction::AdjustGas {
                gas_id: "carbon_dioxide".to_string(),
                delta_pct: 25,
            },
        }))
    } else if keys.just_pressed(KeyCode::KeyV) {
        Some(DevHotkeyAction::Hazard(DevHazardCommand {
            ship_entity: target.ship_entity,
            tile: target.pos,
            action: DevHazardAction::VentTileGases,
        }))
    } else if keys.just_pressed(KeyCode::KeyX) {
        Some(DevHotkeyAction::Hazard(DevHazardCommand {
            ship_entity: target.ship_entity,
            tile: target.pos,
            action: DevHazardAction::ClearTileHazards,
        }))
    } else {
        None
    }
}

/// Marker component for the top-right `dev-tools` palette container.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToolsPaletteRoot;

/// Marker component for the collapsible body of the `dev-tools` palette.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToolsDrawerBody;

/// Marker component for the `[DEV]` expand/collapse button.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToolsToggleButton;

/// Marker component for the `[DEV]` toggle button label.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToolsToggleText;

/// Marker component for the live selected-tile telemetry text block.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToolsTelemetryText;

/// Marker component identifying a clickable playtester hazard/door action button.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevActionButton {
    pub action: DevPaletteAction,
}

/// Marker component for the label text inside a `DevActionButton`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevActionButtonText {
    pub action: DevPaletteAction,
}

/// Container entity holding dynamically populated registered-gas injection/venting rows.
#[derive(Component, Default, Debug, Clone)]
pub struct DevToolsGasContainer {
    pub populated_gas_ids: Vec<String>,
}

/// Marker component identifying a clickable gas injection/venting button for a registered gas.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct DevGasAdjustButton {
    pub gas_id: String,
    pub delta_pct: i16,
}

/// Marker component for the text inside a `DevGasAdjustButton`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevGasAdjustButtonText;

/// Selectable hull options in the `dev-tools` Hull Switcher.
pub const DEV_HULL_SWITCH_OPTIONS: [(&str, &str); 2] = [
    ("aegis_mule_mk1", "Mule Mk.I (Aegis)"),
    ("helios_gladius_mk1", "Gladius Mk.I (Helios)"),
];

/// Spawnable `drones.ron` presets in the `dev-tools` Drone Sandbox (`#40`).
pub const DEV_DRONE_SPAWN_OPTIONS: [(&str, &str); 3] = [
    ("drone_stationary_target", "+ Target Buoy"),
    ("drone_patrol_turret", "+ Patrol Turret"),
    ("drone_hostile_gunship", "+ Gunship Drone"),
];

/// Computes a staggered world-space spawn `(position, rotation)` ahead of `ship_tf`
/// based on existing drone count so repeated sandbox spawns never overlap.
pub fn dev_drone_spawn_pose(
    ship_tf: Option<&SpaceTransform>,
    existing_drone_count: usize,
) -> ([f64; 2], f32) {
    let base_x = ship_tf.map_or(0.0, |t| if t.x.is_finite() { t.x } else { 0.0 });
    let base_y = ship_tf.map_or(0.0, |t| if t.y.is_finite() { t.y } else { 0.0 });
    let ship_rot = ship_tf.map_or(0.0, |t| {
        if t.rotation.is_finite() {
            t.rotation
        } else {
            0.0
        }
    });
    let (sin_r, cos_r) = ship_rot.sin_cos();

    let forward_dist = 420.0 + ((existing_drone_count / 3) as f64) * 110.0;
    let lane_offset = ((existing_drone_count % 3) as f64 - 1.0) * 150.0;
    let world_x = base_x + f64::from(cos_r) * forward_dist - f64::from(sin_r) * lane_offset;
    let world_y = base_y + f64::from(sin_r) * forward_dist + f64::from(cos_r) * lane_offset;
    ([world_x, world_y], ship_rot + PI)
}

/// Marker component identifying a clickable hull switcher button in `dev-tools`.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct DevHullSwitchButton {
    pub hull_id: String,
}

/// Marker component for the text label inside a `DevHullSwitchButton`.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct DevHullSwitchButtonText {
    pub hull_id: String,
    pub label: &'static str,
}

/// Marker component identifying a clickable drone spawn preset button in `dev-tools`.
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct DevSpawnDroneButton {
    pub drone_def_id: String,
}

/// Marker component identifying the clickable `Clear Drones` button in `dev-tools`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevClearDronesButton;

/// Marker component for the live drone count header in `dev-tools`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevDroneSandboxHeaderText;

/// Marker component identifying the button-only cross-brand `1.20x` mismatch toggle in `dev-tools`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToggleMismatchButton;

/// Marker component for the label text inside `DevToggleMismatchButton`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToggleMismatchButtonText;

/// Marker component identifying the button-only `BusAdapter` toggle in `dev-tools`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToggleBusAdapterButton;

/// Marker component for the label text inside `DevToggleBusAdapterButton`.
#[derive(Component, Debug, Clone, Copy)]
pub struct DevToggleBusAdapterButtonText;

/// Spawns the top-right `dev-tools` playtester control palette on `Startup`.
pub fn spawn_dev_tools_palette_system(
    mut commands: Commands,
    existing: Query<(), With<DevToolsPaletteRoot>>,
    state: Res<DevToolsState>,
) {
    if !existing.is_empty() {
        return;
    }

    commands
        .spawn((
            DevToolsPaletteRoot,
            HudInputBlocker,
            Hovered::default(),
            FocusPolicy::Block,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(12.0),
                right: Val::Px(12.0),
                width: Val::Px(286.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                padding: UiRect::all(Val::Px(10.0)),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(hud_palette::PANEL_BG),
            BorderColor::all(hud_palette::PANEL_BORDER),
        ))
        .with_children(|root| {
            // Header row with collapse/expand toggle button.
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|header| {
                header.spawn((
                    Text::new("PLAYTESTER [DEV]"),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(Color::srgb(0.94, 0.89, 0.26)),
                ));

                header
                    .spawn((
                        Button,
                        Hovered::default(),
                        DevToolsToggleButton,
                        Node {
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            |_activate: On<Activate>, mut dev_state: ResMut<DevToolsState>| {
                                dev_state.palette_open = !dev_state.palette_open;
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            DevToolsToggleText,
                            Text::new(if state.palette_open {
                                "HIDE [F9]"
                            } else {
                                "SHOW [F9]"
                            }),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });
            });

            // Collapsible body with tile telemetry + decoupled action buttons.
            root.spawn((
                DevToolsDrawerBody,
                Node {
                    display: if state.palette_open {
                        Display::Flex
                    } else {
                        Display::None
                    },
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(6.0),
                    ..default()
                },
            ))
            .with_children(|body| {
                body.spawn((
                    Node {
                        padding: UiRect::all(Val::Px(8.0)),
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(4.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.08, 0.11, 0.16, 0.95)),
                    BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                ))
                .with_children(|info_box| {
                    info_box.spawn((
                        DevToolsTelemetryText,
                        Text::new(
                            "Click any ShipTile to inspect.\nLeft-click tile twice to toggle door.",
                        ),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                    ));
                });

                for (action, label) in [
                    (
                        DevPaletteAction::ToggleDoor,
                        "[Shift+O] Toggle Door (Open/Seal)",
                    ),
                    (
                        DevPaletteAction::ToggleBreach,
                        "[Shift+B] Breach: Inject / Seal",
                    ),
                    (
                        DevPaletteAction::ToggleFire,
                        "[Shift+F] Fire: Ignite / Exting.",
                    ),
                    (
                        DevPaletteAction::ToggleConduit,
                        "[Shift+P] Conduit: Sever / Restore",
                    ),
                    (
                        DevPaletteAction::VentGases,
                        "[Shift+V] Gases: Vent All (0%)",
                    ),
                    (
                        DevPaletteAction::ClearHazards,
                        "[Shift+X] Clear Tile Hazards",
                    ),
                    (DevPaletteAction::IncrementDeepScar, "Scar: +1 Level (0->3)"),
                    (DevPaletteAction::ClearDeepScar, "Scar: Clear (Drydock)"),
                ] {
                    body.spawn((
                        Button,
                        Hovered::default(),
                        DevActionButton { action },
                        Node {
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(5.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            justify_content: JustifyContent::FlexStart,
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            move |_activate: On<Activate>,
                                  selected: Res<SelectedTileState>,
                                  mut door_writer: MessageWriter<ToggleDoor>,
                                  mut hazard_writer: MessageWriter<DevHazardCommand>| {
                                let Some(target) = selected.selected.or(selected.hovered) else {
                                    return;
                                };
                                emit_palette_action(
                                    action,
                                    target,
                                    &mut door_writer,
                                    &mut hazard_writer,
                                );
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            DevActionButtonText { action },
                            Text::new(label),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                weight: FontWeight::MEDIUM,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });
                }

                body.spawn((
                    Text::new("Multi-Gas Inject / Vent ([Shift+G] +25% CO2):"),
                    TextFont {
                        font_size: FontSize::Px(11.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_MUTED),
                ));

                body.spawn((
                    DevToolsGasContainer::default(),
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(4.0),
                        ..default()
                    },
                ));

                body.spawn((
                    Text::new("Hull Switcher (Phase 2):"),
                    TextFont {
                        font_size: FontSize::Px(11.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_MUTED),
                ));

                body.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(4.0),
                    ..default()
                })
                .with_children(|row| {
                    for (hull_id, label) in DEV_HULL_SWITCH_OPTIONS {
                        let hull_for_obs = hull_id.to_string();
                        row
                            .spawn(
                                (
                                    Button,
                                    Hovered::default(),
                                    DevHullSwitchButton {
                                        hull_id: hull_id.to_string(),
                                    },
                                    Node {
                                        flex_grow: 1.0,
                                        padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: BorderRadius::all(Val::Px(4.0)),
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    BackgroundColor(hud_palette::BTN_IDLE_BG),
                                    BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                                    observe(
                                        move |_activate: On<Activate>,
                                              mut writer: MessageWriter<
                                            DevSwitchShipHullCommand,
                                        >| {
                                            writer.write(DevSwitchShipHullCommand {
                                                hull_id: hull_for_obs.clone(),
                                            });
                                        },
                                    ),
                                ),
                            )
                            .with_children(|btn| {
                                btn.spawn((
                                    DevHullSwitchButtonText {
                                        hull_id: hull_id.to_string(),
                                        label,
                                    },
                                    Text::new(label),
                                    TextFont {
                                        font_size: FontSize::Px(11.0),
                                        weight: FontWeight::MEDIUM,
                                        ..default()
                                    },
                                    TextColor(hud_palette::TEXT_PRIMARY),
                                ));
                            });
                    }
                });

                body.spawn((
                    Text::new("Brand / Thermal Sandbox:"),
                    TextFont {
                        font_size: FontSize::Px(11.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_MUTED),
                ));

                body.spawn((
                    Button,
                    Hovered::default(),
                    DevToggleMismatchButton,
                    Node {
                        padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(4.0)),
                        justify_content: JustifyContent::FlexStart,
                        ..default()
                    },
                    BackgroundColor(hud_palette::BTN_IDLE_BG),
                    BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                    observe(
                        |_activate: On<Activate>,
                         selected: Res<SelectedTileState>,
                         mut writer: MessageWriter<DevToggleCrossBrandMismatchCommand>| {
                            let target = selected.selected.or(selected.hovered);
                            writer.write(DevToggleCrossBrandMismatchCommand {
                                ship_entity: target.map(|t| t.ship_entity),
                                preferred_tile: target.map(|t| t.pos),
                            });
                        },
                    ),
                ))
                .with_children(|btn| {
                    btn.spawn((
                        DevToggleMismatchButtonText,
                        Text::new("Mismatch 1.20x: Inject (Helios)"),
                        TextFont {
                            font_size: FontSize::Px(11.0),
                            weight: FontWeight::MEDIUM,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                    ));
                });

                body.spawn((
                    Button,
                    Hovered::default(),
                    DevToggleBusAdapterButton,
                    Node {
                        padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(4.0)),
                        justify_content: JustifyContent::FlexStart,
                        ..default()
                    },
                    BackgroundColor(hud_palette::BTN_IDLE_BG),
                    BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                    observe(
                        |_activate: On<Activate>,
                         selected: Res<SelectedTileState>,
                         mut writer: MessageWriter<DevToggleBusAdapterCommand>| {
                            let target = selected.selected.or(selected.hovered);
                            writer.write(DevToggleBusAdapterCommand {
                                ship_entity: target.map(|t| t.ship_entity),
                                preferred_tile: target.map(|t| t.pos),
                            });
                        },
                    ),
                ))
                .with_children(|btn| {
                    btn.spawn((
                        DevToggleBusAdapterButtonText,
                        Text::new("BusAdapter: Install (Mitigate)"),
                        TextFont {
                            font_size: FontSize::Px(11.0),
                            weight: FontWeight::MEDIUM,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                    ));
                });

                body.spawn((
                    DevDroneSandboxHeaderText,
                    Text::new("Drone Sandbox (Active: 0):"),
                    TextFont {
                        font_size: FontSize::Px(11.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_MUTED),
                ));

                body.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: Val::Px(4.0),
                    row_gap: Val::Px(4.0),
                    ..default()
                })
                .with_children(|grid| {
                    for (drone_id, label) in DEV_DRONE_SPAWN_OPTIONS {
                        let drone_for_obs = drone_id.to_string();
                        grid.spawn((
                            Button,
                            Hovered::default(),
                            DevSpawnDroneButton {
                                drone_def_id: drone_id.to_string(),
                            },
                            Node {
                                width: Val::Px(128.0),
                                padding: UiRect::axes(Val::Px(5.0), Val::Px(4.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                border_radius: BorderRadius::all(Val::Px(4.0)),
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            BackgroundColor(hud_palette::BTN_IDLE_BG),
                            BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                            observe(
                                move |_activate: On<Activate>,
                                      ships: Query<&SpaceTransform, With<ShipHull>>,
                                      drones: Query<(), With<TargetDrone>>,
                                      mut writer: MessageWriter<DevSpawnDroneCommand>| {
                                    let ship_tf = ships.iter().next();
                                    let (position, rotation) =
                                        dev_drone_spawn_pose(ship_tf, drones.iter().count());
                                    writer.write(DevSpawnDroneCommand {
                                        drone_def_id: drone_for_obs.clone(),
                                        position,
                                        rotation,
                                    });
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn((
                                Text::new(label),
                                TextFont {
                                    font_size: FontSize::Px(10.5),
                                    weight: FontWeight::MEDIUM,
                                    ..default()
                                },
                                TextColor(hud_palette::TEXT_PRIMARY),
                            ));
                        });
                    }

                    grid.spawn((
                        Button,
                        Hovered::default(),
                        DevClearDronesButton,
                        Node {
                            width: Val::Px(128.0),
                            padding: UiRect::axes(Val::Px(5.0), Val::Px(4.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            |_activate: On<Activate>,
                             mut writer: MessageWriter<DevClearDronesCommand>| {
                                writer.write(DevClearDronesCommand);
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            Text::new("[X] Clear Drones"),
                            TextFont {
                                font_size: FontSize::Px(10.5),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });
                });
            });
        });
}

fn emit_palette_action(
    action: DevPaletteAction,
    target: TileTarget,
    door_writer: &mut MessageWriter<ToggleDoor>,
    hazard_writer: &mut MessageWriter<DevHazardCommand>,
) {
    match action {
        DevPaletteAction::ToggleDoor => {
            door_writer.write(ToggleDoor {
                ship_entity: target.ship_entity,
                tile: target.pos,
            });
        }
        DevPaletteAction::ToggleBreach => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::ToggleBreach,
            });
        }
        DevPaletteAction::ToggleFire => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::ToggleFire,
            });
        }
        DevPaletteAction::ToggleConduit => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::ToggleConduit,
            });
        }
        DevPaletteAction::VentGases => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::VentTileGases,
            });
        }
        DevPaletteAction::ClearHazards => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::ClearTileHazards,
            });
        }
        DevPaletteAction::IncrementDeepScar => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::IncrementDeepScar,
            });
        }
        DevPaletteAction::ClearDeepScar => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::ClearDeepScar,
            });
        }
    }
}

/// Handles `F9` palette toggle and `Shift+O`/`B`/`F`/`P`/`G`/`V`/`X` tile hazard hotkeys.
pub fn dev_tools_hotkey_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut dev_state: ResMut<DevToolsState>,
    selected: Res<SelectedTileState>,
    mut door_writer: MessageWriter<ToggleDoor>,
    mut hazard_writer: MessageWriter<DevHazardCommand>,
) {
    if keys.just_pressed(KeyCode::F9) {
        dev_state.palette_open = !dev_state.palette_open;
    }

    let Some(target) = selected.selected.or(selected.hovered) else {
        return;
    };

    if let Some(action) = dev_hotkey_command(&keys, target) {
        match action {
            DevHotkeyAction::Door(cmd) => {
                door_writer.write(cmd);
            }
            DevHotkeyAction::Hazard(cmd) => {
                hazard_writer.write(cmd);
            }
        }
    }
}

fn sorted_registered_gas_ids(gas_defs: Option<&HashMap<String, GasDef>>) -> Vec<String> {
    let mut ids: Vec<String> = match gas_defs {
        Some(defs) if !defs.is_empty() => defs.keys().cloned().collect(),
        _ => vec![
            "carbon_dioxide".to_string(),
            "nitrogen".to_string(),
            "oxygen".to_string(),
        ],
    };
    ids.sort();
    ids
}

fn populate_dev_gas_rows(
    commands: &mut Commands,
    container_entity: Entity,
    desired_gas_ids: &[String],
    gas_defs: Option<&HashMap<String, GasDef>>,
) {
    commands.entity(container_entity).despawn_children();
    commands.entity(container_entity).with_children(|list| {
        for gas_id in desired_gas_ids {
            let abbr = gas_abbreviation(gas_id, gas_defs.and_then(|d| d.get(gas_id.as_str())));
            list.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(4.0),
                ..default()
            })
            .with_children(|row| {
                row.spawn((
                    Text::new(format!("{abbr}:")),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_PRIMARY),
                    Node {
                        min_width: Val::Px(42.0),
                        ..default()
                    },
                ));

                for (delta_pct, delta_label) in [(25_i16, "+25%"), (-25_i16, "-25%")] {
                    let gas_for_btn = gas_id.clone();
                    let gas_for_obs = gas_id.clone();
                    row.spawn((
                        Button,
                        Hovered::default(),
                        DevGasAdjustButton {
                            gas_id: gas_for_btn,
                            delta_pct,
                        },
                        Node {
                            flex_grow: 1.0,
                            padding: UiRect::axes(Val::Px(6.0), Val::Px(3.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            move |_activate: On<Activate>,
                                  selected: Res<SelectedTileState>,
                                  mut hazard_writer: MessageWriter<DevHazardCommand>| {
                                let Some(target) = selected.selected.or(selected.hovered) else {
                                    return;
                                };
                                hazard_writer.write(DevHazardCommand {
                                    ship_entity: target.ship_entity,
                                    tile: target.pos,
                                    action: DevHazardAction::AdjustGas {
                                        gas_id: gas_for_obs.clone(),
                                        delta_pct,
                                    },
                                });
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            DevGasAdjustButtonText,
                            Text::new(format!("{abbr} {delta_label}")),
                            TextFont {
                                font_size: FontSize::Px(11.0),
                                weight: FontWeight::MEDIUM,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });
                }
            });
        }
    });
}

/// Synchronizes the `dev-tools` drawer visibility, live tile telemetry, gas controls, hull switcher,
/// drone sandbox controls, and button states.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_dev_tools_palette_system(
    mut commands: Commands,
    dev_state: Res<DevToolsState>,
    selected: Res<SelectedTileState>,
    catalog: Option<Res<DataRegistry>>,
    ships: Query<(Option<&PersistentId>, &ShipInteriorGrid, Option<&ShipHull>)>,
    submodules: Query<(&PersistentId, &Submodule, Option<&WeaponHardpointState>)>,
    crew: Query<(&CrewMember, &CrewLocation)>,
    drones: Query<(), With<TargetDrone>>,
    mut drawer_query: Query<&mut Node, With<DevToolsDrawerBody>>,
    mut gas_container_query: Query<(Entity, &mut DevToolsGasContainer)>,
    mut text_sets: ParamSet<(
        Query<&mut Text, With<DevToolsToggleText>>,
        Query<&mut Text, With<DevToolsTelemetryText>>,
        Query<(&DevActionButtonText, &mut Text, &mut TextColor)>,
        Query<&mut TextColor, With<DevGasAdjustButtonText>>,
        Query<(&DevHullSwitchButtonText, &mut Text, &mut TextColor)>,
        Query<&mut Text, With<DevDroneSandboxHeaderText>>,
    )>,
    mut action_btn_query: Query<
        (
            &DevActionButton,
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            Without<DevToolsToggleButton>,
            Without<DevGasAdjustButton>,
            Without<DevHullSwitchButton>,
            Without<DevSpawnDroneButton>,
            Without<DevClearDronesButton>,
        ),
    >,
    mut gas_btn_query: Query<
        (
            &DevGasAdjustButton,
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            Without<DevToolsToggleButton>,
            Without<DevActionButton>,
            Without<DevHullSwitchButton>,
            Without<DevSpawnDroneButton>,
            Without<DevClearDronesButton>,
        ),
    >,
    mut hull_btn_query: Query<
        (
            &DevHullSwitchButton,
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            Without<DevToolsToggleButton>,
            Without<DevActionButton>,
            Without<DevGasAdjustButton>,
            Without<DevSpawnDroneButton>,
            Without<DevClearDronesButton>,
        ),
    >,
    mut drone_btn_query: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            Or<(With<DevSpawnDroneButton>, With<DevClearDronesButton>)>,
            Without<DevToolsToggleButton>,
            Without<DevActionButton>,
            Without<DevGasAdjustButton>,
            Without<DevHullSwitchButton>,
        ),
    >,
) {
    let gas_defs = catalog.as_deref().map(|r| &r.gases);
    let catalog_changed = catalog.as_ref().is_some_and(|c| c.is_changed());

    if gas_container_query
        .iter()
        .any(|(_, c)| c.populated_gas_ids.is_empty() || catalog_changed)
    {
        let desired_gas_ids = sorted_registered_gas_ids(gas_defs);
        for (container_entity, mut container) in &mut gas_container_query {
            if container.populated_gas_ids != desired_gas_ids {
                container.populated_gas_ids = desired_gas_ids.clone();
                populate_dev_gas_rows(&mut commands, container_entity, &desired_gas_ids, gas_defs);
            }
        }
    }

    for mut node in &mut drawer_query {
        node.display = if dev_state.palette_open {
            Display::Flex
        } else {
            Display::None
        };
    }

    let toggle_label = if dev_state.palette_open {
        "HIDE [F9]"
    } else {
        "SHOW [F9]"
    };
    for mut text in &mut text_sets.p0() {
        text.0 = toggle_label.to_string();
    }

    let active_target = selected.selected.or(selected.hovered);
    let selected_tile = active_target.and_then(|t| {
        ships.get(t.ship_entity).ok().and_then(|(pid, grid, hull)| {
            grid.get(t.pos.x(), t.pos.y())
                .map(|tile| (t.pos, tile, pid, hull, grid))
        })
    });

    let telemetry_str = match selected_tile {
        Some((pos, tile, ship_pid_opt, hull_opt, grid)) => resolve_tile_and_submodule_telemetry(
            pos,
            tile,
            ship_pid_opt,
            hull_opt,
            grid,
            submodules.iter(),
            crew.iter(),
            catalog.as_deref(),
        ),
        None => "Click any ShipTile to inspect.\nLeft-click tile twice to toggle door.".to_string(),
    };
    for mut text in &mut text_sets.p1() {
        text.0 = telemetry_str.clone();
    }

    let tile_ref = selected_tile.map(|(_, tile, _, _, _)| tile);
    for (btn, hovered, pressed, mut bg, mut border) in &mut action_btn_query {
        let applicable = is_action_applicable(btn.action, tile_ref);
        let active_hazard = is_action_hazard_active(btn.action, tile_ref);
        let (next_bg, next_border) =
            dev_button_colors(applicable, active_hazard, hovered.get(), pressed);
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }

    let gas_applicable = tile_ref.is_some_and(|t| t.kind.is_pressurized());
    for (btn, hovered, pressed, mut bg, mut border) in &mut gas_btn_query {
        let has_gas =
            tile_ref.is_some_and(|t| t.gas_pct(&btn.gas_id) > 0.0 && btn.gas_id != "oxygen");
        let (next_bg, next_border) =
            dev_button_colors(gas_applicable, has_gas, hovered.get(), pressed);
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }
    for mut color in &mut text_sets.p3() {
        color.0 = if gas_applicable {
            hud_palette::TEXT_PRIMARY
        } else {
            hud_palette::TEXT_MUTED
        };
    }

    for (label, mut text, mut color) in &mut text_sets.p2() {
        let applicable = is_action_applicable(label.action, tile_ref);
        text.0 = dev_action_label(label.action, tile_ref);
        color.0 = if applicable {
            hud_palette::TEXT_PRIMARY
        } else {
            hud_palette::TEXT_MUTED
        };
    }

    let active_hull_id = ships
        .iter()
        .next()
        .and_then(|(_, _, hull_opt)| hull_opt.map(|h| h.hull_id.as_str()));
    for (btn, hovered, pressed, mut bg, mut border) in &mut hull_btn_query {
        let is_active = active_hull_id == Some(btn.hull_id.as_str());
        if is_active {
            bg.0 = hud_palette::SPEED_1X_BG;
            *border = BorderColor::all(hud_palette::SPEED_1X_BORDER);
        } else {
            let (next_bg, next_border) = dev_button_colors(true, false, hovered.get(), pressed);
            bg.0 = next_bg;
            *border = BorderColor::all(next_border);
        }
    }
    for (label, mut text, mut color) in &mut text_sets.p4() {
        let is_active = active_hull_id == Some(label.hull_id.as_str());
        text.0 = if is_active {
            format!("* {}", label.label)
        } else {
            label.label.to_string()
        };
        color.0 = hud_palette::TEXT_PRIMARY;
    }

    let drone_count = drones.iter().count();
    for mut text in &mut text_sets.p5() {
        text.0 = format!("Drone Sandbox (Active: {drone_count}):");
    }
    for (hovered, pressed, mut bg, mut border) in &mut drone_btn_query {
        let (next_bg, next_border) = dev_button_colors(true, false, hovered.get(), pressed);
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }
}

/// Synchronizes the `dev-tools` Brand / Thermal Sandbox button labels and highlight states.
#[allow(clippy::type_complexity)]
pub fn sync_dev_brand_sandbox_system(
    selected: Res<SelectedTileState>,
    catalog: Option<Res<DataRegistry>>,
    ships: Query<(Option<&PersistentId>, Option<&ShipHull>), With<ShipInteriorGrid>>,
    submodules: Query<(
        &Submodule,
        Has<DevTestMismatchSubmodule>,
        Has<DevTestBusAdapterSubmodule>,
    )>,
    mut text_sets: ParamSet<(
        Query<(&mut Text, &mut TextColor), With<DevToggleMismatchButtonText>>,
        Query<(&mut Text, &mut TextColor), With<DevToggleBusAdapterButtonText>>,
    )>,
    mut mismatch_btn_query: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<DevToggleMismatchButton>,
            Without<DevToggleBusAdapterButton>,
        ),
    >,
    mut bus_adapter_btn_query: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<DevToggleBusAdapterButton>,
            Without<DevToggleMismatchButton>,
        ),
    >,
) {
    let active_target = selected.selected.or(selected.hovered);
    let active_ship = active_target
        .and_then(|t| ships.get(t.ship_entity).ok())
        .or_else(|| ships.iter().next());
    let active_ship_pid = active_ship.and_then(|(pid, _)| pid.copied());
    let active_hull = active_ship.and_then(|(_, hull_opt)| hull_opt);

    let mismatch_pos = active_ship_pid.and_then(|ship_pid| {
        submodules.iter().find_map(|(sub, is_dev_mismatch, _)| {
            (is_dev_mismatch && sub.ship_id == ship_pid).then_some(sub.grid_pos)
        })
    });
    let mismatch_def =
        active_hull.and_then(|hull| dev_mismatch_submodule_def(catalog.as_deref(), hull));
    let mismatch_can_inject = mismatch_def.is_some();
    let mismatch_applicable = mismatch_pos.is_some() || mismatch_can_inject;
    let mismatch_active = mismatch_pos.is_some();
    let mismatch_mult_label = mismatch_def.map_or(1.20_f32, |def| {
        let extra = def.non_matching_penalty.extra_heat_multiplier;
        if extra.is_finite() && extra > 0.0 {
            extra
        } else {
            1.0
        }
    });
    let mismatch_label = match mismatch_pos {
        Some(pos) => format!(
            "Mismatch {mismatch_mult_label:.2}x: Remove @({}, {})",
            pos.x(),
            pos.y()
        ),
        None if mismatch_can_inject => {
            format!("Mismatch {mismatch_mult_label:.2}x: Inject (Helios)")
        }
        None => "Mismatch 1.20x (Non-Helios hull)".to_string(),
    };
    for (mut text, mut color) in &mut text_sets.p0() {
        text.0 = mismatch_label.clone();
        color.0 = if mismatch_applicable {
            hud_palette::TEXT_PRIMARY
        } else {
            hud_palette::TEXT_MUTED
        };
    }
    for (hovered, pressed, mut bg, mut border) in &mut mismatch_btn_query {
        let (next_bg, next_border) =
            dev_button_colors(mismatch_applicable, mismatch_active, hovered.get(), pressed);
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }

    let dev_adapter_pos = active_ship_pid.and_then(|ship_pid| {
        submodules.iter().find_map(|(sub, _, is_dev_adapter)| {
            (is_dev_adapter
                && sub.category == SubmoduleCategory::BusAdapter
                && sub.ship_id == ship_pid)
                .then_some(sub.grid_pos)
        })
    });
    let existing_adapter_active = active_ship_pid.and_then(|ship_pid| {
        submodules.iter().find_map(|(sub, _, is_dev_adapter)| {
            (!is_dev_adapter
                && sub.category == SubmoduleCategory::BusAdapter
                && sub.ship_id == ship_pid)
                .then_some(sub.active)
        })
    });
    let adapter_applicable = active_ship_pid.is_some();
    let (adapter_active_highlight, adapter_label) = if let Some(pos) = dev_adapter_pos {
        (
            true,
            format!("BusAdapter: Remove @({}, {})", pos.x(), pos.y()),
        )
    } else if let Some(is_active) = existing_adapter_active {
        if is_active {
            (true, "BusAdapter: Deactivate [ACTIVE]".to_string())
        } else {
            (false, "BusAdapter: Activate [OFF]".to_string())
        }
    } else {
        (false, "BusAdapter: Install (Mitigate)".to_string())
    };
    for (mut text, mut color) in &mut text_sets.p1() {
        text.0 = adapter_label.clone();
        color.0 = if adapter_applicable {
            hud_palette::TEXT_PRIMARY
        } else {
            hud_palette::TEXT_MUTED
        };
    }
    for (hovered, pressed, mut bg, mut border) in &mut bus_adapter_btn_query {
        let (next_bg, next_border) = dev_button_colors(
            adapter_applicable,
            adapter_active_highlight,
            hovered.get(),
            pressed,
        );
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }
}

fn is_action_applicable(action: DevPaletteAction, tile: Option<&ShipTile>) -> bool {
    let Some(tile) = tile else {
        return false;
    };
    match action {
        DevPaletteAction::ToggleDoor => tile_has_door(tile.kind),
        DevPaletteAction::ToggleBreach | DevPaletteAction::ClearHazards => true,
        DevPaletteAction::ToggleFire | DevPaletteAction::VentGases => tile.kind.is_pressurized(),
        DevPaletteAction::ToggleConduit => tile_has_conduit(tile.kind),
        DevPaletteAction::IncrementDeepScar => tile.clamped_deep_scar_level() < MAX_DEEP_SCAR_LEVEL,
        DevPaletteAction::ClearDeepScar => {
            tile.clamped_deep_scar_level() > 0 || tile.scar_stress != 0.0
        }
    }
}

fn is_action_hazard_active(action: DevPaletteAction, tile: Option<&ShipTile>) -> bool {
    let Some(tile) = tile else {
        return false;
    };
    match action {
        DevPaletteAction::ToggleDoor => tile_has_door(tile.kind) && !tile.door_open,
        DevPaletteAction::ToggleBreach => tile.breach_severity > 0.0,
        DevPaletteAction::ToggleFire => tile.fire_intensity > 0.0,
        DevPaletteAction::ToggleConduit => tile_has_conduit(tile.kind) && !tile.conduit_intact,
        DevPaletteAction::VentGases => {
            tile.kind.is_pressurized() && tile.gases.values().all(|&v| v <= 0.0)
        }
        DevPaletteAction::ClearHazards | DevPaletteAction::IncrementDeepScar => false,
        DevPaletteAction::ClearDeepScar => tile.clamped_deep_scar_level() > 0,
    }
}

fn dev_action_label(action: DevPaletteAction, tile: Option<&ShipTile>) -> String {
    match (action, tile) {
        (DevPaletteAction::ToggleDoor, Some(t)) if tile_has_door(t.kind) => {
            if t.door_open {
                "[Shift+O] Door: Seal [OPEN]".to_string()
            } else {
                "[Shift+O] Door: Open [SEALED]".to_string()
            }
        }
        (DevPaletteAction::ToggleDoor, _) => "[Shift+O] Toggle Door (Door only)".to_string(),
        (DevPaletteAction::ToggleBreach, Some(t)) => {
            if t.breach_severity > 0.0 {
                "[Shift+B] Breach: Seal [VENTING]".to_string()
            } else {
                "[Shift+B] Breach: Inject [INTACT]".to_string()
            }
        }
        (DevPaletteAction::ToggleBreach, None) => "[Shift+B] Breach: Inject / Seal".to_string(),
        (DevPaletteAction::ToggleFire, Some(t)) => {
            if !t.kind.is_pressurized() {
                "[Shift+F] Fire (Floor/Door only)".to_string()
            } else if t.fire_intensity > 0.0 {
                "[Shift+F] Fire: Exting. [BURNING]".to_string()
            } else {
                "[Shift+F] Fire: Ignite [SAFE]".to_string()
            }
        }
        (DevPaletteAction::ToggleFire, None) => "[Shift+F] Fire: Ignite / Exting.".to_string(),
        (DevPaletteAction::ToggleConduit, Some(t)) => {
            if !tile_has_conduit(t.kind) {
                "[Shift+P] Conduit (No conduit)".to_string()
            } else if t.conduit_intact {
                "[Shift+P] Conduit: Sever [INTACT]".to_string()
            } else {
                "[Shift+P] Conduit: Restore [SEVERED]".to_string()
            }
        }
        (DevPaletteAction::ToggleConduit, None) => "[Shift+P] Conduit: Sever / Restore".to_string(),
        (DevPaletteAction::VentGases, Some(t)) => {
            if !t.kind.is_pressurized() {
                "[Shift+V] Gases (Sealed tile)".to_string()
            } else {
                "[Shift+V] Gases: Vent All (0%)".to_string()
            }
        }
        (DevPaletteAction::VentGases, None) => "[Shift+V] Gases: Vent All (0%)".to_string(),
        (DevPaletteAction::ClearHazards, _) => "[Shift+X] Clear Tile Hazards".to_string(),
        (DevPaletteAction::IncrementDeepScar, Some(t)) => {
            let lv = t.clamped_deep_scar_level();
            if lv >= MAX_DEEP_SCAR_LEVEL {
                "Scar: +1 [MAX Lv.3]".to_string()
            } else {
                format!("Scar: +1 [Lv.{lv} -> Lv.{}]", lv + 1)
            }
        }
        (DevPaletteAction::IncrementDeepScar, None) => "Scar: +1 Level (0->3)".to_string(),
        (DevPaletteAction::ClearDeepScar, Some(t)) => {
            let lv = t.clamped_deep_scar_level();
            if lv > 0 || t.scar_stress != 0.0 {
                format!("Scar: Clear [Lv.{lv} -> 0]")
            } else {
                "Scar: Clear [CLEAN]".to_string()
            }
        }
        (DevPaletteAction::ClearDeepScar, None) => "Scar: Clear (Drydock)".to_string(),
    }
}

fn dev_button_colors(
    applicable: bool,
    hazard_active: bool,
    hovered: bool,
    pressed: bool,
) -> (Color, Color) {
    if !applicable {
        return (Color::srgb(0.08, 0.10, 0.14), Color::srgb(0.18, 0.22, 0.28));
    }
    if hazard_active {
        return (Color::srgb(0.55, 0.25, 0.03), Color::srgb(0.94, 0.89, 0.26));
    }
    if pressed {
        (hud_palette::BTN_PRESSED_BG, hud_palette::BTN_HOVER_BORDER)
    } else if hovered {
        (hud_palette::BTN_HOVER_BG, hud_palette::BTN_HOVER_BORDER)
    } else {
        (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
    }
}

//! `dev-tools` playtester hazard control palette and hotkeys.
//!
//! Strictly decoupled from simulation mutation: reads `ShipInteriorGrid` and
//! `SelectedTileState` immutably and emits `ToggleDoor` / `DevHazardCommand` messages.

use crate::components::{GridPos, ShipInteriorGrid, ShipTile, TileKind};
use crate::systems::{
    DevHazardAction, DevHazardCommand, ToggleDoor, tile_has_conduit, tile_has_door,
};
use crate::ui::hud::hud_palette;
use crate::ui::tile_picker::{HudInputBlocker, SelectedTileState, TileTarget};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};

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
    ClearHazards,
}

/// Result of pressing a playtester tile-action hotkey (`O`, `B`, `F`, `P`, `X`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevHotkeyAction {
    Door(ToggleDoor),
    Hazard(DevHazardCommand),
}

/// Formats high-contrast, colorblind-safe telemetry text (numeric + ASCII badge cues)
/// for the currently selected `ShipTile`.
pub fn format_tile_telemetry(pos: GridPos, tile: &ShipTile) -> String {
    let kind_str = match tile.kind {
        TileKind::HullWall => "HullWall",
        TileKind::Floor => "Floor",
        TileKind::Corridor => "Corridor",
        TileKind::BulkheadDoor => "BulkheadDoor",
        TileKind::Airlock => "Airlock",
        TileKind::Hardpoint => "Hardpoint",
    };

    let door_str = if tile_has_door(tile.kind) {
        if tile.door_open {
            "[OPEN] Open"
        } else {
            "[SEALED] Closed"
        }
    } else {
        "N/A"
    };

    let o2 = if tile.oxygen_pct.is_finite() {
        tile.oxygen_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let o2_badge = if matches!(tile.kind, TileKind::HullWall | TileKind::Hardpoint) {
        "[SEAL]"
    } else if o2 <= 1.0 {
        "[X] VACUUM"
    } else if o2 < 50.0 {
        "[!] LOW"
    } else {
        "[OK]"
    };

    let fire = if tile.fire_intensity.is_finite() {
        tile.fire_intensity.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let fire_badge = if fire > 0.0 { "[^] BURNING" } else { "[SAFE]" };

    let breach = if tile.breach_severity.is_finite() {
        tile.breach_severity.max(0.0)
    } else {
        0.0
    };
    let breach_badge = if breach > 0.0 {
        "[O] VENTING"
    } else {
        "[INTACT]"
    };

    let conduit_str = if !tile_has_conduit(tile.kind) {
        "N/A"
    } else if !tile.conduit_intact {
        "[X] SEVERED"
    } else if tile.power_connected {
        "[+] POWERED"
    } else {
        "[-] UNPOWERED"
    };

    format!(
        "Tile ({}, {}) | {kind_str}\n\
         Door:    {door_str}\n\
         Oxygen:  {o2:.1}% {o2_badge}\n\
         Fire:    {fire:.1}% {fire_badge}\n\
         Breach:  {breach:.1} {breach_badge}\n\
         Conduit: {conduit_str}",
        pos.x(),
        pos.y()
    )
}

/// Maps playtester hotkeys (`O`, `B`, `F`, `P`, `X`) to decoupled tile command messages.
pub fn dev_hotkey_command(
    keys: &ButtonInput<KeyCode>,
    target: TileTarget,
) -> Option<DevHotkeyAction> {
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
                    (DevPaletteAction::ToggleDoor, "[O] Toggle Door (Open/Seal)"),
                    (DevPaletteAction::ToggleBreach, "[B] Breach: Inject / Seal"),
                    (DevPaletteAction::ToggleFire, "[F] Fire: Ignite / Exting."),
                    (
                        DevPaletteAction::ToggleConduit,
                        "[P] Conduit: Sever / Restore",
                    ),
                    (DevPaletteAction::ClearHazards, "[X] Clear Tile Hazards"),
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
                                let Some(target) = selected.selected else {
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
        DevPaletteAction::ClearHazards => {
            hazard_writer.write(DevHazardCommand {
                ship_entity: target.ship_entity,
                tile: target.pos,
                action: DevHazardAction::ClearTileHazards,
            });
        }
    }
}

/// Handles `F9` palette toggle and `O`/`B`/`F`/`P`/`X` tile hazard hotkeys.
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

    let Some(target) = selected.selected else {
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

/// Synchronizes the `dev-tools` drawer visibility, live tile telemetry, and button states.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_dev_tools_palette_system(
    dev_state: Res<DevToolsState>,
    selected: Res<SelectedTileState>,
    ships: Query<&ShipInteriorGrid>,
    mut drawer_query: Query<&mut Node, With<DevToolsDrawerBody>>,
    mut toggle_text_query: Query<
        &mut Text,
        (
            With<DevToolsToggleText>,
            Without<DevToolsTelemetryText>,
            Without<DevActionButtonText>,
        ),
    >,
    mut telemetry_text_query: Query<
        &mut Text,
        (
            With<DevToolsTelemetryText>,
            Without<DevToolsToggleText>,
            Without<DevActionButtonText>,
        ),
    >,
    mut action_btn_query: Query<
        (
            &DevActionButton,
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        Without<DevToolsToggleButton>,
    >,
    mut action_label_query: Query<
        (&DevActionButtonText, &mut Text, &mut TextColor),
        (Without<DevToolsToggleText>, Without<DevToolsTelemetryText>),
    >,
) {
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
    for mut text in &mut toggle_text_query {
        text.0 = toggle_label.to_string();
    }

    let selected_tile = selected.selected.and_then(|t| {
        ships
            .get(t.ship_entity)
            .ok()
            .and_then(|grid| grid.get(t.pos.x(), t.pos.y()).map(|tile| (t.pos, tile)))
    });

    let telemetry_str = match selected_tile {
        Some((pos, tile)) => format_tile_telemetry(pos, tile),
        None => "Click any ShipTile to inspect.\nLeft-click tile twice to toggle door.".to_string(),
    };
    for mut text in &mut telemetry_text_query {
        text.0 = telemetry_str.clone();
    }

    let tile_ref = selected_tile.map(|(_, tile)| tile);
    for (btn, hovered, pressed, mut bg, mut border) in &mut action_btn_query {
        let applicable = is_action_applicable(btn.action, tile_ref);
        let active_hazard = is_action_hazard_active(btn.action, tile_ref);
        let (next_bg, next_border) =
            dev_button_colors(applicable, active_hazard, hovered.get(), pressed);
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }

    for (label, mut text, mut color) in &mut action_label_query {
        let applicable = is_action_applicable(label.action, tile_ref);
        text.0 = dev_action_label(label.action, tile_ref);
        color.0 = if applicable {
            hud_palette::TEXT_PRIMARY
        } else {
            hud_palette::TEXT_MUTED
        };
    }
}

fn is_action_applicable(action: DevPaletteAction, tile: Option<&ShipTile>) -> bool {
    let Some(tile) = tile else {
        return false;
    };
    match action {
        DevPaletteAction::ToggleDoor => tile_has_door(tile.kind),
        DevPaletteAction::ToggleBreach | DevPaletteAction::ClearHazards => true,
        DevPaletteAction::ToggleFire => {
            !matches!(tile.kind, TileKind::HullWall | TileKind::Hardpoint)
        }
        DevPaletteAction::ToggleConduit => tile_has_conduit(tile.kind),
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
        DevPaletteAction::ClearHazards => false,
    }
}

fn dev_action_label(action: DevPaletteAction, tile: Option<&ShipTile>) -> String {
    match (action, tile) {
        (DevPaletteAction::ToggleDoor, Some(t)) if tile_has_door(t.kind) => {
            if t.door_open {
                "[O] Door: Seal [OPEN]".to_string()
            } else {
                "[O] Door: Open [SEALED]".to_string()
            }
        }
        (DevPaletteAction::ToggleDoor, _) => "[O] Toggle Door (Door only)".to_string(),
        (DevPaletteAction::ToggleBreach, Some(t)) => {
            if t.breach_severity > 0.0 {
                "[B] Breach: Seal [VENTING]".to_string()
            } else {
                "[B] Breach: Inject [INTACT]".to_string()
            }
        }
        (DevPaletteAction::ToggleBreach, None) => "[B] Breach: Inject / Seal".to_string(),
        (DevPaletteAction::ToggleFire, Some(t)) => {
            if matches!(t.kind, TileKind::HullWall | TileKind::Hardpoint) {
                "[F] Fire (Floor/Door only)".to_string()
            } else if t.fire_intensity > 0.0 {
                "[F] Fire: Exting. [BURNING]".to_string()
            } else {
                "[F] Fire: Ignite [SAFE]".to_string()
            }
        }
        (DevPaletteAction::ToggleFire, None) => "[F] Fire: Ignite / Exting.".to_string(),
        (DevPaletteAction::ToggleConduit, Some(t)) => {
            if !tile_has_conduit(t.kind) {
                "[P] Conduit (No conduit)".to_string()
            } else if t.conduit_intact {
                "[P] Conduit: Sever [INTACT]".to_string()
            } else {
                "[P] Conduit: Restore [SEVERED]".to_string()
            }
        }
        (DevPaletteAction::ToggleConduit, None) => "[P] Conduit: Sever / Restore".to_string(),
        (DevPaletteAction::ClearHazards, _) => "[X] Clear Tile Hazards".to_string(),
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

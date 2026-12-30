//! Marker components and Bevy UI builders for the Power Distribution HUD panel.

use crate::components::{
    PersistentId, PowerPolicyPreset, ShipInteriorGrid, ShipPowerPolicy, Submodule,
    SubmoduleCategory,
};
use crate::systems::{
    PowerBudgetSummary, SetPowerPolicy, ToggleSubmodulePower, submodule_power_state,
};
use crate::ui::hud::hud_palette;
use crate::ui::power_panel::spec::{
    POWER_PRESET_OPTIONS, PowerPanelState, format_submodule_row_label,
    next_power_priority_override, power_category_label, power_palette, power_preset_short_tag,
    power_priority_override_label, power_telemetry_header_spec, preset_button_text,
    reorder_category, submodule_power_badge_spec, toggle_button_text,
};
use crate::ui::tile_picker::HudInputBlocker;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Overflow, ScrollPosition};
use bevy::ui_widgets::{Activate, Button, observe};

type ShipEntityWithPolicyFilter = (With<ShipInteriorGrid>, With<PersistentId>);
type ShipPolicyQuery<'w, 's> =
    Query<'w, 's, (Entity, Option<&'static ShipPowerPolicy>), ShipEntityWithPolicyFilter>;

/// Marker component for the top-left Power Distribution HUD root (`HudInputBlocker`).
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerPanelRoot;

/// Marker component for the compact collapse/expand button.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerPanelToggleButton;

/// Marker component for the collapse/expand button text.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerPanelToggleText;

/// Marker component for the always-visible live MW telemetry badge container.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerTelemetryBadge;

/// Marker component for the live MW telemetry readout text.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerTelemetryText;

/// Marker component for the collapsible drawer body.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerPanelDrawer;

/// Marker component for the active preset label text (`[CUSTOM]` etc.).
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerPresetBadgeText;

/// Marker component for a macro `PowerPolicyPreset` button.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerPresetButton {
    pub preset: PowerPolicyPreset,
}

/// Marker component for a macro `PowerPolicyPreset` button's text.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerPresetButtonText {
    pub preset: PowerPolicyPreset,
}

/// Marker component for the `Clear Overrides` button.
#[derive(Component, Debug, Clone, Copy)]
pub struct ClearPowerOverridesButton;

/// Marker component for the `Clear Overrides` button text.
#[derive(Component, Debug, Clone, Copy)]
pub struct ClearPowerOverridesText;

/// Container holding dynamically populated category priority reorder rows.
#[derive(Component, Debug, Clone, Default)]
pub struct PowerCategoriesContainer {
    pub populated_order: Vec<SubmoduleCategory>,
}

/// Marker component for a category reorder button (`delta: -1` = up, `delta: 1` = down).
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerCategoryMoveButton {
    pub category: SubmoduleCategory,
    pub delta: i32,
}

/// Scrollable viewport container wrapping the submodule tuning list.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmodulesScrollBody;

/// Container holding dynamically populated per-submodule tuning rows.
#[derive(Component, Debug, Clone, Default)]
pub struct PowerSubmodulesContainer {
    pub populated_ship: Option<Entity>,
    pub populated_pids: Vec<PersistentId>,
}

/// Marker component for a single submodule row inside the Power panel.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleRow {
    pub submodule_id: PersistentId,
}

/// Marker component for a submodule's non-color-only power state badge box.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleBadge {
    pub submodule_id: PersistentId,
}

/// Marker component for a submodule's power state badge text (`[+] ON`, `[!] SHED`, etc.).
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleBadgeText {
    pub submodule_id: PersistentId,
}

/// Marker component for a submodule's display name + MW readout text.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleLabelText {
    pub submodule_id: PersistentId,
}

/// Marker component for a submodule's manual breaker toggle button.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleBreakerButton {
    pub submodule_id: PersistentId,
}

/// Marker component for a submodule's manual breaker button text.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleBreakerText {
    pub submodule_id: PersistentId,
}

/// Marker component for a submodule's priority override cycle button.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleOverrideButton {
    pub submodule_id: PersistentId,
}

/// Marker component for a submodule's priority override button text.
#[derive(Component, Debug, Clone, Copy)]
pub struct PowerSubmoduleOverrideText {
    pub submodule_id: PersistentId,
}

/// Spawns the compact, collapsible Power Distribution HUD panel on `Startup`.
pub fn spawn_power_panel_system(
    mut commands: Commands,
    existing: Query<(), With<PowerPanelRoot>>,
    state: Option<Res<PowerPanelState>>,
) {
    if !existing.is_empty() {
        return;
    }

    let expanded = state.as_deref().is_some_and(|s| s.expanded);
    let header_spec = power_telemetry_header_spec(&PowerBudgetSummary::default());

    commands
        .spawn((
            PowerPanelRoot,
            HudInputBlocker,
            Hovered::default(),
            FocusPolicy::Block,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(142.0),
                left: Val::Px(12.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(hud_palette::PANEL_BG),
            BorderColor::all(hud_palette::PANEL_BORDER),
        ))
        .with_children(|root| {
            // Compact always-visible header row: toggle button + live MW telemetry pill.
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|header| {
                header
                    .spawn((
                        Button,
                        Hovered::default(),
                        PowerPanelToggleButton,
                        Node {
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            |_activate: On<Activate>, mut state: ResMut<PowerPanelState>| {
                                state.expanded = !state.expanded;
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            PowerPanelToggleText,
                            Text::new(toggle_button_text(expanded)),
                            TextFont {
                                font_size: FontSize::Px(11.5),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });

                header
                    .spawn((
                        PowerTelemetryBadge,
                        Node {
                            padding: UiRect::axes(Val::Px(7.0), Val::Px(3.0)),
                            border: UiRect::all(Val::Px(1.5)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(header_spec.bg_color),
                        BorderColor::all(header_spec.border_color),
                    ))
                    .with_children(|badge| {
                        badge.spawn((
                            PowerTelemetryText,
                            Text::new(header_spec.summary_text),
                            TextFont {
                                font_size: FontSize::Px(11.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });
            });

            // Expandable body drawer (hidden by default).
            root.spawn((
                PowerPanelDrawer,
                Node {
                    display: if expanded {
                        Display::Flex
                    } else {
                        Display::None
                    },
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(6.0),
                    width: Val::Px(548.0),
                    max_height: Val::Px(310.0),
                    padding: UiRect::top(Val::Px(2.0)),
                    ..default()
                },
            ))
            .with_children(|drawer| {
                spawn_preset_bar(drawer);
                spawn_drawer_columns(drawer);
            });
        });
}

fn spawn_preset_bar(drawer: &mut ChildSpawnerCommands<'_>) {
    drawer
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            column_gap: Val::Px(6.0),
            ..default()
        })
        .with_children(|row| {
            row.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(4.0),
                ..default()
            })
            .with_children(|presets_row| {
                presets_row.spawn((
                    Text::new("PRESET:"),
                    TextFont {
                        font_size: FontSize::Px(10.5),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_MUTED),
                ));

                for preset in POWER_PRESET_OPTIONS {
                    let is_active = preset == PowerPolicyPreset::Balanced;
                    presets_row
                        .spawn((
                            Button,
                            Hovered::default(),
                            PowerPresetButton { preset },
                            Node {
                                padding: UiRect::axes(Val::Px(7.0), Val::Px(3.0)),
                                border: UiRect::all(Val::Px(if is_active { 2.0 } else { 1.0 })),
                                border_radius: BorderRadius::all(Val::Px(4.0)),
                                ..default()
                            },
                            BackgroundColor(if is_active {
                                power_palette::PRESET_ACTIVE_BG
                            } else {
                                hud_palette::BTN_IDLE_BG
                            }),
                            BorderColor::all(if is_active {
                                power_palette::PRESET_ACTIVE_BORDER
                            } else {
                                hud_palette::BTN_IDLE_BORDER
                            }),
                            observe(
                                move |_activate: On<Activate>,
                                      ships: Query<
                                    Entity,
                                    (With<ShipInteriorGrid>, With<PersistentId>),
                                >,
                                      mut writer: MessageWriter<SetPowerPolicy>| {
                                    if let Some(ship_entity) = ships.iter().next() {
                                        writer.write(SetPowerPolicy::ApplyPreset {
                                            ship_entity,
                                            preset,
                                            clear_overrides: false,
                                        });
                                    }
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn((
                                PowerPresetButtonText { preset },
                                Text::new(preset_button_text(preset, is_active)),
                                TextFont {
                                    font_size: FontSize::Px(10.5),
                                    weight: if is_active {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    },
                                    ..default()
                                },
                                TextColor(hud_palette::TEXT_PRIMARY),
                            ));
                        });
                }
            });

            row.spawn((
                PowerPresetBadgeText,
                Text::new(power_preset_short_tag(PowerPolicyPreset::Balanced)),
                TextFont {
                    font_size: FontSize::Px(10.0),
                    weight: FontWeight::BOLD,
                    ..default()
                },
                TextColor(hud_palette::TEXT_MUTED),
            ));
        });
}

fn spawn_drawer_columns(drawer: &mut ChildSpawnerCommands<'_>) {
    drawer
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FlexStart,
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|cols| {
            // Left column: category priority ordering.
            cols.spawn(Node {
                width: Val::Px(152.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(3.0),
                ..default()
            })
            .with_children(|left| {
                left.spawn((
                    Text::new("PRIORITY ORDER"),
                    TextFont {
                        font_size: FontSize::Px(10.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_MUTED),
                ));
                left.spawn((
                    PowerCategoriesContainer::default(),
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(2.0),
                        ..default()
                    },
                ));
            });

            // Right column: scrollable submodule breaker + override list.
            cols.spawn(Node {
                flex_grow: 1.0,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(3.0),
                ..default()
            })
            .with_children(|right| {
                right
                    .spawn(Node {
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|sub_hdr| {
                        sub_hdr.spawn((
                            Text::new("SUBMODULES (BREAKER / OVERRIDE)"),
                            TextFont {
                                font_size: FontSize::Px(10.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_MUTED),
                        ));
                        sub_hdr
                            .spawn((
                                Button,
                                Hovered::default(),
                                ClearPowerOverridesButton,
                                Node {
                                    padding: UiRect::axes(Val::Px(6.0), Val::Px(2.0)),
                                    border: UiRect::all(Val::Px(1.0)),
                                    border_radius: BorderRadius::all(Val::Px(3.0)),
                                    ..default()
                                },
                                BackgroundColor(hud_palette::BTN_IDLE_BG),
                                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                                observe(
                                    |_activate: On<Activate>,
                                     ships: Query<
                                        Entity,
                                        (With<ShipInteriorGrid>, With<PersistentId>),
                                    >,
                                     mut writer: MessageWriter<SetPowerPolicy>| {
                                        if let Some(ship_entity) = ships.iter().next() {
                                            writer.write(SetPowerPolicy::ClearOverrides {
                                                ship_entity,
                                            });
                                        }
                                    },
                                ),
                            ))
                            .with_children(|btn| {
                                btn.spawn((
                                    ClearPowerOverridesText,
                                    Text::new("Clear Overrides"),
                                    TextFont {
                                        font_size: FontSize::Px(9.5),
                                        weight: FontWeight::NORMAL,
                                        ..default()
                                    },
                                    TextColor(hud_palette::TEXT_MUTED),
                                ));
                            });
                    });

                right
                    .spawn((
                        PowerSubmodulesScrollBody,
                        Hovered::default(),
                        ScrollPosition::default(),
                        Node {
                            flex_direction: FlexDirection::Column,
                            max_height: Val::Px(224.0),
                            overflow: Overflow::scroll_y(),
                            padding: UiRect::right(Val::Px(2.0)),
                            ..default()
                        },
                    ))
                    .with_children(|scroll| {
                        scroll.spawn((
                            PowerSubmodulesContainer::default(),
                            Node {
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(2.0),
                                ..default()
                            },
                        ));
                    });
            });
        });
}

pub(crate) fn populate_category_rows(
    commands: &mut Commands,
    container_ent: Entity,
    consumer_order: &[SubmoduleCategory],
) {
    commands.entity(container_ent).despawn_children();
    let count = consumer_order.len();
    commands.entity(container_ent).with_children(|list| {
        for (idx, &category) in consumer_order.iter().enumerate() {
            let can_up = idx > 0;
            let can_down = idx + 1 < count;
            list.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: Val::Px(4.0),
                    padding: UiRect::axes(Val::Px(5.0), Val::Px(1.5)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(3.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.08, 0.11, 0.16, 0.94)),
                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
            ))
            .with_children(|row| {
                row.spawn((
                    Text::new(format!("{}. {}", idx + 1, power_category_label(category))),
                    TextFont {
                        font_size: FontSize::Px(10.0),
                        weight: FontWeight::MEDIUM,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_PRIMARY),
                ));

                row.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(2.0),
                    ..default()
                })
                .with_children(|btns| {
                    spawn_move_button(btns, category, -1, "^", can_up);
                    spawn_move_button(btns, category, 1, "v", can_down);
                });
            });
        }
    });
}

fn spawn_move_button(
    parent: &mut ChildSpawnerCommands<'_>,
    category: SubmoduleCategory,
    delta: i32,
    glyph: &'static str,
    enabled: bool,
) {
    parent
        .spawn((
            Button,
            Hovered::default(),
            PowerCategoryMoveButton { category, delta },
            Node {
                padding: UiRect::axes(Val::Px(4.0), Val::Px(0.5)),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(2.0)),
                ..default()
            },
            BackgroundColor(if enabled {
                hud_palette::BTN_IDLE_BG
            } else {
                Color::srgb(0.07, 0.09, 0.13)
            }),
            BorderColor::all(if enabled {
                hud_palette::BTN_IDLE_BORDER
            } else {
                Color::srgb(0.18, 0.22, 0.29)
            }),
            observe(
                move |_activate: On<Activate>,
                      ships: ShipPolicyQuery,
                      mut writer: MessageWriter<SetPowerPolicy>| {
                    let default_policy = ShipPowerPolicy::default();
                    let Some((ship_entity, policy_opt)) = ships.iter().next() else {
                        return;
                    };
                    let policy = policy_opt.unwrap_or(&default_policy);
                    if let Some(next_order) =
                        reorder_category(&policy.category_order, category, delta)
                    {
                        writer.write(SetPowerPolicy::SetCategoryOrder {
                            ship_entity,
                            category_order: next_order,
                        });
                    }
                },
            ),
        ))
        .with_children(|btn| {
            btn.spawn((
                Text::new(glyph),
                TextFont {
                    font_size: FontSize::Px(9.5),
                    weight: FontWeight::BOLD,
                    ..default()
                },
                TextColor(if enabled {
                    hud_palette::TEXT_PRIMARY
                } else {
                    Color::srgb(0.42, 0.48, 0.56)
                }),
            ));
        });
}

pub(crate) fn populate_submodule_rows(
    commands: &mut Commands,
    container_ent: Entity,
    grid: &ShipInteriorGrid,
    policy: &ShipPowerPolicy,
    subs: &[(PersistentId, &Submodule)],
) {
    commands.entity(container_ent).despawn_children();
    commands.entity(container_ent).with_children(|list| {
        for &(sub_pid, sub) in subs {
            let state = submodule_power_state(grid, sub);
            let badge = submodule_power_badge_spec(state);
            let is_reactor = sub.category == SubmoduleCategory::Reactor;
            let ov = policy.submodule_overrides.get(&sub_pid).copied();

            list.spawn((
                PowerSubmoduleRow {
                    submodule_id: sub_pid,
                },
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: Val::Px(4.0),
                    padding: UiRect::axes(Val::Px(5.0), Val::Px(2.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(3.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.08, 0.11, 0.16, 0.94)),
                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
            ))
            .with_children(|row| {
                // Status badge + name/MW.
                row.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(4.0),
                    flex_grow: 1.0,
                    ..default()
                })
                .with_children(|left| {
                    left.spawn((
                        PowerSubmoduleBadge {
                            submodule_id: sub_pid,
                        },
                        Node {
                            padding: UiRect::axes(Val::Px(4.0), Val::Px(1.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(2.0)),
                            min_width: Val::Px(84.0),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(badge.bg_color),
                        BorderColor::all(badge.border_color),
                    ))
                    .with_children(|b| {
                        b.spawn((
                            PowerSubmoduleBadgeText {
                                submodule_id: sub_pid,
                            },
                            Text::new(format!("{} {}", badge.icon, badge.tag)),
                            TextFont {
                                font_size: FontSize::Px(9.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });

                    left.spawn((
                        PowerSubmoduleLabelText {
                            submodule_id: sub_pid,
                        },
                        Text::new(format_submodule_row_label(sub)),
                        TextFont {
                            font_size: FontSize::Px(9.5),
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                    ));
                });

                // Controls: breaker toggle + priority override cycle.
                row.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(3.0),
                    ..default()
                })
                .with_children(|ctrl| {
                    ctrl.spawn((
                        Button,
                        Hovered::default(),
                        PowerSubmoduleBreakerButton {
                            submodule_id: sub_pid,
                        },
                        Node {
                            padding: UiRect::axes(Val::Px(5.0), Val::Px(1.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(2.0)),
                            min_width: Val::Px(36.0),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(if sub.active {
                            power_palette::STATE_ON_BG
                        } else {
                            power_palette::STATE_OFF_BG
                        }),
                        BorderColor::all(if sub.active {
                            power_palette::STATE_ON_BORDER
                        } else {
                            power_palette::STATE_OFF_BORDER
                        }),
                        observe(
                            move |_activate: On<Activate>,
                                  mut writer: MessageWriter<ToggleSubmodulePower>| {
                                writer.write(ToggleSubmodulePower::Toggle {
                                    submodule_id: sub_pid,
                                });
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            PowerSubmoduleBreakerText {
                                submodule_id: sub_pid,
                            },
                            Text::new(if sub.active { "ON" } else { "OFF" }),
                            TextFont {
                                font_size: FontSize::Px(9.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });

                    if !is_reactor {
                        ctrl.spawn((
                            Button,
                            Hovered::default(),
                            PowerSubmoduleOverrideButton {
                                submodule_id: sub_pid,
                            },
                            Node {
                                padding: UiRect::axes(Val::Px(5.0), Val::Px(1.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                border_radius: BorderRadius::all(Val::Px(2.0)),
                                min_width: Val::Px(42.0),
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            BackgroundColor(if ov.is_some() {
                                power_palette::OVERRIDE_ACTIVE_BG
                            } else {
                                hud_palette::BTN_IDLE_BG
                            }),
                            BorderColor::all(if ov.is_some() {
                                power_palette::OVERRIDE_ACTIVE_BORDER
                            } else {
                                hud_palette::BTN_IDLE_BORDER
                            }),
                            observe(
                                move |_activate: On<Activate>,
                                      ships: Query<
                                    (Entity, &PersistentId, Option<&ShipPowerPolicy>),
                                    With<ShipInteriorGrid>,
                                >,
                                      submodules: Query<(&PersistentId, &Submodule)>,
                                      mut writer: MessageWriter<SetPowerPolicy>| {
                                    let Some((_, sub)) =
                                        submodules.iter().find(|(pid, _)| **pid == sub_pid)
                                    else {
                                        return;
                                    };
                                    let Some((ship_entity, _, policy_opt)) =
                                        ships.iter().find(|(_, pid, _)| **pid == sub.ship_id)
                                    else {
                                        return;
                                    };
                                    let current = policy_opt
                                        .and_then(|p| p.submodule_overrides.get(&sub_pid).copied());
                                    let next = next_power_priority_override(current);
                                    writer.write(SetPowerPolicy::SetSubmoduleOverride {
                                        ship_entity,
                                        submodule_id: sub_pid,
                                        priority: next,
                                    });
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn((
                                PowerSubmoduleOverrideText {
                                    submodule_id: sub_pid,
                                },
                                Text::new(power_priority_override_label(ov)),
                                TextFont {
                                    font_size: FontSize::Px(9.0),
                                    weight: FontWeight::BOLD,
                                    ..default()
                                },
                                TextColor(hud_palette::TEXT_PRIMARY),
                            ));
                        });
                    }
                });
            });
        }
    });
}

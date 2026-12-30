//! Toggleable, compact RTwP Power Distribution & Diversion HUD panel.
//!
//! Strictly decoupled from simulation mutation: reads authoritative
//! `ShipInteriorGrid`, `ShipPowerPolicy`, and `Submodule` components immutably
//! and emits only `SetPowerPolicy` and `ToggleSubmodulePower` command messages
//! for `SimPlugin` to apply (`ADR-002`).

use crate::components::{
    DEFAULT_POWER_CATEGORY_ORDER, GridPos, GridSize, PersistentId, PowerPolicyPreset,
    PowerPriorityOverride, ShipInteriorGrid, ShipPowerPolicy, Submodule, SubmoduleCategory,
};
use crate::systems::{
    PowerBudgetSummary, SetPowerPolicy, SubmodulePowerState, ToggleSubmodulePower,
    recompute_ship_power_budget, submodule_power_state,
};
use crate::ui::hud::hud_palette;
use crate::ui::pause_menu::PauseMenuState;
use crate::ui::tile_picker::HudInputBlocker;
use bevy::input::mouse::MouseWheel;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Overflow, Pressed, ScrollPosition};
use bevy::ui_widgets::{Activate, Button, observe};
use std::collections::HashSet;

const POWER_LOAD_RATIO_WARN: f32 = 0.85;
const POWER_EPSILON_MW: f32 = 1e-4;
const SCROLL_PX_PER_LINE: f32 = 24.0;

/// Colorblind-safe Okabe-Ito-inspired palette for power telemetry & submodule states.
///
/// Every color is paired with a distinct ASCII glyph and text tag (never color alone).
pub mod power_palette {
    use bevy::prelude::Color;

    pub const SURPLUS_BG: Color = Color::srgb(0.00, 0.36, 0.27);
    pub const SURPLUS_BORDER: Color = Color::srgb(0.00, 0.62, 0.45); // Teal #009E73

    pub const HIGH_LOAD_BG: Color = Color::srgb(0.55, 0.38, 0.00);
    pub const HIGH_LOAD_BORDER: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const DEFICIT_BG: Color = Color::srgb(0.68, 0.24, 0.00); // Vermilion #D55E00
    pub const DEFICIT_BORDER: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const OFFLINE_BG: Color = Color::srgb(0.14, 0.17, 0.22);
    pub const OFFLINE_BORDER: Color = Color::srgb(0.42, 0.48, 0.56);

    pub const STATE_ON_BG: Color = Color::srgb(0.00, 0.40, 0.30);
    pub const STATE_ON_BORDER: Color = Color::srgb(0.00, 0.62, 0.45); // Teal #009E73

    pub const STATE_OFF_BG: Color = Color::srgb(0.14, 0.17, 0.22);
    pub const STATE_OFF_BORDER: Color = Color::srgb(0.44, 0.50, 0.58);

    pub const STATE_SHED_BG: Color = Color::srgb(0.64, 0.24, 0.00); // Vermilion #D55E00
    pub const STATE_SHED_BORDER: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const STATE_DISCONNECTED_BG: Color = Color::srgb(0.54, 0.32, 0.00);
    pub const STATE_DISCONNECTED_BORDER: Color = Color::srgb(0.90, 0.62, 0.00); // Orange #E69F00

    pub const STATE_DESTROYED_BG: Color = Color::srgb(0.46, 0.12, 0.30);
    pub const STATE_DESTROYED_BORDER: Color = Color::srgb(0.80, 0.47, 0.65); // Reddish-purple #CC79A7

    pub const PRESET_ACTIVE_BG: Color = Color::srgb(0.11, 0.42, 0.62);
    pub const PRESET_ACTIVE_BORDER: Color = Color::srgb(0.34, 0.71, 0.91); // Sky blue #56B4E9

    pub const OVERRIDE_ACTIVE_BG: Color = Color::srgb(0.44, 0.32, 0.00);
    pub const OVERRIDE_ACTIVE_BORDER: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442
}

/// Macro power presets surfaced as one-click crisis buttons in the panel.
pub const POWER_PRESET_OPTIONS: [PowerPolicyPreset; 4] = [
    PowerPolicyPreset::Balanced,
    PowerPolicyPreset::Combat,
    PowerPolicyPreset::Escape,
    PowerPolicyPreset::EmergencyLifeSupport,
];

/// Presentation-only state for the toggleable Power Distribution HUD panel.
///
/// Starts collapsed (`expanded: false`) to keep the tactical viewport uncluttered at launch.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PowerPanelState {
    pub expanded: bool,
}

/// Pure, testable visual specification for the live header MW telemetry badge.
#[derive(Debug, Clone, PartialEq)]
pub struct PowerTelemetryHeaderSpec {
    pub glyph: &'static str,
    pub state_label: &'static str,
    pub summary_text: String,
    pub bg_color: Color,
    pub border_color: Color,
}

/// Pure, testable non-color-only badge specification for a `SubmodulePowerState`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubmodulePowerBadgeSpec {
    pub icon: &'static str,
    pub tag: &'static str,
    pub bg_color: Color,
    pub border_color: Color,
}

/// Derives the Okabe-Ito-safe telemetry header spec from a `PowerBudgetSummary`.
pub fn power_telemetry_header_spec(summary: &PowerBudgetSummary) -> PowerTelemetryHeaderSpec {
    let supply = if summary.total_supply_mw.is_finite() {
        summary.total_supply_mw.max(0.0)
    } else {
        0.0
    };
    let demand = if summary.total_demand_mw.is_finite() {
        summary.total_demand_mw.max(0.0)
    } else {
        0.0
    };
    let shed_count = summary.shed_submodules.len();

    let (glyph, state_label, bg_color, border_color) =
        if supply <= POWER_EPSILON_MW && demand > POWER_EPSILON_MW {
            (
                "[!]",
                "BLACKOUT",
                power_palette::DEFICIT_BG,
                power_palette::DEFICIT_BORDER,
            )
        } else if shed_count > 0 || demand > supply + POWER_EPSILON_MW {
            (
                "[!]",
                "DEFICIT",
                power_palette::DEFICIT_BG,
                power_palette::DEFICIT_BORDER,
            )
        } else if supply <= POWER_EPSILON_MW && demand <= POWER_EPSILON_MW {
            (
                "[-]",
                "OFFLINE",
                power_palette::OFFLINE_BG,
                power_palette::OFFLINE_BORDER,
            )
        } else if demand > supply * POWER_LOAD_RATIO_WARN {
            (
                "[~]",
                "HIGH LOAD",
                power_palette::HIGH_LOAD_BG,
                power_palette::HIGH_LOAD_BORDER,
            )
        } else {
            (
                "[+]",
                "SURPLUS",
                power_palette::SURPLUS_BG,
                power_palette::SURPLUS_BORDER,
            )
        };

    let mut summary_text = format!("{glyph} {state_label} | SUP {supply:.1} / DEM {demand:.1} MW");
    if shed_count > 0 {
        summary_text.push_str(&format!(" | SHED:{shed_count}"));
    }
    if summary.island_count > 1 {
        summary_text.push_str(&format!(" | ISL:{}", summary.island_count));
    }

    PowerTelemetryHeaderSpec {
        glyph,
        state_label,
        summary_text,
        bg_color,
        border_color,
    }
}

/// Derives the non-color-only status badge (`icon` + `tag` + Okabe-Ito colors) for `state`.
pub const fn submodule_power_badge_spec(state: SubmodulePowerState) -> SubmodulePowerBadgeSpec {
    match state {
        SubmodulePowerState::Powered => SubmodulePowerBadgeSpec {
            icon: "[+]",
            tag: "ON",
            bg_color: power_palette::STATE_ON_BG,
            border_color: power_palette::STATE_ON_BORDER,
        },
        SubmodulePowerState::ManualOff => SubmodulePowerBadgeSpec {
            icon: "[-]",
            tag: "OFF",
            bg_color: power_palette::STATE_OFF_BG,
            border_color: power_palette::STATE_OFF_BORDER,
        },
        SubmodulePowerState::LoadShed => SubmodulePowerBadgeSpec {
            icon: "[!]",
            tag: "SHED",
            bg_color: power_palette::STATE_SHED_BG,
            border_color: power_palette::STATE_SHED_BORDER,
        },
        SubmodulePowerState::Disconnected => SubmodulePowerBadgeSpec {
            icon: "[X]",
            tag: "NO CONDUIT",
            bg_color: power_palette::STATE_DISCONNECTED_BG,
            border_color: power_palette::STATE_DISCONNECTED_BORDER,
        },
        SubmodulePowerState::Destroyed => SubmodulePowerBadgeSpec {
            icon: "[#]",
            tag: "DMG",
            bg_color: power_palette::STATE_DESTROYED_BG,
            border_color: power_palette::STATE_DESTROYED_BORDER,
        },
    }
}

/// Returns the readable display label for a `PowerPolicyPreset`.
pub const fn power_preset_label(preset: PowerPolicyPreset) -> &'static str {
    match preset {
        PowerPolicyPreset::Balanced => "Balanced",
        PowerPolicyPreset::Combat => "Combat",
        PowerPolicyPreset::Escape => "Escape",
        PowerPolicyPreset::EmergencyLifeSupport => "Life Sup",
        PowerPolicyPreset::Custom => "Custom",
    }
}

/// Returns a concise category name for the priority reorder list.
pub const fn power_category_label(category: SubmoduleCategory) -> &'static str {
    match category {
        SubmoduleCategory::Reactor => "Reactor",
        SubmoduleCategory::LifeSupport => "Life Sup",
        SubmoduleCategory::Medbay => "Medbay",
        SubmoduleCategory::Helm => "Helm",
        SubmoduleCategory::FireControl => "Fire Ctrl",
        SubmoduleCategory::Thruster => "Thruster",
        SubmoduleCategory::Shield => "Shield",
        SubmoduleCategory::Weapon => "Weapon",
        SubmoduleCategory::CargoBay => "Cargo",
        SubmoduleCategory::BusAdapter => "Bus Adpt",
        SubmoduleCategory::JumpDrive => "Jump Drv",
    }
}

/// Returns the button label for a per-submodule priority override (`None` = category default).
pub const fn power_priority_override_label(
    priority: Option<PowerPriorityOverride>,
) -> &'static str {
    match priority {
        None => "AUTO",
        Some(PowerPriorityOverride::Critical) => "CRIT",
        Some(PowerPriorityOverride::High) => "HIGH",
        Some(PowerPriorityOverride::Normal) => "NORM",
        Some(PowerPriorityOverride::Low) => "LOW",
    }
}

/// Cycles a per-submodule priority override: `Auto -> Critical -> High -> Normal -> Low -> Auto`.
pub const fn next_power_priority_override(
    current: Option<PowerPriorityOverride>,
) -> Option<PowerPriorityOverride> {
    match current {
        None => Some(PowerPriorityOverride::Critical),
        Some(PowerPriorityOverride::Critical) => Some(PowerPriorityOverride::High),
        Some(PowerPriorityOverride::High) => Some(PowerPriorityOverride::Normal),
        Some(PowerPriorityOverride::Normal) => Some(PowerPriorityOverride::Low),
        Some(PowerPriorityOverride::Low) => None,
    }
}

/// Formats a submodule's MW output (`+MW` for reactors) or draw (`-MW` / `0.0 MW`).
pub fn format_submodule_mw(sub: &Submodule) -> String {
    if sub.category == SubmoduleCategory::Reactor {
        let out = if sub.power_output_mw.is_finite() {
            sub.power_output_mw.max(0.0)
        } else {
            0.0
        };
        format!("+{out:.1} MW")
    } else {
        let draw = if sub.power_draw_mw.is_finite() {
            sub.power_draw_mw.max(0.0)
        } else {
            0.0
        };
        if draw > 0.0 {
            format!("-{draw:.1} MW")
        } else {
            "0.0 MW".to_string()
        }
    }
}

/// Normalizes a category priority ordering by deduplicating and appending any missing defaults.
pub fn normalize_category_order(current_order: &[SubmoduleCategory]) -> Vec<SubmoduleCategory> {
    let mut normalized = Vec::with_capacity(DEFAULT_POWER_CATEGORY_ORDER.len());
    for &cat in current_order {
        if !normalized.contains(&cat) {
            normalized.push(cat);
        }
    }
    for &cat in &DEFAULT_POWER_CATEGORY_ORDER {
        if !normalized.contains(&cat) {
            normalized.push(cat);
        }
    }
    normalized
}

/// Returns the consumer categories in priority order (excluding `Reactor`, which supplies power).
pub fn consumer_category_order(current_order: &[SubmoduleCategory]) -> Vec<SubmoduleCategory> {
    normalize_category_order(current_order)
        .into_iter()
        .filter(|&cat| cat != SubmoduleCategory::Reactor)
        .collect()
}

/// Moves `category` up (`delta < 0`) or down (`delta > 0`) within the normalized priority list.
///
/// Returns `None` if `category` is `Reactor` or already at the boundary in that direction.
pub fn reorder_category(
    current_order: &[SubmoduleCategory],
    category: SubmoduleCategory,
    delta: i32,
) -> Option<Vec<SubmoduleCategory>> {
    if delta == 0 || category == SubmoduleCategory::Reactor {
        return None;
    }
    let mut consumers = consumer_category_order(current_order);
    let idx = consumers.iter().position(|&c| c == category)?;
    let target = if delta < 0 {
        idx.checked_sub(1)?
    } else {
        let next = idx.checked_add(1)?;
        if next >= consumers.len() {
            return None;
        }
        next
    };
    consumers.swap(idx, target);
    consumers.push(SubmoduleCategory::Reactor);
    Some(consumers)
}

/// Computes read-only MW telemetry without mutating simulation components or duplicating
/// load-shedding logic by running `recompute_ship_power_budget` on a local clone.
pub fn compute_power_telemetry(
    grid: &ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    policy: &ShipPowerPolicy,
    submodules: &[(PersistentId, &Submodule)],
) -> PowerBudgetSummary {
    let Some(ship_pid) = ship_pid else {
        return PowerBudgetSummary::default();
    };
    let mut grid_clone = grid.clone();
    let mut sub_clones: Vec<(PersistentId, Submodule)> = submodules
        .iter()
        .filter(|(_, sub)| sub.ship_id == ship_pid)
        .map(|(pid, sub)| (*pid, (*sub).clone()))
        .collect();
    sub_clones.sort_by_key(|(pid, _)| pid.0);

    let mut sub_refs: Vec<(PersistentId, &mut Submodule)> = sub_clones
        .iter_mut()
        .map(|(pid, sub)| (*pid, sub))
        .collect();
    recompute_ship_power_budget(&mut grid_clone, Some(ship_pid), policy, &mut sub_refs)
}

/// Returns `true` when bare `P` (without Shift/Ctrl/Alt/Super modifiers) toggles the panel.
///
/// Explicitly ignores `Shift+P` (`DevHazardAction::ToggleConduit`) and any input while the
/// modal `ESC` pause menu is open.
pub fn should_toggle_power_panel(keys: &ButtonInput<KeyCode>, pause_open: bool) -> bool {
    if pause_open || !keys.just_pressed(KeyCode::KeyP) {
        return false;
    }
    let modifier_held = keys.pressed(KeyCode::ShiftLeft)
        || keys.pressed(KeyCode::ShiftRight)
        || keys.pressed(KeyCode::ControlLeft)
        || keys.pressed(KeyCode::ControlRight)
        || keys.pressed(KeyCode::AltLeft)
        || keys.pressed(KeyCode::AltRight)
        || keys.pressed(KeyCode::SuperLeft)
        || keys.pressed(KeyCode::SuperRight);
    !modifier_held
}

fn preset_button_text(preset: PowerPolicyPreset, active: bool) -> String {
    let label = power_preset_label(preset);
    if active {
        format!("* {label}")
    } else {
        label.to_string()
    }
}

fn toggle_button_text(expanded: bool) -> &'static str {
    if expanded {
        "[v] PWR [P]"
    } else {
        "[>] PWR [P]"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SubmoduleTelemetryKey {
    pid: PersistentId,
    ship_id: PersistentId,
    category: SubmoduleCategory,
    grid_pos: GridPos,
    footprint: GridSize,
    active: bool,
    intact: bool,
    power_output_bits: u32,
    power_draw_bits: u32,
}

impl SubmoduleTelemetryKey {
    fn from_submodule(pid: PersistentId, sub: &Submodule) -> Self {
        let out = if sub.power_output_mw.is_finite() {
            sub.power_output_mw.max(0.0)
        } else {
            0.0
        };
        let draw = if sub.power_draw_mw.is_finite() {
            sub.power_draw_mw.max(0.0)
        } else {
            0.0
        };
        Self {
            pid,
            ship_id: sub.ship_id,
            category: sub.category,
            grid_pos: sub.grid_pos,
            footprint: sub.footprint,
            active: sub.active,
            intact: sub.health.is_finite() && sub.health > 0.0,
            power_output_bits: if out == 0.0 { 0.0_f32 } else { out }.to_bits(),
            power_draw_bits: if draw == 0.0 { 0.0_f32 } else { draw }.to_bits(),
        }
    }
}

fn fill_conduit_bits(grid: &ShipInteriorGrid, out: &mut Vec<u64>) {
    let words = grid.tiles.len().div_ceil(64);
    out.clear();
    out.resize(words, 0);
    for (idx, tile) in grid.tiles.iter().enumerate() {
        if tile.conduit_intact {
            out[idx / 64] |= 1_u64 << (idx % 64);
        }
    }
}

fn conduit_bits_match(grid: &ShipInteriorGrid, cached: &[u64]) -> bool {
    if grid.tiles.len().div_ceil(64) != cached.len() {
        return false;
    }
    for (word_idx, chunk) in grid.tiles.chunks(64).enumerate() {
        let mut word = 0_u64;
        for (bit_idx, tile) in chunk.iter().enumerate() {
            if tile.conduit_intact {
                word |= 1_u64 << bit_idx;
            }
        }
        if word != cached[word_idx] {
            return false;
        }
    }
    true
}

/// Internal cache avoiding per-frame BFS allocations when power topology inputs are unchanged.
#[derive(Default)]
pub struct PowerTelemetryCache {
    initialized: bool,
    ship_entity: Option<Entity>,
    ship_pid: Option<PersistentId>,
    grid_dims: (u16, u16, usize),
    conduit_bits: Vec<u64>,
    policy: ShipPowerPolicy,
    sub_keys: Vec<SubmoduleTelemetryKey>,
    summary: PowerBudgetSummary,
    scratch_sub_keys: Vec<SubmoduleTelemetryKey>,
    scratch_policy_removed: HashSet<Entity>,
}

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
    let initial_summary = PowerBudgetSummary::default();
    let header_spec = power_telemetry_header_spec(&initial_summary);

    commands
        .spawn((
            PowerPanelRoot,
            HudInputBlocker,
            Hovered::default(),
            FocusPolicy::Block,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(134.0),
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
                // Macro preset bar.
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
                                            border: UiRect::all(Val::Px(if is_active {
                                                2.0
                                            } else {
                                                1.0
                                            })),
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
                            Text::new("[BAL]"),
                            TextFont {
                                font_size: FontSize::Px(10.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_MUTED),
                        ));
                    });

                // Two-column body: Category Priority (left) + Submodules Scroll List (right).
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
                                                        writer.write(
                                                            SetPowerPolicy::ClearOverrides {
                                                                ship_entity,
                                                            },
                                                        );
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
            });
        });
}

fn populate_category_rows(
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

type ShipEntityWithPolicyFilter = (With<ShipInteriorGrid>, With<PersistentId>);
type ShipPolicyQuery<'w, 's> =
    Query<'w, 's, (Entity, Option<&'static ShipPowerPolicy>), ShipEntityWithPolicyFilter>;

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

fn populate_submodule_rows(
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
            let mw_str = format_submodule_mw(sub);
            let is_reactor = sub.category == SubmoduleCategory::Reactor;
            let ov = policy.submodule_overrides.get(&sub_pid).copied();
            let short_name: String = sub.display_name.chars().take(15).collect();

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
                        Text::new(format!("{short_name} {mw_str}")),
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

/// Handles bare `P` toggle hotkey and mouse-wheel scrolling over the submodule list.
pub fn power_panel_input_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel_messages: MessageReader<MouseWheel>,
    pause_menu: Option<Res<PauseMenuState>>,
    mut state: ResMut<PowerPanelState>,
    mut scroll_q: Query<(&Hovered, &mut ScrollPosition), With<PowerSubmodulesScrollBody>>,
) {
    let pause_open = pause_menu.as_deref().is_some_and(|s| s.is_open());
    if pause_open {
        // Drain wheel messages so buffered scroll doesn't jump after closing the pause menu.
        for _ in wheel_messages.read() {}
        return;
    }

    if should_toggle_power_panel(&keys, pause_open) {
        state.expanded = !state.expanded;
    }

    let mut wheel_delta_y = 0.0_f32;
    for msg in wheel_messages.read() {
        wheel_delta_y += match msg.unit {
            bevy::input::mouse::MouseScrollUnit::Line => msg.y * SCROLL_PX_PER_LINE,
            bevy::input::mouse::MouseScrollUnit::Pixel => msg.y,
        };
    }

    if state.expanded && wheel_delta_y != 0.0 {
        for (hovered, mut scroll_pos) in &mut scroll_q {
            if hovered.get() {
                scroll_pos.y = (scroll_pos.y - wheel_delta_y).max(0.0);
            }
        }
    }
}

/// Bundled UI queries for `sync_power_panel_system`.
#[allow(clippy::type_complexity)]
#[derive(bevy::ecs::system::SystemParam)]
pub struct PowerPanelHudQueries<'w, 's> {
    pub toggle_text_q: Query<'w, 's, &'static mut Text, With<PowerPanelToggleText>>,
    pub drawer_q: Query<'w, 's, &'static mut Node, With<PowerPanelDrawer>>,
    pub telemetry_badge_q: Query<
        'w,
        's,
        (&'static mut BackgroundColor, &'static mut BorderColor),
        (
            With<PowerTelemetryBadge>,
            Without<PowerPresetButton>,
            Without<ClearPowerOverridesButton>,
            Without<PowerSubmoduleBadge>,
            Without<PowerSubmoduleBreakerButton>,
            Without<PowerSubmoduleOverrideButton>,
        ),
    >,
    pub telemetry_text_q: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<PowerTelemetryText>,
            Without<PowerPanelToggleText>,
            Without<PowerPresetBadgeText>,
            Without<PowerPresetButtonText>,
            Without<ClearPowerOverridesText>,
            Without<PowerSubmoduleBadgeText>,
            Without<PowerSubmoduleLabelText>,
            Without<PowerSubmoduleBreakerText>,
            Without<PowerSubmoduleOverrideText>,
        ),
    >,
    pub preset_badge_text_q: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<PowerPresetBadgeText>,
            Without<PowerPanelToggleText>,
            Without<PowerTelemetryText>,
            Without<PowerPresetButtonText>,
            Without<ClearPowerOverridesText>,
            Without<PowerSubmoduleBadgeText>,
            Without<PowerSubmoduleLabelText>,
            Without<PowerSubmoduleBreakerText>,
            Without<PowerSubmoduleOverrideText>,
        ),
    >,
    pub preset_btn_q: Query<
        'w,
        's,
        (
            &'static PowerPresetButton,
            &'static Hovered,
            Has<Pressed>,
            &'static mut Node,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        (
            Without<PowerPanelDrawer>,
            Without<PowerTelemetryBadge>,
            Without<ClearPowerOverridesButton>,
            Without<PowerSubmoduleBadge>,
            Without<PowerSubmoduleBreakerButton>,
            Without<PowerSubmoduleOverrideButton>,
        ),
    >,
    pub preset_btn_text_q: Query<
        'w,
        's,
        (
            &'static PowerPresetButtonText,
            &'static mut Text,
            &'static mut TextFont,
        ),
        (
            Without<PowerPanelToggleText>,
            Without<PowerTelemetryText>,
            Without<PowerPresetBadgeText>,
            Without<ClearPowerOverridesText>,
            Without<PowerSubmoduleBadgeText>,
            Without<PowerSubmoduleLabelText>,
            Without<PowerSubmoduleBreakerText>,
            Without<PowerSubmoduleOverrideText>,
        ),
    >,
    pub clear_btn_q: Query<
        'w,
        's,
        (
            &'static Hovered,
            Has<Pressed>,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        (
            With<ClearPowerOverridesButton>,
            Without<PowerTelemetryBadge>,
            Without<PowerPresetButton>,
            Without<PowerSubmoduleBadge>,
            Without<PowerSubmoduleBreakerButton>,
            Without<PowerSubmoduleOverrideButton>,
        ),
    >,
    pub clear_text_q: Query<
        'w,
        's,
        (&'static mut Text, &'static mut TextColor),
        (
            With<ClearPowerOverridesText>,
            Without<PowerPanelToggleText>,
            Without<PowerTelemetryText>,
            Without<PowerPresetBadgeText>,
            Without<PowerPresetButtonText>,
            Without<PowerSubmoduleBadgeText>,
            Without<PowerSubmoduleLabelText>,
            Without<PowerSubmoduleBreakerText>,
            Without<PowerSubmoduleOverrideText>,
        ),
    >,
    pub categories_container_q: Query<'w, 's, (Entity, &'static mut PowerCategoriesContainer)>,
    pub submodules_container_q: Query<'w, 's, (Entity, &'static mut PowerSubmodulesContainer)>,
    pub sub_badge_q: Query<
        'w,
        's,
        (
            &'static PowerSubmoduleBadge,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        (
            Without<PowerTelemetryBadge>,
            Without<PowerPresetButton>,
            Without<ClearPowerOverridesButton>,
            Without<PowerSubmoduleBreakerButton>,
            Without<PowerSubmoduleOverrideButton>,
        ),
    >,
    pub sub_badge_text_q: Query<
        'w,
        's,
        (&'static PowerSubmoduleBadgeText, &'static mut Text),
        (
            Without<PowerPanelToggleText>,
            Without<PowerTelemetryText>,
            Without<PowerPresetBadgeText>,
            Without<PowerPresetButtonText>,
            Without<ClearPowerOverridesText>,
            Without<PowerSubmoduleLabelText>,
            Without<PowerSubmoduleBreakerText>,
            Without<PowerSubmoduleOverrideText>,
        ),
    >,
    pub sub_label_text_q: Query<
        'w,
        's,
        (&'static PowerSubmoduleLabelText, &'static mut Text),
        (
            Without<PowerPanelToggleText>,
            Without<PowerTelemetryText>,
            Without<PowerPresetBadgeText>,
            Without<PowerPresetButtonText>,
            Without<ClearPowerOverridesText>,
            Without<PowerSubmoduleBadgeText>,
            Without<PowerSubmoduleBreakerText>,
            Without<PowerSubmoduleOverrideText>,
        ),
    >,
    pub sub_breaker_q: Query<
        'w,
        's,
        (
            &'static PowerSubmoduleBreakerButton,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        (
            Without<PowerTelemetryBadge>,
            Without<PowerPresetButton>,
            Without<ClearPowerOverridesButton>,
            Without<PowerSubmoduleBadge>,
            Without<PowerSubmoduleOverrideButton>,
        ),
    >,
    pub sub_breaker_text_q: Query<
        'w,
        's,
        (&'static PowerSubmoduleBreakerText, &'static mut Text),
        (
            Without<PowerPanelToggleText>,
            Without<PowerTelemetryText>,
            Without<PowerPresetBadgeText>,
            Without<PowerPresetButtonText>,
            Without<ClearPowerOverridesText>,
            Without<PowerSubmoduleBadgeText>,
            Without<PowerSubmoduleLabelText>,
            Without<PowerSubmoduleOverrideText>,
        ),
    >,
    pub sub_override_q: Query<
        'w,
        's,
        (
            &'static PowerSubmoduleOverrideButton,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        (
            Without<PowerTelemetryBadge>,
            Without<PowerPresetButton>,
            Without<ClearPowerOverridesButton>,
            Without<PowerSubmoduleBadge>,
            Without<PowerSubmoduleBreakerButton>,
        ),
    >,
    pub sub_override_text_q: Query<
        'w,
        's,
        (&'static PowerSubmoduleOverrideText, &'static mut Text),
        (
            Without<PowerPanelToggleText>,
            Without<PowerTelemetryText>,
            Without<PowerPresetBadgeText>,
            Without<PowerPresetButtonText>,
            Without<ClearPowerOverridesText>,
            Without<PowerSubmoduleBadgeText>,
            Without<PowerSubmoduleLabelText>,
            Without<PowerSubmoduleBreakerText>,
        ),
    >,
}

/// Synchronizes the Power Distribution HUD panel from read-only ship, policy, and submodule state.
///
/// Recomputes MW telemetry via `compute_power_telemetry` only when topology inputs change,
/// avoiding BFS allocations on steady frames.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_power_panel_system(
    mut commands: Commands,
    state: Res<PowerPanelState>,
    ships: Query<(
        Entity,
        Ref<PersistentId>,
        Ref<ShipInteriorGrid>,
        Option<Ref<ShipPowerPolicy>>,
    )>,
    submodules: Query<(Ref<PersistentId>, Ref<Submodule>)>,
    mut removed_submodules: RemovedComponents<Submodule>,
    mut removed_policies: RemovedComponents<ShipPowerPolicy>,
    mut cache: Local<PowerTelemetryCache>,
    mut hq: PowerPanelHudQueries,
) {
    let cache = &mut *cache;
    let any_sub_removed = removed_submodules.read().count() > 0;
    cache.scratch_policy_removed.clear();
    cache.scratch_policy_removed.extend(removed_policies.read());

    let toggle_label = toggle_button_text(state.expanded);
    for mut text in &mut hq.toggle_text_q {
        if text.0 != toggle_label {
            text.0 = toggle_label.to_string();
        }
    }

    let target_display = if state.expanded {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in &mut hq.drawer_q {
        if node.display != target_display {
            node.display = target_display;
        }
    }

    let default_policy = ShipPowerPolicy::default();
    let Some((ship_entity, ship_pid_ref, grid_ref, policy_opt)) = ships.iter().next() else {
        let offline = power_telemetry_header_spec(&PowerBudgetSummary::default());
        for (mut bg, mut border) in &mut hq.telemetry_badge_q {
            bg.0 = offline.bg_color;
            *border = BorderColor::all(offline.border_color);
        }
        for mut text in &mut hq.telemetry_text_q {
            if text.0 != offline.summary_text {
                text.0 = offline.summary_text.clone();
            }
        }
        return;
    };

    let ship_pid = *ship_pid_ref;
    let policy = policy_opt.as_deref().unwrap_or(&default_policy);

    let any_sub_changed = any_sub_removed
        || submodules
            .iter()
            .any(|(pid, sub)| pid.is_changed() || sub.is_changed());

    let ship_changed = !cache.initialized
        || cache.ship_entity != Some(ship_entity)
        || cache.ship_pid != Some(ship_pid);
    let grid_dirty = ship_changed
        || (grid_ref.is_changed()
            && ((grid_ref.width, grid_ref.height, grid_ref.tiles.len()) != cache.grid_dims
                || !conduit_bits_match(&grid_ref, &cache.conduit_bits)));
    let policy_dirty = ship_changed
        || match &policy_opt {
            Some(p) => p.is_changed() && **p != cache.policy,
            None => {
                cache.scratch_policy_removed.contains(&ship_entity)
                    && cache.policy != default_policy
            }
        };

    let mut ship_subs: Vec<(PersistentId, &Submodule)> = Vec::new();
    let subs_dirty = if any_sub_changed || ship_changed {
        cache.scratch_sub_keys.clear();
        for (pid, sub) in &submodules {
            if sub.ship_id == ship_pid {
                cache
                    .scratch_sub_keys
                    .push(SubmoduleTelemetryKey::from_submodule(*pid, &sub));
                ship_subs.push((*pid, sub.into_inner()));
            }
        }
        cache
            .scratch_sub_keys
            .sort_unstable_by_key(|k| (k.pid.0, k.grid_pos.y(), k.grid_pos.x()));
        ship_subs.sort_by_key(|(pid, _)| pid.0);
        cache.scratch_sub_keys != cache.sub_keys
    } else {
        false
    };

    if ship_changed || grid_dirty || policy_dirty || subs_dirty {
        if ship_subs.is_empty() && !any_sub_changed && !ship_changed {
            for (pid, sub) in &submodules {
                if sub.ship_id == ship_pid {
                    ship_subs.push((*pid, sub.into_inner()));
                }
            }
            ship_subs.sort_by_key(|(pid, _)| pid.0);
        }
        cache.summary = compute_power_telemetry(&grid_ref, Some(ship_pid), policy, &ship_subs);
        cache.initialized = true;
        cache.ship_entity = Some(ship_entity);
        cache.ship_pid = Some(ship_pid);
        cache.grid_dims = (grid_ref.width, grid_ref.height, grid_ref.tiles.len());
        fill_conduit_bits(&grid_ref, &mut cache.conduit_bits);
        if cache.policy != *policy {
            cache.policy.clone_from(policy);
        }
        if any_sub_changed || ship_changed {
            cache.sub_keys.clear();
            cache.sub_keys.extend_from_slice(&cache.scratch_sub_keys);
        }
    }

    // Update always-visible live MW telemetry badge.
    let header_spec = power_telemetry_header_spec(&cache.summary);
    for (mut bg, mut border) in &mut hq.telemetry_badge_q {
        bg.0 = header_spec.bg_color;
        *border = BorderColor::all(header_spec.border_color);
    }
    for mut text in &mut hq.telemetry_text_q {
        if text.0 != header_spec.summary_text {
            text.0 = header_spec.summary_text.clone();
        }
    }

    if !state.expanded {
        return;
    }

    // Ensure ship_subs is populated for expanded drawer updates.
    if ship_subs.is_empty() {
        for (pid, sub) in &submodules {
            if sub.ship_id == ship_pid {
                ship_subs.push((*pid, sub.into_inner()));
            }
        }
        ship_subs.sort_by_key(|(pid, _)| pid.0);
    }

    // Update preset buttons & active indicator.
    let preset_tag = match policy.preset {
        PowerPolicyPreset::Balanced => "[BAL]",
        PowerPolicyPreset::Combat => "[CMB]",
        PowerPolicyPreset::Escape => "[ESC]",
        PowerPolicyPreset::EmergencyLifeSupport => "[ELS]",
        PowerPolicyPreset::Custom => "[CUSTOM]",
    };
    for mut text in &mut hq.preset_badge_text_q {
        if text.0 != preset_tag {
            text.0 = preset_tag.to_string();
        }
    }

    for (btn, hovered, pressed, mut node, mut bg, mut border) in &mut hq.preset_btn_q {
        let active = policy.preset == btn.preset;
        if active {
            bg.0 = power_palette::PRESET_ACTIVE_BG;
            *border = BorderColor::all(power_palette::PRESET_ACTIVE_BORDER);
            node.border = UiRect::all(Val::Px(2.0));
        } else if pressed {
            bg.0 = hud_palette::BTN_PRESSED_BG;
            *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
            node.border = UiRect::all(Val::Px(1.0));
        } else if hovered.get() {
            bg.0 = hud_palette::BTN_HOVER_BG;
            *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
            node.border = UiRect::all(Val::Px(1.0));
        } else {
            bg.0 = hud_palette::BTN_IDLE_BG;
            *border = BorderColor::all(hud_palette::BTN_IDLE_BORDER);
            node.border = UiRect::all(Val::Px(1.0));
        }
    }

    for (label, mut text, mut font) in &mut hq.preset_btn_text_q {
        let active = policy.preset == label.preset;
        let next = preset_button_text(label.preset, active);
        if text.0 != next {
            text.0 = next;
        }
        font.weight = if active {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
    }

    // Update Clear Overrides button.
    let override_count = policy.submodule_overrides.len();
    let clear_label = if override_count > 0 {
        format!("Clear Overrides ({override_count})")
    } else {
        "Clear Overrides".to_string()
    };
    for (hovered, pressed, mut bg, mut border) in &mut hq.clear_btn_q {
        if override_count > 0 {
            if pressed {
                bg.0 = hud_palette::BTN_PRESSED_BG;
                *border = BorderColor::all(power_palette::OVERRIDE_ACTIVE_BORDER);
            } else if hovered.get() {
                bg.0 = power_palette::HIGH_LOAD_BG;
                *border = BorderColor::all(power_palette::OVERRIDE_ACTIVE_BORDER);
            } else {
                bg.0 = power_palette::OVERRIDE_ACTIVE_BG;
                *border = BorderColor::all(power_palette::OVERRIDE_ACTIVE_BORDER);
            }
        } else {
            bg.0 = hud_palette::BTN_IDLE_BG;
            *border = BorderColor::all(hud_palette::BTN_IDLE_BORDER);
        }
    }
    for (mut text, mut color) in &mut hq.clear_text_q {
        if text.0 != clear_label {
            text.0 = clear_label.clone();
        }
        color.0 = if override_count > 0 {
            hud_palette::TEXT_PRIMARY
        } else {
            hud_palette::TEXT_MUTED
        };
    }

    // Rebuild category priority rows when order changes.
    let consumer_order = consumer_category_order(&policy.category_order);
    for (container_ent, mut container) in &mut hq.categories_container_q {
        if container.populated_order != consumer_order {
            container.populated_order = consumer_order.clone();
            populate_category_rows(&mut commands, container_ent, &consumer_order);
        }
    }

    // Rebuild submodule rows when ship or submodule list changes.
    let desired_pids: Vec<PersistentId> = ship_subs.iter().map(|(pid, _)| *pid).collect();
    for (container_ent, mut container) in &mut hq.submodules_container_q {
        if container.populated_ship != Some(ship_entity) || container.populated_pids != desired_pids
        {
            container.populated_ship = Some(ship_entity);
            container.populated_pids = desired_pids.clone();
            populate_submodule_rows(&mut commands, container_ent, &grid_ref, policy, &ship_subs);
        }
    }

    // Update live per-submodule badges, labels, breakers, and overrides.
    for (badge_m, mut bg, mut border) in &mut hq.sub_badge_q {
        if let Some((_, sub)) = ship_subs.iter().find(|(p, _)| *p == badge_m.submodule_id) {
            let spec = submodule_power_badge_spec(submodule_power_state(&grid_ref, sub));
            bg.0 = spec.bg_color;
            *border = BorderColor::all(spec.border_color);
        }
    }
    for (badge_t, mut text) in &mut hq.sub_badge_text_q {
        if let Some((_, sub)) = ship_subs.iter().find(|(p, _)| *p == badge_t.submodule_id) {
            let spec = submodule_power_badge_spec(submodule_power_state(&grid_ref, sub));
            let next = format!("{} {}", spec.icon, spec.tag);
            if text.0 != next {
                text.0 = next;
            }
        }
    }
    for (label_t, mut text) in &mut hq.sub_label_text_q {
        if let Some((_, sub)) = ship_subs.iter().find(|(p, _)| *p == label_t.submodule_id) {
            let short_name: String = sub.display_name.chars().take(15).collect();
            let next = format!("{short_name} {}", format_submodule_mw(sub));
            if text.0 != next {
                text.0 = next;
            }
        }
    }
    for (brk, mut bg, mut border) in &mut hq.sub_breaker_q {
        if let Some((_, sub)) = ship_subs.iter().find(|(p, _)| *p == brk.submodule_id) {
            if sub.active {
                bg.0 = power_palette::STATE_ON_BG;
                *border = BorderColor::all(power_palette::STATE_ON_BORDER);
            } else {
                bg.0 = power_palette::STATE_OFF_BG;
                *border = BorderColor::all(power_palette::STATE_OFF_BORDER);
            }
        }
    }
    for (brk_t, mut text) in &mut hq.sub_breaker_text_q {
        if let Some((_, sub)) = ship_subs.iter().find(|(p, _)| *p == brk_t.submodule_id) {
            let next = if sub.active { "ON" } else { "OFF" };
            if text.0 != next {
                text.0 = next.to_string();
            }
        }
    }
    for (ov_b, mut bg, mut border) in &mut hq.sub_override_q {
        let ov = policy.submodule_overrides.get(&ov_b.submodule_id).copied();
        if ov.is_some() {
            bg.0 = power_palette::OVERRIDE_ACTIVE_BG;
            *border = BorderColor::all(power_palette::OVERRIDE_ACTIVE_BORDER);
        } else {
            bg.0 = hud_palette::BTN_IDLE_BG;
            *border = BorderColor::all(hud_palette::BTN_IDLE_BORDER);
        }
    }
    for (ov_t, mut text) in &mut hq.sub_override_text_q {
        let ov = policy.submodule_overrides.get(&ov_t.submodule_id).copied();
        let next = power_priority_override_label(ov);
        if text.0 != next {
            text.0 = next.to_string();
        }
    }
}

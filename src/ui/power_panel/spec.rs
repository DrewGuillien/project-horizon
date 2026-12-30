//! Pure visual specs, telemetry helpers, and dirty-tracked cache for the Power HUD panel.

use crate::components::{
    DEFAULT_POWER_CATEGORY_ORDER, GridPos, GridSize, PersistentId, PowerPolicyPreset,
    PowerPriorityOverride, ShipInteriorGrid, ShipPowerPolicy, Submodule, SubmoduleCategory,
};
use crate::systems::{PowerBudgetSummary, SubmodulePowerState, recompute_ship_power_budget};
use bevy::prelude::*;
use std::collections::HashSet;

pub(crate) const POWER_LOAD_RATIO_WARN: f32 = 0.85;
pub(crate) const POWER_EPSILON_MW: f32 = 1e-4;
pub(crate) const SCROLL_PX_PER_LINE: f32 = 24.0;
const SUBMODULE_LABEL_MAX_CHARS: usize = 15;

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

/// Clamps non-finite or negative floating-point MW readings to `0.0`.
#[inline]
pub(crate) fn sanitize_nonneg(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// Derives the Okabe-Ito-safe telemetry header spec from a `PowerBudgetSummary`.
pub fn power_telemetry_header_spec(summary: &PowerBudgetSummary) -> PowerTelemetryHeaderSpec {
    let supply = sanitize_nonneg(summary.total_supply_mw);
    let demand = sanitize_nonneg(summary.total_demand_mw);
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

/// Returns the compact bracketed indicator tag for a `PowerPolicyPreset`.
pub const fn power_preset_short_tag(preset: PowerPolicyPreset) -> &'static str {
    match preset {
        PowerPolicyPreset::Balanced => "[BAL]",
        PowerPolicyPreset::Combat => "[CMB]",
        PowerPolicyPreset::Escape => "[ESC]",
        PowerPolicyPreset::EmergencyLifeSupport => "[ELS]",
        PowerPolicyPreset::Custom => "[CUSTOM]",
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
        let out = sanitize_nonneg(sub.power_output_mw);
        format!("+{out:.1} MW")
    } else {
        let draw = sanitize_nonneg(sub.power_draw_mw);
        if draw > 0.0 {
            format!("-{draw:.1} MW")
        } else {
            "0.0 MW".to_string()
        }
    }
}

/// Formats the truncated submodule display label paired with its MW readout.
pub fn format_submodule_row_label(sub: &Submodule) -> String {
    let short_name: String = sub
        .display_name
        .chars()
        .take(SUBMODULE_LABEL_MAX_CHARS)
        .collect();
    format!("{short_name} {}", format_submodule_mw(sub))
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

pub(crate) fn preset_button_text(preset: PowerPolicyPreset, active: bool) -> String {
    let label = power_preset_label(preset);
    if active {
        format!("* {label}")
    } else {
        label.to_string()
    }
}

pub(crate) fn toggle_button_text(expanded: bool) -> &'static str {
    if expanded {
        "[v] PWR [P]"
    } else {
        "[>] PWR [P]"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubmoduleTelemetryKey {
    pub pid: PersistentId,
    pub ship_id: PersistentId,
    pub category: SubmoduleCategory,
    pub grid_pos: GridPos,
    pub footprint: GridSize,
    pub active: bool,
    pub intact: bool,
    pub power_output_bits: u32,
    pub power_draw_bits: u32,
}

impl SubmoduleTelemetryKey {
    pub(crate) fn from_submodule(pid: PersistentId, sub: &Submodule) -> Self {
        let out = sanitize_nonneg(sub.power_output_mw);
        let draw = sanitize_nonneg(sub.power_draw_mw);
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

pub(crate) fn fill_conduit_bits(grid: &ShipInteriorGrid, out: &mut Vec<u64>) {
    let words = grid.tiles.len().div_ceil(64);
    out.clear();
    out.resize(words, 0);
    for (idx, tile) in grid.tiles.iter().enumerate() {
        if tile.conduit_intact {
            out[idx / 64] |= 1_u64 << (idx % 64);
        }
    }
}

pub(crate) fn conduit_bits_match(grid: &ShipInteriorGrid, cached: &[u64]) -> bool {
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
    pub(crate) initialized: bool,
    pub(crate) ship_entity: Option<Entity>,
    pub(crate) ship_pid: Option<PersistentId>,
    pub(crate) grid_dims: (u16, u16, usize),
    pub(crate) conduit_bits: Vec<u64>,
    pub(crate) policy: ShipPowerPolicy,
    pub(crate) sub_keys: Vec<SubmoduleTelemetryKey>,
    pub(crate) summary: PowerBudgetSummary,
    pub(crate) scratch_sub_keys: Vec<SubmoduleTelemetryKey>,
    pub(crate) scratch_policy_removed: HashSet<Entity>,
    pub(crate) scratch_pid_removed: HashSet<Entity>,
}

impl PowerTelemetryCache {
    /// Clears cached ship/topology state when no active ship exists.
    pub(crate) fn reset(&mut self) {
        self.initialized = false;
        self.ship_entity = None;
        self.ship_pid = None;
        self.grid_dims = (0, 0, 0);
        self.conduit_bits.clear();
        self.policy = ShipPowerPolicy::default();
        self.sub_keys.clear();
        self.summary = PowerBudgetSummary::default();
        self.scratch_sub_keys.clear();
    }
}

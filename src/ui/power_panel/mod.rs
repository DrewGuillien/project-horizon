//! Toggleable, compact RTwP Power Distribution & Diversion HUD panel.
//!
//! Strictly decoupled from simulation mutation: reads authoritative
//! `ShipInteriorGrid`, `ShipPowerPolicy`, and `Submodule` components immutably
//! and emits only `SetPowerPolicy` and `ToggleSubmodulePower` command messages
//! for `SimPlugin` to apply (`ADR-002`).

mod spec;
mod sync;
mod widgets;

pub use spec::{
    POWER_PRESET_OPTIONS, PowerPanelState, PowerTelemetryCache, PowerTelemetryHeaderSpec,
    SubmodulePowerBadgeSpec, compute_power_telemetry, consumer_category_order, format_submodule_mw,
    format_submodule_row_label, next_power_priority_override, normalize_category_order,
    power_category_label, power_palette, power_preset_label, power_preset_short_tag,
    power_priority_override_label, power_telemetry_header_spec, reorder_category,
    should_toggle_power_panel, submodule_power_badge_spec,
};
pub use sync::{PowerPanelHudQueries, power_panel_input_system, sync_power_panel_system};
pub use widgets::{
    ClearPowerOverridesButton, ClearPowerOverridesText, PowerCategoriesContainer,
    PowerCategoryMoveButton, PowerPanelDrawer, PowerPanelRoot, PowerPanelToggleButton,
    PowerPanelToggleText, PowerPresetBadgeText, PowerPresetButton, PowerPresetButtonText,
    PowerSubmoduleBadge, PowerSubmoduleBadgeText, PowerSubmoduleBreakerButton,
    PowerSubmoduleBreakerText, PowerSubmoduleLabelText, PowerSubmoduleOverrideButton,
    PowerSubmoduleOverrideText, PowerSubmoduleRow, PowerSubmodulesContainer,
    PowerSubmodulesScrollBody, PowerTelemetryBadge, PowerTelemetryText, spawn_power_panel_system,
};

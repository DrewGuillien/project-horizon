//! Input handling and dirty-guarded UI synchronization for the Power Distribution HUD panel.

use crate::components::{PersistentId, ShipInteriorGrid, ShipPowerPolicy, Submodule};
use crate::systems::{PowerBudgetSummary, submodule_power_state};
use crate::ui::hud::hud_palette;
use crate::ui::pause_menu::PauseMenuState;
use crate::ui::power_panel::spec::{
    PowerPanelState, PowerTelemetryCache, SCROLL_PX_PER_LINE, SubmoduleTelemetryKey,
    compute_power_telemetry, conduit_bits_match, consumer_category_order, fill_conduit_bits,
    format_submodule_row_label, power_palette, power_preset_short_tag,
    power_priority_override_label, power_telemetry_header_spec, preset_button_text,
    should_toggle_power_panel, submodule_power_badge_spec, toggle_button_text,
};
use crate::ui::power_panel::widgets::{
    ClearPowerOverridesButton, ClearPowerOverridesText, PowerCategoriesContainer, PowerPanelDrawer,
    PowerPanelToggleText, PowerPresetBadgeText, PowerPresetButton, PowerPresetButtonText,
    PowerSubmoduleBadge, PowerSubmoduleBadgeText, PowerSubmoduleBreakerButton,
    PowerSubmoduleBreakerText, PowerSubmoduleLabelText, PowerSubmoduleOverrideButton,
    PowerSubmoduleOverrideText, PowerSubmodulesContainer, PowerSubmodulesScrollBody,
    PowerTelemetryBadge, PowerTelemetryText, populate_category_rows, populate_submodule_rows,
};
use bevy::input::mouse::MouseWheel;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui::{Pressed, ScrollPosition};
use std::collections::HashMap;

#[inline]
fn set_style_if_changed(
    bg: &mut BackgroundColor,
    border: &mut BorderColor,
    target_bg: Color,
    target_border: Color,
) {
    if bg.0 != target_bg {
        bg.0 = target_bg;
    }
    let next_border = BorderColor::all(target_border);
    if *border != next_border {
        *border = next_border;
    }
}

#[inline]
fn set_border_all_if_changed(node: &mut Node, width_px: f32) {
    let target = UiRect::all(Val::Px(width_px));
    if node.border != target {
        node.border = target;
    }
}

#[inline]
fn set_text_if_changed(text: &mut Text, target: &str) {
    if text.0 != target {
        text.0 = target.to_string();
    }
}

#[inline]
fn set_text_color_if_changed(color: &mut TextColor, target: Color) {
    if color.0 != target {
        color.0 = target;
    }
}

#[inline]
fn set_font_weight_if_changed(font: &mut TextFont, target: FontWeight) {
    if font.weight != target {
        font.weight = target;
    }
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
                let next_y = (scroll_pos.y - wheel_delta_y).max(0.0);
                if (scroll_pos.y - next_y).abs() > f32::EPSILON {
                    scroll_pos.y = next_y;
                }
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
    pub scroll_body_q: Query<'w, 's, &'static mut ScrollPosition, With<PowerSubmodulesScrollBody>>,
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

fn clear_panel_for_missing_ship(
    commands: &mut Commands,
    cache: &mut PowerTelemetryCache,
    hq: &mut PowerPanelHudQueries,
) {
    cache.reset();
    let offline = power_telemetry_header_spec(&PowerBudgetSummary::default());
    for (mut bg, mut border) in &mut hq.telemetry_badge_q {
        set_style_if_changed(&mut bg, &mut border, offline.bg_color, offline.border_color);
    }
    for mut text in &mut hq.telemetry_text_q {
        set_text_if_changed(&mut text, &offline.summary_text);
    }
    for (container_ent, mut container) in &mut hq.categories_container_q {
        if !container.populated_order.is_empty() {
            container.populated_order.clear();
            commands.entity(container_ent).despawn_children();
        }
    }
    for (container_ent, mut container) in &mut hq.submodules_container_q {
        if container.populated_ship.is_some() || !container.populated_pids.is_empty() {
            container.populated_ship = None;
            container.populated_pids.clear();
            commands.entity(container_ent).despawn_children();
        }
    }
    for mut scroll_pos in &mut hq.scroll_body_q {
        if scroll_pos.y != 0.0 {
            scroll_pos.y = 0.0;
        }
    }
}

/// Synchronizes the Power Distribution HUD panel from read-only ship, policy, and submodule state.
///
/// Recomputes MW telemetry via `compute_power_telemetry` only when topology inputs change,
/// guards all UI style/text writes so steady frames never mark components `Changed<T>`, and
/// indexes ship submodules by `PersistentId` for `O(1)` per-row updates.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_power_panel_system(
    mut commands: Commands,
    state: Res<PowerPanelState>,
    ships: Query<(
        Entity,
        Option<Ref<PersistentId>>,
        Ref<ShipInteriorGrid>,
        Option<Ref<ShipPowerPolicy>>,
    )>,
    submodules: Query<(Ref<PersistentId>, Ref<Submodule>)>,
    mut removed_submodules: RemovedComponents<Submodule>,
    mut removed_policies: RemovedComponents<ShipPowerPolicy>,
    mut removed_pids: RemovedComponents<PersistentId>,
    mut cache: Local<PowerTelemetryCache>,
    mut hq: PowerPanelHudQueries,
) {
    let cache = &mut *cache;

    // Drain all removal streams unconditionally so buffers never accumulate.
    let any_sub_removed = removed_submodules.read().count() > 0;
    cache.scratch_policy_removed.clear();
    cache.scratch_policy_removed.extend(removed_policies.read());
    cache.scratch_pid_removed.clear();
    cache.scratch_pid_removed.extend(removed_pids.read());

    let toggle_label = toggle_button_text(state.expanded);
    for mut text in &mut hq.toggle_text_q {
        set_text_if_changed(&mut text, toggle_label);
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
    let Some((ship_entity, ship_pid_opt, grid_ref, policy_opt)) = ships
        .iter()
        .find(|(_, pid_opt, _, _)| pid_opt.is_some())
        .or_else(|| ships.iter().next())
    else {
        clear_panel_for_missing_ship(&mut commands, cache, &mut hq);
        return;
    };

    let Some(ship_pid_ref) = ship_pid_opt.as_ref() else {
        clear_panel_for_missing_ship(&mut commands, cache, &mut hq);
        return;
    };

    let ship_pid = **ship_pid_ref;
    let policy = policy_opt.as_deref().unwrap_or(&default_policy);

    let any_pid_removed = !cache.scratch_pid_removed.is_empty();
    let any_sub_changed = any_sub_removed
        || any_pid_removed
        || submodules
            .iter()
            .any(|(pid, sub)| pid.is_changed() || sub.is_changed());

    let ship_changed = !cache.initialized
        || cache.ship_entity != Some(ship_entity)
        || cache.ship_pid != Some(ship_pid)
        || (ship_pid_ref.is_changed() && Some(ship_pid) != cache.ship_pid);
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

    // Update always-visible live MW telemetry badge (equality-guarded).
    let header_spec = power_telemetry_header_spec(&cache.summary);
    for (mut bg, mut border) in &mut hq.telemetry_badge_q {
        set_style_if_changed(
            &mut bg,
            &mut border,
            header_spec.bg_color,
            header_spec.border_color,
        );
    }
    for mut text in &mut hq.telemetry_text_q {
        set_text_if_changed(&mut text, &header_spec.summary_text);
    }

    if !state.expanded {
        return;
    }

    // Update preset buttons & active indicator.
    sync_preset_controls(policy, &mut hq);

    // Rebuild category priority rows when order changes.
    let consumer_order = consumer_category_order(&policy.category_order);
    for (container_ent, mut container) in &mut hq.categories_container_q {
        if container.populated_order != consumer_order {
            container.populated_order = consumer_order.clone();
            populate_category_rows(&mut commands, container_ent, &consumer_order);
        }
    }

    // Ensure ship_subs is populated for expanded drawer rebuild & O(1) lookup.
    if ship_subs.is_empty() && !any_sub_changed && !ship_changed {
        for (pid, sub) in &submodules {
            if sub.ship_id == ship_pid {
                ship_subs.push((*pid, sub.into_inner()));
            }
        }
        ship_subs.sort_by_key(|(pid, _)| pid.0);
    }

    // Rebuild submodule rows when ship or submodule list changes; reset scroll on ship switch.
    let desired_pids: Vec<PersistentId> = ship_subs.iter().map(|(pid, _)| *pid).collect();
    let mut ship_switched = false;
    for (container_ent, mut container) in &mut hq.submodules_container_q {
        if container.populated_ship != Some(ship_entity) || container.populated_pids != desired_pids
        {
            if container.populated_ship != Some(ship_entity) {
                ship_switched = true;
            }
            container.populated_ship = Some(ship_entity);
            container.populated_pids = desired_pids.clone();
            populate_submodule_rows(&mut commands, container_ent, &grid_ref, policy, &ship_subs);
        }
    }
    if ship_switched {
        for mut scroll_pos in &mut hq.scroll_body_q {
            if scroll_pos.y != 0.0 {
                scroll_pos.y = 0.0;
            }
        }
    }

    // Update live per-submodule badges, labels, breakers, and overrides via O(1) map lookup.
    let sub_map: HashMap<PersistentId, &Submodule> = ship_subs.into_iter().collect();
    sync_submodule_rows(&grid_ref, policy, &sub_map, &mut hq);
}

fn sync_preset_controls(policy: &ShipPowerPolicy, hq: &mut PowerPanelHudQueries) {
    let preset_tag = power_preset_short_tag(policy.preset);
    for mut text in &mut hq.preset_badge_text_q {
        set_text_if_changed(&mut text, preset_tag);
    }

    for (btn, hovered, pressed, mut node, mut bg, mut border) in &mut hq.preset_btn_q {
        let active = policy.preset == btn.preset;
        let (target_bg, target_border, target_width) = if active {
            (
                power_palette::PRESET_ACTIVE_BG,
                power_palette::PRESET_ACTIVE_BORDER,
                2.0,
            )
        } else if pressed {
            (
                hud_palette::BTN_PRESSED_BG,
                hud_palette::BTN_HOVER_BORDER,
                1.0,
            )
        } else if hovered.get() {
            (
                hud_palette::BTN_HOVER_BG,
                hud_palette::BTN_HOVER_BORDER,
                1.0,
            )
        } else {
            (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER, 1.0)
        };
        set_style_if_changed(&mut bg, &mut border, target_bg, target_border);
        set_border_all_if_changed(&mut node, target_width);
    }

    for (label, mut text, mut font) in &mut hq.preset_btn_text_q {
        let active = policy.preset == label.preset;
        let next = preset_button_text(label.preset, active);
        set_text_if_changed(&mut text, &next);
        set_font_weight_if_changed(
            &mut font,
            if active {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
        );
    }

    let override_count = policy.submodule_overrides.len();
    let clear_label = if override_count > 0 {
        format!("Clear Overrides ({override_count})")
    } else {
        "Clear Overrides".to_string()
    };
    for (hovered, pressed, mut bg, mut border) in &mut hq.clear_btn_q {
        let (target_bg, target_border) = if override_count > 0 {
            if pressed {
                (
                    hud_palette::BTN_PRESSED_BG,
                    power_palette::OVERRIDE_ACTIVE_BORDER,
                )
            } else if hovered.get() {
                (
                    power_palette::HIGH_LOAD_BG,
                    power_palette::OVERRIDE_ACTIVE_BORDER,
                )
            } else {
                (
                    power_palette::OVERRIDE_ACTIVE_BG,
                    power_palette::OVERRIDE_ACTIVE_BORDER,
                )
            }
        } else {
            (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
        };
        set_style_if_changed(&mut bg, &mut border, target_bg, target_border);
    }
    for (mut text, mut color) in &mut hq.clear_text_q {
        set_text_if_changed(&mut text, &clear_label);
        set_text_color_if_changed(
            &mut color,
            if override_count > 0 {
                hud_palette::TEXT_PRIMARY
            } else {
                hud_palette::TEXT_MUTED
            },
        );
    }
}

fn sync_submodule_rows(
    grid: &ShipInteriorGrid,
    policy: &ShipPowerPolicy,
    sub_map: &HashMap<PersistentId, &Submodule>,
    hq: &mut PowerPanelHudQueries,
) {
    for (badge_m, mut bg, mut border) in &mut hq.sub_badge_q {
        if let Some(sub) = sub_map.get(&badge_m.submodule_id) {
            let spec = submodule_power_badge_spec(submodule_power_state(grid, sub));
            set_style_if_changed(&mut bg, &mut border, spec.bg_color, spec.border_color);
        }
    }
    for (badge_t, mut text) in &mut hq.sub_badge_text_q {
        if let Some(sub) = sub_map.get(&badge_t.submodule_id) {
            let spec = submodule_power_badge_spec(submodule_power_state(grid, sub));
            let next = format!("{} {}", spec.icon, spec.tag);
            set_text_if_changed(&mut text, &next);
        }
    }
    for (label_t, mut text) in &mut hq.sub_label_text_q {
        if let Some(sub) = sub_map.get(&label_t.submodule_id) {
            let next = format_submodule_row_label(sub);
            set_text_if_changed(&mut text, &next);
        }
    }
    for (brk, mut bg, mut border) in &mut hq.sub_breaker_q {
        if let Some(sub) = sub_map.get(&brk.submodule_id) {
            let (target_bg, target_border) = if sub.active {
                (power_palette::STATE_ON_BG, power_palette::STATE_ON_BORDER)
            } else {
                (power_palette::STATE_OFF_BG, power_palette::STATE_OFF_BORDER)
            };
            set_style_if_changed(&mut bg, &mut border, target_bg, target_border);
        }
    }
    for (brk_t, mut text) in &mut hq.sub_breaker_text_q {
        if let Some(sub) = sub_map.get(&brk_t.submodule_id) {
            set_text_if_changed(&mut text, if sub.active { "ON" } else { "OFF" });
        }
    }
    for (ov_b, mut bg, mut border) in &mut hq.sub_override_q {
        let ov = policy.submodule_overrides.get(&ov_b.submodule_id).copied();
        let (target_bg, target_border) = if ov.is_some() {
            (
                power_palette::OVERRIDE_ACTIVE_BG,
                power_palette::OVERRIDE_ACTIVE_BORDER,
            )
        } else {
            (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
        };
        set_style_if_changed(&mut bg, &mut border, target_bg, target_border);
    }
    for (ov_t, mut text) in &mut hq.sub_override_text_q {
        let ov = policy.submodule_overrides.get(&ov_t.submodule_id).copied();
        set_text_if_changed(&mut text, power_priority_override_label(ov));
    }
}

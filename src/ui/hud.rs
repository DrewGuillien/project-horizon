//! Always-visible RTwP `SimClock` HUD bar and hotkey input emitter.
//!
//! Strictly decoupled from simulation mutation: this module reads `SimClock`
//! immutably and emits `SetSimClock` command messages for `SimPlugin` to apply.

use crate::resources::SimClock;
use crate::systems::SetSimClock;
use crate::ui::tile_picker::HudInputBlocker;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};

/// Colorblind-safe Okabe-Ito-inspired HUD colors paired with distinct glyph/text badges.
pub mod hud_palette {
    use bevy::prelude::Color;

    pub const PANEL_BG: Color = Color::srgba(0.05, 0.07, 0.11, 0.94);
    pub const PANEL_BORDER: Color = Color::srgb(0.24, 0.31, 0.41);

    pub const TEXT_PRIMARY: Color = Color::srgb(0.95, 0.97, 0.99);
    pub const TEXT_MUTED: Color = Color::srgb(0.70, 0.77, 0.86);
    pub const TEXT_DARK: Color = Color::srgb(0.05, 0.07, 0.10);

    pub const PAUSED_BG: Color = Color::srgb(0.84, 0.37, 0.00); // Vermilion #D55E00
    pub const PAUSED_BORDER: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const SPEED_1X_BG: Color = Color::srgb(0.11, 0.42, 0.62);
    pub const SPEED_1X_BORDER: Color = Color::srgb(0.34, 0.71, 0.91); // Sky blue #56B4E9

    pub const SPEED_4X_BG: Color = Color::srgb(0.00, 0.46, 0.34);
    pub const SPEED_4X_BORDER: Color = Color::srgb(0.00, 0.62, 0.45); // Teal #009E73

    pub const SPEED_16X_BG: Color = Color::srgb(0.68, 0.46, 0.00);
    pub const SPEED_16X_BORDER: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const BTN_IDLE_BG: Color = Color::srgb(0.11, 0.15, 0.22);
    pub const BTN_HOVER_BG: Color = Color::srgb(0.17, 0.23, 0.32);
    pub const BTN_PRESSED_BG: Color = Color::srgb(0.08, 0.10, 0.15);
    pub const BTN_IDLE_BORDER: Color = Color::srgb(0.27, 0.35, 0.46);
    pub const BTN_HOVER_BORDER: Color = Color::srgb(0.55, 0.74, 0.90);
}

/// Identifies each clickable RTwP `SimClock` control button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockButtonKind {
    Pause,
    Speed1x,
    Speed4x,
    Speed16x,
}

impl ClockButtonKind {
    /// Returns the `SetSimClock` message emitted when this button is activated.
    pub const fn to_command(self) -> SetSimClock {
        match self {
            Self::Pause => SetSimClock::TogglePause,
            Self::Speed1x => SetSimClock::SetSpeed {
                multiplier: 1,
                unpause: true,
            },
            Self::Speed4x => SetSimClock::SetSpeed {
                multiplier: 4,
                unpause: true,
            },
            Self::Speed16x => SetSimClock::SetSpeed {
                multiplier: 16,
                unpause: true,
            },
        }
    }

    const fn button_text(self, active: bool) -> &'static str {
        match (self, active) {
            (Self::Pause, true) => "* || PAUSE [Spc]",
            (Self::Pause, false) => "|| PAUSE [Spc]",
            (Self::Speed1x, true) => "* > 1x [1]",
            (Self::Speed1x, false) => "> 1x [1]",
            (Self::Speed4x, true) => "* >> 4x [2]",
            (Self::Speed4x, false) => ">> 4x [2]",
            (Self::Speed16x, true) => "* >>> 16x [3]",
            (Self::Speed16x, false) => ">>> 16x [3]",
        }
    }
}

/// Pure, testable visual specification for the `SimClock` status badge and active button.
#[derive(Debug, Clone, PartialEq)]
pub struct SimClockBadgeSpec {
    pub glyph: &'static str,
    pub state_label: &'static str,
    pub bg_color: Color,
    pub border_color: Color,
    pub text_color: Color,
    pub active_button: ClockButtonKind,
}

/// Derives the high-contrast, colorblind-safe badge styling for the current `SimClock` state.
pub fn sim_clock_badge_spec(clock: &SimClock) -> SimClockBadgeSpec {
    if clock.paused {
        return SimClockBadgeSpec {
            glyph: "[||]",
            state_label: "PAUSED",
            bg_color: hud_palette::PAUSED_BG,
            border_color: hud_palette::PAUSED_BORDER,
            text_color: hud_palette::TEXT_PRIMARY,
            active_button: ClockButtonKind::Pause,
        };
    }

    match clock.speed_multiplier {
        4 => SimClockBadgeSpec {
            glyph: "[>>]",
            state_label: "4x FAST",
            bg_color: hud_palette::SPEED_4X_BG,
            border_color: hud_palette::SPEED_4X_BORDER,
            text_color: hud_palette::TEXT_PRIMARY,
            active_button: ClockButtonKind::Speed4x,
        },
        16 => SimClockBadgeSpec {
            glyph: "[>>>]",
            state_label: "16x HYPER",
            bg_color: hud_palette::SPEED_16X_BG,
            border_color: hud_palette::SPEED_16X_BORDER,
            text_color: hud_palette::TEXT_PRIMARY,
            active_button: ClockButtonKind::Speed16x,
        },
        _ => SimClockBadgeSpec {
            glyph: "[>]",
            state_label: "1x NORMAL",
            bg_color: hud_palette::SPEED_1X_BG,
            border_color: hud_palette::SPEED_1X_BORDER,
            text_color: hud_palette::TEXT_PRIMARY,
            active_button: ClockButtonKind::Speed1x,
        },
    }
}

/// Formats `SimClock::total_elapsed_seconds` deterministically for HUD readout.
pub fn format_sim_elapsed(total_seconds: f64) -> String {
    let clamped = if total_seconds.is_finite() && total_seconds >= 0.0 {
        total_seconds
    } else {
        0.0
    };
    let tenths_total = (clamped * 10.0).floor() as u64;
    let tenths = tenths_total % 10;
    let whole_secs = tenths_total / 10;
    let secs = whole_secs % 60;
    let mins = (whole_secs / 60) % 60;
    let hours = whole_secs / 3600;

    if hours > 0 {
        format!("T+ {hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("T+ {mins:02}:{secs:02}.{tenths}")
    }
}

/// Maps `Space`, `1`, `2`, and `3` key presses to `SetSimClock` command messages.
pub fn clock_command_from_keys(keys: &ButtonInput<KeyCode>) -> Option<SetSimClock> {
    if keys.just_pressed(KeyCode::Space) {
        Some(SetSimClock::TogglePause)
    } else if keys.just_pressed(KeyCode::Digit1) || keys.just_pressed(KeyCode::Numpad1) {
        Some(SetSimClock::SetSpeed {
            multiplier: 1,
            unpause: true,
        })
    } else if keys.just_pressed(KeyCode::Digit2) || keys.just_pressed(KeyCode::Numpad2) {
        Some(SetSimClock::SetSpeed {
            multiplier: 4,
            unpause: true,
        })
    } else if keys.just_pressed(KeyCode::Digit3) || keys.just_pressed(KeyCode::Numpad3) {
        Some(SetSimClock::SetSpeed {
            multiplier: 16,
            unpause: true,
        })
    } else {
        None
    }
}

/// Marker component for the top-left pinned RTwP `SimClock` HUD container.
#[derive(Component, Debug, Clone, Copy)]
pub struct SimClockHudRoot;

/// Marker component for the prominent `SimClock` status badge container.
#[derive(Component, Debug, Clone, Copy)]
pub struct SimClockStatusBadge;

/// Marker component for the `SimClock` status badge text.
#[derive(Component, Debug, Clone, Copy)]
pub struct SimClockStatusText;

/// Marker component for the `SimClock` elapsed time text.
#[derive(Component, Debug, Clone, Copy)]
pub struct SimClockElapsedText;

/// Marker component identifying an interactive `SimClock` HUD button.
#[derive(Component, Debug, Clone, Copy)]
pub struct SimClockButton {
    pub kind: ClockButtonKind,
}

/// Marker component linking a button label `Text` entity to its `ClockButtonKind`.
#[derive(Component, Debug, Clone, Copy)]
pub struct SimClockButtonLabel {
    pub kind: ClockButtonKind,
}

/// Spawns the always-visible RTwP `SimClock` HUD bar on `Startup`.
pub fn spawn_sim_clock_hud_system(
    mut commands: Commands,
    existing: Query<(), With<SimClockHudRoot>>,
    clock: Option<Res<SimClock>>,
) {
    if !existing.is_empty() {
        return;
    }

    let default_clock = SimClock::default();
    let clock = clock.as_deref().unwrap_or(&default_clock);
    let badge = sim_clock_badge_spec(clock);
    let elapsed_str = format_sim_elapsed(clock.total_elapsed_seconds);

    commands
        .spawn((
            SimClockHudRoot,
            HudInputBlocker,
            Hovered::default(),
            FocusPolicy::Block,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(12.0),
                left: Val::Px(12.0),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                padding: UiRect::axes(Val::Px(10.0), Val::Px(8.0)),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(hud_palette::PANEL_BG),
            BorderColor::all(hud_palette::PANEL_BORDER),
        ))
        .with_children(|bar| {
            // High-contrast status badge pairing glyph + label + border + color.
            bar.spawn((
                SimClockStatusBadge,
                Node {
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
                    border: UiRect::all(Val::Px(2.0)),
                    border_radius: BorderRadius::all(Val::Px(4.0)),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    min_width: Val::Px(136.0),
                    ..default()
                },
                BackgroundColor(badge.bg_color),
                BorderColor::all(badge.border_color),
            ))
            .with_children(|badge_node| {
                badge_node.spawn((
                    SimClockStatusText,
                    Text::new(format!("{} {}", badge.glyph, badge.state_label)),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(badge.text_color),
                ));
            });

            // Elapsed time readout.
            bar.spawn((
                Node {
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(5.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(4.0)),
                    min_width: Val::Px(104.0),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                BackgroundColor(hud_palette::BTN_IDLE_BG),
                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
            ))
            .with_children(|elapsed_box| {
                elapsed_box.spawn((
                    SimClockElapsedText,
                    Text::new(elapsed_str),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        weight: FontWeight::MEDIUM,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_PRIMARY),
                ));
            });

            // Clickable RTwP control buttons.
            for kind in [
                ClockButtonKind::Pause,
                ClockButtonKind::Speed1x,
                ClockButtonKind::Speed4x,
                ClockButtonKind::Speed16x,
            ] {
                let is_active = badge.active_button == kind;
                let (bg, border) = button_colors(kind, is_active, false, false);
                bar.spawn((
                    Button,
                    Hovered::default(),
                    SimClockButton { kind },
                    Node {
                        padding: UiRect::axes(Val::Px(9.0), Val::Px(5.0)),
                        border: UiRect::all(Val::Px(if is_active { 2.0 } else { 1.0 })),
                        border_radius: BorderRadius::all(Val::Px(4.0)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BackgroundColor(bg),
                    BorderColor::all(border),
                    observe(
                        move |_activate: On<Activate>, mut writer: MessageWriter<SetSimClock>| {
                            writer.write(kind.to_command());
                        },
                    ),
                ))
                .with_children(|btn| {
                    btn.spawn((
                        SimClockButtonLabel { kind },
                        Text::new(kind.button_text(is_active)),
                        TextFont {
                            font_size: FontSize::Px(13.0),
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
}

/// Reads `Space`/`1`/`2`/`3` hotkeys and emits `SetSimClock` commands without mutating `SimClock`.
pub fn sim_clock_hotkey_system(
    keys: Res<ButtonInput<KeyCode>>,
    pause_menu: Option<Res<crate::ui::pause_menu::PauseMenuState>>,
    mut writer: MessageWriter<SetSimClock>,
) {
    if pause_menu.as_deref().is_some_and(|s| s.is_open()) {
        return;
    }
    if let Some(cmd) = clock_command_from_keys(&keys) {
        writer.write(cmd);
    }
}

/// Synchronizes the RTwP `SimClock` HUD badge, elapsed readout, and button highlights.
#[allow(clippy::type_complexity)]
pub fn sync_sim_clock_hud_system(
    clock: Option<Res<SimClock>>,
    mut badge_bg_query: Query<
        (&mut BackgroundColor, &mut BorderColor),
        (With<SimClockStatusBadge>, Without<SimClockButton>),
    >,
    mut status_text_query: Query<
        (&mut Text, &mut TextColor),
        (
            With<SimClockStatusText>,
            Without<SimClockElapsedText>,
            Without<SimClockButtonLabel>,
        ),
    >,
    mut elapsed_text_query: Query<
        &mut Text,
        (
            With<SimClockElapsedText>,
            Without<SimClockStatusText>,
            Without<SimClockButtonLabel>,
        ),
    >,
    mut button_query: Query<
        (
            &SimClockButton,
            &Hovered,
            Has<Pressed>,
            &mut Node,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        Without<SimClockStatusBadge>,
    >,
    mut label_query: Query<
        (&SimClockButtonLabel, &mut Text, &mut TextFont),
        (Without<SimClockStatusText>, Without<SimClockElapsedText>),
    >,
) {
    let Some(clock) = clock else {
        return;
    };
    let badge = sim_clock_badge_spec(&clock);

    for (mut bg, mut border) in &mut badge_bg_query {
        bg.0 = badge.bg_color;
        *border = BorderColor::all(badge.border_color);
    }

    for (mut text, mut color) in &mut status_text_query {
        text.0 = format!("{} {}", badge.glyph, badge.state_label);
        color.0 = badge.text_color;
    }

    let elapsed_str = format_sim_elapsed(clock.total_elapsed_seconds);
    for mut text in &mut elapsed_text_query {
        text.0 = elapsed_str.clone();
    }

    for (btn, hovered, pressed, mut node, mut bg, mut border) in &mut button_query {
        let active = badge.active_button == btn.kind;
        let (next_bg, next_border) = button_colors(btn.kind, active, hovered.get(), pressed);
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
        node.border = UiRect::all(Val::Px(if active { 2.0 } else { 1.0 }));
    }

    for (label, mut text, mut font) in &mut label_query {
        let active = badge.active_button == label.kind;
        text.0 = label.kind.button_text(active).to_string();
        font.weight = if active {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
    }
}

fn button_colors(
    kind: ClockButtonKind,
    active: bool,
    hovered: bool,
    pressed: bool,
) -> (Color, Color) {
    if active {
        let (bg, border) = match kind {
            ClockButtonKind::Pause => (hud_palette::PAUSED_BG, hud_palette::PAUSED_BORDER),
            ClockButtonKind::Speed1x => (hud_palette::SPEED_1X_BG, hud_palette::SPEED_1X_BORDER),
            ClockButtonKind::Speed4x => (hud_palette::SPEED_4X_BG, hud_palette::SPEED_4X_BORDER),
            ClockButtonKind::Speed16x => (hud_palette::SPEED_16X_BG, hud_palette::SPEED_16X_BORDER),
        };
        return (bg, border);
    }
    if pressed {
        (hud_palette::BTN_PRESSED_BG, hud_palette::BTN_HOVER_BORDER)
    } else if hovered {
        (hud_palette::BTN_HOVER_BG, hud_palette::BTN_HOVER_BORDER)
    } else {
        (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
    }
}

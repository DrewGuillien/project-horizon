//! Modal `ESC` Pause Menu and WIP Settings sub-menu (Display Mode, Cursor Mode, Quit).
//!
//! Strictly decoupled from simulation mutation: opening or closing the pause menu emits
//! `SetSimClock::SetPaused(...)` commands for `SimPlugin` to apply.

use crate::resources::{CursorMode, PlayerSettings, SimClock, save_player_settings};
use crate::systems::SetSimClock;
use crate::ui::hud::hud_palette;
use crate::ui::tile_picker::HudInputBlocker;
use bevy::app::AppExit;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};
use bevy::window::PrimaryWindow;

const MODAL_BACKDROP_BG: Color = Color::srgba(0.02, 0.03, 0.06, 0.74);
const DISABLED_BTN_BG: Color = Color::srgb(0.08, 0.10, 0.14);
const DISABLED_BTN_BORDER: Color = Color::srgb(0.20, 0.25, 0.32);
const QUIT_HOVER_BG: Color = Color::srgb(0.45, 0.15, 0.12);
const QUIT_HOVER_BORDER: Color = Color::srgb(0.84, 0.37, 0.00);

/// Active screen within the modal `ESC` pause menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PauseMenuScreen {
    #[default]
    Closed,
    Main,
    Settings,
}

/// Presentation state for the modal pause screen and Settings sub-menu.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PauseMenuState {
    pub screen: PauseMenuScreen,
    /// Preserves the prior tactical `SimClock::paused` value across `ESC` → `Resume`.
    pub was_paused_before_open: bool,
    /// Single-frame guard so `ESC` handling doesn't also clear crew selection on the same frame.
    pub consumed_escape: bool,
}

impl PauseMenuState {
    /// Returns `true` while either the main pause screen or Settings sub-menu is visible.
    pub const fn is_open(self) -> bool {
        !matches!(self.screen, PauseMenuScreen::Closed)
    }
}

/// Pure state transition when opening the pause menu.
pub fn open_pause_menu(state: &mut PauseMenuState, currently_paused: bool) -> SetSimClock {
    state.was_paused_before_open = currently_paused;
    state.screen = PauseMenuScreen::Main;
    SetSimClock::SetPaused(true)
}

/// Pure state transition when closing the pause menu via `Resume` or `ESC`.
pub fn resume_from_pause_menu(state: &mut PauseMenuState) -> SetSimClock {
    state.screen = PauseMenuScreen::Closed;
    SetSimClock::SetPaused(state.was_paused_before_open)
}

/// Marker component for the full-screen dimmed pause menu overlay (`GlobalZIndex(1000)`).
#[derive(Component, Debug, Clone, Copy)]
pub struct PauseMenuOverlayRoot;

/// Marker component for the main Pause card (`Resume`, `Save`, `Settings`, `Quit`).
#[derive(Component, Debug, Clone, Copy)]
pub struct PauseMenuMainPanel;

/// Marker component for the WIP Settings card (`Display Mode`, `Cursor Mode`, `Back`).
#[derive(Component, Debug, Clone, Copy)]
pub struct PauseMenuSettingsPanel;

/// Identifies styled buttons inside the pause/settings modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseMenuButtonKind {
    Resume,
    SaveWip,
    Settings,
    Quit,
    DisplayMode,
    CursorMode,
    Back,
}

/// Marker component for interactive pause/settings buttons.
#[derive(Component, Debug, Clone, Copy)]
pub struct PauseMenuButton {
    pub kind: PauseMenuButtonKind,
}

/// Marker component for the Display Mode toggle value label.
#[derive(Component, Debug, Clone, Copy)]
pub struct DisplayModeSettingText;

/// Marker component for the Cursor Mode toggle value label.
#[derive(Component, Debug, Clone, Copy)]
pub struct CursorModeSettingText;

/// Spawns the hidden modal Pause menu and Settings sub-menu on `Startup`.
pub fn spawn_pause_menu_system(
    mut commands: Commands,
    existing: Query<(), With<PauseMenuOverlayRoot>>,
    settings: Option<Res<PlayerSettings>>,
) {
    if !existing.is_empty() {
        return;
    }

    let default_settings = PlayerSettings::default();
    let settings = settings.as_deref().unwrap_or(&default_settings);

    commands
        .spawn((
            PauseMenuOverlayRoot,
            HudInputBlocker,
            Hovered::default(),
            FocusPolicy::Block,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(0.0),
                left: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                display: Display::None,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(MODAL_BACKDROP_BG),
            // Above all HUD panels, below the software custom cursor (`GlobalZIndex(i32::MAX)`).
            GlobalZIndex(1000),
        ))
        .with_children(|overlay| {
            // Main Pause card.
            overlay
                .spawn((
                    PauseMenuMainPanel,
                    Node {
                        width: Val::Px(320.0),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Stretch,
                        row_gap: Val::Px(10.0),
                        padding: UiRect::all(Val::Px(24.0)),
                        border: UiRect::all(Val::Px(2.0)),
                        border_radius: BorderRadius::all(Val::Px(8.0)),
                        ..default()
                    },
                    BackgroundColor(hud_palette::PANEL_BG),
                    BorderColor::all(hud_palette::PANEL_BORDER),
                ))
                .with_children(|panel| {
                    panel.spawn((
                        Text::new("PAUSED"),
                        TextFont {
                            font_size: FontSize::Px(26.0),
                            weight: FontWeight::BOLD,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                        Node {
                            align_self: AlignSelf::Center,
                            margin: UiRect::bottom(Val::Px(2.0)),
                            ..default()
                        },
                    ));
                    panel.spawn((
                        Text::new("ESC to Resume"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            weight: FontWeight::NORMAL,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_MUTED),
                        Node {
                            align_self: AlignSelf::Center,
                            margin: UiRect::bottom(Val::Px(8.0)),
                            ..default()
                        },
                    ));

                    // Resume button.
                    panel
                        .spawn((
                            Button,
                            Hovered::default(),
                            PauseMenuButton {
                                kind: PauseMenuButtonKind::Resume,
                            },
                            menu_button_node(),
                            BackgroundColor(hud_palette::SPEED_1X_BG),
                            BorderColor::all(hud_palette::SPEED_1X_BORDER),
                            observe(
                                |_activate: On<Activate>,
                                 mut state: ResMut<PauseMenuState>,
                                 mut clock_writer: MessageWriter<SetSimClock>| {
                                    clock_writer.write(resume_from_pause_menu(&mut state));
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn(menu_button_text("Resume", hud_palette::TEXT_PRIMARY));
                        });

                    // Save button (intentionally a WIP no-op for now).
                    panel
                        .spawn((
                            Button,
                            Hovered::default(),
                            PauseMenuButton {
                                kind: PauseMenuButtonKind::SaveWip,
                            },
                            menu_button_node(),
                            BackgroundColor(DISABLED_BTN_BG),
                            BorderColor::all(DISABLED_BTN_BORDER),
                            observe(|_activate: On<Activate>| {
                                // Intentionally no-op until persistence save slots are implemented.
                            }),
                        ))
                        .with_children(|btn| {
                            btn.spawn(menu_button_text("Save (WIP)", hud_palette::TEXT_MUTED));
                        });

                    // Settings button.
                    panel
                        .spawn((
                            Button,
                            Hovered::default(),
                            PauseMenuButton {
                                kind: PauseMenuButtonKind::Settings,
                            },
                            menu_button_node(),
                            BackgroundColor(hud_palette::BTN_IDLE_BG),
                            BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                            observe(
                                |_activate: On<Activate>, mut state: ResMut<PauseMenuState>| {
                                    state.screen = PauseMenuScreen::Settings;
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn(menu_button_text("Settings", hud_palette::TEXT_PRIMARY));
                        });

                    // Quit button.
                    panel
                        .spawn((
                            Button,
                            Hovered::default(),
                            PauseMenuButton {
                                kind: PauseMenuButtonKind::Quit,
                            },
                            menu_button_node(),
                            BackgroundColor(hud_palette::BTN_IDLE_BG),
                            BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                            observe(
                                |_activate: On<Activate>, mut exit: MessageWriter<AppExit>| {
                                    exit.write(AppExit::Success);
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn(menu_button_text("Quit", hud_palette::TEXT_PRIMARY));
                        });
                });

            // WIP Settings sub-menu card.
            overlay
                .spawn((
                    PauseMenuSettingsPanel,
                    Node {
                        width: Val::Px(420.0),
                        display: Display::None,
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Stretch,
                        row_gap: Val::Px(12.0),
                        padding: UiRect::all(Val::Px(24.0)),
                        border: UiRect::all(Val::Px(2.0)),
                        border_radius: BorderRadius::all(Val::Px(8.0)),
                        ..default()
                    },
                    BackgroundColor(hud_palette::PANEL_BG),
                    BorderColor::all(hud_palette::PANEL_BORDER),
                ))
                .with_children(|panel| {
                    panel.spawn((
                        Text::new("SETTINGS"),
                        TextFont {
                            font_size: FontSize::Px(24.0),
                            weight: FontWeight::BOLD,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                        Node {
                            align_self: AlignSelf::Center,
                            margin: UiRect::bottom(Val::Px(2.0)),
                            ..default()
                        },
                    ));
                    panel.spawn((
                        Text::new("WIP — preferences are saved automatically"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            weight: FontWeight::NORMAL,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_MUTED),
                        Node {
                            align_self: AlignSelf::Center,
                            margin: UiRect::bottom(Val::Px(6.0)),
                            ..default()
                        },
                    ));

                    // Display Mode row.
                    panel.spawn(setting_row_node()).with_children(|row| {
                        row.spawn(setting_label_text("Display Mode [F11]"));
                        row.spawn((
                                Button,
                                Hovered::default(),
                                PauseMenuButton {
                                    kind: PauseMenuButtonKind::DisplayMode,
                                },
                                setting_toggle_node(),
                                BackgroundColor(hud_palette::BTN_IDLE_BG),
                                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                                observe(
                                    |_activate: On<Activate>,
                                     mut settings: ResMut<PlayerSettings>,
                                     mut windows: Query<&mut Window, With<PrimaryWindow>>| {
                                        settings.display_mode = settings.display_mode.toggled();
                                        let next_mode = settings.display_mode.to_window_mode();
                                        for mut window in &mut windows {
                                            window.mode = next_mode;
                                        }
                                        save_player_settings(&settings);
                                    },
                                ),
                            ))
                            .with_children(|btn| {
                                btn.spawn((
                                    DisplayModeSettingText,
                                    Text::new(settings.display_mode.label()),
                                    TextFont {
                                        font_size: FontSize::Px(13.0),
                                        weight: FontWeight::BOLD,
                                        ..default()
                                    },
                                    TextColor(hud_palette::TEXT_PRIMARY),
                                ));
                            });
                    });

                    // Cursor Mode row.
                    panel.spawn(setting_row_node()).with_children(|row| {
                        row.spawn(setting_label_text("Cursor Mode"));
                        row.spawn((
                                Button,
                                Hovered::default(),
                                PauseMenuButton {
                                    kind: PauseMenuButtonKind::CursorMode,
                                },
                                setting_toggle_node(),
                                BackgroundColor(hud_palette::BTN_IDLE_BG),
                                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                                observe(
                                    |_activate: On<Activate>,
                                     mut settings: ResMut<PlayerSettings>,
                                     mut cursor_mode: ResMut<CursorMode>| {
                                        settings.cursor_mode = settings.cursor_mode.toggled();
                                        *cursor_mode = settings.cursor_mode;
                                        save_player_settings(&settings);
                                    },
                                ),
                            ))
                            .with_children(|btn| {
                                btn.spawn((
                                    CursorModeSettingText,
                                    Text::new(settings.cursor_mode.label()),
                                    TextFont {
                                        font_size: FontSize::Px(13.0),
                                        weight: FontWeight::BOLD,
                                        ..default()
                                    },
                                    TextColor(hud_palette::TEXT_PRIMARY),
                                ));
                            });
                    });

                    // Back button.
                    panel
                        .spawn((
                            Button,
                            Hovered::default(),
                            PauseMenuButton {
                                kind: PauseMenuButtonKind::Back,
                            },
                            menu_button_node(),
                            BackgroundColor(hud_palette::BTN_IDLE_BG),
                            BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                            observe(
                                |_activate: On<Activate>, mut state: ResMut<PauseMenuState>| {
                                    state.screen = PauseMenuScreen::Main;
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn(menu_button_text("Back", hud_palette::TEXT_PRIMARY));
                        });
                });
        });
}

/// Handles `Escape` transitions between `Closed`, `Main`, and `Settings`, pausing/resuming
/// `SimClock` cleanly via `SetSimClock` messages.
pub fn pause_menu_input_system(
    keys: Res<ButtonInput<KeyCode>>,
    clock: Option<Res<SimClock>>,
    selected_crew: Option<Res<crate::ui::crew_ui::SelectedCrewState>>,
    mut state: ResMut<PauseMenuState>,
    mut clock_writer: MessageWriter<SetSimClock>,
) {
    state.consumed_escape = false;
    if !keys.just_pressed(KeyCode::Escape) {
        return;
    }

    match state.screen {
        PauseMenuScreen::Settings => {
            state.screen = PauseMenuScreen::Main;
            state.consumed_escape = true;
        }
        PauseMenuScreen::Main => {
            clock_writer.write(resume_from_pause_menu(&mut state));
            state.consumed_escape = true;
        }
        PauseMenuScreen::Closed => {
            // Let `crew_pointer_picking_system` cancel active order mode first.
            if selected_crew.as_deref().is_some_and(|s| s.order_mode) {
                return;
            }
            let currently_paused = clock.as_deref().is_some_and(|c| c.paused);
            clock_writer.write(open_pause_menu(&mut state, currently_paused));
            state.consumed_escape = true;
        }
    }
}

/// Synchronizes pause/settings modal visibility, button styling, and active preference labels.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_pause_menu_system(
    state: Res<PauseMenuState>,
    settings: Option<Res<PlayerSettings>>,
    mut overlay_q: Query<&mut Node, With<PauseMenuOverlayRoot>>,
    mut main_panel_q: Query<
        &mut Node,
        (
            With<PauseMenuMainPanel>,
            Without<PauseMenuOverlayRoot>,
            Without<PauseMenuSettingsPanel>,
        ),
    >,
    mut settings_panel_q: Query<
        &mut Node,
        (
            With<PauseMenuSettingsPanel>,
            Without<PauseMenuOverlayRoot>,
            Without<PauseMenuMainPanel>,
        ),
    >,
    mut buttons_q: Query<(
        &PauseMenuButton,
        &Hovered,
        Has<Pressed>,
        &mut BackgroundColor,
        &mut BorderColor,
    )>,
    mut display_text_q: Query<
        &mut Text,
        (With<DisplayModeSettingText>, Without<CursorModeSettingText>),
    >,
    mut cursor_text_q: Query<
        &mut Text,
        (With<CursorModeSettingText>, Without<DisplayModeSettingText>),
    >,
) {
    let overlay_display = if state.is_open() {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in &mut overlay_q {
        node.display = overlay_display;
    }

    let main_display = if state.screen == PauseMenuScreen::Main {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in &mut main_panel_q {
        node.display = main_display;
    }

    let settings_display = if state.screen == PauseMenuScreen::Settings {
        Display::Flex
    } else {
        Display::None
    };
    for mut node in &mut settings_panel_q {
        node.display = settings_display;
    }

    for (btn, hovered, pressed, mut bg, mut border) in &mut buttons_q {
        let (next_bg, next_border) = pause_button_colors(btn.kind, hovered.get(), pressed);
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }

    if let Some(settings) = settings {
        let display_label = settings.display_mode.label();
        for mut text in &mut display_text_q {
            text.0 = display_label.to_string();
        }
        let cursor_label = settings.cursor_mode.label();
        for mut text in &mut cursor_text_q {
            text.0 = cursor_label.to_string();
        }
    }
}

fn pause_button_colors(kind: PauseMenuButtonKind, hovered: bool, pressed: bool) -> (Color, Color) {
    match kind {
        PauseMenuButtonKind::SaveWip => (DISABLED_BTN_BG, DISABLED_BTN_BORDER),
        PauseMenuButtonKind::Resume => {
            if pressed {
                (hud_palette::BTN_PRESSED_BG, hud_palette::SPEED_1X_BORDER)
            } else if hovered {
                (hud_palette::SPEED_1X_BG, hud_palette::TEXT_PRIMARY)
            } else {
                (hud_palette::SPEED_1X_BG, hud_palette::SPEED_1X_BORDER)
            }
        }
        PauseMenuButtonKind::Quit => {
            if pressed {
                (hud_palette::BTN_PRESSED_BG, QUIT_HOVER_BORDER)
            } else if hovered {
                (QUIT_HOVER_BG, QUIT_HOVER_BORDER)
            } else {
                (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
            }
        }
        PauseMenuButtonKind::Settings
        | PauseMenuButtonKind::DisplayMode
        | PauseMenuButtonKind::CursorMode
        | PauseMenuButtonKind::Back => {
            if pressed {
                (hud_palette::BTN_PRESSED_BG, hud_palette::BTN_HOVER_BORDER)
            } else if hovered {
                (hud_palette::BTN_HOVER_BG, hud_palette::BTN_HOVER_BORDER)
            } else {
                (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
            }
        }
    }
}

fn menu_button_node() -> Node {
    Node {
        padding: UiRect::axes(Val::Px(14.0), Val::Px(10.0)),
        border: UiRect::all(Val::Px(1.5)),
        border_radius: BorderRadius::all(Val::Px(5.0)),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        ..default()
    }
}

fn menu_button_text(label: &str, color: Color) -> (Text, TextFont, TextColor) {
    (
        Text::new(label),
        TextFont {
            font_size: FontSize::Px(15.0),
            weight: FontWeight::BOLD,
            ..default()
        },
        TextColor(color),
    )
}

fn setting_row_node() -> Node {
    Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        column_gap: Val::Px(12.0),
        ..default()
    }
}

fn setting_label_text(label: &str) -> (Text, TextFont, TextColor) {
    (
        Text::new(label),
        TextFont {
            font_size: FontSize::Px(14.0),
            weight: FontWeight::MEDIUM,
            ..default()
        },
        TextColor(hud_palette::TEXT_PRIMARY),
    )
}

fn setting_toggle_node() -> Node {
    Node {
        min_width: Val::Px(190.0),
        padding: UiRect::axes(Val::Px(12.0), Val::Px(8.0)),
        border: UiRect::all(Val::Px(1.5)),
        border_radius: BorderRadius::all(Val::Px(4.0)),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::DisplayMode;

    #[test]
    fn open_and_resume_preserve_prior_clock_pause_state() {
        let mut state = PauseMenuState::default();
        assert!(!state.is_open());

        // Opening while running pauses clock and remembers it was running.
        assert_eq!(
            open_pause_menu(&mut state, false),
            SetSimClock::SetPaused(true)
        );
        assert!(state.is_open());
        assert_eq!(state.screen, PauseMenuScreen::Main);
        assert_eq!(
            resume_from_pause_menu(&mut state),
            SetSimClock::SetPaused(false)
        );
        assert!(!state.is_open());

        // Opening while already paused via Space keeps it paused on Resume.
        assert_eq!(
            open_pause_menu(&mut state, true),
            SetSimClock::SetPaused(true)
        );
        assert_eq!(
            resume_from_pause_menu(&mut state),
            SetSimClock::SetPaused(true)
        );
        assert!(!state.is_open());
    }

    #[test]
    fn display_and_cursor_labels_are_human_readable() {
        assert_eq!(
            DisplayMode::BorderlessFullscreen.label(),
            "Borderless Fullscreen"
        );
        assert_eq!(DisplayMode::Windowed.label(), "Windowed");
        assert_eq!(CursorMode::Hardware.label(), "Hardware (OS)");
        assert_eq!(CursorMode::Software.label(), "Software (Overlay)");
    }
}

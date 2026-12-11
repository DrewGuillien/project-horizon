use bevy::prelude::*;
use project_horizon::{systems::SimPlugin, ui::UiPlugin};

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Project Horizon".into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins((SimPlugin, UiPlugin))
        .run();
}

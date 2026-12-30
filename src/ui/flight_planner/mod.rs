//! Interactive Bezier Flight Planner UI, world-space spline/handle/facing/speed-pip
//! renderer, semi-transparent actual-velocity ghost vector, and tactical flight HUD.
//!
//! Strictly decoupled from simulation mutation: reads `SpaceTransform`, `SpaceVelocity`,
//! `BezierFlightPlan`, `CombatTargetState`, `ShipInteriorGrid`, `Submodule`, and `CrewMember`
//! immutably and emits `SetBezierFlightPlan` / `ClearBezierFlightPlan` command messages.

mod hud;
mod input;
mod math;
mod visuals;

pub use hud::{
    CameraFollowToggleButton, CameraFollowToggleText, CameraZoomBadgeText, ClearFlightPlanButton,
    FacingModeToggleButton, FacingModeToggleText, FireControlStatusPill, FireControlStatusText,
    FlightPlannerHudRoot, FlightTelemetryText, HelmStationStatusPill, HelmStationStatusText,
    WaypointSpeedButton, WaypointSpeedText, spawn_flight_planner_hud_system,
    sync_flight_planner_hud_system,
};
pub use input::flight_planner_input_system;
pub use math::{
    BezierDragTarget, FlightPlannerState, TailForwardHandle, VelocityGhostSpec,
    active_trimmed_segments, adjust_waypoint_speed_command, append_waypoint_command,
    drag_bezier_handle_command, drag_bezier_handle_command_with_agility,
    drag_bezier_handle_command_with_lock, flight_palette, next_facing_mode, pick_bezier_handle,
    pick_bezier_handle_with_lifecycle, remove_waypoint_command, speed_pip_count,
    tail_forward_handle_pos, trim_bezier_segment_from_t, velocity_ghost_spec,
};
pub use visuals::{
    BezierHandleVisual, FlightPartRenderQueries, FlightRenderAssets, FlightSplineCache,
    FlightSplineContainer, FlightVisualsRoot, PenPreviewContainer, VelocityGhostRoot,
    sync_flight_planner_visuals_system,
};

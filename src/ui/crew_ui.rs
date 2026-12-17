//! RTwP crew selection, direct micro-order assignment UI, world-space crew tokens,
//! and diegetic active order paths & target tile glyphs.
//!
//! Strictly decoupled from simulation mutation: systems in this module read `CrewMember`,
//! `CrewLocation`, `CrewExertion`, `ShipInteriorGrid`, and `SimClock` immutably and emit
//! `AssignCrewOrder` messages for `SimPlugin` to apply in `SimCommandSet::Apply`.

use crate::components::{
    BASE_CREW_MAX_HEALTH, CrewExertion, CrewLocation, CrewMember, CrewOrder, CrewRank, Department,
    GridPos, PersistentId, ShipInteriorGrid, ShipTile, SpaceTransform, Submodule,
    SubmoduleCategory, TileKind,
};
use crate::resources::{DataRegistry, SpeciesDef};
use crate::systems::{AssignCrewOrder, is_mannable_station, tile_has_conduit};
use crate::ui::camera::{CameraRig, MainCamera};
use crate::ui::flight_planner::FlightPlannerState;
use crate::ui::hud::hud_palette;
use crate::ui::ship_view::{
    RenderedShipRegistry, ShipRenderAssets, TILE_SIZE, grid_to_local_center,
    resolve_ship_world_transform,
};
use crate::ui::tile_picker::{
    HudInputBlocker, HudPointerBlockers, SelectedTileState, TileTarget, logical_cursor_to_world_2d,
    pick_tile_at_world_pos,
};
use bevy::ecs::entity::Entities;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};
use bevy::window::PrimaryWindow;
use std::collections::HashMap;

/// World-space Z layers strictly below `Z_HULL_ROOF` (`10.0`) so tactical exterior zoom hides them.
pub const Z_ORDER_PATH: f32 = 5.2;
pub const Z_ORDER_TARGET: f32 = 5.4;
pub const Z_CREW_SELECTION: f32 = 6.0;
pub const Z_CREW_TOKEN: f32 = 6.2;
pub const Z_CREW_BADGE: f32 = 6.4;

/// World-space hit radius for selecting a crew token with the pointer.
pub const CREW_PICK_RADIUS: f32 = 20.0;

/// Okabe-Ito colorblind-safe colors for crew departments and order markers.
pub mod crew_palette {
    use bevy::prelude::Color;

    pub const DEPT_HELM: Color = Color::srgb(0.34, 0.71, 0.91); // Sky blue #56B4E9
    pub const DEPT_ENGINEERING: Color = Color::srgb(0.90, 0.62, 0.00); // Orange #E69F00
    pub const DEPT_GUNNERY: Color = Color::srgb(0.84, 0.37, 0.00); // Vermilion #D55E00
    pub const DEPT_MEDBAY: Color = Color::srgb(0.00, 0.62, 0.45); // Bluish green #009E73
    pub const DEPT_LOGISTICS: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const CHASSIS_DARK: Color = Color::srgb(0.09, 0.12, 0.17);
    pub const CHASSIS_DOWNED: Color = Color::srgb(0.28, 0.31, 0.37);
    pub const VISOR_LIGHT: Color = Color::srgb(0.84, 0.90, 0.96);

    pub const RANK_SENIOR: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const RANK_SPECIALIST: Color = Color::srgb(0.78, 0.85, 0.94);
    pub const RANK_JUNIOR: Color = Color::srgb(0.46, 0.54, 0.66);

    pub const SELECT_RING: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const HOVER_RING: Color = Color::srgba(0.34, 0.71, 0.91, 0.88);

    pub const HEALTH_OK: Color = Color::srgb(0.00, 0.62, 0.45);
    pub const HEALTH_WARN: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const HEALTH_CRIT: Color = Color::srgb(0.84, 0.37, 0.00);
    pub const HEALTH_TRACK: Color = Color::srgba(0.04, 0.06, 0.09, 0.92);

    pub const ORDER_MOVE: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const ORDER_REPAIR: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const ORDER_FIGHT_FIRE: Color = Color::srgb(0.84, 0.37, 0.00);
    pub const ORDER_MAN_STATION: Color = Color::srgb(0.00, 0.62, 0.45);
}

/// Presentation-only state tracking hovered/selected `CrewMember` and order-mode toggle.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedCrewState {
    pub hovered: Option<Entity>,
    pub selected: Option<Entity>,
    /// Explicit order-mode toggle (`M` key or HUD button) allowing left-click to issue tile orders.
    pub order_mode: bool,
    /// Set for one frame when crew picking or order-mode consumed a left-click so tile picking
    /// does not inadvertently toggle an underlying door.
    pub consumed_left_click: bool,
}

/// Distinct procedural base body/head silhouette categories derived from `SpeciesDef.silhouette_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeciesSilhouette {
    HumanoidStandard,
}

/// Maps `SpeciesDef.silhouette_id` to a `SpeciesSilhouette` deterministically with safe fallback.
pub fn species_silhouette_for_id(silhouette_id: &str) -> SpeciesSilhouette {
    match silhouette_id.trim().to_ascii_lowercase().as_str() {
        "humanoid_standard" => SpeciesSilhouette::HumanoidStandard,
        _ => SpeciesSilhouette::HumanoidStandard,
    }
}

/// Resolves a human-readable species display name from an optional `SpeciesDef` with safe fallback.
pub fn resolve_species_display_name(species_id: &str, species: Option<&SpeciesDef>) -> String {
    if let Some(def) = species {
        let name = def.display_name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    let trimmed = species_id.trim();
    if trimmed.is_empty() {
        return "Unknown".to_string();
    }
    if trimmed.eq_ignore_ascii_case("human") {
        return "Human".to_string();
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => {
            let rest: String = chars.map(|c| if c == '_' { ' ' } else { c }).collect();
            format!("{}{}", first.to_uppercase(), rest)
        }
        None => "Unknown".to_string(),
    }
}

/// Returns a compact uppercase species badge tag (e.g. `"HUM"`).
pub fn species_badge_tag(species_id: &str, species: Option<&SpeciesDef>) -> String {
    let source = species
        .map(|s| s.id.as_str())
        .filter(|id| !id.trim().is_empty())
        .unwrap_or(species_id);
    let tag: String = source
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(3)
        .collect::<String>()
        .to_ascii_uppercase();
    if tag.is_empty() {
        "UNK".to_string()
    } else {
        tag
    }
}

/// Distinct procedural department badge shapes so crew roles never rely on color alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepartmentBadgeShape {
    ForwardChevron,
    EngineerHexagon,
    CrosshairRhombus,
    MedicalCross,
    LogisticsCrate,
}

/// Pure, testable three-channel visual specification for a `CrewMember` token in world space:
/// 1. `species_silhouette`: base body/head silhouette (`SpeciesDef.silhouette_id`).
/// 2. `department_color` + `badge_shape`: uniform/accent color & distinct department icon.
/// 3. `rank_color` + `rank_border_weight` + `rank_badge_count`: outer frame weight & pip/chevron count.
#[derive(Debug, Clone, PartialEq)]
pub struct CrewVisualSpec {
    pub species_silhouette: SpeciesSilhouette,
    pub department_color: Color,
    pub badge_shape: DepartmentBadgeShape,
    pub rank_color: Color,
    pub rank_border_weight: f32,
    pub rank_badge_count: u8,
    pub health_norm: f32,
    pub health_color: Color,
    pub downed: bool,
}

/// Distinct target glyph silhouettes for active crew orders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderGlyphKind {
    Move,
    Repair,
    FightFire,
    ManStation,
}

/// Pure, testable visual specification for an active `CrewOrder` path and target glyph.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderVisualSpec {
    pub kind: OrderGlyphKind,
    pub target: GridPos,
    pub color: Color,
}

/// Automatically selects the appropriate `CrewOrder` when right-clicking (or order-mode clicking)
/// a `ShipTile` at `pos`, upgrading walkable station tiles (`Helm`, `FireControl`, `Weapon`) to
/// `CrewOrder::ManStation(submodule_id)` when intact.
pub fn order_for_tile_with_stations(
    pos: GridPos,
    tile: &ShipTile,
    submodules: &[(&PersistentId, &Submodule)],
    ship_pid: PersistentId,
) -> Option<CrewOrder> {
    let base = order_for_tile(pos, tile)?;
    if !matches!(base, CrewOrder::MoveToTile { .. }) {
        return Some(base);
    }

    let station = tile
        .submodule_id
        .and_then(|pid| {
            submodules
                .iter()
                .find(|(id, sub)| **id == pid && sub.ship_id == ship_pid)
                .copied()
        })
        .or_else(|| {
            submodules
                .iter()
                .find(|(_, sub)| {
                    sub.ship_id == ship_pid
                        && pos.x() >= sub.grid_pos.x()
                        && pos.x() < sub.grid_pos.x().saturating_add(sub.footprint.width)
                        && pos.y() >= sub.grid_pos.y()
                        && pos.y() < sub.grid_pos.y().saturating_add(sub.footprint.height)
                })
                .copied()
        });

    if let Some((station_pid, sub)) = station
        && is_mannable_station(sub.category)
        && sub.health.is_finite()
        && sub.health > 0.0
    {
        return Some(CrewOrder::ManStation(*station_pid));
    }

    Some(base)
}

/// Automatically selects the appropriate `CrewOrder` when right-clicking (or order-mode clicking)
/// a `ShipTile` at `pos`.
///
/// Deterministic hazard precedence:
/// 1. `FightFire` on burnable tiles with `fire_intensity > 0.0`.
/// 2. `RepairTile` on breached tiles (`breach_severity > 0.0`) or severed conduits.
/// 3. `MoveToTile` on traversable/door tiles (`Floor`, `Corridor`, `BulkheadDoor`, `Airlock`).
/// 4. `None` on intact `HullWall` or `Hardpoint` tiles with no repairable damage.
pub fn order_for_tile(pos: GridPos, tile: &ShipTile) -> Option<CrewOrder> {
    let can_burn = !matches!(tile.kind, TileKind::HullWall | TileKind::Hardpoint);
    if can_burn && tile.fire_intensity.is_finite() && tile.fire_intensity > 0.0 {
        return Some(CrewOrder::FightFire {
            x: pos.x(),
            y: pos.y(),
        });
    }

    let has_breach = tile.breach_severity.is_finite() && tile.breach_severity > 0.0;
    let has_severed_conduit = tile_has_conduit(tile.kind) && !tile.conduit_intact;
    if has_breach || has_severed_conduit {
        return Some(CrewOrder::RepairTile {
            x: pos.x(),
            y: pos.y(),
        });
    }

    if matches!(tile.kind, TileKind::HullWall | TileKind::Hardpoint) {
        None
    } else {
        Some(CrewOrder::MoveToTile {
            x: pos.x(),
            y: pos.y(),
        })
    }
}

/// Returns `(short_tag, glyph, display_name)` for a `Department` (colorblind-safe text + icon cue).
pub const fn department_badge(dept: Department) -> (&'static str, &'static str, &'static str) {
    match dept {
        Department::Helm => ("HLM", "[>]", "Helm"),
        Department::Engineering => ("ENG", "[+]", "Engineering"),
        Department::Gunnery => ("GUN", "[X]", "Gunnery"),
        Department::Medbay => ("MED", "[H]", "Medbay"),
        Department::Logistics => ("LOG", "[=]", "Logistics"),
    }
}

/// Returns a compact rank tag for HUD badges.
pub const fn rank_tag(rank: CrewRank) -> &'static str {
    match rank {
        CrewRank::SeniorOfficer => "SR",
        CrewRank::Specialist => "SPEC",
        CrewRank::Junior => "JR",
    }
}

/// Formats a human-readable, colorblind-safe label for any `CrewOrder`.
pub fn format_crew_order_label(order: &CrewOrder) -> String {
    match order {
        CrewOrder::FollowDepartmentStance => "[~] Dept Stance (Idle)".to_string(),
        CrewOrder::MoveToTile { x, y } => format!("[->] Move to ({x}, {y})"),
        CrewOrder::RepairTile { x, y } => format!("[W] Repair ({x}, {y})"),
        CrewOrder::FightFire { x, y } => format!("[*] Fight Fire ({x}, {y})"),
        CrewOrder::TreatPatient(pid) => format!("[+] Treat Patient #{}", pid.0),
        CrewOrder::ManStation(pid) => format!("[H] Man Station #{}", pid.0),
    }
}

struct CrewHealthDisplay {
    hp: f32,
    max_hp: f32,
    pct: f32,
    norm: f32,
    badge: &'static str,
}

fn crew_health_display(member: &CrewMember) -> CrewHealthDisplay {
    let max_hp = if member.max_health.is_finite() && member.max_health > 0.0 {
        member.max_health
    } else {
        BASE_CREW_MAX_HEALTH
    };
    let hp = if member.health.is_finite() {
        member.health.clamp(0.0, max_hp)
    } else {
        0.0
    };
    let pct = ((hp / max_hp) * 100.0).clamp(0.0, 100.0);
    let badge = if pct <= 0.0 {
        "[X] DOWN"
    } else if pct < 25.0 {
        "[!] CRIT"
    } else if pct < 60.0 {
        "[!] INJURED"
    } else {
        "[OK]"
    };
    CrewHealthDisplay {
        hp,
        max_hp,
        pct,
        norm: (pct / 100.0).clamp(0.0, 1.0),
        badge,
    }
}

/// Formats a compact, legible crew status summary containing species, name, department,
/// `health / max_health`, exertion, and order.
pub fn format_crew_status_summary_for_species(
    member: &CrewMember,
    exertion: Option<CrewExertion>,
    species: Option<&SpeciesDef>,
) -> String {
    let (dept_tag, dept_glyph, dept_name) = department_badge(member.department);
    let rank = rank_tag(member.rank);
    let species_name = resolve_species_display_name(&member.species_id, species);
    let species_tag = species_badge_tag(&member.species_id, species);
    let health = crew_health_display(member);
    let exertion_str = match exertion.unwrap_or(CrewExertion::Idle) {
        CrewExertion::Idle => "Idle",
        CrewExertion::Moving => "Moving",
        CrewExertion::Working => "Working",
        CrewExertion::FightingFire => "Fighting Fire",
    };
    let order_str = format_crew_order_label(&member.current_order);
    format!(
        "[{dept_tag} | {rank}] {}\n\
         Species: [{species_tag}] {species_name}\n\
         Dept:    {dept_glyph} {dept_name} | {exertion_str}\n\
         HP:      {:.0} / {:.0} | {:.0}% {}\n\
         Order:   {order_str}",
        member.name, health.hp, health.max_hp, health.pct, health.badge
    )
}

/// Formats a compact, legible crew status summary with fallback species display formatting.
pub fn format_crew_status_summary(member: &CrewMember, exertion: Option<CrewExertion>) -> String {
    format_crew_status_summary_for_species(member, exertion, None)
}

/// Derives the pure, colorblind-safe three-channel visual specification for a `CrewMember`
/// using an optional `SpeciesDef` lookup.
pub fn crew_visual_spec_for_species(
    member: &CrewMember,
    species: Option<&SpeciesDef>,
) -> CrewVisualSpec {
    let species_silhouette = species
        .map(|s| species_silhouette_for_id(&s.silhouette_id))
        .unwrap_or(SpeciesSilhouette::HumanoidStandard);

    let (department_color, badge_shape) = match member.department {
        Department::Helm => (
            crew_palette::DEPT_HELM,
            DepartmentBadgeShape::ForwardChevron,
        ),
        Department::Engineering => (
            crew_palette::DEPT_ENGINEERING,
            DepartmentBadgeShape::EngineerHexagon,
        ),
        Department::Gunnery => (
            crew_palette::DEPT_GUNNERY,
            DepartmentBadgeShape::CrosshairRhombus,
        ),
        Department::Medbay => (
            crew_palette::DEPT_MEDBAY,
            DepartmentBadgeShape::MedicalCross,
        ),
        Department::Logistics => (
            crew_palette::DEPT_LOGISTICS,
            DepartmentBadgeShape::LogisticsCrate,
        ),
    };
    let (rank_color, rank_border_weight, rank_badge_count) = match member.rank {
        CrewRank::Junior => (crew_palette::RANK_JUNIOR, 1.5, 1),
        CrewRank::Specialist => (crew_palette::RANK_SPECIALIST, 2.5, 2),
        CrewRank::SeniorOfficer => (crew_palette::RANK_SENIOR, 3.5, 3),
    };

    let health = crew_health_display(member);
    let downed = health.pct <= 0.0;
    let health_color = if health.pct < 25.0 {
        crew_palette::HEALTH_CRIT
    } else if health.pct < 60.0 {
        crew_palette::HEALTH_WARN
    } else {
        crew_palette::HEALTH_OK
    };

    CrewVisualSpec {
        species_silhouette,
        department_color,
        badge_shape,
        rank_color,
        rank_border_weight,
        rank_badge_count,
        health_norm: health.norm,
        health_color,
        downed,
    }
}

/// Derives the pure, colorblind-safe visual specification for a `CrewMember` with fallback species silhouette.
pub fn crew_visual_spec(member: &CrewMember) -> CrewVisualSpec {
    crew_visual_spec_for_species(member, None)
}

/// Derives the visual specification for an active tile-targeted `CrewOrder`, or `None` when idle.
pub fn order_visual_spec(order: &CrewOrder) -> Option<OrderVisualSpec> {
    order_visual_spec_with_target(order, None)
}

/// Derives the visual specification for an active `CrewOrder`, resolving `CrewOrder::ManStation`
/// when `station_target` tile coordinates are provided.
pub fn order_visual_spec_with_target(
    order: &CrewOrder,
    station_target: Option<GridPos>,
) -> Option<OrderVisualSpec> {
    match *order {
        CrewOrder::MoveToTile { x, y } => Some(OrderVisualSpec {
            kind: OrderGlyphKind::Move,
            target: GridPos(x, y),
            color: crew_palette::ORDER_MOVE,
        }),
        CrewOrder::RepairTile { x, y } => Some(OrderVisualSpec {
            kind: OrderGlyphKind::Repair,
            target: GridPos(x, y),
            color: crew_palette::ORDER_REPAIR,
        }),
        CrewOrder::FightFire { x, y } => Some(OrderVisualSpec {
            kind: OrderGlyphKind::FightFire,
            target: GridPos(x, y),
            color: crew_palette::ORDER_FIGHT_FIRE,
        }),
        CrewOrder::ManStation(_) => station_target.map(|target| OrderVisualSpec {
            kind: OrderGlyphKind::ManStation,
            target,
            color: crew_palette::ORDER_MAN_STATION,
        }),
        CrewOrder::FollowDepartmentStance | CrewOrder::TreatPatient(_) => None,
    }
}

/// Computes the ship-local 2D position of a crew member, interpolating along `loc.path[0]`.
pub fn crew_local_position(loc: &CrewLocation, grid: &ShipInteriorGrid) -> Vec2 {
    let base = grid_to_local_center(
        loc.tile.x(),
        loc.tile.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    if let Some(&next) = loc.path.first()
        && loc.move_progress.is_finite()
        && loc.move_progress > 0.0
    {
        let next_pos = grid_to_local_center(next.x(), next.y(), grid.width, grid.height, TILE_SIZE);
        return base.lerp(next_pos, loc.move_progress.clamp(0.0, 1.0));
    }
    base
}

/// Computes the world-space 2D position of a crew member given their ship's `Transform`.
pub fn crew_world_position(
    loc: &CrewLocation,
    grid: &ShipInteriorGrid,
    ship_transform: &Transform,
) -> Vec2 {
    let local = crew_local_position(loc, grid);
    ship_transform
        .to_matrix()
        .transform_point3(local.extend(0.0))
        .truncate()
}

/// Picks the closest crew entity within `CREW_PICK_RADIUS` of `world_pos`.
pub fn pick_crew_at_world_pos<'a>(
    world_pos: Vec2,
    crew: impl Iterator<Item = (Entity, &'a CrewLocation)>,
    ships: &HashMap<PersistentId, (&'a ShipInteriorGrid, Transform)>,
) -> Option<Entity> {
    if !world_pos.is_finite() {
        return None;
    }

    let max_dist_sq = CREW_PICK_RADIUS * CREW_PICK_RADIUS;
    let mut best: Option<(f32, u64, Entity)> = None;

    for (entity, loc) in crew {
        let Some(&(grid, ship_transform)) = ships.get(&loc.ship_id) else {
            continue;
        };
        let pos = crew_world_position(loc, grid, &ship_transform);
        let dist_sq = pos.distance_squared(world_pos);
        if dist_sq <= max_dist_sq {
            let bits = entity.to_bits();
            let replace = match best {
                None => true,
                Some((best_dist_sq, best_bits, _)) => {
                    dist_sq < best_dist_sq - 1e-4
                        || ((dist_sq - best_dist_sq).abs() <= 1e-4 && bits < best_bits)
                }
            };
            if replace {
                best = Some((dist_sq, bits, entity));
            }
        }
    }

    best.map(|(_, _, entity)| entity)
}

/// Shared procedural `ColorMaterial` and rank-frame mesh cache for crew tokens, selection rings, and order markers.
#[derive(Resource, Clone)]
pub struct CrewRenderAssets {
    pub rank_frame_junior: Handle<Mesh>,
    pub rank_frame_specialist: Handle<Mesh>,
    pub rank_frame_senior: Handle<Mesh>,
    pub dept_helm_mat: Handle<ColorMaterial>,
    pub dept_engineering_mat: Handle<ColorMaterial>,
    pub dept_gunnery_mat: Handle<ColorMaterial>,
    pub dept_medbay_mat: Handle<ColorMaterial>,
    pub dept_logistics_mat: Handle<ColorMaterial>,
    pub chassis_dark_mat: Handle<ColorMaterial>,
    pub chassis_downed_mat: Handle<ColorMaterial>,
    pub visor_light_mat: Handle<ColorMaterial>,
    pub rank_senior_mat: Handle<ColorMaterial>,
    pub rank_specialist_mat: Handle<ColorMaterial>,
    pub rank_junior_mat: Handle<ColorMaterial>,
    pub select_ring_mat: Handle<ColorMaterial>,
    pub hover_ring_mat: Handle<ColorMaterial>,
    pub health_ok_mat: Handle<ColorMaterial>,
    pub health_warn_mat: Handle<ColorMaterial>,
    pub health_crit_mat: Handle<ColorMaterial>,
    pub health_track_mat: Handle<ColorMaterial>,
    pub order_move_mat: Handle<ColorMaterial>,
    pub order_repair_mat: Handle<ColorMaterial>,
    pub order_fire_mat: Handle<ColorMaterial>,
    pub order_station_mat: Handle<ColorMaterial>,
}

impl FromWorld for CrewRenderAssets {
    fn from_world(world: &mut World) -> Self {
        let (rank_frame_junior, rank_frame_specialist, rank_frame_senior) = {
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            (
                meshes.add(Annulus::new(0.45, 0.50)),
                meshes.add(Annulus::new(0.40, 0.50)),
                meshes.add(Annulus::new(0.34, 0.50)),
            )
        };
        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            rank_frame_junior,
            rank_frame_specialist,
            rank_frame_senior,
            dept_helm_mat: materials.add(ColorMaterial::from_color(crew_palette::DEPT_HELM)),
            dept_engineering_mat: materials
                .add(ColorMaterial::from_color(crew_palette::DEPT_ENGINEERING)),
            dept_gunnery_mat: materials.add(ColorMaterial::from_color(crew_palette::DEPT_GUNNERY)),
            dept_medbay_mat: materials.add(ColorMaterial::from_color(crew_palette::DEPT_MEDBAY)),
            dept_logistics_mat: materials
                .add(ColorMaterial::from_color(crew_palette::DEPT_LOGISTICS)),
            chassis_dark_mat: materials.add(ColorMaterial::from_color(crew_palette::CHASSIS_DARK)),
            chassis_downed_mat: materials
                .add(ColorMaterial::from_color(crew_palette::CHASSIS_DOWNED)),
            visor_light_mat: materials.add(ColorMaterial::from_color(crew_palette::VISOR_LIGHT)),
            rank_senior_mat: materials.add(ColorMaterial::from_color(crew_palette::RANK_SENIOR)),
            rank_specialist_mat: materials
                .add(ColorMaterial::from_color(crew_palette::RANK_SPECIALIST)),
            rank_junior_mat: materials.add(ColorMaterial::from_color(crew_palette::RANK_JUNIOR)),
            select_ring_mat: materials.add(ColorMaterial::from_color(crew_palette::SELECT_RING)),
            hover_ring_mat: materials.add(ColorMaterial::from_color(crew_palette::HOVER_RING)),
            health_ok_mat: materials.add(ColorMaterial::from_color(crew_palette::HEALTH_OK)),
            health_warn_mat: materials.add(ColorMaterial::from_color(crew_palette::HEALTH_WARN)),
            health_crit_mat: materials.add(ColorMaterial::from_color(crew_palette::HEALTH_CRIT)),
            health_track_mat: materials.add(ColorMaterial::from_color(crew_palette::HEALTH_TRACK)),
            order_move_mat: materials.add(ColorMaterial::from_color(crew_palette::ORDER_MOVE)),
            order_repair_mat: materials.add(ColorMaterial::from_color(crew_palette::ORDER_REPAIR)),
            order_fire_mat: materials
                .add(ColorMaterial::from_color(crew_palette::ORDER_FIGHT_FIRE)),
            order_station_mat: materials
                .add(ColorMaterial::from_color(crew_palette::ORDER_MAN_STATION)),
        }
    }
}

/// Tracks rendered world-space entities per `CrewMember`.
#[derive(Resource, Default, Debug)]
pub struct RenderedCrewRegistry {
    pub crew_roots: HashMap<Entity, Entity>,
}

/// Visual root entity for a single rendered `CrewMember` token.
#[derive(Component, Debug, Clone)]
pub struct CrewVisualRoot {
    pub crew_entity: Entity,
    pub ship_id: PersistentId,
    pub head_chassis: Entity,
    pub body_chassis: Entity,
    pub selection_ring: Entity,
    pub hover_ring: Entity,
    pub health_bar_fill: Entity,
    pub downed_markers: Vec<Entity>,
    pub target_glyph_root: Entity,
    pub target_move_parts: Vec<Entity>,
    pub target_repair_parts: Vec<Entity>,
    pub target_fire_parts: Vec<Entity>,
    pub target_station_parts: Vec<Entity>,
    pub path_container: Entity,
    pub last_rendered_tile: GridPos,
    pub last_rendered_path: Vec<GridPos>,
    pub last_rendered_order: CrewOrder,
}

/// Marker component for the world-space selection highlight ring around a crew member.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewSelectionRing {
    pub crew_entity: Entity,
}

/// Marker component for a crew member's world-space active order target tile glyph.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewOrderTargetGlyph {
    pub crew_entity: Entity,
}

/// Marker component for each world-space path segment / waypoint of an active crew order.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewOrderPathSegment {
    pub crew_entity: Entity,
}

/// Marker component for the pinned bottom-left selected crew status HUD card.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewStatusHudRoot;

/// Marker component for the selected crew header text (`[DEPT | RANK] Name`).
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewHudHeaderText;

/// Marker component for the selected crew department/health telemetry text.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewHudStatsText;

/// Marker component for the selected crew HUD health bar fill node.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewHudHealthBarFill;

/// Marker component for the selected crew current order text.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewHudOrderText;

/// Marker component for the Order Mode toggle button in the crew status HUD card.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewOrderModeButton;

/// Marker component for the Order Mode toggle button text.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewOrderModeText;

/// Marker component for the Cancel Order (`FollowDepartmentStance`) button.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewCancelOrderButton;

/// Marker component for the Deselect Crew `[X]` button.
#[derive(Component, Debug, Clone, Copy)]
pub struct CrewDeselectButton;

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn try_emit_tile_order(
    crew_entity: Entity,
    target: Option<TileTarget>,
    ships: &Query<(
        Entity,
        &PersistentId,
        &ShipInteriorGrid,
        Option<&SpaceTransform>,
        Option<&Transform>,
    )>,
    submodules: &[(&PersistentId, &Submodule)],
    crew: &Query<(Entity, &CrewMember, &CrewLocation)>,
    order_writer: &mut MessageWriter<AssignCrewOrder>,
) -> bool {
    let Some(target) = target else {
        return false;
    };
    let Ok((_, ship_pid, grid, _, _)) = ships.get(target.ship_entity) else {
        return false;
    };
    let Ok((_, member, loc)) = crew.get(crew_entity) else {
        return false;
    };
    if !member.health.is_finite() || member.health <= 0.0 || loc.ship_id != *ship_pid {
        return false;
    }
    let Some(tile) = grid.get(target.pos.x(), target.pos.y()) else {
        return false;
    };
    let Some(order) = order_for_tile_with_stations(target.pos, tile, submodules, *ship_pid) else {
        return false;
    };
    order_writer.write(AssignCrewOrder { crew_entity, order });
    true
}

#[allow(clippy::type_complexity)]
fn try_emit_man_station_hotkey(
    crew_entity: Entity,
    tile_target: Option<TileTarget>,
    ships: &Query<(
        Entity,
        &PersistentId,
        &ShipInteriorGrid,
        Option<&SpaceTransform>,
        Option<&Transform>,
    )>,
    submodules: &[(&PersistentId, &Submodule)],
    crew: &Query<(Entity, &CrewMember, &CrewLocation)>,
    order_writer: &mut MessageWriter<AssignCrewOrder>,
) -> bool {
    let Ok((_, member, loc)) = crew.get(crew_entity) else {
        return false;
    };
    if !member.health.is_finite() || member.health <= 0.0 {
        return false;
    }

    if let Some(target) = tile_target
        && let Ok((_, ship_pid, grid, _, _)) = ships.get(target.ship_entity)
        && *ship_pid == loc.ship_id
        && let Some(tile) = grid.get(target.pos.x(), target.pos.y())
        && let Some(CrewOrder::ManStation(station_pid)) =
            order_for_tile_with_stations(target.pos, tile, submodules, *ship_pid)
    {
        order_writer.write(AssignCrewOrder {
            crew_entity,
            order: CrewOrder::ManStation(station_pid),
        });
        return true;
    }

    if let Some((helm_pid, _)) = submodules.iter().find(|(_, sub)| {
        sub.ship_id == loc.ship_id
            && sub.category == SubmoduleCategory::Helm
            && sub.health.is_finite()
            && sub.health > 0.0
    }) {
        order_writer.write(AssignCrewOrder {
            crew_entity,
            order: CrewOrder::ManStation(**helm_pid),
        });
        return true;
    }
    false
}

/// Handles crew selection (left-click), Order Mode (`M` / `Escape`), `[H]` Man Station hotkey,
/// and micro-order emission (right-click without drag or Order Mode left-click) without mutating
/// `CrewMember` directly.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn crew_pointer_picking_system(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &Transform, &GlobalTransform), With<MainCamera>>,
    rig: Res<CameraRig>,
    ships: Query<(
        Entity,
        &PersistentId,
        &ShipInteriorGrid,
        Option<&SpaceTransform>,
        Option<&Transform>,
    )>,
    submodules: Query<(&PersistentId, &Submodule)>,
    crew: Query<(Entity, &CrewMember, &CrewLocation)>,
    hud_blockers: HudPointerBlockers,
    planner_state: Option<Res<FlightPlannerState>>,
    selected_tile: Option<Res<SelectedTileState>>,
    mut selected_crew: ResMut<SelectedCrewState>,
    mut order_writer: MessageWriter<AssignCrewOrder>,
) {
    selected_crew.consumed_left_click = false;

    // Clear stale selection if the crew entity despawned.
    if let Some(sel) = selected_crew.selected
        && crew.get(sel).is_err()
    {
        selected_crew.selected = None;
        selected_crew.order_mode = false;
    }

    if keys.just_pressed(KeyCode::Escape) {
        if selected_crew.order_mode {
            selected_crew.order_mode = false;
        } else {
            selected_crew.selected = None;
        }
    }

    if keys.just_pressed(KeyCode::KeyM) && selected_crew.selected.is_some() {
        selected_crew.order_mode = !selected_crew.order_mode;
    }

    let all_subs: Vec<(&PersistentId, &Submodule)> = submodules.iter().collect();

    if keys.just_pressed(KeyCode::KeyH)
        && let Some(crew_entity) = selected_crew.selected
    {
        let tile_hint = selected_tile
            .as_deref()
            .and_then(|s| s.hovered.or(s.selected));
        if try_emit_man_station_hotkey(
            crew_entity,
            tile_hint,
            &ships,
            &all_subs,
            &crew,
            &mut order_writer,
        ) {
            selected_crew.order_mode = false;
        }
    }

    if hud_blockers.is_blocked() || planner_state.is_some_and(|p| p.planner_mode) {
        selected_crew.hovered = None;
        return;
    }

    let Ok(window) = windows.single() else {
        selected_crew.hovered = None;
        return;
    };
    let Some(cursor_logical) = window.cursor_position() else {
        selected_crew.hovered = None;
        return;
    };
    let Ok((camera, cam_transform, cam_global)) = cameras.single() else {
        selected_crew.hovered = None;
        return;
    };

    let world_pos = camera
        .viewport_to_world_2d(cam_global, cursor_logical)
        .ok()
        .or_else(|| {
            logical_cursor_to_world_2d(
                cursor_logical,
                Vec2::new(window.width(), window.height()),
                cam_transform.translation.truncate(),
                rig.current_scale,
            )
        });
    let Some(world_pos) = world_pos else {
        selected_crew.hovered = None;
        return;
    };

    let mut ship_map: HashMap<PersistentId, (&ShipInteriorGrid, Transform)> = HashMap::new();
    let mut resolved_ships: Vec<(Entity, &ShipInteriorGrid, Transform)> = Vec::new();
    for (e, pid, grid, st, bt) in &ships {
        let tf = resolve_ship_world_transform(st, bt);
        ship_map.insert(*pid, (grid, tf));
        resolved_ships.push((e, grid, tf));
    }

    let hovered_crew = pick_crew_at_world_pos(
        world_pos,
        crew.iter().map(|(e, _, loc)| (e, loc)),
        &ship_map,
    );
    selected_crew.hovered = hovered_crew;

    let hovered_tile = pick_tile_at_world_pos(
        world_pos,
        resolved_ships
            .iter()
            .map(|(e, grid, tf)| (*e, *grid, Some(tf))),
    );

    if mouse_buttons.just_pressed(MouseButton::Left) {
        if selected_crew.order_mode
            && let Some(crew_entity) = selected_crew.selected
        {
            try_emit_tile_order(
                crew_entity,
                hovered_tile,
                &ships,
                &all_subs,
                &crew,
                &mut order_writer,
            );
            selected_crew.order_mode = false;
            selected_crew.consumed_left_click = true;
            return;
        }

        if let Some(crew_entity) = hovered_crew {
            selected_crew.selected = Some(crew_entity);
            selected_crew.consumed_left_click = true;
        } else if hovered_tile.is_none() {
            selected_crew.selected = None;
            selected_crew.order_mode = false;
        }
    }

    if rig.right_click_released
        && let Some(crew_entity) = selected_crew.selected
        && try_emit_tile_order(
            crew_entity,
            hovered_tile,
            &ships,
            &all_subs,
            &crew,
            &mut order_writer,
        )
    {
        selected_crew.order_mode = false;
    }
}

/// Spawns and updates world-space crew tokens, selection rings, health micro-bars,
/// active order paths, and target tile glyphs (strictly read-only on simulation state).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_crew_visuals_system(
    mut commands: Commands,
    entities: &Entities,
    ship_assets: Res<ShipRenderAssets>,
    crew_assets: Res<CrewRenderAssets>,
    catalog: Option<Res<DataRegistry>>,
    ship_registry: Res<RenderedShipRegistry>,
    mut crew_registry: ResMut<RenderedCrewRegistry>,
    selected_crew: Res<SelectedCrewState>,
    ships: Query<(&PersistentId, &ShipInteriorGrid)>,
    submodules: Query<(&PersistentId, &Submodule)>,
    crew_query: Query<(Entity, &CrewMember, &CrewLocation)>,
    mut visual_roots: Query<(&mut CrewVisualRoot, &mut Transform)>,
    mut part_transforms: Query<
        &mut Transform,
        (Without<CrewVisualRoot>, Without<ShipInteriorGrid>),
    >,
    mut visibility_query: Query<&mut Visibility>,
    mut material_query: Query<&mut MeshMaterial2d<ColorMaterial>>,
    mut removed_crew: RemovedComponents<CrewMember>,
) {
    // 1. Despawn visual hierarchies for removed crew members.
    for removed_entity in removed_crew.read() {
        if let Some(root_entity) = crew_registry.crew_roots.remove(&removed_entity) {
            if let Ok((root, _)) = visual_roots.get(root_entity) {
                if entities.contains(root.target_glyph_root) {
                    commands.entity(root.target_glyph_root).despawn();
                }
                if entities.contains(root.path_container) {
                    commands.entity(root.path_container).despawn();
                }
            }
            if entities.contains(root_entity) {
                commands.entity(root_entity).despawn();
            }
        }
    }

    let mut ship_grids: HashMap<PersistentId, &ShipInteriorGrid> = HashMap::new();
    for (pid, grid) in &ships {
        ship_grids.insert(*pid, grid);
    }

    // 2. Spawn visual hierarchies for newly spawned crew members.
    for (crew_entity, member, loc) in &crew_query {
        if crew_registry.crew_roots.contains_key(&crew_entity) {
            continue;
        }
        let Some(&ship_root) = ship_registry.ship_pid_to_root.get(&loc.ship_id) else {
            continue;
        };
        let Some(grid) = ship_grids.get(&loc.ship_id) else {
            continue;
        };

        let species_def = catalog
            .as_deref()
            .and_then(|r| r.species(&member.species_id));
        let root_entity = spawn_crew_visual_hierarchy(
            &mut commands,
            &ship_assets,
            &crew_assets,
            ship_root,
            crew_entity,
            member,
            species_def,
            loc,
            grid,
        );
        crew_registry.crew_roots.insert(crew_entity, root_entity);
    }

    // 3. Synchronize crew positions, health micro-bars, selection rings, and active order paths/targets.
    for (crew_entity, member, loc) in &crew_query {
        let Some(&root_entity) = crew_registry.crew_roots.get(&crew_entity) else {
            continue;
        };
        let Some(grid) = ship_grids.get(&loc.ship_id) else {
            continue;
        };
        let Ok((mut root, mut root_tf)) = visual_roots.get_mut(root_entity) else {
            continue;
        };

        let local_pos = crew_local_position(loc, grid);
        root_tf.translation.x = local_pos.x;
        root_tf.translation.y = local_pos.y;
        root_tf.translation.z = Z_CREW_TOKEN;

        let species_def = catalog
            .as_deref()
            .and_then(|r| r.species(&member.species_id));
        let spec = crew_visual_spec_for_species(member, species_def);
        let is_selected = selected_crew.selected == Some(crew_entity);
        let is_hovered = !is_selected && selected_crew.hovered == Some(crew_entity);

        if let Ok(mut vis) = visibility_query.get_mut(root.selection_ring) {
            *vis = if is_selected {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
        if let Ok(mut vis) = visibility_query.get_mut(root.hover_ring) {
            *vis = if is_hovered {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }

        // Update chassis downed state and health bar.
        let chassis_mat = if spec.downed {
            crew_assets.chassis_downed_mat.clone()
        } else {
            crew_assets.chassis_dark_mat.clone()
        };
        for chassis_e in [root.head_chassis, root.body_chassis] {
            if let Ok(mut mat) = material_query.get_mut(chassis_e) {
                mat.0 = chassis_mat.clone();
            }
        }
        for &downed_e in &root.downed_markers {
            if let Ok(mut vis) = visibility_query.get_mut(downed_e) {
                *vis = if spec.downed {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                };
            }
        }
        if let Ok(mut bar_tf) = part_transforms.get_mut(root.health_bar_fill) {
            let max_w = 24.0;
            let fill_w = (spec.health_norm * max_w).max(0.0);
            bar_tf.scale.x = fill_w.max(0.001);
            bar_tf.translation.x = -max_w * 0.5 + fill_w * 0.5;
        }
        if let Ok(mut bar_vis) = visibility_query.get_mut(root.health_bar_fill) {
            *bar_vis = if spec.health_norm > 0.005 {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
        if let Ok(mut bar_mat) = material_query.get_mut(root.health_bar_fill) {
            bar_mat.0 = if spec.health_norm < 0.25 {
                crew_assets.health_crit_mat.clone()
            } else if spec.health_norm < 0.60 {
                crew_assets.health_warn_mat.clone()
            } else {
                crew_assets.health_ok_mat.clone()
            };
        }

        // Rebuild order path segments & target glyph whenever tile, path, or active order changes.
        if root.last_rendered_tile != loc.tile
            || root.last_rendered_path != loc.path
            || root.last_rendered_order != member.current_order
        {
            let station_target = match member.current_order {
                CrewOrder::ManStation(station_pid) => loc.path.last().copied().or_else(|| {
                    submodules
                        .iter()
                        .find(|(pid, sub)| **pid == station_pid && sub.ship_id == loc.ship_id)
                        .map(|(_, sub)| sub.grid_pos)
                }),
                _ => None,
            };
            sync_crew_order_visuals(
                &mut commands,
                &ship_assets,
                &crew_assets,
                grid,
                crew_entity,
                loc,
                &member.current_order,
                station_target,
                &root,
                &mut part_transforms,
                &mut visibility_query,
            );
            root.last_rendered_tile = loc.tile;
            root.last_rendered_path = loc.path.clone();
            root.last_rendered_order = member.current_order.clone();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_crew_visual_hierarchy(
    commands: &mut Commands,
    ship_assets: &ShipRenderAssets,
    crew_assets: &CrewRenderAssets,
    ship_root: Entity,
    crew_entity: Entity,
    member: &CrewMember,
    species_def: Option<&SpeciesDef>,
    loc: &CrewLocation,
    grid: &ShipInteriorGrid,
) -> Entity {
    let spec = crew_visual_spec_for_species(member, species_def);
    let local_pos = crew_local_position(loc, grid);
    let dept_mat = match member.department {
        Department::Helm => crew_assets.dept_helm_mat.clone(),
        Department::Engineering => crew_assets.dept_engineering_mat.clone(),
        Department::Gunnery => crew_assets.dept_gunnery_mat.clone(),
        Department::Medbay => crew_assets.dept_medbay_mat.clone(),
        Department::Logistics => crew_assets.dept_logistics_mat.clone(),
    };
    let (rank_mat, rank_frame_mesh) = match member.rank {
        CrewRank::SeniorOfficer => (
            crew_assets.rank_senior_mat.clone(),
            crew_assets.rank_frame_senior.clone(),
        ),
        CrewRank::Specialist => (
            crew_assets.rank_specialist_mat.clone(),
            crew_assets.rank_frame_specialist.clone(),
        ),
        CrewRank::Junior => (
            crew_assets.rank_junior_mat.clone(),
            crew_assets.rank_frame_junior.clone(),
        ),
    };

    let mut selection_ring = Entity::PLACEHOLDER;
    let mut hover_ring = Entity::PLACEHOLDER;
    let mut head_chassis = Entity::PLACEHOLDER;
    let mut body_chassis = Entity::PLACEHOLDER;
    let mut health_bar_fill = Entity::PLACEHOLDER;
    let mut downed_markers = Vec::with_capacity(2);

    let root_entity = commands
        .spawn((
            ChildOf(ship_root),
            Transform::from_xyz(local_pos.x, local_pos.y, Z_CREW_TOKEN),
            Visibility::Inherited,
        ))
        .with_children(|parent| {
            // Selection highlight ring + corner brackets (hidden unless selected).
            selection_ring = parent
                .spawn((
                    CrewSelectionRing { crew_entity },
                    Mesh2d(ship_assets.annulus.clone()),
                    MeshMaterial2d(crew_assets.select_ring_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, Z_CREW_SELECTION - Z_CREW_TOKEN)
                        .with_scale(Vec3::new(37.0, 37.0, 1.0)),
                    Visibility::Hidden,
                ))
                .with_children(|ring| {
                    for angle in [
                        0.0_f32,
                        std::f32::consts::FRAC_PI_2,
                        std::f32::consts::PI,
                        -std::f32::consts::FRAC_PI_2,
                    ] {
                        let offset = Vec2::from_angle(angle) * 0.52;
                        ring.spawn((
                            Mesh2d(ship_assets.unit_square.clone()),
                            MeshMaterial2d(crew_assets.select_ring_mat.clone()),
                            Transform::from_xyz(offset.x, offset.y, 0.05)
                                .with_rotation(Quat::from_rotation_z(angle))
                                .with_scale(Vec3::new(0.18, 0.09, 1.0)),
                        ));
                    }
                })
                .id();

            // Hover highlight ring.
            hover_ring = parent
                .spawn((
                    Mesh2d(ship_assets.annulus.clone()),
                    MeshMaterial2d(crew_assets.hover_ring_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, Z_CREW_SELECTION - Z_CREW_TOKEN - 0.05)
                        .with_scale(Vec3::new(34.0, 34.0, 1.0)),
                    Visibility::Hidden,
                ))
                .id();

            // Channel 3 (Rank): outer frame/border weight + chevron pip badges (never obscures silhouette).
            parent.spawn((
                Mesh2d(rank_frame_mesh),
                MeshMaterial2d(rank_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(30.0, 30.0, 1.0)),
            ));
            let badge_z = Z_CREW_BADGE - Z_CREW_TOKEN;
            for pip_idx in 0..spec.rank_badge_count {
                let pip_y = 2.0 + f32::from(pip_idx) * 4.2;
                parent.spawn((
                    Mesh2d(ship_assets.triangle_right.clone()),
                    MeshMaterial2d(rank_mat.clone()),
                    Transform::from_xyz(14.5, pip_y, badge_z + 0.04)
                        .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2))
                        .with_scale(Vec3::new(4.2, 4.8, 1.0)),
                ));
            }

            // Channel 1 (Species silhouette) + Channel 2 (Department uniform & icon).
            match spec.species_silhouette {
                SpeciesSilhouette::HumanoidStandard => {
                    head_chassis = parent
                        .spawn((
                            Mesh2d(ship_assets.circle.clone()),
                            MeshMaterial2d(crew_assets.chassis_dark_mat.clone()),
                            Transform::from_xyz(0.0, 6.0, 0.1).with_scale(Vec3::new(9.5, 9.5, 1.0)),
                        ))
                        .id();
                    parent.spawn((
                        Mesh2d(ship_assets.unit_square.clone()),
                        MeshMaterial2d(crew_assets.visor_light_mat.clone()),
                        Transform::from_xyz(0.0, 6.5, 0.14).with_scale(Vec3::new(5.8, 1.9, 1.0)),
                    ));

                    body_chassis = parent
                        .spawn((
                            Mesh2d(ship_assets.hexagon.clone()),
                            MeshMaterial2d(crew_assets.chassis_dark_mat.clone()),
                            Transform::from_xyz(0.0, -3.5, 0.1)
                                .with_scale(Vec3::new(18.5, 11.5, 1.0)),
                        ))
                        .id();

                    // Primary Department uniform torso/shoulders + dark medallion backing for chest icon.
                    parent.spawn((
                        Mesh2d(ship_assets.unit_square.clone()),
                        MeshMaterial2d(dept_mat.clone()),
                        Transform::from_xyz(0.0, -3.5, 0.12).with_scale(Vec3::new(15.5, 8.0, 1.0)),
                    ));
                    parent.spawn((
                        Mesh2d(ship_assets.circle.clone()),
                        MeshMaterial2d(crew_assets.chassis_dark_mat.clone()),
                        Transform::from_xyz(0.0, -3.5, 0.15).with_scale(Vec3::new(10.5, 10.5, 1.0)),
                    ));
                }
            }

            // Department distinct icon shape (colorblind-safe shape + Okabe-Ito color).
            let chest_y = -3.5_f32;
            match spec.badge_shape {
                DepartmentBadgeShape::ForwardChevron => {
                    parent.spawn((
                        Mesh2d(ship_assets.triangle_right.clone()),
                        MeshMaterial2d(dept_mat),
                        Transform::from_xyz(0.5, chest_y, badge_z)
                            .with_scale(Vec3::new(8.5, 8.5, 1.0)),
                    ));
                }
                DepartmentBadgeShape::EngineerHexagon => {
                    parent.spawn((
                        Mesh2d(ship_assets.hexagon.clone()),
                        MeshMaterial2d(dept_mat),
                        Transform::from_xyz(0.0, chest_y, badge_z)
                            .with_scale(Vec3::new(9.0, 9.0, 1.0)),
                    ));
                }
                DepartmentBadgeShape::CrosshairRhombus => {
                    parent.spawn((
                        Mesh2d(ship_assets.rhombus.clone()),
                        MeshMaterial2d(dept_mat),
                        Transform::from_xyz(0.0, chest_y, badge_z)
                            .with_scale(Vec3::new(9.0, 9.0, 1.0)),
                    ));
                }
                DepartmentBadgeShape::MedicalCross => {
                    parent.spawn((
                        Mesh2d(ship_assets.unit_square.clone()),
                        MeshMaterial2d(dept_mat.clone()),
                        Transform::from_xyz(0.0, chest_y, badge_z)
                            .with_scale(Vec3::new(8.5, 2.8, 1.0)),
                    ));
                    parent.spawn((
                        Mesh2d(ship_assets.unit_square.clone()),
                        MeshMaterial2d(dept_mat),
                        Transform::from_xyz(0.0, chest_y, badge_z + 0.02)
                            .with_scale(Vec3::new(2.8, 8.5, 1.0)),
                    ));
                }
                DepartmentBadgeShape::LogisticsCrate => {
                    parent.spawn((
                        Mesh2d(ship_assets.unit_square.clone()),
                        MeshMaterial2d(dept_mat),
                        Transform::from_xyz(0.0, chest_y, badge_z)
                            .with_scale(Vec3::new(7.5, 7.5, 1.0)),
                    ));
                }
            }

            // Downed X overlay (hidden while healthy).
            for angle in [std::f32::consts::FRAC_PI_4, -std::f32::consts::FRAC_PI_4] {
                downed_markers.push(
                    parent
                        .spawn((
                            Mesh2d(ship_assets.unit_square.clone()),
                            MeshMaterial2d(crew_assets.health_crit_mat.clone()),
                            Transform::from_xyz(0.0, 0.5, badge_z + 0.1)
                                .with_rotation(Quat::from_rotation_z(angle))
                                .with_scale(Vec3::new(20.0, 3.0, 1.0)),
                            Visibility::Hidden,
                        ))
                        .id(),
                );
            }

            // World-space health micro-bar underneath token.
            parent.spawn((
                Mesh2d(ship_assets.unit_square.clone()),
                MeshMaterial2d(crew_assets.health_track_mat.clone()),
                Transform::from_xyz(0.0, -17.5, badge_z).with_scale(Vec3::new(26.0, 5.0, 1.0)),
            ));
            health_bar_fill = parent
                .spawn((
                    Mesh2d(ship_assets.unit_square.clone()),
                    MeshMaterial2d(crew_assets.health_ok_mat.clone()),
                    Transform::from_xyz(0.0, -17.5, badge_z + 0.02)
                        .with_scale(Vec3::new(24.0, 3.0, 1.0)),
                ))
                .id();
        })
        .id();

    // Target glyph root (child of ship_root so it sits at target tile coordinates).
    let mut target_move_parts = Vec::with_capacity(2);
    let mut target_repair_parts = Vec::with_capacity(2);
    let mut target_fire_parts = Vec::with_capacity(2);
    let mut target_station_parts = Vec::with_capacity(2);

    let target_glyph_root = commands
        .spawn((
            CrewOrderTargetGlyph { crew_entity },
            ChildOf(ship_root),
            Transform::from_xyz(0.0, 0.0, Z_ORDER_TARGET),
            Visibility::Hidden,
        ))
        .with_children(|parent| {
            // MoveToTile glyph: hollow ring + diamond center.
            target_move_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.annulus.clone()),
                        MeshMaterial2d(crew_assets.order_move_mat.clone()),
                        Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(28.0, 28.0, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            target_move_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.rhombus.clone()),
                        MeshMaterial2d(crew_assets.order_move_mat.clone()),
                        Transform::from_xyz(0.0, 0.0, 0.05).with_scale(Vec3::new(12.0, 12.0, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );

            // RepairTile glyph: hexagon frame + wrench diagonal bar.
            target_repair_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.hexagon.clone()),
                        MeshMaterial2d(crew_assets.order_repair_mat.clone()),
                        Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(26.0, 26.0, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            target_repair_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.unit_square.clone()),
                        MeshMaterial2d(crew_assets.chassis_dark_mat.clone()),
                        Transform::from_xyz(0.0, 0.0, 0.05)
                            .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4))
                            .with_scale(Vec3::new(18.0, 4.5, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );

            // FightFire glyph: opposing triangles forming an extinguisher reticle.
            target_fire_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.triangle_left.clone()),
                        MeshMaterial2d(crew_assets.order_fire_mat.clone()),
                        Transform::from_xyz(5.0, 0.0, 0.0).with_scale(Vec3::new(14.0, 18.0, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            target_fire_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.triangle_right.clone()),
                        MeshMaterial2d(crew_assets.order_fire_mat.clone()),
                        Transform::from_xyz(-5.0, 0.0, 0.0).with_scale(Vec3::new(14.0, 18.0, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );

            // ManStation glyph: octagon frame + forward station helm chevron.
            target_station_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.octagon.clone()),
                        MeshMaterial2d(crew_assets.order_station_mat.clone()),
                        Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(28.0, 28.0, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            target_station_parts.push(
                parent
                    .spawn((
                        Mesh2d(ship_assets.triangle_right.clone()),
                        MeshMaterial2d(crew_assets.chassis_dark_mat.clone()),
                        Transform::from_xyz(1.5, 0.0, 0.05).with_scale(Vec3::new(13.0, 13.0, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
        })
        .id();

    let path_container = commands
        .spawn((
            ChildOf(ship_root),
            Transform::from_xyz(0.0, 0.0, Z_ORDER_PATH),
            Visibility::Inherited,
        ))
        .id();

    let root = CrewVisualRoot {
        crew_entity,
        ship_id: loc.ship_id,
        head_chassis,
        body_chassis,
        selection_ring,
        hover_ring,
        health_bar_fill,
        downed_markers,
        target_glyph_root,
        target_move_parts,
        target_repair_parts,
        target_fire_parts,
        target_station_parts,
        path_container,
        // Sentinel values force initial order visual sync on first update if active.
        last_rendered_tile: GridPos(u16::MAX, u16::MAX),
        last_rendered_path: Vec::new(),
        last_rendered_order: CrewOrder::FollowDepartmentStance,
    };
    commands.entity(root_entity).insert(root);

    root_entity
}

#[allow(clippy::too_many_arguments)]
fn sync_crew_order_visuals(
    commands: &mut Commands,
    ship_assets: &ShipRenderAssets,
    crew_assets: &CrewRenderAssets,
    grid: &ShipInteriorGrid,
    crew_entity: Entity,
    loc: &CrewLocation,
    order: &CrewOrder,
    station_target: Option<GridPos>,
    root: &CrewVisualRoot,
    part_transforms: &mut Query<
        &mut Transform,
        (Without<CrewVisualRoot>, Without<ShipInteriorGrid>),
    >,
    visibility_query: &mut Query<&mut Visibility>,
) {
    // Clear existing path segment children before rebuilding for the updated path.
    commands.entity(root.path_container).despawn_children();

    let Some(order_spec) = order_visual_spec_with_target(order, station_target) else {
        if let Ok(mut vis) = visibility_query.get_mut(root.target_glyph_root) {
            *vis = Visibility::Hidden;
        }
        return;
    };

    // Update target tile glyph position and shape visibility.
    let target_local = grid_to_local_center(
        order_spec.target.x(),
        order_spec.target.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    if let Ok(mut tf) = part_transforms.get_mut(root.target_glyph_root) {
        tf.translation.x = target_local.x;
        tf.translation.y = target_local.y;
        tf.translation.z = Z_ORDER_TARGET;
    }
    if let Ok(mut vis) = visibility_query.get_mut(root.target_glyph_root) {
        *vis = Visibility::Inherited;
    }

    let show_move = order_spec.kind == OrderGlyphKind::Move;
    let show_repair = order_spec.kind == OrderGlyphKind::Repair;
    let show_fire = order_spec.kind == OrderGlyphKind::FightFire;
    let show_station = order_spec.kind == OrderGlyphKind::ManStation;
    set_parts_vis(visibility_query, &root.target_move_parts, show_move);
    set_parts_vis(visibility_query, &root.target_repair_parts, show_repair);
    set_parts_vis(visibility_query, &root.target_fire_parts, show_fire);
    set_parts_vis(visibility_query, &root.target_station_parts, show_station);

    let line_mat = match order_spec.kind {
        OrderGlyphKind::Move => crew_assets.order_move_mat.clone(),
        OrderGlyphKind::Repair => crew_assets.order_repair_mat.clone(),
        OrderGlyphKind::FightFire => crew_assets.order_fire_mat.clone(),
        OrderGlyphKind::ManStation => crew_assets.order_station_mat.clone(),
    };

    // Build path chain from current tile through every waypoint, plus final target connector if adjacent.
    let mut points: Vec<Vec2> = Vec::with_capacity(loc.path.len() + 2);
    points.push(grid_to_local_center(
        loc.tile.x(),
        loc.tile.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    ));
    for wp in &loc.path {
        points.push(grid_to_local_center(
            wp.x(),
            wp.y(),
            grid.width,
            grid.height,
            TILE_SIZE,
        ));
    }
    if loc.path.last().copied().unwrap_or(loc.tile) != order_spec.target {
        points.push(target_local);
    }

    if points.len() < 2 {
        return;
    }

    commands
        .entity(root.path_container)
        .with_children(|parent| {
            for pair in points.windows(2) {
                let a = pair[0];
                let b = pair[1];
                let delta = b - a;
                let len = delta.length();
                if len <= 1.0 {
                    continue;
                }
                let mid = (a + b) * 0.5;
                let angle = delta.y.atan2(delta.x);
                parent.spawn((
                    CrewOrderPathSegment { crew_entity },
                    Mesh2d(ship_assets.unit_square.clone()),
                    MeshMaterial2d(line_mat.clone()),
                    Transform::from_xyz(mid.x, mid.y, 0.0)
                        .with_rotation(Quat::from_rotation_z(angle))
                        .with_scale(Vec3::new(len, 4.0, 1.0)),
                ));
            }

            // Waypoint node markers at intermediate steps for crisp paused readability.
            for &pt in points.iter().skip(1).take(points.len().saturating_sub(2)) {
                parent.spawn((
                    CrewOrderPathSegment { crew_entity },
                    Mesh2d(ship_assets.rhombus.clone()),
                    MeshMaterial2d(line_mat.clone()),
                    Transform::from_xyz(pt.x, pt.y, 0.05).with_scale(Vec3::new(9.0, 9.0, 1.0)),
                ));
            }
        });
}

fn set_parts_vis(
    visibility_query: &mut Query<&mut Visibility>,
    entities: &[Entity],
    visible: bool,
) {
    let target = if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for &entity in entities {
        if let Ok(mut vis) = visibility_query.get_mut(entity) {
            *vis = target;
        }
    }
}

/// Spawns the bottom-left Selected Crew Status HUD card on `Startup`.
pub fn spawn_crew_status_hud_system(
    mut commands: Commands,
    existing: Query<(), With<CrewStatusHudRoot>>,
) {
    if !existing.is_empty() {
        return;
    }

    commands
        .spawn((
            CrewStatusHudRoot,
            HudInputBlocker,
            Hovered::default(),
            FocusPolicy::Block,
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(12.0),
                left: Val::Px(12.0),
                width: Val::Px(356.0),
                display: Display::None,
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
            // Top row: Crew header + [X] Deselect button.
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|header| {
                header.spawn((
                    CrewHudHeaderText,
                    Text::new("[CREW] None Selected"),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(hud_palette::TEXT_PRIMARY),
                ));

                header
                    .spawn((
                        Button,
                        Hovered::default(),
                        CrewDeselectButton,
                        Node {
                            padding: UiRect::axes(Val::Px(7.0), Val::Px(2.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            |_activate: On<Activate>,
                             mut selected_crew: ResMut<SelectedCrewState>| {
                                selected_crew.selected = None;
                                selected_crew.order_mode = false;
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            Text::new("[X]"),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });
            });

            // Department & health summary text.
            root.spawn((
                CrewHudStatsText,
                Text::new("Dept: - | Health: -"),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..default()
                },
                TextColor(hud_palette::TEXT_PRIMARY),
            ));

            // Health progress bar.
            root.spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(8.0),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(3.0)),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.05, 0.07, 0.10)),
                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
            ))
            .with_children(|track| {
                track.spawn((
                    CrewHudHealthBarFill,
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    BackgroundColor(crew_palette::HEALTH_OK),
                ));
            });

            // Current order readout.
            root.spawn((
                CrewHudOrderText,
                Text::new("Order: [~] Dept Stance (Idle)"),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    weight: FontWeight::MEDIUM,
                    ..default()
                },
                TextColor(Color::srgb(0.94, 0.89, 0.26)),
            ));

            // Action row: Order Mode toggle & Cancel Order.
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|actions| {
                actions
                    .spawn((
                        Button,
                        Hovered::default(),
                        CrewOrderModeButton,
                        Node {
                            flex_grow: 1.0,
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(5.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            |_activate: On<Activate>,
                             mut selected_crew: ResMut<SelectedCrewState>| {
                                if selected_crew.selected.is_some() {
                                    selected_crew.order_mode = !selected_crew.order_mode;
                                }
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            CrewOrderModeText,
                            Text::new("[M] Order Mode: OFF"),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                weight: FontWeight::MEDIUM,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });

                actions
                    .spawn((
                        Button,
                        Hovered::default(),
                        CrewCancelOrderButton,
                        Node {
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(5.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        BackgroundColor(hud_palette::BTN_IDLE_BG),
                        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                        observe(
                            |_activate: On<Activate>,
                             selected_crew: Res<SelectedCrewState>,
                             mut writer: MessageWriter<AssignCrewOrder>| {
                                if let Some(crew_entity) = selected_crew.selected {
                                    writer.write(AssignCrewOrder {
                                        crew_entity,
                                        order: CrewOrder::FollowDepartmentStance,
                                    });
                                }
                            },
                        ),
                    ))
                    .with_children(|btn| {
                        btn.spawn((
                            Text::new("Clear Order"),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                weight: FontWeight::MEDIUM,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });
            });

            root.spawn((
                Text::new("R-Click tile/station: Move / Repair / [H] Man Station | Esc: Deselect"),
                TextFont {
                    font_size: FontSize::Px(11.0),
                    ..default()
                },
                TextColor(hud_palette::TEXT_MUTED),
            ));
        });
}

/// Synchronizes the bottom-left Selected Crew Status HUD card with `SelectedCrewState`
/// and authoritative `CrewMember` / `CrewExertion` components (read-only).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_crew_status_hud_system(
    selected_crew: Res<SelectedCrewState>,
    catalog: Option<Res<DataRegistry>>,
    crew: Query<(&CrewMember, Option<&CrewExertion>, &CrewLocation)>,
    submodules: Query<(&PersistentId, &Submodule)>,
    mut root_query: Query<(&mut Node, &mut BorderColor), With<CrewStatusHudRoot>>,
    mut header_query: Query<
        &mut Text,
        (
            With<CrewHudHeaderText>,
            Without<CrewHudStatsText>,
            Without<CrewHudOrderText>,
            Without<CrewOrderModeText>,
        ),
    >,
    mut stats_query: Query<
        &mut Text,
        (
            With<CrewHudStatsText>,
            Without<CrewHudHeaderText>,
            Without<CrewHudOrderText>,
            Without<CrewOrderModeText>,
        ),
    >,
    mut health_bar_query: Query<
        (&mut Node, &mut BackgroundColor),
        (With<CrewHudHealthBarFill>, Without<CrewStatusHudRoot>),
    >,
    mut order_query: Query<
        &mut Text,
        (
            With<CrewHudOrderText>,
            Without<CrewHudHeaderText>,
            Without<CrewHudStatsText>,
            Without<CrewOrderModeText>,
        ),
    >,
    mut order_mode_btn_query: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<CrewOrderModeButton>,
            Without<CrewStatusHudRoot>,
            Without<CrewHudHealthBarFill>,
            Without<CrewCancelOrderButton>,
        ),
    >,
    mut order_mode_text_query: Query<
        &mut Text,
        (
            With<CrewOrderModeText>,
            Without<CrewHudHeaderText>,
            Without<CrewHudStatsText>,
            Without<CrewHudOrderText>,
        ),
    >,
    mut cancel_btn_query: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<CrewCancelOrderButton>,
            Without<CrewStatusHudRoot>,
            Without<CrewHudHealthBarFill>,
            Without<CrewOrderModeButton>,
        ),
    >,
) {
    let selected_data = selected_crew.selected.and_then(|e| crew.get(e).ok());

    let Some((member, exertion, loc)) = selected_data else {
        for (mut node, _) in &mut root_query {
            node.display = Display::None;
        }
        return;
    };

    let species_def = catalog
        .as_deref()
        .and_then(|r| r.species(&member.species_id));
    let spec = crew_visual_spec_for_species(member, species_def);
    let (dept_tag, dept_glyph, dept_name) = department_badge(member.department);
    let rank = rank_tag(member.rank);
    let species_name = resolve_species_display_name(&member.species_id, species_def);
    let species_tag = species_badge_tag(&member.species_id, species_def);
    let health = crew_health_display(member);
    let exertion_str = match exertion.copied().unwrap_or(CrewExertion::Idle) {
        CrewExertion::Idle => "Idle",
        CrewExertion::Moving => "Moving",
        CrewExertion::Working => "Working",
        CrewExertion::FightingFire => "Fighting Fire",
    };

    for (mut node, mut border) in &mut root_query {
        node.display = Display::Flex;
        *border = BorderColor::all(spec.department_color);
    }

    for mut text in &mut header_query {
        text.0 = format!("[{dept_tag} | {rank}] {}", member.name);
    }
    for mut text in &mut stats_query {
        text.0 = format!(
            "Species: [{species_tag}] {species_name} | Dept: {dept_glyph} {dept_name} ({exertion_str})\n\
             Health: {:.0} / {:.0} | {:.0}% {}",
            health.hp, health.max_hp, health.pct, health.badge
        );
    }
    for (mut node, mut bg) in &mut health_bar_query {
        node.width = Val::Percent(health.pct);
        bg.0 = spec.health_color;
    }
    for mut text in &mut order_query {
        let order_label = match member.current_order {
            CrewOrder::ManStation(station_pid) => submodules
                .iter()
                .find(|(pid, sub)| **pid == station_pid && sub.ship_id == loc.ship_id)
                .map(|(_, sub)| format!("[H] Man Station: {}", sub.display_name))
                .unwrap_or_else(|| format_crew_order_label(&member.current_order)),
            _ => format_crew_order_label(&member.current_order),
        };
        text.0 = format!("Order: {order_label}");
    }

    for (hovered, pressed, mut bg, mut border) in &mut order_mode_btn_query {
        if selected_crew.order_mode {
            bg.0 = crew_palette::DEPT_HELM;
            *border = BorderColor::all(crew_palette::SELECT_RING);
        } else if pressed {
            bg.0 = hud_palette::BTN_PRESSED_BG;
            *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
        } else if hovered.get() {
            bg.0 = hud_palette::BTN_HOVER_BG;
            *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
        } else {
            bg.0 = hud_palette::BTN_IDLE_BG;
            *border = BorderColor::all(hud_palette::BTN_IDLE_BORDER);
        }
    }
    for mut text in &mut order_mode_text_query {
        text.0 = if selected_crew.order_mode {
            "[M] ORDER MODE: ON".to_string()
        } else {
            "[M] Order Mode: OFF".to_string()
        };
    }

    let has_active_order = member.current_order != CrewOrder::FollowDepartmentStance;
    for (hovered, pressed, mut bg, mut border) in &mut cancel_btn_query {
        if !has_active_order {
            bg.0 = Color::srgb(0.08, 0.10, 0.14);
            *border = BorderColor::all(Color::srgb(0.18, 0.22, 0.28));
        } else if pressed {
            bg.0 = hud_palette::BTN_PRESSED_BG;
            *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
        } else if hovered.get() {
            bg.0 = hud_palette::BTN_HOVER_BG;
            *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
        } else {
            bg.0 = hud_palette::BTN_IDLE_BG;
            *border = BorderColor::all(hud_palette::BTN_IDLE_BORDER);
        }
    }
}

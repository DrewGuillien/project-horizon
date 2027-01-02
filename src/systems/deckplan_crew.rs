//! Deterministic continuous `ShipDeckplan` crew order execution, reach-radius interactions,
//! area-scaled room respiration, and lockstep `FixedUpdate` ECS systems (`ADR-005`, `ADR-013`).
//!
//! Pure geometry/A*/steering helpers live in [`crate::systems::deckplan_nav`] and are re-exported
//! here for convenience.

use crate::components::deckplan::is_finite_vec2;
use crate::components::{
    CrewExertion, CrewMember, CrewStatModifiers, DEFAULT_CREW_REACH_RADIUS, DeckplanCrewLocation,
    DeckplanCrewOrder, DeckplanNavStatus, DeckplanSubmodulePose, PersistentId, ShipDeckplan,
    Submodule, closest_point_on_segment,
};
use crate::resources::{DataRegistry, PersistentIdGenerator, SimClock, SpeciesDef};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, FIRE_ZERO_EPSILON, compute_sim_substeps, sanitize_nonneg, sanitize_pct,
};
use crate::systems::crew::{
    CrewSimConfig, effective_crew_max_health, exertion_o2_drain_rate, resolve_crew_modifiers,
    species_breathable_gas, toxic_gas_damage_per_sec,
};
use crate::systems::deckplan_atmosphere::{
    DECKPLAN_REF_ROOM_AREA, DeckplanAtmoIndex, deckplan_needs_step, next_fallback_fire_id,
    step_deckplan_with_index,
};
use crate::systems::deckplan_nav::{
    DeckplanNavIndex, advance_deckplan_movement, dist2, find_portal_path_with_index,
    has_wall_line_of_sight, is_point_blocked_by_submodule, sanitize_collision_radius,
};
pub use crate::systems::deckplan_nav::{
    DeckplanRoute, DeckplanSubmoduleRef, find_deckplan_portal_path, find_enclosing_room,
};
use crate::systems::deckplan_power::DeckplanPowerState;
use bevy::prelude::*;
use std::collections::HashMap;

/// Arrival distance threshold for `MoveTo` and `ManStation` orders in ship-local units.
const ARRIVAL_EPSILON: f32 = 2.0;

/// Command message assigning a continuous `DeckplanCrewOrder` to a crew entity (`ADR-013`).
///
/// Processed in `SimCommandSet::Apply` even while `SimClock.paused == true` so routes update
/// immediately.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct AssignDeckplanCrewOrder {
    pub crew_entity: Entity,
    pub order: DeckplanCrewOrder,
}

/// Immediately applies a `DeckplanCrewOrder` to a living crew member on `deckplan`, validating
/// targets and precomputing `portal_path` / `room_path` (works while `SimClock.paused == true`).
#[allow(clippy::too_many_arguments)]
pub fn apply_assign_deckplan_crew_order(
    deckplan: &ShipDeckplan,
    member: &mut CrewMember,
    loc: &mut DeckplanCrewLocation,
    exertion: &mut CrewExertion,
    order: &DeckplanCrewOrder,
    submodules: &[DeckplanSubmoduleRef<'_>],
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> bool {
    if !member.health.is_finite() || member.health <= 0.0 || !is_finite_vec2(loc.pos) {
        return false;
    }

    let nav = DeckplanNavIndex::build(deckplan);
    loc.collision_radius = sanitize_collision_radius(loc.collision_radius);
    loc.room_id = find_enclosing_room(&loc.pos, deckplan);

    match *order {
        DeckplanCrewOrder::Idle => {
            reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            true
        }
        other => {
            if let DeckplanCrewOrder::MoveTo { pos } = other
                && is_point_blocked_by_submodule(pos, loc.collision_radius, submodules, loc.ship_id)
            {
                loc.order = other;
                set_deckplan_crew_blocked(loc, exertion);
                return false;
            }
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, &nav, loc, &other, submodules)
            else {
                return false;
            };
            let Some(start_room) = loc.room_id else {
                return false;
            };
            let Some(route) = find_portal_path_with_index(
                deckplan,
                &nav,
                loc.pos,
                start_room,
                goal_pos,
                goal_room,
                loc.collision_radius,
                config,
                species,
            ) else {
                loc.order = other;
                set_deckplan_crew_blocked(loc, exertion);
                return false;
            };
            loc.order = other;
            loc.portal_path = route.portal_path;
            loc.room_path = route.room_path;
            loc.work_progress = 0.0;
            loc.nav_status = DeckplanNavStatus::Moving;
            true
        }
    }
}

/// Applies one deterministic substep of room-based respiration, toxic gas damage, local
/// `FireNode` proximity damage, and area-scaled byproduct emission for a living crew member.
#[allow(clippy::too_many_arguments)]
pub fn step_deckplan_crew_respiration_and_health(
    deckplan: &mut ShipDeckplan,
    member: &mut CrewMember,
    loc: &mut DeckplanCrewLocation,
    exertion: CrewExertion,
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }

    let mods = modifiers.clamped();
    let max_hp = effective_crew_max_health(member, species, mods);
    member.max_health = max_hp;

    if !member.health.is_finite() || member.health <= 0.0 {
        member.health = 0.0;
        return;
    }
    member.health = member.health.clamp(0.0, max_hp);

    if !is_finite_vec2(loc.pos) {
        loc.room_id = None;
        return;
    }
    let radius = sanitize_collision_radius(loc.collision_radius);
    let room_id = find_enclosing_room(&loc.pos, deckplan);
    loc.room_id = room_id;
    let Some(room_id) = room_id else {
        return;
    };
    let Some(room_idx) = deckplan.rooms.iter().position(|r| r.id == room_id) else {
        return;
    };

    let area = f64::from(deckplan.rooms[room_idx].area());
    if !area.is_finite() || area <= 0.0 {
        return;
    }
    let area_scale = f64::from(DECKPLAN_REF_ROOM_AREA) / area;

    let base_drain_rate = exertion_o2_drain_rate(exertion, config);
    let breathable = species_breathable_gas(species, config);

    let mut health_loss = 0.0_f32;
    if let Some((gas_id, min_safe_pct)) = breathable {
        let current_pct = f64::from(sanitize_pct(deckplan.rooms[room_idx].gas_pct(gas_id)));
        let drain = f64::from(sanitize_nonneg(base_drain_rate))
            * f64::from(mods.gas_consumption_mult)
            * area_scale
            * f64::from(dt_secs);
        let next_pct = sanitize_pct((current_pct - drain) as f32);
        deckplan.rooms[room_idx].set_gas_pct(gas_id, next_pct);

        let threshold = sanitize_pct(min_safe_pct);
        if threshold > 0.0 && next_pct < threshold {
            let deficit_ratio = ((threshold - next_pct) / threshold).clamp(0.0, 1.0);
            health_loss += sanitize_nonneg(config.hypoxia_damage_per_sec) * deficit_ratio * dt_secs;
        }
    }

    health_loss += toxic_gas_damage_per_sec(&deckplan.rooms[room_idx].gases, species) * dt_secs;

    // Apply damage from the strongest active FireNode touching the crew member's circle.
    let mut max_fire = 0.0_f32;
    for fire in &deckplan.fire_nodes {
        if fire.room_id != room_id || !is_finite_vec2(fire.pos) {
            continue;
        }
        let intensity = sanitize_pct(fire.intensity);
        if intensity <= 0.0 {
            continue;
        }
        let touch_dist = sanitize_nonneg(fire.radius) + radius;
        if dist2(loc.pos, fire.pos) <= touch_dist {
            max_fire = max_fire.max(intensity);
        }
    }
    if max_fire > 0.0 {
        health_loss +=
            sanitize_nonneg(config.fire_damage_at_max_per_sec) * (max_fire / 100.0) * dt_secs;
    }

    let scaled_loss = health_loss * mods.hazard_damage_mult;
    if scaled_loss > 0.0 {
        member.health = (member.health - scaled_loss).clamp(0.0, max_hp);
    }

    if member.health > 0.0
        && let Some(spec) = species
        && let Some(byproduct) = &spec.respiratory_byproduct
    {
        let emit = f64::from(sanitize_nonneg(byproduct.emission_rate_per_sec))
            * area_scale
            * f64::from(dt_secs);
        if emit > 0.0 {
            let current = f64::from(sanitize_pct(
                deckplan.rooms[room_idx].gas_pct(&byproduct.gas_id),
            ));
            deckplan.rooms[room_idx]
                .set_gas_pct(&byproduct.gas_id, sanitize_pct((current + emit) as f32));
        }
    }
}

/// Advances one deterministic substep of continuous crew navigation, reach-radius interactions,
/// and room-based respiration/health for all crew aboard `deckplan`.
pub fn step_deckplan_crew_on_ship(
    deckplan: &mut ShipDeckplan,
    ship_pid: Option<PersistentId>,
    crew: &mut [(
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )],
    submodules: &[DeckplanSubmoduleRef<'_>],
    dt_secs: f32,
    config: &CrewSimConfig,
    species_defs: Option<&HashMap<String, SpeciesDef>>,
) {
    step_deckplan_crew_on_ship_with_power(
        deckplan,
        ship_pid,
        None,
        crew,
        submodules,
        dt_secs,
        config,
        species_defs,
    );
}

#[allow(clippy::too_many_arguments)]
fn step_deckplan_crew_on_ship_with_power(
    deckplan: &mut ShipDeckplan,
    ship_pid: Option<PersistentId>,
    power_state: Option<&DeckplanPowerState>,
    crew: &mut [(
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )],
    submodules: &[DeckplanSubmoduleRef<'_>],
    dt_secs: f32,
    config: &CrewSimConfig,
    species_defs: Option<&HashMap<String, SpeciesDef>>,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    let Some(ship_pid) = ship_pid else {
        return;
    };

    let nav = DeckplanNavIndex::build(deckplan);

    for (member, loc, exertion) in crew.iter_mut() {
        if loc.ship_id != ship_pid {
            continue;
        }
        loc.collision_radius = sanitize_collision_radius(loc.collision_radius);
        loc.work_progress = sanitize_nonneg(loc.work_progress);

        let species = species_defs.and_then(|map| map.get(&member.species_id));
        let modifiers = resolve_crew_modifiers(species, &member.traits, &config.trait_modifiers);
        let max_hp = effective_crew_max_health(member, species, modifiers);
        member.max_health = max_hp;

        if !member.health.is_finite() || member.health <= 0.0 {
            member.health = 0.0;
            reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            continue;
        }
        member.health = member.health.clamp(0.0, max_hp);

        if !is_finite_vec2(loc.pos) {
            loc.room_id = None;
            set_deckplan_crew_blocked(loc, exertion);
            continue;
        }

        loc.room_id = find_enclosing_room(&loc.pos, deckplan);

        step_deckplan_crew_order(
            deckplan,
            &nav,
            power_state,
            loc,
            exertion,
            submodules,
            dt_secs,
            config,
            species,
            modifiers,
        );
        step_deckplan_crew_respiration_and_health(
            deckplan, member, loc, **exertion, dt_secs, config, species, modifiers,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn step_deckplan_crew_order(
    deckplan: &mut ShipDeckplan,
    nav: &DeckplanNavIndex,
    power_state: Option<&DeckplanPowerState>,
    loc: &mut DeckplanCrewLocation,
    exertion: &mut CrewExertion,
    submodules: &[DeckplanSubmoduleRef<'_>],
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) {
    let order = loc.order;
    match order {
        DeckplanCrewOrder::Idle => {
            loc.portal_path.clear();
            loc.room_path.clear();
            loc.work_progress = 0.0;
            loc.nav_status = DeckplanNavStatus::Idle;
            *exertion = CrewExertion::Idle;
        }
        DeckplanCrewOrder::MoveTo { pos } => {
            loc.work_progress = 0.0;
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                set_deckplan_crew_blocked(loc, exertion);
                return;
            };
            if is_point_blocked_by_submodule(pos, loc.collision_radius, submodules, loc.ship_id) {
                set_deckplan_crew_blocked(loc, exertion);
                return;
            }
            if dist2(loc.pos, goal_pos) <= ARRIVAL_EPSILON {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Arrived;
                *exertion = CrewExertion::Idle;
                return;
            }
            advance_deckplan_movement(
                deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                species, modifiers,
            );
            if dist2(loc.pos, goal_pos) <= ARRIVAL_EPSILON {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Arrived;
                *exertion = CrewExertion::Idle;
            }
        }
        DeckplanCrewOrder::ManStation(station_id) => {
            loc.work_progress = 0.0;
            let Some(sub_ref) = submodules
                .iter()
                .find(|s| s.id == station_id && s.pose.ship_id == loc.ship_id)
            else {
                set_deckplan_crew_blocked(loc, exertion);
                return;
            };
            if let Some(sub) = sub_ref.submodule
                && (!sub.health.is_finite() || sub.health <= 0.0)
            {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Blocked);
                return;
            }
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                set_deckplan_crew_blocked(loc, exertion);
                return;
            };

            if dist2(loc.pos, goal_pos) > ARRIVAL_EPSILON {
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
            }
            if dist2(loc.pos, goal_pos) <= ARRIVAL_EPSILON {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Arrived;
                let powered_and_alive = match sub_ref.submodule {
                    None => true,
                    Some(sub) => {
                        sub.health.is_finite()
                            && sub.health > 0.0
                            && sub.active
                            && !sub.power_shed
                            && power_state.is_none_or(|ps| ps.is_submodule_powered(station_id))
                    }
                };
                *exertion = if powered_and_alive {
                    CrewExertion::Working
                } else {
                    CrewExertion::Idle
                };
            }
        }
        DeckplanCrewOrder::FightFire(fire_id) => {
            loc.work_progress = 0.0;
            let Some(fire_idx) = deckplan.fire_nodes.iter().position(|f| f.id == fire_id) else {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            };
            let fire_intensity = sanitize_pct(deckplan.fire_nodes[fire_idx].intensity);
            if fire_intensity <= 0.0 {
                deckplan.fire_nodes.remove(fire_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            }
            let Some((goal_pos, goal_room, reach_bonus)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                set_deckplan_crew_blocked(loc, exertion);
                return;
            };
            let interact_dist = DEFAULT_CREW_REACH_RADIUS + reach_bonus;
            if !can_reach_target(loc.pos, goal_pos, interact_dist, nav) {
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
                if !can_reach_target(loc.pos, goal_pos, interact_dist, nav) {
                    return;
                }
            }

            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Working;
            *exertion = CrewExertion::FightingFire;

            let rate = sanitize_nonneg(config.fire_fight_rate_per_sec)
                * modifiers.clamped().firefighting_rate_mult;
            let next = (fire_intensity - rate * dt_secs).max(0.0);
            if next < FIRE_ZERO_EPSILON {
                deckplan.fire_nodes.remove(fire_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            } else {
                deckplan.fire_nodes[fire_idx].intensity = next;
            }
        }
        DeckplanCrewOrder::RepairBreach(breach_id) => {
            loc.work_progress = 0.0;
            let Some(breach_idx) = deckplan.breach_nodes.iter().position(|b| b.id == breach_id)
            else {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            };
            let sev = sanitize_nonneg(deckplan.breach_nodes[breach_idx].severity);
            if sev <= 0.0 {
                deckplan.breach_nodes.remove(breach_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            }
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                set_deckplan_crew_blocked(loc, exertion);
                return;
            };
            if !can_reach_target(loc.pos, goal_pos, DEFAULT_CREW_REACH_RADIUS, nav) {
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
                if !can_reach_target(loc.pos, goal_pos, DEFAULT_CREW_REACH_RADIUS, nav) {
                    return;
                }
            }

            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Working;
            *exertion = CrewExertion::Working;

            let rate = sanitize_nonneg(config.breach_repair_rate_per_sec)
                * modifiers.clamped().work_rate_mult;
            let next = (sev - rate * dt_secs).max(0.0);
            if next < FIRE_ZERO_EPSILON {
                deckplan.breach_nodes.remove(breach_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            } else {
                deckplan.breach_nodes[breach_idx].severity = next;
            }
        }
        DeckplanCrewOrder::RepairConduit(seg_id) => {
            if deckplan.conduit_segment_intact(seg_id) != Some(false) {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            }
            let Some((node_a, node_b)) = conduit_segment_endpoints(deckplan, seg_id) else {
                set_deckplan_crew_blocked(loc, exertion);
                return;
            };
            let closest = closest_point_on_segment(loc.pos, node_a, node_b);
            if !can_reach_target(loc.pos, closest, DEFAULT_CREW_REACH_RADIUS, nav) {
                let Some((goal_pos, goal_room, _)) =
                    resolve_order_target(deckplan, nav, loc, &order, submodules)
                else {
                    set_deckplan_crew_blocked(loc, exertion);
                    return;
                };
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
                let new_closest = closest_point_on_segment(loc.pos, node_a, node_b);
                if !can_reach_target(loc.pos, new_closest, DEFAULT_CREW_REACH_RADIUS, nav) {
                    return;
                }
            }

            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Working;
            *exertion = CrewExertion::Working;

            let rate = sanitize_nonneg(config.conduit_repair_rate_per_sec)
                * modifiers.clamped().work_rate_mult;
            loc.work_progress = sanitize_nonneg(loc.work_progress) + rate * dt_secs;
            if loc.work_progress >= 1.0 {
                // Reuse the #124 ShipDeckplan conduit repair seam.
                deckplan.repair_conduit_segment(seg_id);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            }
        }
    }
}

/// Requires both reach distance and unobstructed line-of-sight against solid walls so crew can
/// never extinguish fires, seal breaches, or repair conduits through closed bulkheads.
#[inline]
fn can_reach_target(
    crew_pos: [f32; 2],
    target_pos: [f32; 2],
    max_dist: f32,
    nav: &DeckplanNavIndex,
) -> bool {
    dist2(crew_pos, target_pos) <= max_dist
        && has_wall_line_of_sight(crew_pos, target_pos, &nav.solid_walls)
}

fn resolve_order_target(
    deckplan: &ShipDeckplan,
    nav: &DeckplanNavIndex,
    loc: &DeckplanCrewLocation,
    order: &DeckplanCrewOrder,
    submodules: &[DeckplanSubmoduleRef<'_>],
) -> Option<([f32; 2], PersistentId, f32)> {
    match *order {
        DeckplanCrewOrder::Idle => None,
        DeckplanCrewOrder::MoveTo { pos } => {
            if !is_finite_vec2(pos) {
                return None;
            }
            let room = find_enclosing_room(&pos, deckplan)?;
            Some((pos, room, 0.0))
        }
        DeckplanCrewOrder::ManStation(station_id) => {
            let sub_ref = submodules
                .iter()
                .find(|s| s.id == station_id && s.pose.ship_id == loc.ship_id)?;
            let anchor = sub_ref.pose.station_anchor?;
            if !is_finite_vec2(anchor) {
                return None;
            }
            let room = sub_ref
                .pose
                .room_id
                .filter(|rid| nav.rooms.contains_key(&rid.0))
                .or_else(|| find_enclosing_room(&anchor, deckplan))?;
            Some((anchor, room, 0.0))
        }
        DeckplanCrewOrder::FightFire(fire_id) => {
            let fire = deckplan.fire_nodes.iter().find(|f| f.id == fire_id)?;
            if !is_finite_vec2(fire.pos) {
                return None;
            }
            let room = if nav.rooms.contains_key(&fire.room_id.0) {
                fire.room_id
            } else {
                find_enclosing_room(&fire.pos, deckplan)?
            };
            Some((fire.pos, room, sanitize_nonneg(fire.radius)))
        }
        DeckplanCrewOrder::RepairBreach(breach_id) => {
            let breach = deckplan.breach_nodes.iter().find(|b| b.id == breach_id)?;
            if !is_finite_vec2(breach.pos) {
                return None;
            }
            let room = if nav.rooms.contains_key(&breach.room_id.0) {
                breach.room_id
            } else {
                find_enclosing_room(&breach.pos, deckplan)?
            };
            Some((breach.pos, room, 0.0))
        }
        DeckplanCrewOrder::RepairConduit(seg_id) => {
            let (a, b) = conduit_segment_endpoints(deckplan, seg_id)?;
            let closest = closest_point_on_segment(loc.pos, a, b);
            let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            for candidate in [closest, mid, a, b] {
                if let Some(room) = find_enclosing_room(&candidate, deckplan) {
                    return Some((candidate, room, 0.0));
                }
            }
            None
        }
    }
}

fn conduit_segment_endpoints(
    deckplan: &ShipDeckplan,
    seg_id: PersistentId,
) -> Option<([f32; 2], [f32; 2])> {
    let seg = deckplan.conduit_segments.iter().find(|s| s.id == seg_id)?;
    let node_a = deckplan.conduit_nodes.iter().find(|n| n.id == seg.node_a)?;
    let node_b = deckplan.conduit_nodes.iter().find(|n| n.id == seg.node_b)?;
    if !is_finite_vec2(node_a.pos) || !is_finite_vec2(node_b.pos) {
        return None;
    }
    Some((node_a.pos, node_b.pos))
}

fn set_deckplan_crew_blocked(loc: &mut DeckplanCrewLocation, exertion: &mut CrewExertion) {
    loc.portal_path.clear();
    loc.room_path.clear();
    loc.work_progress = 0.0;
    loc.nav_status = DeckplanNavStatus::Blocked;
    *exertion = CrewExertion::Idle;
}

fn reset_deckplan_crew_to_idle(
    loc: &mut DeckplanCrewLocation,
    exertion: &mut CrewExertion,
    status: DeckplanNavStatus,
) {
    loc.order = DeckplanCrewOrder::Idle;
    loc.portal_path.clear();
    loc.room_path.clear();
    loc.work_progress = 0.0;
    loc.nav_status = status;
    *exertion = CrewExertion::Idle;
}

fn group_submodules_by_ship<'a>(
    submodules: &'a Query<'_, '_, (&PersistentId, &DeckplanSubmodulePose, Option<&Submodule>)>,
) -> HashMap<PersistentId, Vec<DeckplanSubmoduleRef<'a>>> {
    let mut by_ship: HashMap<PersistentId, Vec<DeckplanSubmoduleRef<'a>>> = HashMap::new();
    for (pid, pose, sub) in submodules {
        by_ship
            .entry(pose.ship_id)
            .or_default()
            .push(DeckplanSubmoduleRef {
                id: *pid,
                pose,
                submodule: sub,
            });
    }
    for list in by_ship.values_mut() {
        list.sort_unstable_by_key(|s| s.id.0);
    }
    by_ship
}

/// Applies pending `AssignDeckplanCrewOrder` messages in `SimCommandSet::Apply`, updating
/// continuous orders and precomputing room-portal A* routes even while `SimClock.paused == true`.
#[allow(clippy::too_many_arguments)]
pub fn apply_assign_deckplan_crew_order_system(
    mut messages: MessageReader<AssignDeckplanCrewOrder>,
    crew_config: Res<CrewSimConfig>,
    registry: Option<Res<DataRegistry>>,
    deckplans: Query<(&PersistentId, &ShipDeckplan)>,
    submodules: Query<(&PersistentId, &DeckplanSubmodulePose, Option<&Submodule>)>,
    mut crew_query: Query<(
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )>,
) {
    let species_defs = registry.as_deref().map(|r| &r.species);
    let mut ship_map: HashMap<PersistentId, &ShipDeckplan> = HashMap::new();
    for (pid, dp) in &deckplans {
        ship_map.entry(*pid).or_insert(dp);
    }
    let subs_by_ship = group_submodules_by_ship(&submodules);

    for msg in messages.read() {
        let Ok((mut member, mut loc, mut exertion)) = crew_query.get_mut(msg.crew_entity) else {
            continue;
        };
        let Some(&dp) = ship_map.get(&loc.ship_id) else {
            continue;
        };
        let ship_subs = subs_by_ship
            .get(&loc.ship_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let species = species_defs.and_then(|map| map.get(&member.species_id));
        apply_assign_deckplan_crew_order(
            dp,
            &mut member,
            &mut loc,
            &mut exertion,
            &msg.order,
            ship_subs,
            &crew_config,
            species,
        );
    }
}

/// Unified `FixedUpdate` system advancing continuous `ShipDeckplan` crew navigation/respiration
/// and per-room multi-gas atmosphere/fire simulation in lockstep deterministic substeps scaled
/// by `SimClock::effective_scale()`.
#[allow(clippy::too_many_arguments)]
pub fn deckplan_interior_simulation_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    atmo_config: Res<AtmosphereFireConfig>,
    crew_config: Res<CrewSimConfig>,
    registry: Option<Res<DataRegistry>>,
    mut id_gen: Option<ResMut<PersistentIdGenerator>>,
    mut deckplans: Query<(
        Entity,
        Option<&PersistentId>,
        &mut ShipDeckplan,
        Option<&DeckplanPowerState>,
    )>,
    submodules: Query<(&PersistentId, &DeckplanSubmodulePose, Option<&Submodule>)>,
    mut crew_query: Query<(
        Entity,
        Option<&PersistentId>,
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &atmo_config) else {
        return;
    };
    let gas_defs = registry.as_deref().map(|r| &r.gases);
    let species_defs = registry.as_deref().map(|r| &r.species);
    let subs_by_ship = group_submodules_by_ship(&submodules);

    // Collect ships in canonical (pid, entity) order.
    let mut ship_entries: Vec<(Option<u64>, Entity, u64)> = deckplans
        .iter()
        .map(|(ent, pid, dp, _)| (pid.map(|p| p.0), ent, next_fallback_fire_id(dp)))
        .collect();
    ship_entries.sort_unstable_by_key(|&(pid, ent, _)| (pid, ent));
    if ship_entries.is_empty() {
        return;
    }

    // Collect all continuous crew sorted canonically by (PersistentId.0, Entity).
    let mut crew_items: Vec<_> = crew_query.iter_mut().collect();
    crew_items.sort_unstable_by_key(|(ent, pid, _, _, _)| (pid.map(|p| p.0), *ent));

    // Lockstep outer-substep, inner-ship loop preserves identical results across 1x/4x/16x.
    for _ in 0..total_steps {
        for (ship_pid_raw, ship_ent, fallback_next) in &mut ship_entries {
            let Ok((_, ship_pid_opt, mut deckplan, power_state)) = deckplans.get_mut(*ship_ent)
            else {
                continue;
            };
            let ship_pid = ship_pid_opt.copied();

            if let Some(pid) = *ship_pid_raw {
                let ship_pid_val = PersistentId(pid);
                let ship_subs = subs_by_ship
                    .get(&ship_pid_val)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut ship_crew: Vec<(
                    &mut CrewMember,
                    &mut DeckplanCrewLocation,
                    &mut CrewExertion,
                )> = crew_items
                    .iter_mut()
                    .filter(|(_, _, _, loc, _)| loc.ship_id == ship_pid_val)
                    .map(|(_, _, member, loc, exertion)| {
                        (member.as_mut(), loc.as_mut(), exertion.as_mut())
                    })
                    .collect();

                if !ship_crew.is_empty() {
                    step_deckplan_crew_on_ship_with_power(
                        &mut deckplan,
                        ship_pid,
                        power_state,
                        &mut ship_crew,
                        ship_subs,
                        step_dt,
                        &crew_config,
                        species_defs,
                    );
                }
            }

            let atmo_index = DeckplanAtmoIndex::build(&deckplan);
            if deckplan_needs_step(&deckplan, &atmo_index, &atmo_config, gas_defs) {
                let mut allocate = || match id_gen.as_deref_mut() {
                    Some(generator) => generator.allocate(),
                    None => {
                        let id = PersistentId(*fallback_next);
                        *fallback_next = fallback_next.saturating_add(1);
                        id
                    }
                };
                step_deckplan_with_index(
                    &mut deckplan,
                    &atmo_index,
                    step_dt,
                    &atmo_config,
                    gas_defs,
                    &mut allocate,
                );
            }
        }
    }
}

//! Deterministic `FixedUpdate` physical conduit power flood-fill and Life Support coupling.

use crate::components::{PersistentId, ShipInteriorGrid, Submodule, SubmoduleCategory};
use crate::resources::{DataRegistry, SimClock};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, compute_sim_substeps, for_each_cardinal_neighbor, is_tile_permeable,
    sanitize_pct, step_atmosphere_and_fire, valid_grid_dimensions,
};
use bevy::prelude::*;
use std::collections::{HashMap, VecDeque};

fn group_submodules_by_ship<'a>(
    submodules: &'a Query<&Submodule>,
) -> HashMap<PersistentId, Vec<&'a Submodule>> {
    let mut subs_by_ship: HashMap<PersistentId, Vec<&'a Submodule>> = HashMap::new();
    for sub in submodules {
        subs_by_ship.entry(sub.ship_id).or_default().push(sub);
    }
    subs_by_ship
}

fn subs_for_ship<'a>(
    subs_by_ship: &'a HashMap<PersistentId, Vec<&'a Submodule>>,
    ship_pid: Option<&PersistentId>,
) -> &'a [&'a Submodule] {
    ship_pid
        .and_then(|pid| subs_by_ship.get(pid))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// `FixedUpdate` system computing `ShipTile::power_connected` for every ship grid via
/// orthogonal flood-fill from active, intact Reactor `Submodule` tiles across `conduit_intact` tiles.
pub fn power_flood_fill_system(
    mut ships: Query<(Option<&PersistentId>, &mut ShipInteriorGrid)>,
    submodules: Query<&Submodule>,
) {
    let subs_by_ship = group_submodules_by_ship(&submodules);

    for (ship_pid, mut grid) in &mut ships {
        let ship_subs = subs_for_ship(&subs_by_ship, ship_pid);
        recompute_ship_power(&mut grid, ship_pid.copied(), ship_subs);
    }
}

/// `FixedUpdate` system advancing Life Support gas generation/scrubbing alongside atmosphere
/// diffusion, vacuum venting, and fire cellular automata in lockstep deterministic substeps.
pub fn interior_atmosphere_and_life_support_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    config: Res<AtmosphereFireConfig>,
    registry: Option<Res<DataRegistry>>,
    mut ships: Query<(Option<&PersistentId>, &mut ShipInteriorGrid)>,
    submodules: Query<&Submodule>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &config) else {
        return;
    };

    let gas_defs = registry.as_deref().map(|r| &r.gases);
    let subs_by_ship = group_submodules_by_ship(&submodules);

    for (ship_pid, mut grid) in &mut ships {
        let ship_subs = subs_for_ship(&subs_by_ship, ship_pid);

        for _ in 0..total_steps {
            step_life_support(&mut grid, ship_pid.copied(), ship_subs, step_dt);
            step_atmosphere_and_fire(&mut grid, step_dt, &config, gas_defs);
        }
    }
}

/// Recomputes `power_connected` on `grid` via BFS from active Reactor tiles across `conduit_intact` tiles.
pub fn recompute_ship_power(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    submodules: &[&Submodule],
) {
    for tile in &mut grid.tiles {
        tile.power_connected = false;
    }

    let Some(ship_pid) = ship_pid else {
        return;
    };

    let Some((width, height)) = valid_grid_dimensions(grid) else {
        return;
    };

    let mut queue = VecDeque::new();

    for sub in submodules {
        if sub.ship_id != ship_pid
            || sub.category != SubmoduleCategory::Reactor
            || !sub.active
            || !sub.health.is_finite()
            || sub.health <= 0.0
        {
            continue;
        }

        let start_x = sub.grid_pos.x();
        let start_y = sub.grid_pos.y();
        let end_x = start_x.saturating_add(sub.footprint.width).min(grid.width);
        let end_y = start_y
            .saturating_add(sub.footprint.height)
            .min(grid.height);

        for ty in start_y..end_y {
            for tx in start_x..end_x {
                if let Some(idx) = grid.index(tx, ty)
                    && grid.tiles[idx].conduit_intact
                    && !grid.tiles[idx].power_connected
                {
                    grid.tiles[idx].power_connected = true;
                    queue.push_back((usize::from(tx), usize::from(ty)));
                }
            }
        }
    }

    while let Some((x, y)) = queue.pop_front() {
        for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
            if grid.tiles[n_idx].conduit_intact && !grid.tiles[n_idx].power_connected {
                grid.tiles[n_idx].power_connected = true;
                queue.push_back((n_idx % width, n_idx / width));
            }
        });
    }
}

fn sorted_positive_gas_deltas(
    rates: &HashMap<String, f32>,
    area: u32,
    dt_secs: f32,
) -> Vec<(&str, f32)> {
    let mut entries: Vec<(&str, f32)> = rates
        .iter()
        .filter_map(|(gas_id, &rate)| {
            if !rate.is_finite() || rate <= 0.0 {
                return None;
            }
            let delta = (rate / (area as f32)) * dt_secs;
            (delta.is_finite() && delta > 0.0).then_some((gas_id.as_str(), delta))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    entries
}

/// Applies one deterministic substep of Life Support gas generation and scrubbing on `grid`.
///
/// Only active, healthy (`health > 0.0`) Life Support submodules on tiles with
/// `power_connected == true` and `breach_severity == 0.0` generate or scrub gases.
pub fn step_life_support(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    submodules: &[&Submodule],
    dt_secs: f32,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    let Some(ship_pid) = ship_pid else {
        return;
    };

    if valid_grid_dimensions(grid).is_none() {
        return;
    }

    for sub in submodules {
        if sub.ship_id != ship_pid
            || sub.category != SubmoduleCategory::LifeSupport
            || !sub.active
            || !sub.health.is_finite()
            || sub.health <= 0.0
        {
            continue;
        }

        let area = u32::from(sub.footprint.width).saturating_mul(u32::from(sub.footprint.height));
        if area == 0 {
            continue;
        }
        let gen_deltas = sorted_positive_gas_deltas(&sub.gas_generation, area, dt_secs);
        let scrub_deltas = sorted_positive_gas_deltas(&sub.gas_scrubbing, area, dt_secs);
        if gen_deltas.is_empty() && scrub_deltas.is_empty() {
            continue;
        }

        let start_x = sub.grid_pos.x();
        let start_y = sub.grid_pos.y();
        let end_x = start_x.saturating_add(sub.footprint.width).min(grid.width);
        let end_y = start_y
            .saturating_add(sub.footprint.height)
            .min(grid.height);

        for ty in start_y..end_y {
            for tx in start_x..end_x {
                if let Some(idx) = grid.index(tx, ty) {
                    let tile = &mut grid.tiles[idx];
                    if tile.power_connected
                        && tile.breach_severity == 0.0
                        && is_tile_permeable(tile)
                    {
                        for (gas_id, delta) in &gen_deltas {
                            let cur = tile.gas_pct(gas_id);
                            tile.set_gas_pct(gas_id, sanitize_pct(cur + delta));
                        }
                        for (gas_id, scrub) in &scrub_deltas {
                            let cur = tile.gas_pct(gas_id);
                            if cur > 0.0 {
                                tile.set_gas_pct(gas_id, sanitize_pct(cur - scrub));
                            }
                        }
                    }
                }
            }
        }
    }
}

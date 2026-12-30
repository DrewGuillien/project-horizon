# Domain Glossary — Project Horizon

Shared ubiquitous language for *Project Horizon*. Maintained by `exec-producer` (`01a-exec-producer.md`) and updated during `grill-with-docs` and `domain-modeling` sessions.

## Ship & Hardware
- **Hull Frame:** Base vessel chassis defining exterior silhouette (with optional `Exterior Void` cells for non-rectangular outlines), armor profile, exterior hardpoint mounts, and the interior `ShipInteriorGrid`.
- **Exterior Void Tile (`TileKind::Void`):** Empty non-structural cell inside a hull's bounding `grid_size` rectangle that lies outside the sculpted ship perimeter; ignored by atmosphere, power, crew pathfinding, raycast armor, and the silhouette-masked cutaway roof mesh.
- **Manufacturer Specialization:** Rule in `manufacturers.ron` specifying which `HullClass` and `SubmoduleCategory` lines a corporation or Civilian Contractor manufactures.
- **Submodule:** Modular equipment installed onto interior grid tiles (e.g., Reactors, Life Support, Medbay, Thrusters, Shields, Weapons, Cargo Bays, Bus Adapters, Experimental Jump Drives).
- **Bulkhead Door:** Sealable interior `ShipTile` (`TileKind::BulkheadDoor`) that blocks O2 diffusion, vacuum venting, and fire spread when `door_open` is `false`.
- **Bus Adapter Module:** Bulky bridge submodule required when mixing proprietary manufacturer hardware (e.g., *Helios Dynamics* plasma buses) with third-party parts without accepting heat penalties.
- **Deep Scar:** Persistent structural/atmospheric damage (`deep_scar_level` `1–3`) left on a specific `ShipTile` after severe weapon impacts, meltdowns, prolonged fires, or sustained breaches; caps local tile max structural integrity and imposes persistent slow atmospheric leaks or halved conduit reliability until repaired at an equipped drydock.
- **Station Manning:** Operational requirement in Phase 2+ where `Helm`, `FireControl`, and active `Weapon` stations require crew stationed on their control tiles to operate (automation modules are excluded from Phase 2); `Helm` uses `Piloting`, one Bridge `FireControl` Co-Pilot operates all linked `Fixed` weapons simultaneously via `Gunnery`, and each `Swivel Turret` requires its own independent gunner (`Gunnery` scales reload rate, accuracy, and turret slew speed).
- **Fixed Cannon (`MountKind::Fixed`):** Narrow-arc (`0°–15°`) exterior weapon mounted along a fixed hull axis; requires turning the vessel to aim, rewarded with longer structural barrel/range, higher velocity, superior armor/Deep Scar penetration, better power/heat efficiency, exclusive heavy/spinal classes, and centralized Bridge `FireControl` operation.
- **Swivel Turret (`MountKind::Turret`):** Rotary exterior weapon (`~45°–360°` effective swivel arc) simulating a live `current_turret_angle` and `slew_rate_deg_per_sec`; trades turret-ring mass, rotary power draw, larger interior gunwell footprints, and lower armor-penetration ceiling for wide arc tracking while maneuvering and requires independent gunner manning.
- **Bridge Fire Control (`FireControl`):** Flight-deck Co-Pilot console adjacent to `Helm` allowing a single stationed crew member (`Gunnery` skill) to aim and fire all linked `Fixed` cannons simultaneously.
- **Weapon Role (`WeaponRole`):** Tactical weapon specialization—`PointDefense` (ultra-fast slew, short range, prioritizes incoming Guided Ordnance then agile small craft under `FireAtWill`), `AntiSmallCraft` (rapid-fire high-velocity tracking), `AntiLargeCraft` (slow-slewing heavy shield/armor/Deep Scar punch), and `AllPurpose` (balanced medium skirmish turret).
- **Guided Ordnance (Phase 3+):** Interceptable self-propelled missiles and torpedoes drawing from finite shipboard ammunition stores (restocked via stations/`CargoBay`) rather than pure reactor power/cooldowns.
- **Per-Submodule Thermal Load:** Local heat accumulated by active/firing submodules (`heat_generation`), amplified `1.20x` by cross-manufacturer mismatch penalties unless a `BusAdapter` is installed, and offset by Helios `+15%` efficiency synergy; overheating throttles output/fire-rate and risks igniting a fire on the submodule's tile.

## Interior Simulation & Crew
- **ShipInteriorGrid:** Per-ship 2D tile grid tracking tile kind, `gases` (multi-gas mixture map), `fire_intensity`, `power_connected`, `conduit_intact`, `breach_severity`, and `deep_scar_level`.
- **Gas Catalog (`GasDef`):** Data-driven atmospheric gas definition in `assets/data/gases.ron` specifying gas ID, display metadata, diffusion behavior, and `supports_combustion`.
- **Gas Mixture:** Per-tile `HashMap<String, f32>` concentration map (`0.0..=100.0`) on `ShipTile` replacing scalar `oxygen_pct` so multi-species atmospheres, toxic cross-hazards, and respiratory byproducts share one deterministic cellular automaton.
- **Species (`SpeciesDef`):** Data-driven biological/crew classification in `assets/data/species.ron` defining Phase 1 multiplicative stat baselines, optional innate `default_traits`, respiratory/byproduct profile, and base grid silhouette / sprite metadata.
- **Breathable Gas:** A species' required atmospheric gas ID, minimum safe concentration threshold, and exertion-scaled consumption rate on `SpeciesDef` (or `None` for non-breathing species).
- **Toxic Gas:** An atmospheric gas ID and threshold on `SpeciesDef` above which a crew member suffers continuous hazard damage.
- **Respiratory Byproduct:** Optional `(gas_id, emission_rate_per_sec)` emitted by a living crew member onto their occupied `ShipTile` (enabling CO2 exhalation or future O2-producing plant species).
- **Crew Stat Modifiers:** Multiplicative Phase 1 modifier bundle (`species baseline × active trait multipliers`, clamped to safe bounds) scaling movement speed, gas consumption, work/repair rate, firefighting rate, hazard damage resistance, and max health.
- **Department:** Functional crew division (*Helm/Navigation*, *Engineering*, *Gunnery/Tactical*, *Medbay*, *Logistics/Cargo*).
- **Senior Officer:** Department Head leading a functional department and mentoring assigned Junior Mentees.
- **Junior Mentee:** Understudy assigned to a Senior Officer who gains accelerated skill XP and inherits behavioral traits during voyages and crises.
- **Department Stance:** High-level priority rule issued to a department (e.g., prioritizing conduit repair over hull patching) during RTwP operations.
- **Selected Crew Dossier (`CrewStatusHudRoot`):** Bottom-left HUD panel opened when a crew member is selected, displaying their Crew Portrait, Name, Species, Rank, Department, Health, Exertion, Order/Station controls, and extensible slots for Service Tenure ("Time with Crew") and In-Depth Health/Injury/Trait details—keeping dense metadata off the 2D interior tile grid.

## Space Flight & RTwP Combat
- **Bezier Flight Plan (`BezierFlightPlan`):** Chained cubic Bezier route (`C1` entry tangent from ship velocity, draggable tangent handles, per-waypoint target speed, and Facing Mode: *Follow Tangent* vs *Lock Target Bearing*), plotted fluidly without a mode toggle via Right-click/drag outside the ship (Pen-tool pivot `p3` + forward anchor `D - P` whose distance sets intended `target_speed`, replacing by default or `Shift`-chaining) while paused or in real time.
- **Flight Control Config (`FlightControlConfig`):** Data-driven tuning parameters in `assets/data/flight_controls.ron` governing Pen-tool drag-distance-to-speed scaling, drag deadzone, handle-length clamping, and minimum/maximum speed mapping for playtest feel iteration.
- **Flight-Assist Semi-Newtonian Physics:** 2D rigid-body flight simulation combining ship mass, linear/angular inertia, and physical directional thruster vectors with idle damping; thruster power loss, damage, or an unmanned Helm causes realistic drift off the plotted Bezier curve.
- **4-Arc Directional Shields (`ShieldArcs`):** Fore, Aft, Port, and Starboard shield pools powered by interior `Shield` submodules that absorb hits by impact angle before exterior armor and interior tiles take damage.
- **Kinetic vs. Thermal Weapons:** Exterior hardpoint weapon archetypes—Kinetic projectiles pierce shields better, shatter armor, sever conduits, and inflict structural damage; Thermal weapons spike shield drain, raise target heat, and ignite interior fires.
- **Target / Combat Drone (`DroneDef`):** Simplified hull-HP and optional directional-shield opponent defined in `assets/data/drones.ron` for Phase 2 skirmish/range testing without full AI interior crew simulation.

## Travel, Economy & Persistence
- **SimClock:** Authoritative fixed-timestep clock supporting tactical pause (`0x`) and continuous time compression (`1x`, `4x`, `16x`).
- **Jump Gate:** Fixed interstellar transit choke point linking star systems, enforcing corporate tolls and contraband scans.
- **CourierPacket:** Delayed cross-system market, bounty, and reputation update carried physically between systems by NPC courier traffic.
- **PersistentId:** Stable `u64` identifier used across `serde` save/load snapshots instead of ephemeral Bevy `Entity` IDs.
- **Placeholder Sprite:** Lightweight box/geometric `.png` asset under `assets/sprites/` used during Phase 2+ runnable milestones to exercise `AssetServer` loading and case-sensitive path validation before final `impl-art` sprite sheets replace them in Phase 5.
- **Manufacturer Sprite Variant:** Bespoke top-down illustrated 2D `.png` sprite (`128x128` per tile, lowercase `snake_case`, calm mid/low-contrast value range) authored per active catalog manufacturer (*Aegis-Vanguard Industrial*, *Helios Dynamics*, and *Civilian Contractors*) for interior structural tiles and submodules, replacing Phase 1 procedural placeholders before Vertical Slice completion while keeping dynamic hazard, conduit, selection, and scar overlays procedural and keeping exterior hull roofs free of submodule cutouts.

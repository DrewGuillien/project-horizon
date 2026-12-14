# Domain Glossary — Project Horizon

Shared ubiquitous language for *Project Horizon*. Maintained by `exec-producer` (`01a-exec-producer.md`) and updated during `grill-with-docs` and `domain-modeling` sessions.

## Ship & Hardware
- **Hull Frame:** Base vessel chassis defining exterior silhouette, armor profile, exterior hardpoint mounts, and the interior `ShipInteriorGrid`.
- **Manufacturer Specialization:** Rule in `manufacturers.ron` specifying which `HullClass` and `SubmoduleCategory` lines a corporation or Civilian Contractor manufactures.
- **Submodule:** Modular equipment installed onto interior grid tiles (e.g., Reactors, Life Support, Medbay, Thrusters, Shields, Weapons, Cargo Bays, Bus Adapters, Experimental Jump Drives).
- **Bulkhead Door:** Sealable interior `ShipTile` (`TileKind::BulkheadDoor`) that blocks O2 diffusion, vacuum venting, and fire spread when `door_open` is `false`.
- **Bus Adapter Module:** Bulky bridge submodule required when mixing proprietary manufacturer hardware (e.g., *Helios Dynamics* plasma buses) with third-party parts without accepting heat penalties.
- **Deep Scar:** Persistent structural/atmospheric damage left on a specific `ShipTile` after severe breaches, meltdowns, or prolonged fires; caps integrity or leaks O2 until repaired at an equipped drydock.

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

## Travel, Economy & Persistence
- **SimClock:** Authoritative fixed-timestep clock supporting tactical pause (`0x`) and continuous time compression (`1x`, `4x`, `16x`).
- **Jump Gate:** Fixed interstellar transit choke point linking star systems, enforcing corporate tolls and contraband scans.
- **CourierPacket:** Delayed cross-system market, bounty, and reputation update carried physically between systems by NPC courier traffic.
- **PersistentId:** Stable `u64` identifier used across `serde` save/load snapshots instead of ephemeral Bevy `Entity` IDs.

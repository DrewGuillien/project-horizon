# Master Game Design & Technical Architecture Specification

**Project Codename:** *Project Horizon / Meridian* (Working Title)

**Genre:** Persistent Spacefaring Ship & Crew Management RPG

**Engine & Stack:** Rust + Bevy (ECS), `serde` + RON (Rusty Object Notation)

**Target Scope:** Scalable Vertical Slice (2 Star Systems, 3 Factions, 3 Hull Classes)

## 1. Vision & Core Design Pillars

### 1.1 High-Concept Pitch

A long-form ("marathon, not a sprint") spacefaring ship and crew management RPG where your vessel and crew serve as a living, physical extension of your identity. Starting with a cramped 5-person courier and scaling up to a multi-department cruiser, every engineering compromise, market cornering scheme, and life-or-death crisis leaves permanent scars on your hull, reshapes your crew's chain of command, and ripples across interstellar trade lanes.

### 1.2 The Four Pillars

1. **Ship & Crew as Player Identity:** Your playstyle—whether honest bulk trader, corporate privateer, deep-space explorer, or black-market smuggler—is expressed physically through how you strip and retrofit corporation-built hulls, customize livery, and build out your ship's departments.
2. **Consequence & Succession Over Time:** Nothing resets cleanly. Deep battle scars require costly, deliberate drydock work; crew rosters scale without artificial caps, creating a generational **Senior Officer → Junior Mentee** pipeline where losing a veteran you trained since hour one forces their understudy into the fire.
3. **Meaningful Downtime & Space Logistics:** Interstellar space is vast. Continuous real-time travel with time compression (`1x` to `16x`) turns multi-day voyages between planets and Jump Gates into critical downtime for medical recovery, hull maintenance, morale building, and mentorship—while active crew headcount continuously drains oxygen and supplies.
4. **Emergent Economy with Information Lag:** Markets run on a supply/demand network where cornering a commodity triggers systemic shortages and narrative faction reprisals. Crucially, economic data, bounties, and reputation propagate across systems at the speed of Jump Gate courier traffic, rewarding information arbitrage and fast ships.

## 2. Core Gameplay Systems

### 2.1 Ship Architecture & Manufacturer Philosophy

- **Hull Frames vs. Submodules:** Players buy ships either as turnkey factory configurations or as stripped base hulls from shipyards and salvage yards (not 100% freeform voxel hulls). Each hull defines:
  - Exterior silhouette, armor profile, and exterior hardpoint mounts anchored directly along the continuous hull outer polygon (weapons with physical `pos`, `mount_facing_deg`, `max_swivel_arc_deg`, and `allowed_mounts` limits; thrusters; utility pods).
  - Continuous interior deckplan (`ShipDeckplan`, zero tile grid): hull outer polygon, enclosed room/corridor polygons supporting arbitrary 2D angles and sloped bulkheads, line-segment structural walls (`WallSegment`), sealable door/airlock portals (`DoorPortal`) placed freely along wall segments, walkable weapon breech/turret-well `station_anchor` points linked to exterior hardpoints via `hardpoint_id`, and an explicit 2D power/data conduit graph (`ConduitNode` / `ConduitSegment`).
  - Ship-local continuous `f32` coordinates centered at `(0, 0)` matching `SpaceTransform` world units directly (`64.0` units ≈ 1 legacy tile).
- **Clean Exterior Hull Presentation & Manufacturer-Flexible Deckplans:**
  - In zoomed-out exterior tactical view, the hull roof shows **only** exterior armor plating, corporate livery, thrusters, exterior weapon mounts/rotating barrels, and hull damage/scars/breach vents. All interior submodules remain hidden beneath the roof until cutaway zoom reveals them—no custom exterior submodule windows or noisy displays.
  - Interior deckplans follow design principles rather than rigid validator templates so manufacturers retain distinct layout philosophies (*Aegis-Vanguard* open-rail corridor utility vs. *Helios Dynamics* tight armored combat bays): ships read as intentional enclosed vessels with purposeful rooms/sections connected by corridors and bulkheads, sculpted non-rectangular outlines (via exterior void cells), and minimal dead "object soup" open space.
- **Corporate Manufacturers & Specialization (No Hard Build Silos):** Corporations specialize in specific hull classes and submodule categories rather than manufacturing every product line, while generic **Civilian/Independent Contractors** supply baseline utility gear (such as basic Medbay autodocs, standard cargo racks, and universal adapters):
  - *Aegis-Vanguard Industrial:* Specializes in rugged Courier and Freighter hulls, standard Reactors, Life Support, and Cargo Bays. Standardized open-rail architecture with generous conduit redundancy and zero cross-brand penalties.
  - *Helios Dynamics:* Specializes in Gunship hulls, high-output Plasma Reactors, Thrusters, Shields, and Weapons. Pairing Helios reactors with Helios thrusters/weapons yields +15% thermal/power efficiency, whereas mixing third-party submodules requires installing bulky **Bus Adapter Modules** or accepting heat buildup.
- **Persistent Physical Wear & Scars:**
  - Standard field repairs restore structural hit points, patch breaches, and splice conduits during or after combat.
  - Severe weapon impacts, reactor meltdowns, prolonged fires, or sustained breaches cross severity thresholds to inflict **Deep Scars** (`ScarNode` with `pos`, `radius`, `level: 1–3`, and optional wall-segment/submodule anchor)—visually altering the affected hull/deck/wall/machinery overlay, capping local structural integrity, and imposing persistent slow atmospheric leaks into the enclosing room or degrading nearby conduit reliability until repaired at an equipped drydock for significant credits and time.
  - Ships support custom naming, hull registry codes, and color/emblem liveries.
- **Per-Submodule Thermal Load & Brand Coupling:**
  - Active and firing submodules accumulate local thermal load from `heat_generation`, dissipating passively each fixed tick. Unadapted cross-manufacturer mismatches apply `non_matching_penalty.extra_heat_multiplier` (`1.20x`) unless a `BusAdapter` module is installed and powered on the ship; matching *Helios Dynamics* hulls/reactors/thrusters/weapons apply `+15%` efficiency synergy. Overheating throttles submodule output/fire-rate and risks igniting a localized `FireNode` at the submodule's position.

### 2.2 Ship Interior Simulation (Continuous Polygon Rooms & Nodes)

- **Unified 2D Space & Seamless Zoom:** Combat and flight take place on a single continuous 2D tactical plane. Zooming in smoothly fades the silhouette-masked exterior roof layer (`hull_cutaway.wgsl`, built from the hull outer polygon) to expose the continuous room polygons, angled walls, door portals, conduits, and crew movement in real time.
- **Per-Room Multi-Gas Atmosphere & Localized Hazard Nodes:**
  - Every enclosed interior `Room` tracks a data-driven **Gas Mixture** (`gases: HashMap<String, f32>` keyed by `assets/data/gases.ron` IDs, `0.0–100.0%`, scaled by room area/volume) and `temperature`.
  - Localized **`FireNode`** markers (`pos`, `radius`, `intensity`, `room_id`) burn gases flagged `supports_combustion` (e.g., `"oxygen"`) in their enclosing room, spread to nearby flammable points/submodules, and are extinguished by crew within reach of `pos`.
  - Localized **`BreachNode`** markers (`pos`, `wall_segment_id`, `severity`, `room_id`) vent all gases proportionally from their enclosing room into vacuum; closed `BulkheadDoor` and `Airlock` portals isolate compromised rooms across all gas types and block fire propagation.
  - **Dynamic Species-Scaled Gas Consumption & Byproducts:** Active crew members continuously consume their species' required breathable gas from their enclosing `Room` based on exertion (`Idle`, `Moving`, `Working`, `FightingFire`) and species/trait modifiers, suffer hazard damage from hypoxia or species-defined toxic gases, and can emit optional respiratory byproducts into their current room (supporting future plant-based O2 producers or CO2 exhalers). Scaling from 5 crew to 20 crew quadruples baseline life-support demand, forcing players to upgrade or add Life Support submodules before expanding their roster. *(Note: Starter ships intentionally stay at `100% O2` for now; revisit `O2/N2` mix calibration, fire growth rates, and relative warning thresholds once new species with complex gas requirements are implemented.)*
- **Explicit 2D Power & Conduit Graph:**
  - Reactors generate power routed through continuous 2D conduit polylines/segments (`ConduitNode` and `ConduitSegment`) to submodules. If a stray railgun slug intersects a corridor conduit segment, downstream submodules lose power unless redundant routing exists or an engineer repairs the severed segment. Players will manage MW allocation via a **two-tier power control model**: quick crisis priority shifting (macro presets / priority order) plus fine-grained per-submodule controls (e.g., powering down a redundant second `LifeSupport` outside a crisis).

### 2.3 Crew RPG, Chain of Command & Mentorship

- **Uncapped Scaling & Command Overhead:** There is no hard cap on crew size, but larger vessels require more stations manned simultaneously. Without structured leadership, command efficiency degrades.
- **Department Heads & Junior Mentees:**
  - Crew organize into functional departments (**Helm/Navigation**, **Engineering**, **Gunnery/Tactical**, **Medbay**, **Logistics/Cargo**).
  - Each department is led by a **Senior Officer (Department Head)** who can be assigned **Junior Mentees**.
- **Control Model & Station Manning (RTwP):**
  - Players can pause at any time (`0x`) and issue direct micro-orders to any individual crew member during emergencies.
  - **Mandatory Station Manning (Phase 2+):** Automated uncrewed stations are excluded from Phase 2 (`supports_automation: false`). `Helm` flight execution requires at least **1 Pilot** (`Piloting` skill). **Fixed Weapons** route fire control to a Bridge/Flight Deck **`FireControl` (Co-Pilot) station**, allowing **1 Co-Pilot** (`Gunnery` skill) to operate all linked Fixed cannons simultaneously. **Swivel Turrets** must each be manned independently (**1 Gunner per turret**, `Gunnery` scaling reload rate, accuracy, and **turret slew speed**). Multi-crew heavy turret loaders and automated Point-Defense submodules unlock in Phase 3+.
  - **Department Stances (Phase 3):** High-level department priorities and automatic Junior shadowing under Senior Officers unlock in Phase 3 alongside behavioral traits.
- **Multi-Species Crew Infrastructure & Modifier Pipeline:**
  - While the Vertical Slice ships with **Human** crew (`"human"` in `assets/data/species.ron`), the simulation builds multi-species and trait infrastructure early.
  - **Hybrid Species + Trait Model:** Each `SpeciesDef` defines baseline Phase 1 biological multipliers (movement speed, respiratory gas consumption, repair/work rate, firefighting rate, hazard damage resistance, max health), optional innate `default_traits`, respiratory/toxic/byproduct gas rules, and base crew silhouette/sprite metadata. Individual and inherited behavioral traits live in `CrewMember.traits` (`traits.ron` loading deferred until behavioral traits land in Phase 2+).
  - **Multiplicative Stacking:** Effective Phase 1 crew stats combine `species baseline × active trait multipliers` (clamped to safe bounds). Phase 2+ hooks (combat effectiveness, mentorship XP gain, fatigue/morale) extend this modifier struct when Phase 2 begins.
- **Mentorship & Loss (Phase 3+):**
  - Beginning in Phase 3, Juniors earn accelerated skill XP and inherit behavioral traits (`assets/data/traits.ron`) when working alongside a Senior during voyages and crises.
  - If a beloved Senior Medbay Officer dies in a boarding action, the player faces a genuine operational and emotional crisis—promoting a half-trained Junior who worked under them for 10 hours carries weight that hiring a random stranger at a port never could.

### 2.5 Space Flight, Bezier Navigation & RTwP Combat

- **Bezier Flight Planner & Semi-Newtonian Physics:**
  - Players steer fluidly without a separate planner mode toggle: **Right-clicking and dragging outside the ship** plots cubic Bezier flight vectors in the 2D tactical plane (while **Right-clicking inside the ship** continues to issue `CrewOrder`s to selected crewmates, and **Middle-drag / WASD / Arrow keys** pan the camera).
  - **Pen-Tool Pivot, Forward Handle & Hidden Incoming Control:** Pressing Right-click in open space sets the waypoint **pivot** (`p3`), and dragging sets the forward travel **handle** (`D - P`). Drag distance `|D - P|` maps directly to intended `target_speed` (via tunable parameters in `assets/data/flight_controls.ron`), bounded by the ship's **approach-range curvature agility limit** (`t ∈ [0.65, 1.0]`, scaled by `agility_limit_factor`) so high-speed turns stay aligned with thruster capability while keeping straightaway arrival speeds responsive. The backward incoming handle (`c2`) remains active under the hood—scaled by ship linear acceleration relative to `incoming_accel_reference` and chord-proportional smoothing (`[0.38, 0.58] * chord_len`) to prevent curve pinching—but is hidden and non-pickable for a simpler **anchor + forward-handle** interface. Adjacent segments use collinear `G1` joints with independent handle lengths (`preserve_handle_lengths`). A quick Right-click within the drag deadzone plots an arrival/stop waypoint (`target_speed = 0`).
  - **Replace vs. Chain, Editing & Active-Flight Lifecycle:** Right-click/drag replaces the active `BezierFlightPlan` by default (`Shift + Right-click/drag` chains an additional waypoint), with `C1`-continuous entry tangent derived from ship velocity, draggable Left-click handles on existing curves (including the final fly-through waypoint's forward `TailForward` handle), Right-click on an existing waypoint handle to remove it, `Del`/`Backspace` to clear the route (`C`/`Home` remain camera recenter), and Facing Mode (*Follow Tangent* or *Lock Target Bearing*). Outside the ship, Left-click prioritizes `Bezier handle/waypoint drag > hostile drone target selection > deselect crew/tile`. Once the ship begins traversing the active segment (`segment_t > 0.0`), the departing anchor's outgoing handle (`p0 -> c1`) hides and becomes non-interactable; when approaching the upcoming waypoint (`segment_t >= 0.70` or within `120.0` units), `segs[0].c2` locks against mirroring from `segs[1].c1` so the curve never whips behind the ship. Routes can be created or adjusted while paused (`0x`) or in real time (`1x`–`16x`), freeing attention for interior crisis management while the route executes.
  - Ships move under **Flight-Assist Semi-Newtonian Physics**: real mass, linear/angular inertia, directional thruster vectors (`MainThruster` / maneuvering thrust), and auto-damping when idle. Autopilot ramps speed smoothly from anchor to anchor along each segment, hands off seamlessly across fly-through anchors, allows distance-scaled peak speed with intentional semi-Newtonian coasting on final stop waypoints (`target_speed = 0`), and steers naturally back toward the curve (`move_dir`) when displaced off path—losing thruster power, taking thruster damage, or pulling crew off Helm causes realistic physical drift off the plotted line.
- **4-Arc Directional Shields & Exterior Armor:**
  - `Shield` submodules power four independent directional shield arcs (**Fore**, **Aft**, **Port**, **Starboard**) wrapping the vessel. Incoming shots resolve against the struck arc first; excess or penetrating damage hits exterior hull wall armor before breaching into `ShipDeckplan`.
- **Exterior Hardpoints, Mount Geometry & Tactical Weapon Roles:**
  - Players click hostile contacts to designate a primary target and toggle per-hardpoint firing modes (**Hold Fire**, **Fire at Will**, **Focus Target**) constrained by effective swivel arcs, real turret barrel alignment, power, and manning status.
  - **Mount Constraints (`Fixed` vs. `Turret`):** Hull hardpoints declare `mount_facing_deg`, `max_swivel_arc_deg`, `allowed_mounts` (`Fixed | Turret | Any`), and slot size (`Small`, `Medium`, `Large/Spinal`). Weapon submodules declare intrinsic `mount_kind`, `weapon_role`, `swivel_arc_deg`, and `slew_rate_deg_per_sec`, yielding `effective_arc = min(hardpoint.max_swivel_arc_deg, weapon.swivel_arc_deg)`. Exterior hardpoints link via `hardpoint_id` to walkable interior `Floor` stations (perimeter breech stations or dorsal roof turret wells) so central `360°` turrets remain reachable by crew without creating impassable interior walls.
  - **Swivel Opportunity Cost (Engineering & Aesthetics):** **Fixed Cannons (`0°–15°` arc)** bore along hull structural rails with long accelerator barrels and direct reactor feeds—achieving longer range, higher projectile velocity, superior armor/shield penetration & Deep Scar impulse, better power/heat efficiency, exclusive heavy/spinal classes, and centralized Bridge `FireControl` Co-Pilot operation—at the cost of turning the vessel (`FacingMode::LockTargetBearing` or Bezier heading) to aim. **Turrets (`~45°–360°` arc)** require heavy rotary rings, gimbal actuators, compact balanced barrels, and independent gunners—imposing higher mass/power draw per unit output, larger interior footprints on heavy turrets, shorter effective range, and lower armor-penetration ceilings in exchange for wide firing arcs and continuous target tracking while maneuvering.
  - **Live Turret Slewing & Tactical Roles:** Every weapon tracks a live `current_turret_angle` in `FixedUpdate`, slewing toward the lead vector at `slew_rate_deg_per_sec` (scaled by gunner `Gunnery` skill) and firing only when within range, arc limits, and alignment tolerance. Four `WeaponRole` specializations govern tracking and target fit:
    - **Point Defense (`PointDefense`):** Ultra-fast slew, short range; under `FireAtWill`, automatically prioritizes incoming **Guided Ordnance** (Phase 3+) first, then close-range small craft/drones; negligible heavy armor damage.
    - **Anti-Small-Craft (`AntiSmallCraft`):** Rapid-fire autocannons and pulse lasers with high slew and high projectile speed to track agile Couriers and Drones.
    - **Anti-Large-Craft (`AntiLargeCraft`):** Heavy railguns, plasma cannons, and siege lances with slow slew and heavy shield/armor/Deep Scar punch—physically out-tracked by agile craft orbiting at close range.
    - **All-Purpose (`AllPurpose`):** Balanced medium-arc skirmish turrets.
  - **Kinetic vs. Thermal & Guided Ordnance:** **Kinetic Weapons** (railguns/autocannons) retain higher shield bleed-through, shatter exterior armor, sever floor conduits, and inflict heavy structural tile damage. **Thermal Weapons** (plasma/lasers) drain directional shields rapidly, spike target heat, and ignite interior fires. **Guided Ordnance (Phase 3+)** adds interceptable self-propelled missiles and torpedoes consuming finite shipboard ammunition stores (restocked via stations/`CargoBay`) rather than pure power/cooldowns.
- **Exterior-to-Interior Penetration & Deep Scars:**
  - Projectiles piercing shields and exterior hull wall armor raycast continuously through `ShipDeckplan`, intersecting `WallSegment`s, `Submodule` footprints, and `ConduitSegment`s, inducing `BreachNode` vents, spawning `FireNode`s, and severing conduits. Crossing severity thresholds (heavy structural impact, prolonged fire, or sustained breach) creates or upgrades localized `ScarNode` markers (`level: 1–3`).
- **Tactical Target & Combat Drones (`assets/data/drones.ron`):**
  - Phase 2 validates flight, shields, weapons, and interior damage coupling against simplified hull-HP/shielded **Target & Combat Drones** (e.g., stationary target drone, patrolling turret drone, hostile gunship drone) spawnable in the tactical sandbox, deferring full AI interior-grid crew simulation to Phase 3+.

### 2.4 Interstellar Travel, Downtime & Emergent Economy

- **2-System Vertical Slice Topology:**
  - **System A (Core Industrial Hub):** Heavily policed by *Aegis-Vanguard*, featuring an orbital shipyard, a rich mining belt, an agri-station, and a corporate HQ.
  - **System B (Frontier Extraction & Freeport):** Contested by *Helios Dynamics* and the *Freeport Syndicate* (pirates/smugglers), featuring volatile resource outposts and a black-market hub.
- **Jump Gates & Hyperlane Corridors:**
  - Standard interstellar transit occurs via fixed **Jump Gates** linking the two systems. Gates charge corporate transit tolls, enforce contraband scans, and serve as natural strategic chokepoints for blockades or ambushes.
  - Expensive, power-hungry **Experimental Jump Drives** exist as specialized late-tier submodules allowing point-to-point jumps off the gate network.
- **Continuous Flight & Downtime (`1x`, `4x`, `16x`):**
  - Voyages between stations and gates run in continuous real time with player-controlled time compression. Alerts/encounters automatically drop compression back to `1x` and optionally auto-pause.
  - Downtime ticks drive wound healing, stress/morale recovery, preventive submodule maintenance, and Senior-to-Junior training sessions.
- **Market Simulation & Information Lag:**
  - Each station simulates production, consumption, and stockpile elasticity for core commodities (Fuel, Refined Ore, Medical Supplies, Luxury Goods, Ship Parts).
  - **Threshold Triggers:** Driving a station's Medical Supplies below 15% triggers price spikes, spawns emergency relief contracts, or provokes corporate trade sanctions.
  - **Courier Propagation Delay:** Market price updates, bounty placements, and faction reputation shifts travel between System A and System B aboard physical NPC courier ships passing through the Jump Gate—creating a real window to outrun a bad reputation or exploit cross-system price shocks.

## 3. Technical Architecture (Rust + Bevy ECS)

### 3.1 Core Architectural Principles

1. **Strict Simulation / Presentation Separation:** All authoritative game state lives in pure, `serde`-serializable ECS components and resources (`SimState`). Rendering sprites, shaders, particle emitters, and UI widgets (`RenderState`) observe simulation entities and can be completely torn down and rebuilt on save-game load.
2. **Deterministic Fixed-Timestep Simulation:** Core physics, interior cellular automata (O2/fire), and AI ticks run inside Bevy's `FixedUpdate` schedule, scaled cleanly by the active time-compression multiplier (`0x` Paused, `1x`, `4x`, `16x`).
3. **100% Data-Driven Content via RON:** All hulls, submodules, manufacturer modifiers, gases, species, commodities, crew traits, and narrative events are loaded from external `.ron` files at startup and validated against Rust structs.

### 3.2 Workspace & Crate Structure

```text
horizon_game/
├── Cargo.toml
├── assets/
│   ├── data/
│   │   ├── manufacturers.ron
│   │   ├── hulls.ron
│   │   ├── submodules.ron
│   │   ├── drones.ron          # Phase 2 target & combat drone presets
│   │   ├── flight_controls.ron # Tunable Bezier Pen-tool drag-to-speed & deadzone config
│   │   ├── gases.ron
│   │   ├── species.ron
│   │   ├── commodities.ron
│   │   ├── traits.ron          # Deferred until Phase 3 command & mentorship
│   │   └── events.ron
│   ├── sprites/                # Phase 2 placeholder .png hulls/drones -> Phase 5 illustrated tiles/submodules/crew
│   │   ├── ships/
│   │   ├── drones/
│   │   ├── tiles/              # Phase 5 bespoke manufacturer interior structural tiles (128x128)
│   │   ├── submodules/         # Phase 5 bespoke manufacturer submodule sprites (128x128)
│   │   └── crew/               # Phase 5 species grid tokens & Selected Crew Dossier portraits
│   └── shaders/
│       └── hull_cutaway.wgsl
└── src/
    ├── main.rs                 # App setup, plugin registration, state transitions
    ├── components/             # Pure serde ECS components (ShipInteriorGrid, CrewMember, flight/combat)
    ├── resources/              # SimClock, PersistentIdGenerator, DataRegistry
    ├── systems/
    │   ├── mod.rs              # SimPlugin FixedUpdate & SimCommandSet registration
    │   ├── atmosphere.rs       # Multi-gas cellular automata, venting, fire spread
    │   ├── power.rs            # Orthogonal conduit flood-fill, life support & thermal coupling
    │   ├── crew.rs             # A* pathfinding, station manning, needs & orders
    │   ├── space_physics.rs    # Bezier autopilot, semi-Newtonian flight, 4-arc shields, weapons, raycast impacts
    │   ├── commands.rs         # Player/dev-tools command events
    │   └── spawner.rs          # Ship, crew & drone spawning from DataRegistry
    └── ui/                     # Cutaway camera, ship/crew/tactical renderers, Bezier editor, RTwP HUD
```

### 3.3 Core ECS Components & Resources

```rust
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Authoritative simulation clock supporting tactical pause and time compression.
#[derive(Resource, Serialize, Deserialize, Debug, Clone)]
pub struct SimClock {
    pub paused: bool,
    pub speed_multiplier: u8, // 1, 4, or 16
    pub total_elapsed_seconds: f64,
}

/// Unique persistent ID used across save files instead of ephemeral Bevy Entity IDs.
#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PersistentId(pub u64);

/// Interior grid representation for a ship entity.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct ShipInteriorGrid {
    pub width: u16,
    pub height: u16,
    pub tiles: Vec<ShipTile>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ShipTile {
    pub kind: TileKind,           // HullWall, Floor, Corridor, BulkheadDoor, Airlock, Hardpoint
    pub door_open: bool,          // Relevant for BulkheadDoor and Airlock; closed blocks gases & fire
    pub gases: HashMap<String, f32>, // Gas ID -> concentration (0.0..=100.0)
    pub fire_intensity: f32,      // 0.0..=100.0
    pub power_connected: bool,
    pub conduit_intact: bool,
    pub breach_severity: f32,     // > 0.0 vents oxygen to vacuum
    pub deep_scar_level: u8,      // 0 = clean; > 0 requires drydock overhaul
    pub submodule_id: Option<PersistentId>,
}

/// Crew member RPG & Chain-of-Command component.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct CrewMember {
    pub name: String,
    pub species_id: String, // Validated against species.ron; defaults to "human"
    pub department: Department,
    pub rank: CrewRank, // Junior, Specialist, SeniorOfficer
    pub mentor_id: Option<PersistentId>,
    pub skills: HashMap<SkillType, f32>,
    pub traits: Vec<String>,
    pub health: f32,
    pub morale: f32,
    pub fatigue: f32,
    pub current_order: CrewOrder,
}

/// Station market state for emergent supply/demand simulation.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct MarketNode {
    pub station_name: String,
    pub faction_id: String,
    pub system_id: String,
    pub inventories: HashMap<String, CommodityStock>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CommodityStock {
    pub current_units: f32,
    pub target_equilibrium: f32,
    pub production_per_day: f32,
    pub consumption_per_day: f32,
    pub base_price: f32,
}

/// Delayed cross-system information packet carried via Jump Gate traffic.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CourierPacket {
    pub origin_system: String,
    pub destination_system: String,
    pub payload: GalaxyEventPayload, // PriceShock, BountyUpdate, FactionRepChange
    pub arrival_timestamp: f64,
}
```

## 4. Data-Driven Schema Examples (RON)

### 4.1 Manufacturer & Hull Definition (`assets/data/hulls.ron`)

```ron
[
    (
        id: "aegis_mule_mk1",
        display_name: "Aegis-Vanguard 'Mule' Mk.I Courier",
        manufacturer_id: "aegis_vanguard",
        hull_class: LightCourier,
        recommended_crew: (min: 3, optimal: 5, max_life_support_rating: 6),
        base_hull_hp: 450.0,
        mass_tons: 180.0,
        grid_size: (width: 10, height: 6),
        hardpoints: [
            (id: "hp_nose_1", slot_type: SmallWeapon, grid_pos: (9, 2)),
            (id: "hp_engine_1", slot_type: MainThruster, grid_pos: (0, 2)),
            (id: "hp_engine_2", slot_type: MainThruster, grid_pos: (0, 3)),
        ],
        factory_loadout: [
            (submodule_id: "aegis_reactor_s1", grid_pos: (2, 2)),
            (submodule_id: "aegis_lifesupport_s1", grid_pos: (4, 1)),
            (submodule_id: "med_autodoc_basic", grid_pos: (6, 1)),
            (submodule_id: "cargo_rack_standard", grid_pos: (5, 3)),
        ],
    ),
]
```

### 4.2 Submodule Definition (`assets/data/submodules.ron`)

```ron
[
    (
        id: "helios_reactor_m2",
        display_name: "Helios Mk.II Compact Plasma Core",
        manufacturer_id: "helios_dynamics",
        footprint: (width: 2, height: 2),
        power_output_mw: 42.0,
        heat_generation: 14.0,
        brand_synergy: Some((
            matching_manufacturer: "helios_dynamics",
            bonus_description: "+15% power output when installed in a Helios hull or wired to Helios thrusters.",
            efficiency_multiplier: 1.15,
        )),
        non_matching_penalty: (
            requires_adapter_module: false,
            extra_heat_multiplier: 1.20,
        ),
    ),
]
```

### 4.3 Threshold-Triggered Narrative Event (`assets/data/events.ron`)

```ron
[
    (
        id: "evt_med_shortage_blockade",
        title: "Quarantine & Price Gouging",
        trigger_conditions: [
            StationStockBelow(commodity: "medical_supplies", ratio: 0.15),
            PlayerReputationAbove(faction: "helios_dynamics", min_rep: -20),
        ],
        description: "With local medical stockpiles critically depleted, Helios security forces have established a customs cordon around the orbital dock—and corporate buyers are paying triple market rate for discreet deliveries.",
        choices: [
            (
                label: "Sell your cargo hold at peak emergency markup",
                effects: [
                    SellAllCommodity(commodity: "medical_supplies", price_multiplier: 3.0),
                    ModifyReputation(faction: "freeport_syndicate", delta: -15),
                    SetWorldFlag("profiteered_system_b_plague"),
                ],
            ),
            (
                label: "Donate supplies to the station clinic",
                effects: [
                    RemoveCommodity(commodity: "medical_supplies", units: 20),
                    ModifyReputation(faction: "freeport_syndicate", delta: 25),
                    GrantCrewMorale(delta: 15.0),
                ],
            ),
        ],
    ),
]
```

### 4.4 Gas & Species Definitions (`assets/data/gases.ron` & `assets/data/species.ron`)

```ron
// assets/data/gases.ron
[
    (
        id: "oxygen",
        display_name: "Oxygen (O2)",
        supports_combustion: true,
        diffusion_rate_mult: 1.0,
    ),
    (
        id: "nitrogen",
        display_name: "Nitrogen (N2)",
        supports_combustion: false,
        diffusion_rate_mult: 1.0,
    ),
    (
        id: "carbon_dioxide",
        display_name: "Carbon Dioxide (CO2)",
        supports_combustion: false,
        diffusion_rate_mult: 0.9,
    ),
]

// assets/data/species.ron
[
    (
        id: "human",
        display_name: "Human",
        silhouette_id: "humanoid_standard",
        breathable_gas: Some((
            gas_id: "oxygen",
            min_safe_pct: 20.0,
            consumption_mult: 1.0,
        )),
        toxic_gases: [
            (gas_id: "carbon_dioxide", max_safe_pct: 8.0, damage_per_sec: 4.0),
        ],
        respiratory_byproduct: None,
        modifiers: (
            move_speed_mult: 1.0,
            gas_consumption_mult: 1.0,
            work_rate_mult: 1.0,
            firefighting_rate_mult: 1.0,
            hazard_damage_mult: 1.0,
            max_health_mult: 1.0,
        ),
        default_traits: [],
    ),
]
```

## 5. Vertical Slice Scope & Phased Roadmap

### Vertical Slice Target Content

- **Star Systems (2):** *Valen Reach* (Aegis-Vanguard Industrial Core, 4 stations) & *Cinder Expanse* (Helios/Freeport Frontier, 4 stations), connected by 1 bidirectional Jump Gate corridor.
- **Factions (3):** *Aegis-Vanguard Industrial* (Corp), *Helios Dynamics* (Corp), and *The Freeport Syndicate* (Pirate/Independent).
- **Crew Species (1 Active, Multi-Species Infrastructure):** *Human* (`"human"` in `species.ron`) for the Vertical Slice, built atop full `gases.ron` multi-gas atmosphere and `species.ron` modifier/silhouette infrastructure.
- **Playable Ships (3 Hull Classes; Phase 1–2 ships 2 active hulls):**
  1. *Light Courier* (`aegis_mule_mk1`, 4–6 crew) — Agile *Ebon Hawk*-style starter vessel armed with **Port + Starboard Fixed Cannons** (operated simultaneously by 1 Bridge `FireControl` Co-Pilot) and **1 Dorsal `360°` Gimbal Turret** (1 independent gunner) to fend off pursuers while maneuvering or fleeing (`1 Pilot + 1 Co-Pilot + 1 Turret Gunner + 2 Engineering/Utility` across 5 starter crew).
  2. *Helios Gunship* (`helios_gladius_mk1` or equivalent Gunship class, 6–8 crew) — Slower, higher-output Helios hull armed with overlapping **Swivel Turrets** to compensate for lower maneuverability, **1 Fixed Forward Finisher Cannon** (Bridge `FireControl` operated) to finish slow/crippled targets, and a **Point-Defense Turret** to screen agile attackers—validating `+15%` Helios synergy and cross-brand heat penalties in Phase 2.
  3. *Medium Armed Freighter* (8–12 crew) & *Heavy Industrial Cruiser* (15–20 crew) — Larger multi-department expansions (including `Large`/`Spinal` mounts) for Phases 3–4.
- **Target & Combat Drones (`drones.ron`):** 3 simplified hull-HP/shielded drone archetypes (Stationary Target Drone, Patrol Turret Drone, Hostile Gunship Drone) for Phase 2 combat sandbox testing.
- **Submodules (~15+):** Reactors, Life Support tiers, Medbay tiers, Helm station, Thrusters, 4-Arc Shields, Kinetic & Thermal Weapons, Bus Adapter, Cargo Bay, plus late-tier Experimental Jump Drive.

### Development Milestones

#### Phase 1: Deterministic Ship Grid & Crew Sandbox

- Initialize Bevy workspace with `FixedUpdate` clock (`Pause`, `1x`, `4x`, `16x`) and RTwP time-control HUD.
- Load `manufacturers.ron`, `hulls.ron`, `submodules.ron`, `gases.ron`, and `species.ron` (enforcing manufacturer category specialization and gas/species cross-references) to spawn a playable interior tile grid and multi-species-ready crew.
- Implement deterministic multi-gas tile diffusion, proportional vacuum venting, closed `BulkheadDoor`/`Airlock` isolation, species-scaled gas consumption/byproducts/toxicity, fire propagation (via `supports_combustion` gases), and orthogonal conduit power flood-fill.
- Implement A* pathfinding for crew members (scaled by species/trait modifiers), pause-friendly direct micro-orders, procedural colorblind-safe tile/overlay visuals (clean species-silhouette crew tokens with subtle inside-tile selection brackets, hover nameplates, and a Selected Crew Dossier HUD for Portrait/Rank/Department/Health/Tenure details), `hull_cutaway.wgsl` zoom transition, and `dev-tools` playtest hazard triggers.

#### Phase 2: Unified 2D Space Flight, Bezier Navigation & RTwP Combat

- Add **Flight-Assist Semi-Newtonian** 2D space flight physics, directional thrusters, and an interactive **chained cubic Bezier flight planner** (`C1` velocity-tangent entry, draggable handles, per-waypoint speed targets, Facing Mode: *Follow Tangent* / *Lock Target Bearing*) editable paused or in real time.
- Enforce **mandatory station manning** for `Helm` (Pilot), Bridge `FireControl` (1 Co-Pilot operating all linked `Fixed` weapons simultaneously), and independent `Swivel Turret` stations (`1 gunner per turret`, no automation in Phase 2), scaling maneuver responsiveness, reload rate, accuracy, and **turret slew speed** by `Piloting`/`Gunnery` crew skills.
- Implement **4-Arc Directional Shields** (`Fore`/`Aft`/`Port`/`Starboard`), per-tile exterior armor, RTwP target selection, per-hardpoint firing modes (*Hold Fire* / *Fire at Will* / *Focus Target* with PD priority), **Fixed vs. Turret mount constraints** (`mount_facing_deg`, `max_swivel_arc_deg`, `allowed_mounts`), live `current_turret_angle` slewing, `WeaponRole` profiles (`PointDefense` / `AntiSmallCraft` / `AntiLargeCraft` / `AllPurpose`), and **Kinetic** vs **Thermal** weapon projectiles.
- Implement **per-submodule thermal load**, Helios `+15%` synergy, `1.20x` cross-brand heat penalty (mitigated by `BusAdapter`), and overheat throttling/fire ignition.
- Implement **exterior-to-interior raycast penetration** damaging tiles/submodules, breaching hulls, severing conduits, and inflicting **Deep Scars** (`deep_scar_level` `1–3`) with persistent structural caps, slow atmospheric leaks, or halved conduit reliability until drydock overhaul.
- Expand `submodules.ron`, update `aegis_mule_mk1`'s `factory_loadout`, add 1 playable Helios Gunship hull, and add 3 Target/Combat Drone presets in `assets/data/drones.ron` (plus `dev-tools` combat/drone controls).

#### Phase 3: Command Hierarchy, Department Stances & Mentorship

- Build **Department Stances** and automated **Senior Officer → Junior Mentee** shadowing, accelerated skill XP, and behavioral trait inheritance (`assets/data/traits.ron`).
- Add **Guided Ordnance (Missiles/Torpedoes)** with finite shipboard ammunition stores (restocked via stations/`CargoBay`) and full `PointDefense` ordnance interception, `Large`/`Spinal` capital mounts, multi-crew heavy turret loaders, and optional automated PD submodules (`supports_automation: true`).
- Lay groundwork for multi-crew AI interior simulation on full NPC vessels.

#### Phase 4: 2-System Map, Jump Gates & Emergent Economy

- Build the 2-system sector map with 8 total stations, continuous travel, and the Jump Gate transit/toll mechanic.
- Implement `MarketNode` supply/demand ticks, commodity trading UI, and threshold-based scarcity triggers.
- Implement physical NPC courier ships carrying `CourierPacket` updates across the Jump Gate to create realistic information lag.

#### Phase 5: Persistence, Narrative Events & Polish

- Finalize `serde` save/load snapshots preserving every `ScarNode`, crew relationship/mentorship tree, market stockpile, and world flag.
- Wire up the RON event deck (`events.ron`) to react dynamically to market cornering, faction standing, and crew composition.
- Balance economy curves, O2 drain rates, and drydock scar repair costs across a multi-hour test playthrough.
- **Continuous Deckplan Texture Mapping & Submodule Art:** Repurpose the `128x128` manufacturer PNGs under `assets/sprites/tiles/` as UV-tiled polygon floor/corridor deck textures and stretched/tiled linear strips along arbitrary `WallSegment` and `DoorPortal` geometry (no tile-grid alignment). Render all 11 submodule categories at continuous `(x, y, rotation_deg)` transforms with oriented/circular footprints and bespoke manufacturer variants (*Aegis-Vanguard*, *Helios Dynamics*, *Civilian Contractors*), plus crew species tokens/portraits, layered beneath dynamic procedural overlays for per-room gases, `FireNode`s, `BreachNode`s, `ConduitSegment`s, selection brackets, hover nameplates, `ScarNode`s, and rotating turret barrels. Exterior hull roofs remain clean of interior cutouts/windows.

### 5.2 Runnable Milestones & Minimum Placeholder Asset Pipeline

To allow hands-on testing via `cargo run` before the full Vertical Slice is complete, each completed gameplay milestone pairs authoritative simulation with minimum required `.ron` data, procedural overlays, and placeholder `.png` sprites:

- **Compile-Safe Incremental Milestones:** ECS PRs introducing enum variants matched by `src/ui/` (e.g., `SubmoduleCategory::Helm`, `CrewOrder::ManStation`) must include minimal placeholder match arms so `UiPlugin` compiles and runs continuously between PRs.
- **Phase 2 Placeholder `.png` Sprites (`assets/sprites/`):** Lightweight box/geometric `.png` sprites (`ships/aegis_mule_mk1.png`, `ships/helios_gladius_mk1.png`, `drones/drone_stationary_target.png`, `drones/drone_patrol_turret.png`, `drones/drone_hostile_gunship.png`) exercise Bevy `AssetServer` sprite loading and case-sensitive `snake_case` path validation early. Current procedural interior tile, submodule, and crew placeholders remain untouched through Phases 2–4 and are replaced by bespoke manufacturer-specific illustrated 2D sprites (`128x128`) in Phase 5 before Vertical Slice completion.
- **Decoupled Runnable Checkpoints:**
  1. *Phase 1 Multi-Species / Multi-Gas:* Runnable once species/gas UI & `dev-tools` gas injection land (`#26` → `#27`).
  2. *Phase 2 Ship Flight & Bezier Navigation:* Ship flight controls (`#33`) become interactively runnable upon completion of the full Tactical Space View & Bezier Planner (`#35`), including a starfield/spatial reference backdrop, camera-follow toggle, `CrewOrder::ManStation` ordering, placeholder hull sprites, and `dev-tools` hull switcher (`aegis_mule_mk1` / `helios_gladius_mk1`).
  3. *Phase 2 RTwP Combat & Drone Sandbox:* Shield, weapon, thermal, and drone UI (`#34` → Combat Sandbox UI) is decoupled from Deep Scars (`#36`) so combat is runnable immediately before `#36` and Deep Scar visual overlays land.
  4. *Phase 2 Penetration & Deep Scars (`1–3`):* Runnable once `#36` and Deep Scar/thermal inspection overlays land.

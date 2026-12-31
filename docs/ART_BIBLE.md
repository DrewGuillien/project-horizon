# Art Bible — Project Horizon

Owned by `lead-art` (`.agents/agents/02-lead-art.md`). Governs visual direction, palette contrast, and unified 2D zoom legibility.

## 1. Unified 2D Zoom Legibility & Reference Philosophy
- **Tactical Zoom (Exterior View — Clean Hull Anti-Clutter Rule):** Ships must read cleanly by sculpted silhouette, corporate manufacturer livery, thrusters, exterior weapon mounts/rotating barrels, and hull damage/scars/breach vents without visual noise. **Do not** render interior submodule cutouts, skylights, or custom exterior displays on the hull roof (avoiding *Cosmoteer*-style exterior clutter); all interior submodules remain concealed until cutaway zoom fades the roof away.
- **Interior Cutaway Zoom:** Zooming in smoothly fades the silhouette-masked exterior roof (`hull_cutaway.wgsl`, matching the true non-rectangular hull outline rather than a rectangular box) to expose the interior tile grid, rooms, corridors, power conduits, crew positions, and active hazards.
- **Deckplan Philosophy (Manufacturer-Flexible, Anti-"Object Soup"):** Avoid cavernous open-plan layouts with floating submodules (*Shortest Trip to Earth*-style "object soup"). These are guiding design principles rather than rigid validator templates so manufacturers retain distinct layout philosophies (e.g., *Aegis-Vanguard* open-rail corridor arteries vs. *Helios Dynamics* compact armored combat bays):
  - Vessels read as intentional enclosed spaceships with purposeful rooms/sections linked by dedicated corridors and sealable bulkheads.
  - Sculpted non-rectangular silhouettes (enabled by exterior `Void` cells in hull grids) replace boxy rectangles.
- **Cruiser-Scale Readability (*FTL* Clarity, Richer Detail):** Preserve *FTL*-grade instant legibility while scaling up to multi-department cruisers through three consistent cues:
  1. **Distinct `Corridor` vs. `Floor` Architecture:** Directional ribbed grating, trim, and conduit trenches on `Corridor` tiles clearly separate traffic arteries from room deck plating (`Floor`).
  2. **Subtle Functional Room Floor Markings:** Low-contrast stencils/inlays (e.g., cargo bay grid, medbay cross inlay, engineering hazard border) convey room purpose without noisy department color stripes.
  3. **Tight Flush Submodule Fit:** Multi-tile machinery seats cleanly flush against room bulkheads rather than floating in empty open tiles.

## 2. Corporate Visual Identities
- **Aegis-Vanguard Industrial:** Standardized industrial plating, clear structural framing, durable utilitarian markings, high conduit redundancy visibility.
- **Helios Dynamics:** Sleek high-output plasma aesthetics, distinct proprietary bus styling, luminous thermal/reactor accents.
- **Freeport Syndicate:** Salvaged, retrofitted, asymmetric silhouettes and weathered markings.

## 3. Persistent Wear & Damage States
Every ship tile and submodule should support recognizable visual state progression:
- **Intact:** Clean factory/custom livery.
- **Field-Patched / Scorched:** Temporary combat wear and soot.
- **Deep Scar (`deep_scar_level > 0`):** Persistent structural deformity/scar sprite overlay remaining visible until drydock overhaul.

## 4. Phase 1 Procedural Representation
- Current procedural 2D shapes, silhouette outlines, and distinct iconography remain **untouched through Phases 2–4** until the Phase 5 Vertical Slice sprite replacement pass. Paired with `hull_cutaway.wgsl` opacity blending, they preserve clear distinction between `Floor`, `Corridor`, `HullWall`, `BulkheadDoor` (open/closed), `Airlock`, and `Hardpoint` tiles across all zoom levels.

## 5. Multi-Species Crew & Multi-Gas Visual Separation
- **Uncluttered Crew Grid Tokens & Subtle Selection:**
  1. **Species & Individuality (`SpeciesDef.silhouette_id`):** World-space crew tokens render the clean base body/head **Species silhouette** (extensible for future FTL-inspired procedural hair, face, and alien feature customizations so individuals read as unique and memorable) without bulky outer Rank rings/frames or protruding bars cluttering the tile.
  2. **Subtle Selection & Hover Brackets:** Selected crew display **thin corner brackets + a soft under-glow disc** confined cleanly inside the tile bounds (cool ice-white / soft cyan at ~60–75% opacity, shifting to a distinct subtle accent in `Order Mode`, reserving yellow/gold for alerts and Senior Officer HUD badges). Hovering a crew member renders a cohesive low-profile hover ring and a **hover nameplate** above their head for rapid scanning without clicking.
  3. **Department & Rank in the Selected Crew Dossier:** Full **Department**, **Rank (`Junior`, `Specialist`, `SeniorOfficer`)**, and **Crew Portrait** details live in the Selected Crew Dossier HUD card rather than competing for pixels inside the 2D tile.
- **Multi-Gas Tile Readability:** Tiles keep a single clean primary breathable-gas level bar by default, pairing any toxic or non-breathable gas contamination with a distinct stippled/hatched pattern and gas code badge so color alone never carries atmospheric hazard state.

## 6. Phase 2 Space Flight, Bezier Splines, Shields & Deep Scars
- **Bezier Flight Plan & Velocity Ghost:** Plotted cubic Bezier segments render cleanly across zoomed-out tactical distances with distinct spline strokes (subtle stroke-thickness scaling by segment speed fraction relative to `FlightControlConfig::max_speed`), draggable forward tangent handle nodes (including the final fly-through waypoint's `TailForward` handle; backward incoming `c2` handles stay hidden for visual clarity), per-waypoint speed pips, facing-mode glyphs (*Follow Tangent* chevron vs *Lock Target Bearing* tick), and a semi-transparent actual-velocity ghost vector so Semi-Newtonian drift is legible at a glance. During an active **Right-drag Pen-tool gesture** outside the ship, render a dashed preview spline through the pressed pivot (`p3`), an anchor glyph (`unit_square` stop vs. `octagon` + forward chevron fly-through), a **forward-only** visible handle arm and diamond (backward `c2` hidden), a speed-coupled ring/readout resized to the agility-clamped handle length, an `[AGILITY]` clamp badge when curvature limits cap the requested speed, and a distinct arrival/stop glyph when within the drag deadzone (`target_speed = 0`). Existing route handles remain hover-highlighted when active for Left-drag adjustment or Right-click removal without obscuring interior cutaway tiles. While actively traversing a segment (`segment_t > 0.0`), hide the departing `p0 -> c1` arm and `Control1` handle behind the ship, and lock `segs[0].c2` against mirroring once the ship nears the upcoming waypoint.
- **4-Arc Directional Shields & Projectiles:** Fore/Aft/Port/Starboard shield arcs render as four segmented perimeter arcs whose stroke thickness and segmented pips reflect charge % plus directional hit flashes. **Kinetic** rounds render as crisp metallic tracer slugs with spall sparks; **Thermal** shots render as luminous plasma bolts/beams with thermal flare.
- **Fixed Cannons vs. Swivel Turrets & Weapon Role Silhouettes:**
  - **Fixed Cannons:** Render as elongated, hull-integrated barrel/rail assemblies along the ship's forward/flank axis with visible recoil channels and glowing capacitor/conduit feeds extending the vessel silhouette.
  - **Swivel Turrets:** Render with a circular/octagonal **turret ring** and a **live rotating barrel assembly** synced to `current_turret_angle`—**Point Defense:** compact multi-barrel rotary; **Anti-Small-Craft:** twin rapid-fire barrels; **Anti-Large-Craft:** heavy-bore armored housing; **All-Purpose:** balanced medium twin/single turret.
  - **Cutaway Interior Stations:** Walkable `Floor` weapon stations clearly distinguish inline fixed breech bays, the Bridge `FireControl` Co-Pilot console, and circular turret-well gunner rings (allowing dorsal `360°` turrets to overlay walkable interior bays cleanly).
- **Helios Gunship, Courier & Target/Combat Drones:** `aegis_mule_mk1` expresses an agile *Ebon Hawk*-inspired utility silhouette with twin fixed flank cannon housings and a central dorsal turret mount; `helios_gladius_mk1` expresses Helios Dynamics' heavier angular gunship aesthetic with overlapping turret pylons, a prow finisher barrel, and luminous reactor/bus accents. Hull `.png` placeholders (`#39`) keep base hull silhouettes clean so procedural rotating barrels and fixed assemblies layer cleanly on top. Simplified `drones.ron` adversaries use compact geometric silhouettes (target buoy, patrol turret, hostile gunship drone) clearly distinct from multi-tile crewed player ships.
- **Deep Scar Progression (`1–3`) & Thermal Badges:** `deep_scar_level` `1–3` escalates visually on tiles (Level 1 scorched plating, Level 2 buckled structural ribs + hash marks, Level 3 jagged breach weld + hazard badge). Overheating submodules pulse with a thermal warning chevron badge and ring indicator.

## 7. Minimum Asset & Placeholder Matrix (Phases 1–5)
To keep every completed feature runnable in `cargo run` before Vertical Slice polish, Phase 2 introduces lightweight `.png` placeholder sprites under `assets/sprites/` alongside procedural overlays, exercising Bevy `AssetServer` loading and case-sensitive `snake_case` path checks early:

| Phase / Feature | Minimum Required Assets & Placeholders | Phase 5 Production Upgrade |
|---|---|---|
| **Phase 1: Grid, Gas, Fire, Power & Crew** | `manufacturers.ron`, `hulls.ron`, `submodules.ron`, `gases.ron`, `hull_cutaway.wgsl`, procedural tiles/crew/overlays (untouched through Phases 2–4). | Phase 5 illustrated top-down 2D sprite replacement under `assets/sprites/tiles/` and `assets/sprites/submodules/` (bespoke manufacturer variants; procedural dynamic overlays retained). |
| **Phase 1: Multi-Species & Multi-Gas** | `species.ron` (`"human"`), procedural `"humanoid_standard"` token, hatched toxic-gas pattern + gas badges. | Phase 5 illustrated crew grid tokens & Selected Crew Dossier portraits under `assets/sprites/crew/` (`"human"` active, extensible per `species.ron`); multi-gas stipple/badge overlays retained. |
| **Phase 2: Hulls, Flight & Drones** | Box/geometric `.png` placeholders (`assets/sprites/ships/aegis_mule_mk1.png`, `ships/helios_gladius_mk1.png`, `drones/drone_stationary_target.png`, `drones/drone_patrol_turret.png`, `drones/drone_hostile_gunship.png`), procedural starfield dots, Bezier splines, velocity ghost, `Helm` placeholder console. | Detailed corporate hull roof/exterior sprite sheets & animated thrusters. |
| **Phase 2: Shields, Weapons & Scars** | Procedural 4-arc shield shells, Kinetic/Thermal projectile tracers/bolts, target reticle, Deep Scar `1–3` & thermal overheat tile overlays. | Particle emitters, beam shaders & bespoke scar decals. |
| **Phase 3: Command & Mentorship (Planned)** | `traits.ron`, procedural Department Stance icons & Senior→Junior mentorship link badges. | Officer portrait frames & trait badge icons. |
| **Phase 4: 2-System Map & Economy (Planned)** | `commodities.ron`, placeholder station/Jump Gate/courier `.png` icons, procedural Sector Map & Market Ledger UI. | Bespoke station exterior sprites & system background art. |
| **Phase 5: Persistence & Events (Planned)** | `events.ron`, save/load RON/bincode files, Narrative Event modal UI. | Interior sprite replacement (`tiles/`, `submodules/`, `crew/` per Section 8), final event illustration cards & audio/VFX polish. |

## 8. Phase 5 Illustrated Sprite Spec & Layering Order
Before Vertical Slice completion (Phase 5), interior procedural placeholders are replaced with **top-down illustrated 2D industrial sprites** locked at **`128×128` per tile** (lowercase `snake_case` PNGs under `assets/sprites/`). Current procedural placeholders remain **untouched** until Phase 5.

- **Detail & Value Target:** Rich top-down industrial detail (rivets, pipes, deck grating, wiring recesses, consoles) kept within a **calm mid/low-contrast value range** so dynamic overlays stay crisp and readable at zoomed-out cutaway distances.
- **Overhead Cutaway Plan-View Perspective (Mandatory for Walls & Doors):** Every interior tile must be drawn strictly from **directly overhead in cutaway plan view** (matching a blueprint slice of the deck). In particular, `BulkheadDoor` tiles (`bulkhead_door_open`, `bulkhead_door_closed`) must read as a **wall-aligned doorframe strip with sliding door leaves along the doorway axis and floor visible on both sides**—**never** as a front-elevation door face or a horizontal floor hatch.
- **Manufacturer Differentiation:** Ship **bespoke manufacturer-specific sprite variants** for every active catalog manufacturer (*Aegis-Vanguard Industrial*, *Helios Dynamics*, and *Civilian Contractors* utility modules)—do **not** rely on a single runtime-tinted base sprite.
- **In-Scope Asset Sets:**
  1. **Interior Structural Tiles (`assets/sprites/tiles/`):** `Floor` (deck plating + optional subtle functional room decals such as cargo grid, medbay cross inlay, engineering hazard border), `Corridor` (distinct directional ribbed grating/conduit trenches), `HullWall`, `BulkheadDoor` (open/closed), `Airlock`, `Hardpoint`.
  2. **Submodules (`assets/sprites/submodules/`):** All 11 categories (`Reactor`, `LifeSupport`, `Medbay`, `Helm`, `FireControl`, `Thruster`, `Shield`, `Weapon` fixed breech & turret-well, `CargoBay`, `BusAdapter`, `JumpDrive`), designed to seat flush against room bulkheads. **`Reactor` vs. `Shield` must have unmistakably distinct silhouettes** at both interior and zoomed-out tactical distances (e.g., core containment cell + heat vents for `Reactor` vs. domed emitter coil + directional arc pylons for `Shield`).
  3. **Crew Tokens & Portraits (`assets/sprites/crew/`):** Species grid tokens and Selected Crew Dossier portraits (`"human"` active for Vertical Slice, extensible per `species.ron`).
- **Out of Scope:** Bespoke exterior ship roof PNGs and drones remain on their separate track (`ships/`, `drones/`). The `hull_cutaway.wgsl` silhouette-masked roof mesh upgrade is tracked separately from `#71`–`#75`.
- **Interior Cutaway Layering Order (bottom → top):**
  1. Base structural tile sprite (`assets/sprites/tiles/`).
  2. Power/bus conduit overlays & scorch/field-patch wear.
  3. Submodule sprite (`assets/sprites/submodules/`, bespoke per manufacturer).
  4. Persistent `Deep Scar` (`1–3`) structural deformity overlay & thermal overheat badge.
  5. Crew grid token (`assets/sprites/crew/`), selection brackets, hover ring & hover nameplate.
  6. Atmospheric gas tint/stipple/code badge & active fire VFX overlays.
  7. Live rotating dorsal turret barrels (synced to `current_turret_angle`) & exterior `hull_cutaway.wgsl` roof fade.

# UX & Accessibility Bible — Project Horizon

Owned by `lead-ux` (`.agents/agents/02-lead-ux.md`). Governs Real-Time with Pause (RTwP) ergonomics, telemetry clarity, and accessibility standards.

## 1. Real-Time with Pause (RTwP) Ergonomics
- **Always-Visible Time State:** Current simulation speed (`PAUSED`, `1x`, `4x`, `16x`) must be unmistakable at a glance. Critical alerts (hull breach, fire, low O2, encounter) automatically drop compression to `1x` (with optional auto-pause).
- **Two-Tier Control Model:**
  - *Routine / Standard Combat:* High-level **Department Stances** and crew-shadowing status must be legible without micromanagement.
  - *Emergency Micro-Orders:* While paused, selecting any individual crew member and assigning tile/repair/medical orders must be immediate and clearly confirmed.

## 2. Colorblind-Safe & Diegetic Telemetry
- **Never Rely on Color Alone:** Oxygen/breathable-gas depletion, toxic gas contamination, fire intensity, severed power conduits, and Deep Scars must pair color coding with distinct iconography, patterns, gas abbreviations (`O2`, `N2`, `CO2`, etc.), or numeric/bar indicators.
- **Diegetic World Cues Over Modal Clutter:** Prefer world-space tile overlays (venting particles, unpowered room dimming, conduit break markers, crew order-path lines) over stacked pop-up dialogs during active combat.
- **Multi-Gas Tile & Crew Species Clarity:**
  - World-space tile bars track primary breathable gas (`O2` for Human-crewed starter ships) at a glance without cluttering the grid; hovering or selecting a tile displays the full per-gas percentage breakdown.
  - `CrewStatusHudRoot` displays the selected crew member's **Species** label/badge alongside Name, Rank, Department, Exertion, and `health / max_health`, while keeping Species silhouette, Department color, and Rank badge visually distinct on the grid.
- **Scaling & Contrast:** HUD typography and status badges must remain legible across standard desktop resolutions and zoomed-out tactical views.
- **Phase 1 Playtester Controls (`dev-tools`):** RTwP time controls (`Space` pause, `1`/`2`/`3` for `1x`/`4x`/`16x`, plus clickable HUD bar) remain pinned and legible; dev hazard toggles (door open/close, breach, fire, conduit break, and gas injection/venting) provide immediate visual confirmation on the hovered/selected tile.

## 3. Phase 2 RTwP Space Flight, Bezier Planner & Combat Ergonomics
- **Spatial Reference Backdrop & Camera-Follow Toggle:** Tactical space renders a low-clutter procedural starfield / subtle coordinate grid so semi-Newtonian ship translation and drift are immediately legible, paired with a toggleable camera-follow mode (`F` or HUD toggle) so moving vessels stay framed without locking manual pan.
- **Direct Station Manning (`CrewOrder::ManStation`):** Selecting a crew member and clicking/right-clicking a `Helm`, Bridge `FireControl` (Co-Pilot), or `Swivel Turret` station tile issues `CrewOrder::ManStation(submodule_id)` with clear path and `[H] Man Station` HUD confirmation. Manning `FireControl` operates all linked `Fixed` cannons simultaneously (`[CO-PILOT]` link badge), whereas each `Swivel Turret` shows its own independent gunner slot.
- **Pause-Friendly Bezier Route Editing:** Players can plot chained cubic Bezier segments, drag control handles, adjust per-waypoint target speed, toggle Facing Mode (*Follow Tangent* vs *Lock Target Bearing*), and clear routes while **PAUSED (`0x`)** or running (`1x`–`16x`). Active `dev-tools`/crew tile-picking vs tactical Bezier/target selection modes must never conflict ambiguously.
- **Firing-Arc Cones & Live Barrel Telemetry:** Hovering or selecting a weapon hardpoint (or editing a `BezierFlightPlan`) renders its effective world-space swivel cone (`mount_facing_deg ± effective_arc/2`) and live barrel vector (`current_turret_angle`), using a crisp narrow centerline reticle for `Fixed` cannons so ship-turning alignment is unmistakable while paused.
- **Station Manning & Weapon Status Badges:** Because Phase 2 enforces mandatory station manning (no automation), `Helm`, `FireControl`, and `Weapon` tiles and the tactical HUD display unmistakable non-color-only icon + text badges whenever a weapon is blocked (`UNMANNED`, `NO POWER`, `OVERHEAT`, `OUT OF ARC`, or `SLEWING`).
- **Tactical Weapons & 4-Arc Shield Strip:** Clicking a hostile drone designates the active target with a high-contrast corner-bracket reticle and range readout. A low-clutter tactical strip displays Fore/Aft/Port/Starboard shield bars + numeric `%`, role tags (`PD`, `ANTI-SM`, `ANTI-LG`, `MULTI`), mount tags (`[CO-PILOT FIXED]` vs `[TURRET]`), and per-hardpoint firing mode buttons (`Hold Fire`, `Fire at Will`, `Focus Target`). Under `FireAtWill`, `PointDefense` turrets automatically prioritize incoming **Guided Ordnance** (Phase 3+) first and close-in small craft/drones second, while `Focus Target` overrides onto the designated target.
- **Thermal, Synergy & Deep Scar Readouts:** Submodule inspection shows `Heat %` alongside brand status (`Helios +15%`, `Mismatch 1.20x`, or `BusAdapter`), and scarred tiles list `SCAR Lv.1–3` with explicit penalty tags (`Integrity Cap`, `Atmo Leak`, `Conduit Unstable`).
- **Phase 2 `dev-tools` Tactical Sandbox:** Extend `dev-tools` incrementally per milestone—hull switcher (`aegis_mule_mk1` vs `helios_gladius_mk1`) with the Flight milestone, drone spawn/clear (`drones.ron` presets) with the Combat milestone, and test scar/damage triggers with the Deep Scars milestone.

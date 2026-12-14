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

# Art Bible — Project Horizon

Owned by `lead-art` (`.agents/agents/02-lead-art.md`). Governs visual direction, palette contrast, and unified 2D zoom legibility.

## 1. Unified 2D Zoom Legibility
- **Tactical Zoom (Exterior View):** Ships must read cleanly by silhouette, corporate manufacturer livery, and hardpoint/thruster telemetry without visual noise.
- **Interior Cutaway Zoom:** Zooming in smoothly reveals the interior tile grid (`hull_cutaway.wgsl`), rooms, corridors, power conduits, crew positions, and active hazards.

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
- Until `impl-art` sprite sheets are produced post-playtest, Phase 1 renders hulls, interior tiles, submodules, crew, doors, and hazards using crisp procedural 2D shapes, silhouette outlines, and distinct iconography paired with `hull_cutaway.wgsl` opacity blending—preserving clear distinction between `Floor`, `Corridor`, `HullWall`, `BulkheadDoor` (open/closed), `Airlock`, and `Hardpoint` tiles across all zoom levels.

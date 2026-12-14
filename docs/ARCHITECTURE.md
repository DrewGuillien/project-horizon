# Architecture Bible — Project Horizon

Owned by `lead-dev` (`.agents/agents/02-lead-dev.md`). Governs ECS module boundaries, determinism invariants, and persistence schemas.

## 1. Core Architectural Invariants
1. **Strict Simulation / Presentation Separation (`SimState` vs. `RenderState`):**
   - Authoritative gameplay state lives in `serde`-serializable ECS `Component`s and `Resource`s under `src/components/`, `src/resources/`, and `src/systems/`.
   - Systems under `src/ui/` and rendering layers observe simulation state and emit player commands/events without embedding simulation logic or mutating authoritative state directly.
2. **Deterministic Fixed-Timestep Simulation:**
   - Physics, tile-level cellular automata (O2 diffusion, fire spread, power routing), and crew/economy ticks run on Bevy's `FixedUpdate` schedule scaled by `SimClock` (`paused`, `1x`, `4x`, `16x`).
   - Simulation loops must never panic (no `.unwrap()` on fallible runtime state in simulation systems).
3. **100% Data-Driven Content via RON:**
   - Hulls, submodules, manufacturer modifiers, commodities, traits, and narrative events are defined in `assets/data/*.ron` and validated at startup rather than hardcoded in systems.
4. **Save/Load Identity Stability:**
   - Cross-entity references in serialized components (e.g., `mentor_id`, `submodule_id`) must use `PersistentId(u64)` rather than raw Bevy `Entity` IDs.

## 2. Crate & Module Layout
- `src/components/` — Pure ECS components (`PersistentId`, `ShipInteriorGrid` with multi-gas `ShipTile`, `CrewMember` with `species_id`, `MarketNode`, etc.)
- `src/resources/` — Authoritative simulation resources (`SimClock`, `CourierPacket` queues, loaded RON registries including `gases.ron` and `species.ron`)
- `src/systems/` — Fixed-timestep simulation systems (grid physics, crew AI/mentorship, space flight, economy, galaxy/courier propagation)
- `src/ui/` — RTwP HUD, department command panels, diegetic overlays, and market ledgers

## 3. Cross-Platform Invariants (Windows, Linux, macOS)
1. **Case-Sensitive Asset Paths:** Enforce lowercase `snake_case` filenames under `assets/` and forward slashes (`/`) in all `.ron` definitions and `Path` lookups. Startup asset validation tests must verify exact filename casing so Windows NTFS never masks Linux/macOS failures.
2. **OS-Standard Save Paths & Fixed-Width Serialization:** Save files must resolve to the OS user-data directory (never relative `./saves/`), and all `serde`/`bincode` save schemas must use explicit fixed-width numeric types (`u64`, `u16`, `u8`, `f32`, `f64`—never `usize`/`isize`).
3. **Portable WGSL Shaders:** Keep `assets/shaders/*.wgsl` within Bevy `Material2d` and conservative `wgpu` limits so shaders compile identically across DX12/Vulkan (Windows), Vulkan (Linux), and Metal (macOS).
4. **Input & HiDPI Abstraction:** Keep keybindings data-driven or abstracted inside `src/ui/` (supporting `Ctrl`/`Cmd` conventions and `scale_factor` HiDPI scaling) rather than hardcoding OS-specific modifiers in simulation or UI logic.
5. **Headless Simulation Tests:** `SimPlugin` tests must run cleanly without a window, audio device, or GPU so the full simulation suite passes on headless CI runners.

## 4. Architecture Decision Records (ADRs)
- **ADR-001 (Cross-Platform Tooling & CI):** Local Windows development targets `x86_64-pc-windows-msvc` (Visual Studio C++ Build Tools); cross-platform verification and release packaging run natively on `ubuntu-latest`, `windows-latest`, and `macos-latest` GitHub Actions runners rather than cross-compiling from Windows.
- **ADR-002 (Phase 1 Grid & Command Boundaries):** Atmosphere diffusion, fire cellular automata, orthogonal power flood-fill from active reactors through intact conduits, and crew A* movement run in `FixedUpdate` scaled by `SimClock`; closed `BulkheadDoor`/`Airlock` tiles and `HullWall` block O2/fire propagation. UI systems interact only by reading `SimState` and emitting player command events (`ToggleDoor`, `AssignCrewOrder`, `SetSimClock`, plus `dev-tools` hazard triggers).
- **ADR-003 (Manufacturer Capability Validation):** `DataRegistry` validates at startup that every hull and submodule references a valid `ManufacturerId` whose `supported_hull_classes` / `supported_categories` cover that product, and that all `.ron` asset paths use lowercase `snake_case`.
- **ADR-004 (Data-Driven Multi-Gas `ShipTile` & Deterministic Diffusion):** `ShipTile` stores a `gases: HashMap<String, f32>` mixture keyed by `assets/data/gases.ron` IDs (`0.0..=100.0`) rather than a scalar `oxygen_pct`. Cellular automata in `atmosphere.rs` iterate gas IDs in deterministic sorted order (`supports_combustion` gates fire growth; breaches vent all gases proportionally; closed `BulkheadDoor`/`Airlock` and `HullWall`/`Hardpoint` isolate all gases). `LifeSupport` submodules declare `gas_generation` and optional `gas_scrubbing` maps validated against `gases.ron`.
- **ADR-005 (Multi-Species & Hybrid Modifier Pipeline):** `CrewMember` carries `species_id: String` (defaulting to `"human"` for save migration) validated against `assets/data/species.ron`. Each `SpeciesDef` defines Phase 1 biological multipliers (`CrewStatModifiers`), optional `default_traits: Vec<String>` (with `traits.ron` loading deferred until behavioral traits land), and respiratory/toxic/byproduct gas profiles validated against `gases.ron`. Effective Phase 1 crew stats combine `species baseline × active trait multipliers` multiplicatively inside `crew.rs` and scale movement, gas consumption/byproduct emission, hazard damage, repair/firefighting rates, and `max_health`.

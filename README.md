# Project Horizon

Persistent spacefaring ship and crew management RPG built with Rust + Bevy ECS, `serde`, and RON.

## Project Layout

- `DESIGN_SPEC.md` — Master Game Design & Technical Architecture Specification
- `GLOSSARY.md` — Ubiquitous domain language for Project Horizon
- `docs/` — Living domain bibles (`ARCHITECTURE.md`, `ART_BIBLE.md`, `UX_ACCESSIBILITY.md`)
- `assets/` — Data-driven `.ron` definitions (`data/`), 2D sprites (`sprites/`), and shaders (`shaders/`)
- `src/` — ECS components (`components/`), resources (`resources/`), simulation systems (`systems/`), and RTwP UI (`ui/`)
- `AGENTS.md` — Two-track agent workflow, time-boxed `/sprint` rules, and tiered PR gates
- `.agents/` — Project Horizon workflow skills (`/design`, `/playtest`, `/sprint`, `/bug`, `/sprint-retro`), `multi-role-council`, and role definitions (`agents/`)
- `scripts/init-github-labels.ps1` (and `.sh`) — Bootstraps Scrum, quota, wave, and PR review gate labels on GitHub

## External Skill Dependencies (`Matt Pocock Skills` Plugin)

Project Horizon avoids duplicating Matt Pocock's skills inside `.agents/skills/` and instead relies on the **Matt Pocock Skills** Antigravity plugin being enabled:

| External Skill | Used By | Purpose |
|---|---|---|
| `grill-with-docs`, `grilling`, `to-spec` | `/design`, `exec-producer` | Dependency-driven design interviews, `GLOSSARY.md` / ADR updates, and `DESIGN_SPEC.md` edits |
| `domain-modeling`, `codebase-design` | `lead-dev`, `exec-producer`, `GLOSSARY.md` | Ubiquitous domain language and deep ECS module boundaries |
| `to-tickets`, `wayfinder` | `scrum-master` | Splitting oversized (>8 pt) issues into atomic vertical slices |
| `tdd`, `diagnosing-bugs` | `/bug`, `impl-ecs` | Test-first feature loops and failing regression reproduction |
| `retro`, `writing-for-agents` | `/sprint-retro`, `scrum-master` | Evidence-based sprint retrospectives and prompt/doc refinements |
| `prototype` | `AGENTS.md` (Prototype Track) | Throwaway game-feel spikes before committing mechanics to `DESIGN_SPEC.md` |
| `code-review` | `review-style`, `review-compliance` | Referenced only by guardrail (leaf reviewers never invoke `/code-review` recursively) |

## Commands

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo run
```

## Troubleshooting

### Linux Wayland (Vulkan Swapchain Resize / Maximize)

Under native Wayland (`sctk_adwaita`) with Vulkan in Bevy `0.20.1` / `wgpu`, resizing or maximizing the window can trigger an upstream surface-loss bug (`ERROR_SURFACE_LOST_KHR` with empty `caps.present_modes`, panicking inside `bevy_render-0.20.1/src/view/window/mod.rs:503`) or leave a faint pre-maximized frame border.

If you encounter this on Linux, run via XWayland or the OpenGL backend instead:

```sh
WINIT_UNIX_BACKEND=x11 cargo run
# or
WGPU_BACKEND=gl cargo run
```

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

### Linux Wayland (WSLg Maximize Border & Vulkan Swapchain Resize)

The game launches in borderless fullscreen by default; press `ESC` for the pause menu (`Resume`, `Save (WIP)`, `Settings`, `Quit`) or `F11` to toggle between borderless fullscreen and windowed mode (`1280×720` default, resizable down to `640×360`). Display and cursor preferences (`Hardware` vs. `Software` overlay; defaults to `Software` on WSLg) persist automatically in `settings.ron` (`$XDG_CONFIG_HOME/project_horizon/`, `%APPDATA%\project_horizon\`, or `~/Library/Application Support/project_horizon/`).

Under native Wayland (`sctk-adwaita 0.10.1`) with Bevy `0.20.1` / `winit 0.30.13` / `wgpu`:

- Maximizing a windowed-mode window on WSLg can leave pre-maximized 1px `wl_subsurface` border outlines stuck over the window (`microsoft/wslg#1521`).
- Resizing with Vulkan can trigger an upstream surface-loss bug (`ERROR_SURFACE_LOST_KHR` with empty `caps.present_modes`, panicking inside `bevy_render-0.20.1/src/view/window/mod.rs:503`).

On Linux, `src/main.rs` automatically prefers X11/XWayland when `DISPLAY` and `libxkbcommon-x11.so.0` are both available (since `WINIT_UNIX_BACKEND` was removed in `winit 0.29`). If you see a note about missing `libxkbcommon-x11.so.0` on Ubuntu/Debian/WSL2, install it:

```sh
sudo apt install libxkbcommon-x11-0
```

If you need to control the backend manually:

```sh
# Opt back into native Wayland
PROJECT_HORIZON_WAYLAND=1 cargo run

# Manually force X11/XWayland or OpenGL backend
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET cargo run
# or
WGPU_BACKEND=gl cargo run
```

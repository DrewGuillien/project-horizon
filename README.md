# Project Horizon

Persistent spacefaring ship and crew management RPG built with Rust + Bevy ECS, `serde`, and RON.

## Project Layout

- `DESIGN_SPEC.md` — Master Game Design & Technical Architecture Specification
- `GLOSSARY.md` — Ubiquitous domain language for Project Horizon
- `docs/` — Living domain bibles (`ARCHITECTURE.md`, `ART_BIBLE.md`, `UX_ACCESSIBILITY.md`)
- `assets/` — Data-driven `.ron` definitions (`data/`), 2D sprites (`sprites/`), and shaders (`shaders/`)
- `src/` — ECS components (`components/`), resources (`resources/`), simulation systems (`systems/`), and RTwP UI (`ui/`)
- `AGENTS.md` — Two-track agent workflow, time-boxed `/sprint` rules, and tiered PR gates
- `.agents/` — Workflow skills (`/design`, `/playtest`, `/sprint`, `/bug`, `/sprint-retro`), `multi-role-council`, Matt Pocock skills, and role definitions (`agents/`)
- `scripts/init-github-labels.ps1` (and `.sh`) — Bootstraps Scrum, quota, wave, and PR review gate labels on GitHub

## Commands

```sh
cargo clippy --all-targets -- -D warnings
cargo test --workspace
cargo run
```

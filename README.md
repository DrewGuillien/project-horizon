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

## Unattended Desktop Sprint Setup (Windows)

For reliable 2–3 hour autonomous `/sprint` runs without laptop sleep disconnects or AMOLED burn-in:

1. Clone on your desktop, ensure `Git\cmd`, `GitHub CLI`, and `%USERPROFILE%\.cargo\bin` are on your Windows `PATH`, and configure the MSVC toolchain once:
   ```powershell
   rustup default stable-x86_64-pc-windows-msvc
   gh auth login
   ```
2. Prevent Windows AC sleep during the run (`powercfg /change standby-timeout-ac 0`) and dim/turn off the monitor after starting `/sprint 2h go`.
3. In Antigravity Project-Level Settings, add a Command Allowlist rule for `gh` (or approve `gh pr create --body-file ...`, `gh pr edit ...`, `gh pr merge ...` once). Coordinator centralizes all `git` writes and `gh` commands in prefix-safe single invocations so subagents run unattended without permission stalls.

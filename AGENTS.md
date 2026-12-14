# Project Horizon — Agent & Designer Operating Guide

**Project:** Persistent spacefaring ship & crew management RPG in Rust + Bevy (`0.20.1`), `serde`, and RON.
**Human Role:** Lead Game Designer & Playtester.
**Design & Architecture Anchors:** `DESIGN_SPEC.md`, `GLOSSARY.md`, `docs/ARCHITECTURE.md`, `docs/ART_BIBLE.md`, `docs/UX_ACCESSIBILITY.md`.
**External Skill Prerequisite:** Requires the **Matt Pocock Skills** Antigravity plugin (dependency map in `README.md`).

## Two-Track Operating Model

Design and backlog planning are decoupled from time-boxed autonomous execution and hands-on playtesting:

| Mode | Trigger | Purpose | Code / PR Output |
|---|---|---|---|
| **Design & Backlog** | `/design` (or abstract idea drop) | Clarify mechanics, reconcile `DESIGN_SPEC.md`, `GLOSSARY.md`, `docs/*.md`, and existing open issues; emit pre-scored `status:backlog` GitHub issues | Docs + `status:backlog` issues only |
| **Prototype** | `/prototype` | Throwaway spike to validate game feel before locking specs | Local spike; discard or promote to `/design` |
| **Autonomous Sprint** | `/sprint [time-box] [budget]` | Burn down `wave:0-priority` and unblocked `status:backlog` issues inside a wall-clock & quota box | Merged PRs on `main`, closed issues |
| **Playtest & Tuning** | `/playtest` | Rapid interactive `.ron`/HUD/feel iteration on a `playtest/session-*` branch + note triage | 1 batched tuning PR + `/bug` / `/design` items |
| **Bug Triage** | `/bug` | Verify defect against `DESIGN_SPEC.md`; either fix interactively now or queue as `wave:0-priority` | Immediate fix or `wave:0-priority` issue |
| **Retrospective** | `/sprint-retro` | Audit recent closed PRs/issues to refine CI, `docs/`, and agent prompts | Approved process updates |

## Execution & Concurrency Rules (Windows + Rust/Bevy)

1. **Pre-Work Git Sync (Multi-Machine Safety):** Because work moves between Laptop and Desktop, the Coordinator must verify git is clean and up-to-date before starting any workflow (`/design`, `/prototype`, `/sprint`, `/playtest`, `/bug`, `/sprint-retro`) or branching from `main`, using individual unchained commands:
   - Run `git status --short`; if uncommitted or untracked changes exist, stop and ask the user whether to commit, stash, or discard before proceeding.
   - Run `git fetch --prune origin` and inspect `git status -sb`.
   - Ensure `main` is checked out (unless intentionally resuming an active feature or playtest branch) and fast-forward via `git pull --ff-only origin main` (or `git pull --ff-only` on a tracked branch). If `--ff-only` fails due to divergence, stop and ask the user.
2. **PR-Only Implementation Rule (No Direct Commits to `main`):** Every implemented issue, feature, bugfix, or batched playtest pass **must** be developed on a dedicated branch (`feat/issue-<num>`, `fix/issue-<num>`, or `playtest/session-<YYYYMMDD>`) and opened as a **GitHub Pull Request** against `main`—even for solo or `points:1` changes—so every change has an inspectable `git diff` and review trail.
3. **Mandatory Pre-PR Local Gate (Replaces Per-PR CI):** Because GitHub Actions CI runs on **merges to `main`** (not every PR push), every branch modifying Rust code or `.ron` assets must pass the full check suite locally (`powershell -NoProfile -ExecutionPolicy Bypass -File scripts/check.ps1` on Windows) **before** opening or updating a PR, and record the results under `## Verification` in the PR body:
   - `cargo fmt --all -- --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo clippy --no-default-features --all-targets -- -D warnings`
   - `cargo test --workspace`
4. **Branch, Worktree & Build Safety:**
   - Run implementers (`impl-ecs`, `impl-ui`, `impl-art`) sequentially on the main workspace **or** give parallel implementers (for disjoint-file issues) isolated `Workspace: "branch"` copies sharing `CARGO_TARGET_DIR` so Bevy is not recompiled from scratch per branch and `git checkout` calls never collide (note: concurrent Cargo runs still serialize on `target/`'s lock).
5. **Time-Box Cutoff Safety:** During `/sprint`, enforce soft time-box cutoffs **only between issues** (after a PR merges or fails cleanly). Never leave half-implemented edits on dirty branches when time runs out.
6. **Windows & Prefix-Safe Git/GitHub Tooling:**
   - Use PowerShell (`scripts/init-github-labels.ps1`) when bootstrapping GitHub labels on Windows.
   - **Centralize `git` Writes & `gh` Commands in the Coordinator:** Coordinator creates/checks out `feat/issue-<num>`, commits/pushes verified working-tree edits, writes `git diff main...<branch>` to `<scratch>/diff-issue-<num>.patch` for read-only leaf reviewers, and runs all `gh` write/network commands (`gh issue edit`, `gh pr create`, `gh pr review --comment`, `gh pr edit`, `gh pr merge`) so subagents never stall on `.git` sandbox locks or permission prompts.
   - **Windows Non-Interactive Shell Paths:** In sandboxed Windows shells where `git`, `gh`, `cargo`, or MSVC `link.exe` are missing from `PATH`, invoke explicit binary paths (`C:\Program Files\Git\cmd\git.exe`, `C:\Program Files\GitHub CLI\gh.exe`, `%USERPROFILE%\.cargo\bin\cargo.exe` + `vcvars64.bat`) and ensure `C:\Program Files\Git\cmd` is on `PATH` for `gh pr create`/`gh pr merge`.
   - **Prefix-Safe `gh` Command Shapes:** Run each `gh` command individually (never chain with `;`) and pass multi-line bodies via `--body-file <scratch-file>` instead of inline multi-line `--body "..."` strings so prefix-based "Allow always" rules persist across PRs. Use `gh pr review --comment --body-file ...` paired with gate labels (`style:approved`, `compliance:approved`, `qa:approved`, `changes-requested`) since GitHub rejects `--approve`/`--request-changes` on your own PR.
   - **Issue Label Hygiene:** Strip `status:review` when a PR squash-merges and closes an issue, and clear stale `wave:*` labels at the start of each new `/sprint`.

## Tiered PR Review Gates

Scale review overhead to risk so small tuning PRs do not burn sprint quota:
- **`points:1` (`.ron` balance, docs, minor UI copy/style):** Passing local pre-flight in PR body + `review-compliance` (`compliance:approved`).
- **`points:2` (`type:feature`):** Passing local pre-flight + `review-style` (`style:approved`) + `review-compliance` (`compliance:approved`).
- **`points:5`, `points:8`, or `type:bug`:** Passing local pre-flight + `review-style` + `review-compliance` + `qa-verifier` (`qa:approved`).
- **Post-Merge 3-OS CI:** GitHub Actions runs `ubuntu-latest`, `windows-latest`, and `macos-latest` on every merge to `main`. If `main` turns red, queue a `wave:0-priority` `/bug` PR immediately.
- **Circuit Breaker (`bounces:2`):** Any issue failing review twice receives `status:blocked` and stops immediately for human input.

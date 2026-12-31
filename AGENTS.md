# Project Horizon — Agent & Designer Operating Guide

**Project:** Persistent spacefaring ship & crew management RPG in Rust + Bevy (`0.20.1`), `serde`, and RON.
**Human Role:** Lead Game Designer & Playtester.
**Design & Architecture Anchors:** `DESIGN_SPEC.md`, `GLOSSARY.md`, `docs/ARCHITECTURE.md`, `docs/ART_BIBLE.md`, `docs/UX_ACCESSIBILITY.md`.
**External Skill Prerequisite:** Requires the **Matt Pocock Skills** Antigravity plugin (dependency map in `README.md`).

## Two-Track Operating Model

| Mode | Trigger | Purpose | Code / PR Output |
|---|---|---|---|
| **Design & Backlog** | `/design` | Clarify mechanics, reconcile living docs and open issues, emit pre-scored `status:backlog` issues | Docs PR + `status:backlog` issues |
| **Prototype** | `/prototype` | Throwaway spike to validate game feel before locking specs | Local spike; discard or promote to `/design` |
| **Autonomous Sprint** | `/sprint [time-box] [budget]` | Burn down `wave:0-priority` and unblocked `status:backlog` issues inside a time & quota box | Merged PRs on `main`, closed issues |
| **Playtest & Tuning** | `/playtest` | Rapid interactive `.ron`/HUD/feel iteration on a `playtest/session-*` branch + note triage | 1 batched tuning PR + `/bug` / `/design` items |
| **Bug Triage** | `/bug` | Verify defect against `DESIGN_SPEC.md`; fix interactively or queue as `wave:0-priority` | Immediate fix PR or `wave:0-priority` issue |
| **Retrospective** | `/sprint-retro` | Audit recent closed PRs/issues to refine CI, `docs/`, and agent prompts | Approved process PR |

## Execution & Tooling Rules

1. **Pre-Work Git Sync:** Verify git is clean and aligned with `origin/main` before starting any workflow or branching from `main` using individual unchained commands:
   - Run `git status --short`; if uncommitted or untracked changes exist, pause and ask the user whether to commit, stash, or discard.
   - Run `git fetch --prune origin`, inspect `git status -sb`, and ensure `main` (or the intended active branch) is fast-forwarded via `git pull --ff-only origin main`. Pause and ask the user if `--ff-only` fails due to divergence.
2. **PR-Only `main` Branch & Hygiene:** Develop every feature, bugfix, doc update, and batched playtest pass on a dedicated branch (`feat/issue-<num>`, `fix/issue-<num>`, `docs/<slug>`, or `playtest/session-<YYYYMMDD>`) and open a GitHub Pull Request against `main`. Switch back to `main` after a PR merges (or once the session finishes with the PR pushed) so the next session starts cleanly on `main`.
3. **Mandatory Pre-PR Local Gate:** Every branch modifying Rust code or `assets/` must pass the OS-appropriate local pre-flight gate before opening or updating a PR (see OS-Specific Tooling below), recording the exact observed results under `## Verification` in the PR body. Docs-only PRs run `scripts/check_docs.py`.
4. **Coordinator-Centralized `git`/`gh` & Sandbox Bypass (All OSes):**
   - The Coordinator runs all `.git` writes (`fetch`, `pull`, `checkout`, `commit`, `push`), writes `git diff main...<branch>` to `target/review-patches/diff-issue-<num>.patch` (gitignored via `/target`, directly readable by read-only leaf reviewers), and runs all `gh` commands.
   - Run `.git` mutating commands and `gh` commands with `BypassSandbox: true` on all OSes (network access, `gh` auth config, and `.git` lockfiles/refs are blocked in the sandbox).
   - Keep `gh` commands unchained and prefix-safe by passing multi-line bodies via `--body-file <scratch-file>`. Use `gh pr review --comment --body-file ...` paired with gate labels (`style:approved`, `compliance:approved`, `qa:approved`, `changes-requested`).

### OS-Specific Tooling

| OS | Pre-PR Gate | Docs Check | Binary Paths & Notes |
|---|---|---|---|
| **Linux / macOS** | `sh scripts/check.sh` | `python3 scripts/check_docs.py` | Standard `git`, `gh`, `cargo` on `PATH`. |
| **Windows** | `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/check.ps1` | `python scripts/check_docs.py` | If not on `PATH`, invoke `C:\Program Files\Git\cmd\git.exe`, `C:\Program Files\GitHub CLI\gh.exe`, `%USERPROFILE%\.cargo\bin\cargo.exe`. Bootstrap labels via `scripts/init-github-labels.ps1`. |

## Tiered PR Review Gates

- **`points:1` (`.ron` balance, docs, minor UI copy/style):** Passing `scripts/check.ps1` / `scripts/check.sh` (or diff check for docs) in PR body + `review-compliance` (`compliance:approved`).
- **`points:2` (`type:feature`):** Passing `scripts/check.ps1` / `scripts/check.sh` + `review-style` (`style:approved`) + `review-compliance` (`compliance:approved`).
- **`points:5`, `points:8`, or `type:bug`:** Passing `scripts/check.ps1` / `scripts/check.sh` + `review-style` + `review-compliance` + `qa-verifier` (`qa:approved`).
- **Art Assets (`art:*` or any PR adding/modifying `assets/sprites/`):** **Mandatory Human Approval Gate.** After automated checks and leaf reviewer approvals, **do not merge**—present the PR link and asset paths/previews to the Lead Game Designer and wait for explicit approval in chat before running `gh pr merge`.
- **Post-Merge & PR CI:** GitHub Actions runs on PRs and merges to `main` (`ubuntu-latest`, `windows-latest`, `macos-latest`). Queue a `wave:0-priority` `/bug` PR immediately if `main` turns red.
- **Circuit Breaker (`bounces:2`):** Any issue failing review twice receives `status:blocked` and halts for human input.

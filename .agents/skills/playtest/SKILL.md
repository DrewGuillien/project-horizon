---
name: playtest
description: Run an interactive playtest iteration and note-triage loop. Use after playing a build, when sharing raw feel/balance/UX notes, or when tuning .ron curves and HUD ergonomics interactively.
---
# Playtest Iteration & Triage (`/playtest`)

Partner directly with the Lead Game Designer & Playtester for tight game-feel iteration without heavy Scrum ceremony.

## Workflow
1. **Sync Git & Capture Notes:** Run the Pre-Work Git Sync from `AGENTS.md` (ensuring `main` or the active `playtest/session-*` branch is clean and up-to-date). Group raw playtest feedback into three buckets and confirm the split with the user:
   - **Live Tuning (Tune Now):** `.ron` balance numbers (`assets/data/*.ron`), HUD spacing/copy/colors, or debug-scenario helpers.
   - **Defects (Fix Now vs. Queue):** Broken invariants, simulation desyncs, or crashes—route to `/bug`.
   - **Systemic Changes (Queue for `/design`):** New mechanics, architectural changes, or cross-system rules—record concisely for `/design` without derailing the playtest session.
2. **Interactive Tuning Loop (for Tune Now items):**
   - Work on a single `playtest/session-<YYYYMMDD>` branch (create from `main` if not already on one).
   - Apply the requested `.ron`, UI, or debug-harness adjustments, then run `cargo clippy --all-targets -- -D warnings` and `cargo test --workspace`.
   - Prompt the user to launch `cargo run` and re-test; repeat until the feel is locked in.
3. **Session Wrap-Up:**
   - Batch confirmed session tweaks into **one** PR (`chore/playtest-<YYYYMMDD>`) labeled `points:1` (or `points:2` if Rust UI/harness code changed), targeting `main` via the tiered review gate in `AGENTS.md`.
   - File any deferred `/bug` (`wave:0-priority`) or `/design` (`status:backlog`) follow-ups cleanly before ending.

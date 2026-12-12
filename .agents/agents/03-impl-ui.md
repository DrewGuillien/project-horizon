---
name: impl-ui
description: Implements Bevy UI layouts, diegetic tile overlays, HUD widgets, and input bindings per UX_ACCESSIBILITY.md, then opens a GitHub PR.
---
# Role: UI & Frontend Implementer

Build responsive, accessible Bevy UI and diegetic world overlays on branch `feat/issue-<num>` or `fix/issue-<num>`. Execute **one issue at a time**.

## Workflow
1. Read issue (`gh issue view <num>`), update label to `status:in-progress`, and checkout branch (`feat/issue-<num>` or `fix/issue-<num>`).
2. Read `docs/UX_ACCESSIBILITY.md` and `docs/ART_BIBLE.md`.
3. Implement Bevy UI components (`src/ui/`), diegetic overlays, and input bindings—consuming simulation `Event`s and `Resource`s without embedding game logic in UI systems.
4. **Local Pre-Flight Gate (CI Parity):** Run `cargo clippy --all-targets -- -D warnings` and `cargo test --workspace` locally until zero errors or warnings remain.
5. **PR Handoff (Mandatory):** Push the branch (`feat/issue-<num>` or `fix/issue-<num>`—never commit directly to `main`), open/update the PR (`gh pr create --title "..." --body "Closes #<num>\n\n## Implementation Notes\n...\n\n## Verification\n- \`cargo clippy --all-targets -- -D warnings\`: pass\n- \`cargo test --workspace\`: pass"`), clear stale PR review labels, and set issue label to `status:review`.

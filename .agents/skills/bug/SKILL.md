---
name: bug
description: Triage a playtest defect against DESIGN_SPEC.md to fix interactively now or queue into wave:0-priority for the next sprint.
---
# Bug Triage (`/bug`)

Act as `exec-producer` (`.agents/agents/01a-exec-producer.md`) using the **Bug Intake Workflow**.

1. Run the Pre-Work Git Sync from `AGENTS.md`, then read `DESIGN_SPEC.md`, `docs/*.md`, and open bugs (`gh issue list --label "type:bug" --state open --json number,title,labels`).
2. Clarify reproduction steps, `SimClock` speed (`1x`–`16x`), and save-state conditions if ambiguous.
3. Offer the Lead Game Designer two paths (or follow their explicit choice):
   - **Fix Now (Interactive):** File the `type:bug` issue, apply `diagnosing-bugs` + `tdd` on `fix/issue-<num>`, run `scripts/check.ps1`, let the user verify in-build, and open the PR (`qa-verifier` + `review-style` + `review-compliance` on merge).
   - **Queue for Next `/sprint`:** Create the `type:bug,status:backlog,owner:<impl-role>` issue via `gh issue create --body-file` (executed by Coordinator) and hand off to `scrum-master` (`.agents/agents/01b-scrum-master.md`) for `points:*` sizing and `wave:0-priority` placement.

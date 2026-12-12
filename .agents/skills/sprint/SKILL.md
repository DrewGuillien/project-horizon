---
name: sprint
description: Run a time-boxed and quota-boxed autonomous coding sprint pulling ready issues from wave:0-priority and status:backlog. Use when ready to implement, review, and merge queued backlog issues.
---
# Time-Boxed Autonomous Sprint (`/sprint`)

Act as `scrum-master` (`.agents/agents/01b-scrum-master.md`) in **Time-Boxed Sprint Execution Mode**.

## Inputs (Optional Parameters from User)
- **Time Box:** e.g. `3h`, `90m` (default: `2h`). Record `sprint_start` and compute `soft_cutoff = sprint_start + time_box - 20m` (reserve buffer so the active PR finishes reviewing and merging cleanly).
- **Quota Budget:** e.g. `12pts`, `4 art` (default: `12 pts + 4 art calls`).
- **Focus Filter:** Optional phase, label, or explicit issue numbers (`phase:1`, `wave:0-priority`, `#12 #15`).
- **Auto-Start Flag:** If user writes `go` or `auto`, skip the manifest pause after packing.

## Execution Loop
1. **Pack Unblocked Wave:** Query `gh issue list --state open --json number,title,body,labels`. Prioritize `wave:0-priority` bugs first, then `status:backlog` issues whose `Blocked by #...` dependencies are closed. Fit inside both the time box and quota budget; score any unscored issues first.
2. **Go / No-Go Manifest:** Present the selected issues, point totals, wave order, and `soft_cutoff` time. Pause for approval unless `go`/`auto` was specified.
3. **Dispatch & Verify Per Issue:**
   - Check current time (`Get-Date`) and remaining point budget **before** starting each issue. If past `soft_cutoff` or budget is exhausted, stop cleanly on `main` and jump to Step 4.
   - Dispatch the matching Implementer (`impl-ecs`, `impl-ui`, or `impl-art`) per `AGENTS.md` concurrency and PR-only rules. Confirm local `cargo clippy --all-targets -- -D warnings` and `cargo test --workspace` pass and are documented in the PR body before review.
   - Dispatch the **Tiered Review Gate** from `AGENTS.md` (`review-compliance`, plus `review-style` for `points:2+`, plus `qa-verifier` for `points:5`/`8` or `type:bug`).
   - Enforce `bounces:2`: if any issue hits 2 review bounces, mark `status:blocked`, stop that branch, and surface it in the summary.
   - On all required review approvals, `review-compliance` squash-merges the PR (which triggers the 3-OS `main` CI workflow) and auto-closes the issue; sync local `main` before starting the next issue.
4. **Sprint Summary:** Report merged PRs, closed issues, blocked/deferred items, and elapsed time vs. point budget.

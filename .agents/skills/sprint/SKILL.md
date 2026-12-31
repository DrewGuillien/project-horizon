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
1. **Sync Git & Pack Unblocked Wave:** Run the Pre-Work Git Sync from `AGENTS.md` so `main` is clean and fast-forwarded to `origin/main`. Then query `gh issue list --state open --json number,title,labels` (fetching full bodies via `gh issue view <num>` for candidate issues), clear any stale `wave:*` labels from prior sprints, and prioritize `wave:0-priority` bugs first and `status:backlog` issues whose `Blocked by #...` dependencies are closed. Fit inside both the time box and quota budget (prefer `<= 12–15` SRP-calibrated pts per 5h window); score or split any oversized/unscored issues first.
2. **Register Write-Enabled Implementer Runners:** Because `.agents/agents/*.md` workspace agents default to read-only tools, use `define_subagent` with `EnableWriteTools: true` for active implementer types (`impl-ecs-exec`, `impl-ui-exec`, `impl-art-exec`). Run implementers sequentially on the main workspace—or assign isolated `Workspace: "branch"` copies sharing `CARGO_TARGET_DIR` for disjoint-file parallel issues (concurrent Cargo runs still serialize on `target/`'s lock). Keep leaf reviewers (`review-style`, `review-compliance`, `qa-verifier`) read-only inspecting the Coordinator-generated `target/review-patches/diff-issue-<num>.patch` and changed files.
3. **Go / No-Go Manifest:** Present the selected issues, point totals, wave order, and `soft_cutoff` time. Pause for approval unless `go`/`auto` was specified.
4. **Dispatch & Verify Per Issue:**
   - Check current time (`Get-Date` on Windows, `date` on POSIX) and remaining point budget **only between issues** (after a PR merges or fails cleanly; never leave half-implemented edits on dirty branches when time expires). If past `soft_cutoff` or budget is exhausted, stop cleanly on `main` and jump to Step 5.
   - Coordinator updates the issue label (`status:in-progress`), creates/checks out `feat/issue-<num>` (or assigns isolated `Workspace: "branch"` for disjoint-file parallel issues), and dispatches the matching write-enabled Implementer (`impl-ecs-exec`, `impl-ui-exec`, or `impl-art-exec`). Implementers pass `scripts/check.ps1` (Windows) or `scripts/check.sh` (Linux/macOS), leave edits in the branch working tree, and write PR notes to `pr-issue-<num>.md` in their own scratch directory (returning the exact path to the Coordinator).
   - Coordinator commits and pushes `feat/issue-<num>`, writes `git diff main...feat/issue-<num>` to `target/review-patches/diff-issue-<num>.patch`, opens the PR via `gh pr create --title "..." --body-file <path>` (prefix-safe, unchained), and marks the issue `status:review`.
   - Dispatch the **Tiered Review Gate** from `AGENTS.md` (`review-compliance`, plus `review-style` for `points:2+`, plus `qa-verifier` for `points:5`/`8` or `type:bug`) while `feat/issue-<num>` remains checked out so reviewers can read `target/review-patches/diff-issue-<num>.patch` and changed branch files directly, returning structured verdicts to the Coordinator.
   - Coordinator posts review comments/labels (`gh pr review --comment --body-file ...`, `gh pr edit --add-label ...`). If `changes-requested`, increment bounce label (`bounces:1` -> `bounces:2`); at `bounces:2`, mark `status:blocked`, stop that branch, and surface it in the summary. If a quota/time cutoff halts a review mid-PR, switch cleanly to `main` and re-checkout `feat/issue-<num>` before resuming reviewers.
   - On all required approvals, **for any PR adding/modifying `assets/sprites/` or carrying an `art:*` label, pause and ask the Lead Game Designer for explicit art approval in chat before merging** (sharing the PR link and key asset previews). Once approved (or for non-art PRs), Coordinator checks out `main`, runs `gh pr merge <pr> --squash --delete-branch`, strips `status:review` from the closed issue (`gh issue edit <num> --remove-label "status:review"`), and pulls `main` before starting the next issue.
5. **Sprint Summary:** Report merged PRs, closed issues, blocked/deferred items, and elapsed time vs. point budget.

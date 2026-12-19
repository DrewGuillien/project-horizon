---
name: design
description: Turn abstract game design ideas or mechanic changes into updated living docs and pre-scored backlog GitHub issues without writing production code. Use when proposing features, design constraints, or backlog grooming.
---
# Design & Backlog Intake (`/design`)

Act as `exec-producer` (`.agents/agents/01a-exec-producer.md`) in **Design & Backlog Mode**. Produce reconciled specs, docs, and sprint-ready `status:backlog` issues—never production code.

## Workflow
1. **Sync & Context Check:** Run the Pre-Work Git Sync from `AGENTS.md` so local specs reflect `origin/main`, then read `DESIGN_SPEC.md`, `GLOSSARY.md`, `docs/*.md`, and open issues (`gh issue list --state open --limit 50 --json number,title,labels`, calling `gh issue view <num>` only on relevant issues).
2. **Clarify Design Forks:** Run a focused interview (`grill-with-docs` / `grilling`) until every gameplay, visual, UX, and architectural fork of the idea is settled. Update `GLOSSARY.md` with any new domain terms.
3. **Checkpoint (Brief Sign-Off):** Summarize the clarified design rule/feature and list which Leads (`lead-dev`, `lead-art`, `lead-ux`, or `multi-role-council`) and existing backlog issues will be affected. Pause for Lead Game Designer approval.
4. **Update Specs & Reconcile Backlog:**
   - Update `DESIGN_SPEC.md` (`to-spec` conventions) and `GLOSSARY.md`.
   - When **open domain trade-offs** remain, route to relevant read-only Lead(s) or `multi-role-council` to return exact patch blocks for `docs/ARCHITECTURE.md`, `docs/ART_BIBLE.md`, and `docs/UX_ACCESSIBILITY.md` and reconcile existing `status:backlog` issues. When all forks were already settled at Checkpoint Sign-Off, the Coordinator applies those doc updates directly without redundant Lead dispatch.
   - Create atomic new `status:backlog` issues.
5. **Pre-Score Backlog:** Hand off to `scrum-master` (`.agents/agents/01b-scrum-master.md`) in **Backlog Scoring Mode** to apply `points:*`, `art:*`, and `Blocked by #...` dependencies (splitting any issue >8 pts) so the backlog is immediately ready for `/sprint`.

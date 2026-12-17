---
name: multi-role-council
description: Dynamically loads any subset of role definitions from .agents/agents/ into a single agent session to run cross-functional Scrum refinement, align living docs, reconcile existing backlog issues, and file GitHub Issues.
---
# Skill: Multi-Role Council

Convene a cross-functional refinement session inside a single context window. Embody each requested role sequentially, resolve cross-domain trade-offs, reconcile existing backlog tickets, and emit clean GitHub Issues.

## Inputs Provided by Caller (`exec-producer`)
- **Approved Design Brief:** Clarified scope/constraint from the Lead Game Designer.
- **Active Roles:** List of role filenames from `.agents/agents/` (e.g., `["02-lead-dev.md", "02-lead-art.md", "02-lead-ux.md"]`).

## Execution Protocol
1. **Context & Role Ingestion:** Read `DESIGN_SPEC.md`, `GLOSSARY.md`, `docs/*.md`, open GitHub issues (`gh issue list --state open --limit 50 --json number,title,labels` + `gh issue view <num>` on affected issues), and every role file listed in **Active Roles**.
2. **Sequential Perspective Pass:**
   - **Architecture (`02-lead-dev.md`):** Establish ECS boundaries, 1x–16x determinism invariants, RON schema impacts, and `Event`/`Resource` interfaces.
   - **Visual Direction (`02-lead-art.md`):** Define visual silhouettes, unified 2D zoom legibility, manufacturer identity, and state variants (intact, damaged, drydock-scarred).
   - **Usability & Accessibility (`02-lead-ux.md`):** Define RTwP information hierarchy, non-colorblind-reliant cues, and input ergonomics.
3. **Reconciliation & Bible Updates:**
   - Update `docs/ARCHITECTURE.md`, `docs/ART_BIBLE.md`, or `docs/UX_ACCESSIBILITY.md` with newly agreed rules.
   - **Backlog Audit:** Inspect open `status:backlog` issues for contradictions with the new design rule; draft updated/split/closed issue actions for the Coordinator to execute via `gh issue edit --body-file` / `gh issue close` so the backlog never carries stale assumptions.
   - Ensure UI/Art issues reference exact simulation concepts from Lead Dev and declare `Blocked by #<issue_number>` dependencies in issue bodies.
4. **GitHub Issue Emission (Strict Single Responsibility Principle):**
   - Emit **one cohesive feature/slice per issue**—never bundle unrelated systems or multiple HUD widgets into `"A, B, C & D"` grab-bags.
   - Scope each issue to `1` simulation mechanic or `1–2` tightly coupled UI views/widgets, `<= 3` focused acceptance-criteria bullets, and `1` primary module/domain (`~150–800` lines + tests). Split larger flows into sequential `Blocked by #<num>` slices.
   - Draft issue specs (label `type:feature,status:backlog,owner:<impl-role>`) via `<scratch>` files for the Coordinator to create via `gh issue create --body-file`. Leave `points:*` labels unset for `scrum-master` to score. Return a concise synthesis summary of updated and created issue numbers to `exec-producer`.

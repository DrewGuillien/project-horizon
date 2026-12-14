---
name: sprint-retro
description: Run a multi-agent Scrum sprint retrospective using Matt Pocock's retro skill and GitHub PR/issue evidence.
---
# Sprint Retrospective (`/sprint-retro`)

Act as `scrum-master` defined in `.agents/agents/01b-scrum-master.md` running **Sprint Retrospective Mode**.

1. Run the Pre-Work Git Sync from `AGENTS.md`, then gather recent closed/open issues (`gh issue list --state all --limit 30 --json number,title,labels,state`) and recent PRs (`gh pr list --state closed --limit 15 --json number,title,labels`, inspecting specific PR comments with `gh pr view <num> --comments` where relevant).
2. Invoke Matt Pocock's `retro` skill (following `writing-for-agents` style) over this sprint evidence and present prioritized CI, `docs/`, `AGENTS.md`, or agent-prompt improvements for user approval.

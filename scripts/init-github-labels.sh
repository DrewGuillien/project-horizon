#!/usr/bin/env bash
set -euo pipefail

labels=(
  # Type & Owner
  "type:feature|0e8a16|New game mechanic or system"
  "type:bug|d73a4a|Playtest defect or regression"
  "owner:impl-ecs|1d76db|Assigned to ECS & Systems Implementer"
  "owner:impl-ui|5319e7|Assigned to UI & Frontend Implementer"
  "owner:impl-art|fbca04|Assigned to 2D Asset Artist"

  # Workflow Status
  "status:backlog|ededed|Awaiting sprint wave assignment"
  "status:in-progress|0075ca|Actively being implemented on branch"
  "status:review|d93f0b|PR open and awaiting quality gates"
  "status:blocked|b60205|Hit 2-bounce circuit breaker or architecture escalation"
  "status:deferred|cfd3d7|Deferred to future quota window"

  # Quota Compute Points & Art Calls
  "points:1|c2e0c6|XS (1 pt | ~1-2 turns)"
  "points:2|7057ff|S (2 pts | ~3-5 turns)"
  "points:5|008672|M (5 pts | ~6-12 turns)"
  "points:8|e99695|L (8 pts | ~12-20+ turns; max 1 per 5h window)"
  "art:1|fef2c0|1 image generation call"
  "art:2|fef2c0|2 image generation calls"
  "art:4|fef2c0|4 image generation calls"

  # Execution Waves & Bounces
  "wave:0-priority|b60205|Priority bugfix wave"
  "wave:1|bfdadc|Sprint Execution Wave 1"
  "wave:2|bfdadc|Sprint Execution Wave 2"
  "wave:3|bfdadc|Sprint Execution Wave 3"
  "wave:4|bfdadc|Sprint Execution Wave 4"
  "wave:5|bfdadc|Sprint Execution Wave 5"
  "bounces:1|f9d0c4|Failed review once (1 bounce remaining)"
  "bounces:2|b60205|Circuit breaker triggered (2 bounces)"

  # PR Review Gate Labels
  "style:approved|0e8a16|Passed Style & Craft Reviewer"
  "compliance:approved|0e8a16|Passed Spec & Accessibility Reviewer"
  "qa:approved|0e8a16|Passed QA Defect & Regression Verifier"
  "changes-requested|d93f0b|Reviewer requested changes"
)

for entry in "${labels[@]}"; do
  IFS="|" read -r name color desc <<< "$entry"
  gh label create "$name" --color "$color" --description "$desc" --force
done

echo "GitHub Scrum & Review labels initialized."

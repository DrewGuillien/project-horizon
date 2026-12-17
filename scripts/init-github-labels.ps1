$ErrorActionPreference = "Stop"

$labels = @(
    # Type & Owner
    @{ Name = "type:feature"; Color = "0e8a16"; Desc = "New game mechanic or system" },
    @{ Name = "type:bug"; Color = "d73a4a"; Desc = "Playtest defect or regression" },
    @{ Name = "owner:impl-ecs"; Color = "1d76db"; Desc = "Assigned to ECS & Systems Implementer" },
    @{ Name = "owner:impl-ui"; Color = "5319e7"; Desc = "Assigned to UI & Frontend Implementer" },
    @{ Name = "owner:impl-art"; Color = "fbca04"; Desc = "Assigned to 2D Asset Artist" },

    # Workflow Status
    @{ Name = "status:backlog"; Color = "ededed"; Desc = "Awaiting sprint wave assignment" },
    @{ Name = "status:in-progress"; Color = "0075ca"; Desc = "Actively being implemented on branch" },
    @{ Name = "status:review"; Color = "d93f0b"; Desc = "PR open and awaiting quality gates" },
    @{ Name = "status:blocked"; Color = "b60205"; Desc = "Hit 2-bounce circuit breaker or architecture escalation" },
    @{ Name = "status:deferred"; Color = "cfd3d7"; Desc = "Deferred to future quota window" },

    # Quota Compute Points & Art Calls
    @{ Name = "points:1"; Color = "c2e0c6"; Desc = "XS (1 pt | ~1-2 turns)" },
    @{ Name = "points:2"; Color = "7057ff"; Desc = "S (2 pts | ~3-5 turns)" },
    @{ Name = "points:5"; Color = "008672"; Desc = "M (5 pts | ~6-12 turns)" },
    @{ Name = "points:8"; Color = "e99695"; Desc = "L (8 pts | ~12-20+ turns; max 1 per 5h window)" },
    @{ Name = "art:1"; Color = "fef2c0"; Desc = "1 image generation call" },
    @{ Name = "art:2"; Color = "fef2c0"; Desc = "2 image generation calls" },
    @{ Name = "art:4"; Color = "fef2c0"; Desc = "4 image generation calls" },

    # Execution Waves & Bounces
    @{ Name = "wave:0-priority"; Color = "b60205"; Desc = "Priority bugfix wave" },
    @{ Name = "wave:1"; Color = "bfdadc"; Desc = "Sprint Execution Wave 1" },
    @{ Name = "wave:2"; Color = "bfdadc"; Desc = "Sprint Execution Wave 2" },
    @{ Name = "wave:3"; Color = "bfdadc"; Desc = "Sprint Execution Wave 3" },
    @{ Name = "wave:4"; Color = "bfdadc"; Desc = "Sprint Execution Wave 4" },
    @{ Name = "wave:5"; Color = "bfdadc"; Desc = "Sprint Execution Wave 5" },
    @{ Name = "bounces:1"; Color = "f9d0c4"; Desc = "Failed review once (1 bounce remaining)" },
    @{ Name = "bounces:2"; Color = "b60205"; Desc = "Circuit breaker triggered (2 bounces)" },

    # PR Review Gate Labels
    @{ Name = "style:approved"; Color = "0e8a16"; Desc = "Passed Style & Craft Reviewer" },
    @{ Name = "compliance:approved"; Color = "0e8a16"; Desc = "Passed Spec & Accessibility Reviewer" },
    @{ Name = "qa:approved"; Color = "0e8a16"; Desc = "Passed QA Defect & Regression Verifier" },
    @{ Name = "changes-requested"; Color = "d93f0b"; Desc = "Reviewer requested changes" }
)

foreach ($label in $labels) {
    gh label create $label.Name --color $label.Color --description $label.Desc --force
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to create label $($label.Name)"
    }
}

Write-Host "GitHub Scrum & Review labels initialized."

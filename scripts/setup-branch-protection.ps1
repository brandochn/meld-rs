# Applies branch protection rules to the main branch of the repository.
#
# Requirements:
#   - GitHub CLI installed (`gh`)
#   - Authenticated with admin access (`gh auth login`)
#
# Example:
#   scripts\setup-branch-protection.ps1
#   scripts\setup-branch-protection.ps1 -RequiredApprovals 1
param(
    [string]$Repo = "brandochn/meld-rs",
    [string]$Branch = "main",
    [int]$RequiredApprovals = 0,
    [string]$RequiredCheck = "Lint and test"
)

$ErrorActionPreference = "Stop"

if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    throw "GitHub CLI ('gh') is not installed. Install it from https://cli.github.com/ and run 'gh auth login'."
}

gh auth status *> $null
if ($LASTEXITCODE -ne 0) {
    throw "Not authenticated with GitHub. Run 'gh auth login' first."
}

$payload = @{
    required_status_checks = @{
        strict   = $true
        contexts = @($RequiredCheck)
    }
    enforce_admins = $true
    required_pull_request_reviews = @{
        dismiss_stale_reviews           = $true
        require_code_owner_reviews      = $false
        required_approving_review_count = $RequiredApprovals
    }
    restrictions = $null
    required_linear_history = $false
    allow_force_pushes = $false
    allow_deletions = $false
    required_conversation_resolution = $true
} | ConvertTo-Json -Depth 5

$payload | gh api --method PUT "repos/$Repo/branches/$Branch/protection" --input - | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "Failed to apply branch protection to $Repo`:$Branch."
}

Write-Host "Branch protection applied to ${Repo}:${Branch}"
Write-Host "  - Pull requests required (direct pushes blocked, including admins)"
Write-Host "  - Required status check: $RequiredCheck"
Write-Host "  - Required approving reviews: $RequiredApprovals"
Write-Host "  - Force pushes and branch deletion disabled"

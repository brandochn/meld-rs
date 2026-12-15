#!/usr/bin/env bash
# Applies branch protection rules to the main branch of the repository.
#
# Requirements:
#   - GitHub CLI installed (`gh`)
#   - Authenticated with admin access (`gh auth login`)
#
# Environment overrides:
#   REPO=owner/name            Repository (default: brandochn/meld-rs)
#   BRANCH=main                Branch to protect (default: main)
#   REQUIRED_APPROVALS=0       Approving reviews required (default: 0 for a
#                              solo-maintained repository; set to 1+ when
#                              other maintainers can review)
#   REQUIRED_CHECK="Lint and test"  Required status check from ci.yml
set -euo pipefail

REPO="${REPO:-brandochn/meld-rs}"
BRANCH="${BRANCH:-main}"
REQUIRED_APPROVALS="${REQUIRED_APPROVALS:-0}"
REQUIRED_CHECK="${REQUIRED_CHECK:-Lint and test}"

if ! command -v gh >/dev/null 2>&1; then
    echo "error: GitHub CLI ('gh') is not installed." >&2
    echo "Install it from https://cli.github.com/ and run 'gh auth login'." >&2
    exit 1
fi

if ! gh auth status >/dev/null 2>&1; then
    echo "error: not authenticated with GitHub. Run 'gh auth login' first." >&2
    exit 1
fi

payload=$(cat <<JSON
{
  "required_status_checks": {
    "strict": true,
    "contexts": ["${REQUIRED_CHECK}"]
  },
  "enforce_admins": true,
  "required_pull_request_reviews": {
    "dismiss_stale_reviews": true,
    "require_code_owner_reviews": false,
    "required_approving_review_count": ${REQUIRED_APPROVALS}
  },
  "restrictions": null,
  "required_linear_history": false,
  "allow_force_pushes": false,
  "allow_deletions": false,
  "required_conversation_resolution": true
}
JSON
)

printf '%s' "$payload" | gh api \
    --method PUT "repos/${REPO}/branches/${BRANCH}/protection" \
    --input - >/dev/null

echo "Branch protection applied to ${REPO}:${BRANCH}"
echo "  - Pull requests required (direct pushes blocked, including admins)"
echo "  - Required status check: ${REQUIRED_CHECK}"
echo "  - Required approving reviews: ${REQUIRED_APPROVALS}"
echo "  - Force pushes and branch deletion disabled"

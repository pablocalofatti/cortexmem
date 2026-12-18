#!/bin/sh
# Fail when a workflow uses a third-party action that is not pinned to a full
# commit SHA followed by a "# vX.Y.Z" comment.
# Usage: check-action-pins.sh [WORKFLOW_DIR]

set -eu

WORKFLOW_DIR="${1:-$(cd "$(dirname "$0")/.." && pwd)/.github/workflows}"

UNPINNED="$(grep -rnE '^[[:space:]]*(-[[:space:]]+)?uses:' "${WORKFLOW_DIR}" \
    | grep -vE 'uses:[[:space:]]*["'"'"']?\./' \
    | grep -vE 'uses:[[:space:]]*[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40}[[:space:]]+#[[:space:]]*v[0-9]' \
    || true)"

if [ -n "${UNPINNED}" ]; then
    printf 'error: actions must be pinned to a full commit SHA with a "# vX.Y.Z" comment:\n%s\n' "${UNPINNED}" >&2
    exit 1
fi

printf 'all actions in %s are pinned by commit SHA\n' "${WORKFLOW_DIR}"

#!/bin/sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
CHECK_SH="${SCRIPT_DIR}/../check-action-pins.sh"
FAILURES=0
PASSES=0
SHA="0123456789abcdef0123456789abcdef01234567"

check() {
    if [ "$2" = "$3" ]; then
        PASSES=$((PASSES + 1))
        printf 'ok - %s\n' "$1"
    else
        FAILURES=$((FAILURES + 1))
        printf 'not ok - %s (expected exit %s, got %s)\n' "$1" "$3" "$2"
    fi
}

run_on() {
    DIR="$(mktemp -d)"
    printf '%s\n' "$1" > "${DIR}/wf.yml"
    "${CHECK_SH}" "${DIR}" >/dev/null 2>&1
    STATUS=$?
    rm -rf "${DIR}"
    return "${STATUS}"
}

run_on "      - uses: actions/checkout@${SHA} # v7.0.1"
check "should accept an action pinned to a full commit sha with a version comment" "$?" "0"

run_on "    uses: ./.github/workflows/build-release.yml"
check "should accept a local reusable workflow" "$?" "0"

run_on "      - uses: actions/checkout@v4"
check "should reject an action pinned to a tag" "$?" "1"

run_on "      - uses: anthropics/claude-code-action@beta"
check "should reject an action pinned to a branch" "$?" "1"

run_on "      - uses: actions/checkout@${SHA}"
check "should reject a sha pin without a version comment" "$?" "1"

run_on "      - uses: \"actions/checkout@v4\""
check "should reject a quoted tag pin" "$?" "1"

printf '\n%d passed, %d failed\n' "${PASSES}" "${FAILURES}"
[ "${FAILURES}" -eq 0 ]

#!/bin/sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SYNC_SH="${SCRIPT_DIR}/../sync-npm-version.sh"
FAILURES=0
PASSES=0

check() {
    if [ "$2" = "$3" ]; then
        PASSES=$((PASSES + 1))
        printf 'ok - %s\n' "$1"
    else
        FAILURES=$((FAILURES + 1))
        printf 'not ok - %s (expected %s, got %s)\n' "$1" "$3" "$2"
    fi
}

make_fixture() {
    FIXTURE="$(mktemp -d)"
    mkdir -p "${FIXTURE}/npm"
    printf '[package]\nname = "cortexmem"\nversion = "9.8.7"\n\n[dependencies]\nfoo = { version = "1.2.3" }\n' > "${FIXTURE}/Cargo.toml"
    printf '{\n  "name": "@pablocalofatti/cortexmem",\n  "version": "%s"\n}\n' "$1" > "${FIXTURE}/npm/package.json"
    printf '%s' "${FIXTURE}"
}

STALE="$(make_fixture 1.0.0)"
"${SYNC_SH}" --check --root "${STALE}" >/dev/null 2>&1
check "should fail --check when npm version differs from Cargo.toml" "$?" "1"

"${SYNC_SH}" --root "${STALE}" >/dev/null 2>&1
check "should write the Cargo.toml version into npm/package.json" "$(node -p "require('${STALE}/npm/package.json').version")" "9.8.7"
check "should keep the scoped package name when syncing" "$(node -p "require('${STALE}/npm/package.json').name")" "@pablocalofatti/cortexmem"

"${SYNC_SH}" --check --root "${STALE}" >/dev/null 2>&1
check "should pass --check once versions match" "$?" "0"

TAGGED="$(make_fixture 9.8.7)"
"${SYNC_SH}" --check --tag v9.8.7 --root "${TAGGED}" >/dev/null 2>&1
check "should accept a tag that matches Cargo.toml" "$?" "0"

"${SYNC_SH}" --check --tag v9.8.8 --root "${TAGGED}" >/dev/null 2>&1
check "should reject a tag that differs from Cargo.toml" "$?" "1"

rm -rf "${STALE}" "${TAGGED}"
printf '\n%d passed, %d failed\n' "${PASSES}" "${FAILURES}"
[ "${FAILURES}" -eq 0 ]

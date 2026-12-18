#!/bin/sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
INSTALL_SH="${SCRIPT_DIR}/../install.sh"
FAILURES=0
PASSES=0

pass() {
    PASSES=$((PASSES + 1))
    printf 'ok - %s\n' "$1"
}

fail() {
    FAILURES=$((FAILURES + 1))
    printf 'not ok - %s\n' "$1"
}

run_in_installer() {
    (
        CORTEXMEM_INSTALL_LIB=1
        export CORTEXMEM_INSTALL_LIB
        . "${INSTALL_SH}"
        "$@"
    ) >/dev/null 2>&1
}

WORK_DIR="$(mktemp -d)" || exit 1
if [ -z "${WORK_DIR}" ] || [ ! -d "${WORK_DIR}" ]; then
    echo "mktemp failed" >&2
    exit 1
fi
trap 'rm -rf "${WORK_DIR}"' EXIT

mkdir -p "${WORK_DIR}/pkg"
printf 'fake-binary\n' > "${WORK_DIR}/pkg/cortexmem"
tar -czf "${WORK_DIR}/cortexmem-linux-x64.tar.gz" -C "${WORK_DIR}/pkg" cortexmem
GOOD_HASH="$(cd "${WORK_DIR}" && { sha256sum cortexmem-linux-x64.tar.gz 2>/dev/null || shasum -a 256 cortexmem-linux-x64.tar.gz; } | awk '{print $1}')"
printf '%s  cortexmem-linux-x64.tar.gz\n%s  cortexmem-darwin-arm64.tar.gz\n' "${GOOD_HASH}" "0000000000000000000000000000000000000000000000000000000000000000" > "${WORK_DIR}/SHA256SUMS"

if run_in_installer verify_checksum "${WORK_DIR}/cortexmem-linux-x64.tar.gz" cortexmem-linux-x64.tar.gz "${WORK_DIR}/SHA256SUMS"; then
    pass "should accept a tarball whose sha256 matches SHA256SUMS"
else
    fail "should accept a tarball whose sha256 matches SHA256SUMS"
fi

cp "${WORK_DIR}/cortexmem-linux-x64.tar.gz" "${WORK_DIR}/tampered.tar.gz"
printf 'tampered' >> "${WORK_DIR}/tampered.tar.gz"
if run_in_installer verify_checksum "${WORK_DIR}/tampered.tar.gz" cortexmem-linux-x64.tar.gz "${WORK_DIR}/SHA256SUMS"; then
    fail "should reject a tampered tarball"
else
    pass "should reject a tampered tarball"
fi

if run_in_installer verify_checksum "${WORK_DIR}/cortexmem-linux-x64.tar.gz" cortexmem-linux-arm64.tar.gz "${WORK_DIR}/SHA256SUMS"; then
    fail "should reject a tarball with no SHA256SUMS entry"
else
    pass "should reject a tarball with no SHA256SUMS entry"
fi

for url in \
    "https://github.com/pablocalofatti/cortexmem/releases/download/v1.4.1/SHA256SUMS" \
    "https://objects.githubusercontent.com/github-production-release-asset/abc" \
    "https://release-assets.githubusercontent.com/github-production-release-asset/abc" \
    "https://api.github.com/repos/pablocalofatti/cortexmem/releases/latest"; do
    if run_in_installer is_allowed_url "${url}"; then
        pass "should allow ${url}"
    else
        fail "should allow ${url}"
    fi
done

for url in \
    "http://github.com/pablocalofatti/cortexmem/releases/download/v1.4.1/SHA256SUMS" \
    "https://evil.example/cortexmem-linux-x64.tar.gz" \
    "https://github.com.evil.example/x" \
    "https://github.com@evil.example/x" \
    "https://evil.example/https://github.com/x" \
    "https://github.com:8443/x"; do
    if run_in_installer is_allowed_url "${url}"; then
        fail "should reject ${url}"
    else
        pass "should reject ${url}"
    fi
done


mkdir -p "${WORK_DIR}/nogh" "${WORK_DIR}/gh-ok" "${WORK_DIR}/gh-bad" "${WORK_DIR}/gh-loggedout"
printf '#!/bin/sh\n[ "$1" = auth ] && exit 0\ncase "$*" in *"--signer-workflow pablocalofatti/cortexmem/.github/workflows/release.yml"*) exit 0 ;; esac\nexit 1\n' > "${WORK_DIR}/gh-ok/gh"
printf '#!/bin/sh\n[ "$1" = auth ] && exit 0\nexit 1\n' > "${WORK_DIR}/gh-bad/gh"
printf '#!/bin/sh\n[ "$1" = auth ] && exit 1\nexit 0\n' > "${WORK_DIR}/gh-loggedout/gh"
chmod +x "${WORK_DIR}/gh-ok/gh" "${WORK_DIR}/gh-bad/gh" "${WORK_DIR}/gh-loggedout/gh"
TARBALL="${WORK_DIR}/cortexmem-linux-x64.tar.gz"

attest_with_path() {
    (
        PATH="$1"
        export PATH
        run_in_installer verify_attestation "${TARBALL}"
    )
}

if attest_with_path "${WORK_DIR}/nogh"; then
    pass "should fall back to the checksum when gh is missing"
else
    fail "should fall back to the checksum when gh is missing"
fi

if attest_with_path "${WORK_DIR}/gh-loggedout"; then
    pass "should fall back to the checksum when gh is not logged in"
else
    fail "should fall back to the checksum when gh is not logged in"
fi

if attest_with_path "${WORK_DIR}/gh-ok"; then
    pass "should accept a tarball whose attestation verifies"
else
    fail "should accept a tarball whose attestation verifies"
fi

if attest_with_path "${WORK_DIR}/gh-bad"; then
    fail "should refuse a tarball whose attestation does not verify"
else
    pass "should refuse a tarball whose attestation does not verify"
fi

if (CORTEXMEM_SKIP_ATTESTATION=1; export CORTEXMEM_SKIP_ATTESTATION; attest_with_path "${WORK_DIR}/gh-bad"); then
    pass "should skip the attestation check when explicitly disabled"
else
    fail "should skip the attestation check when explicitly disabled"
fi

DEFAULT_MODIFY="$(CORTEXMEM_INSTALL_LIB=1 sh -c '. "$1"; parse_args; printf %s "${MODIFY_PATH}"' sh "${INSTALL_SH}")"
if [ "${DEFAULT_MODIFY}" = "false" ]; then
    pass "should not modify PATH or rc files by default"
else
    fail "should not modify PATH or rc files by default (got '${DEFAULT_MODIFY}')"
fi

OPTIN_MODIFY="$(CORTEXMEM_INSTALL_LIB=1 sh -c '. "$1"; parse_args --modify-path; printf %s "${MODIFY_PATH}"' sh "${INSTALL_SH}")"
if [ "${OPTIN_MODIFY}" = "true" ]; then
    pass "should modify PATH only when --modify-path is passed"
else
    fail "should modify PATH only when --modify-path is passed (got '${OPTIN_MODIFY}')"
fi

if run_in_installer parse_args --bogus; then
    fail "should reject unknown arguments"
else
    pass "should reject unknown arguments"
fi

printf '\n%d passed, %d failed\n' "${PASSES}" "${FAILURES}"
[ "${FAILURES}" -eq 0 ]

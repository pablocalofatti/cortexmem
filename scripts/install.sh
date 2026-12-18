#!/bin/sh
# cortexmem installer
# Usage: curl -fsSL https://raw.githubusercontent.com/pablocalofatti/cortexmem/main/scripts/install.sh | sh
#        curl -fsSL https://raw.githubusercontent.com/pablocalofatti/cortexmem/main/scripts/install.sh | sh -s -- --modify-path
#
# Options:
#   --modify-path          append the install directory to PATH in your shell rc file
#
# Environment variables:
#   CORTEXMEM_INSTALL_DIR       — override install directory (default: ~/.cortexmem/bin)
#   CORTEXMEM_SKIP_ATTESTATION  — set to 1 to skip the build provenance check (releases
#                                 published before artifact attestations existed)
#
# Every download is checked against the release's SHA256SUMS, and redirects are
# only followed to GitHub release hosts. SHA256SUMS comes from the same release as the
# tarball, so it catches corruption but not a tampered release; when the GitHub CLI (gh) is
# installed and logged in, the tarball's build provenance is also verified with
# `gh attestation verify`, which proves it was built by this repository's release workflow.

set -e

REPO="pablocalofatti/cortexmem"
SIGNER_WORKFLOW="${REPO}/.github/workflows/release.yml"
BINARY_NAME="cortexmem"
CHECKSUMS_FILE="SHA256SUMS"
DEFAULT_INSTALL_DIR="${HOME}/.cortexmem/bin"
INSTALL_DIR="${CORTEXMEM_INSTALL_DIR:-${DEFAULT_INSTALL_DIR}}"
ALLOWED_HOSTS="github.com api.github.com objects.githubusercontent.com release-assets.githubusercontent.com"
MAX_REDIRECTS=5
MODIFY_PATH=false

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

has_command() {
    command -v "$1" >/dev/null 2>&1
}

# Colors (only when stdout is a terminal)
if [ -t 1 ]; then
    RED='\033[0;31m'
    GREEN='\033[0;32m'
    YELLOW='\033[0;33m'
    BLUE='\033[0;34m'
    BOLD='\033[1m'
    RESET='\033[0m'
else
    RED=''
    GREEN=''
    YELLOW=''
    BLUE=''
    BOLD=''
    RESET=''
fi

info() {
    printf "${BLUE}info${RESET}: %s\n" "$1"
}

warn() {
    printf "${YELLOW}warn${RESET}: %s\n" "$1" >&2
}

error() {
    printf "${RED}error${RESET}: %s\n" "$1" >&2
    exit 1
}

success() {
    printf "${GREEN}success${RESET}: %s\n" "$1"
}

usage() {
    printf 'Usage: install.sh [--modify-path]\n'
    printf '  --modify-path  append %s to PATH in your shell rc file\n' "${INSTALL_DIR}"
}

parse_args() {
    MODIFY_PATH=false
    for ARG in "$@"; do
        case "${ARG}" in
            --modify-path) MODIFY_PATH=true ;;
            -h | --help)   usage; exit 0 ;;
            *)             usage >&2; error "Unknown argument: ${ARG}" ;;
        esac
    done
}

# ---------------------------------------------------------------------------
# Platform detection
# ---------------------------------------------------------------------------

detect_platform() {
    OS="$(uname -s)"
    ARCH="$(uname -m)"

    case "${OS}" in
        Darwin)  OS="darwin" ;;
        Linux)   OS="linux" ;;
        *)       error "Unsupported operating system: ${OS}. cortexmem supports macOS and Linux." ;;
    esac

    case "${ARCH}" in
        x86_64 | amd64)    ARCH="x64" ;;
        aarch64 | arm64)   ARCH="arm64" ;;
        *)                 error "Unsupported architecture: ${ARCH}. cortexmem supports x64 and arm64." ;;
    esac

    PLATFORM="${OS}-${ARCH}"
    info "Detected platform: ${BOLD}${PLATFORM}${RESET}"
}

# ---------------------------------------------------------------------------
# HTTP client abstraction (redirects restricted to GitHub hosts)
# ---------------------------------------------------------------------------

is_allowed_url() {
    case "$1" in
        https://*) ;;
        *) return 1 ;;
    esac
    AUTHORITY="$(printf '%s' "$1" | sed -E 's#^https://([^/?#]*).*#\1#')"
    for HOST in ${ALLOWED_HOSTS}; do
        if [ "${AUTHORITY}" = "${HOST}" ]; then
            return 0
        fi
    done
    return 1
}

fetch_hop() {
    HOP_URL="$1"
    HOP_OUTPUT="$2"
    if has_command curl; then
        curl -sS --proto '=https' -o "${HOP_OUTPUT}" -w '%{http_code} %{redirect_url}' "${HOP_URL}"
    elif has_command wget; then
        HOP_HEADERS="${HOP_OUTPUT}.headers"
        wget -q -S --max-redirect=0 -O "${HOP_OUTPUT}" "${HOP_URL}" 2>"${HOP_HEADERS}" || true
        HOP_STATUS="$(grep -E '^ *HTTP/' "${HOP_HEADERS}" | tail -1 | awk '{print $2}')"
        HOP_LOCATION="$(grep -iE '^ *Location:' "${HOP_HEADERS}" | tail -1 | sed -E 's/^ *[Ll]ocation: *//' | tr -d '\r')"
        rm -f "${HOP_HEADERS}"
        printf '%s %s' "${HOP_STATUS:-000}" "${HOP_LOCATION}"
    else
        error "Neither curl nor wget found. Please install one and try again."
    fi
}

fetch() {
    URL="$1"
    OUTPUT="$2"
    HOPS=0

    while :; do
        is_allowed_url "${URL}" || error "Refusing to download from a non-GitHub host: ${URL}"
        RESPONSE="$(fetch_hop "${URL}" "${OUTPUT}")" || error "Download failed: ${URL}"
        STATUS="${RESPONSE%% *}"
        LOCATION="${RESPONSE#* }"
        case "${STATUS}" in
            200) return 0 ;;
            301 | 302 | 303 | 307 | 308)
                HOPS=$((HOPS + 1))
                [ "${HOPS}" -le "${MAX_REDIRECTS}" ] || error "Too many redirects while downloading ${1}"
                [ -n "${LOCATION}" ] || error "Redirect without a location while downloading ${1}"
                URL="${LOCATION}"
                ;;
            *) rm -f "${OUTPUT}"; error "Download failed with HTTP ${STATUS}: ${URL}" ;;
        esac
    done
}

# ---------------------------------------------------------------------------
# Checksum verification
# ---------------------------------------------------------------------------

sha256_of() {
    if has_command sha256sum; then
        sha256sum "$1" | awk '{print $1}'
    elif has_command shasum; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        error "Neither sha256sum nor shasum found; cannot verify the download."
    fi
}

verify_checksum() {
    FILE_PATH="$1"
    FILE_NAME="$2"
    SUMS_PATH="$3"

    EXPECTED="$(awk -v name="${FILE_NAME}" '$2 == name || $2 == "*" name {print $1}' "${SUMS_PATH}" | head -1)"
    [ -n "${EXPECTED}" ] || error "${FILE_NAME} is not listed in ${CHECKSUMS_FILE}; refusing to install."

    ACTUAL="$(sha256_of "${FILE_PATH}")"
    if [ "${ACTUAL}" != "${EXPECTED}" ]; then
        error "Checksum mismatch for ${FILE_NAME} (expected ${EXPECTED}, got ${ACTUAL}); refusing to install."
    fi
    info "Checksum verified (sha256 ${ACTUAL})"
}

verify_attestation() {
    FILE_PATH="$1"
    if [ "${CORTEXMEM_SKIP_ATTESTATION:-}" = 1 ]; then
        warn "Skipping the build provenance check (CORTEXMEM_SKIP_ATTESTATION=1)."
        return 0
    fi
    if ! has_command gh || ! gh auth status >/dev/null 2>&1; then
        warn "GitHub CLI (gh) not available or not logged in: only the SHA256SUMS checksum was verified, which does not prove where the binary was built. Install gh, run 'gh auth login' and reinstall to also verify build provenance."
        return 0
    fi
    if gh attestation verify "${FILE_PATH}" --repo "${REPO}" --signer-workflow "${SIGNER_WORKFLOW}" >/dev/null 2>&1; then
        info "Build provenance verified (GitHub artifact attestation)"
        return 0
    fi
    error "Build provenance check failed: 'gh attestation verify' found no valid attestation from ${SIGNER_WORKFLOW} for this tarball; refusing to install. Set CORTEXMEM_SKIP_ATTESTATION=1 only for releases published before attestations were added."
}

# ---------------------------------------------------------------------------
# Fetch latest release tag
# ---------------------------------------------------------------------------

get_latest_version() {
    info "Fetching latest release..."
    RELEASE_JSON_FILE="$(mktemp)"
    fetch "https://api.github.com/repos/${REPO}/releases/latest" "${RELEASE_JSON_FILE}"
    RELEASE_JSON="$(cat "${RELEASE_JSON_FILE}")"
    rm -f "${RELEASE_JSON_FILE}"

    VERSION="$(printf '%s' "${RELEASE_JSON}" | grep '"tag_name"' | sed -E 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/')"

    if [ -z "${VERSION}" ]; then
        error "Could not determine latest release version. Check https://github.com/${REPO}/releases"
    fi

    info "Latest version: ${BOLD}${VERSION}${RESET}"
}

# ---------------------------------------------------------------------------
# Check existing installation
# ---------------------------------------------------------------------------

check_existing() {
    TARGET="${INSTALL_DIR}/${BINARY_NAME}"
    if [ -f "${TARGET}" ]; then
        CURRENT="$("${TARGET}" --version 2>/dev/null || echo "unknown")"
        warn "cortexmem is already installed at ${TARGET} (${CURRENT})"
        info "Upgrading to ${VERSION}..."
    fi
}

# ---------------------------------------------------------------------------
# Download and install
# ---------------------------------------------------------------------------

download_and_install() {
    TARBALL="${BINARY_NAME}-${PLATFORM}.tar.gz"
    RELEASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"

    TMPDIR_INSTALL="$(mktemp -d)"
    trap 'rm -rf "${TMPDIR_INSTALL}"' EXIT

    info "Downloading ${BOLD}${CHECKSUMS_FILE}${RESET}..."
    fetch "${RELEASE_URL}/${CHECKSUMS_FILE}" "${TMPDIR_INSTALL}/${CHECKSUMS_FILE}"

    info "Downloading ${BOLD}${TARBALL}${RESET}..."
    fetch "${RELEASE_URL}/${TARBALL}" "${TMPDIR_INSTALL}/${TARBALL}"

    verify_checksum "${TMPDIR_INSTALL}/${TARBALL}" "${TARBALL}" "${TMPDIR_INSTALL}/${CHECKSUMS_FILE}"
    verify_attestation "${TMPDIR_INSTALL}/${TARBALL}"

    info "Extracting..."
    mkdir -p "${TMPDIR_INSTALL}/extract"
    tar -xzf "${TMPDIR_INSTALL}/${TARBALL}" -C "${TMPDIR_INSTALL}/extract"

    EXTRACTED_BIN="${TMPDIR_INSTALL}/extract/${BINARY_NAME}"
    if [ ! -f "${EXTRACTED_BIN}" ]; then
        error "Could not find ${BINARY_NAME} binary in the downloaded archive."
    fi

    mkdir -p "${INSTALL_DIR}"
    mv "${EXTRACTED_BIN}" "${INSTALL_DIR}/${BINARY_NAME}"
    chmod +x "${INSTALL_DIR}/${BINARY_NAME}"

    success "Installed ${BINARY_NAME} to ${INSTALL_DIR}/${BINARY_NAME}"
}

# ---------------------------------------------------------------------------
# PATH setup (opt-in with --modify-path)
# ---------------------------------------------------------------------------

add_to_path() {
    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*) return ;;
    esac

    SHELL_NAME="$(basename "${SHELL:-/bin/sh}")"
    EXPORT_LINE="export PATH=\"${INSTALL_DIR}:\$PATH\""

    case "${SHELL_NAME}" in
        zsh)  RC_FILE="${HOME}/.zshrc" ;;
        *)    RC_FILE="${HOME}/.bashrc" ;;
    esac

    if [ -f "${RC_FILE}" ] && grep -qF "${INSTALL_DIR}" "${RC_FILE}" 2>/dev/null; then
        info "${RC_FILE} already adds ${INSTALL_DIR} to PATH"
    else
        printf '\n# cortexmem\n%s\n' "${EXPORT_LINE}" >> "${RC_FILE}"
        info "Added cortexmem to PATH in ${RC_FILE}"
    fi

    export PATH="${INSTALL_DIR}:${PATH}"
}

# ---------------------------------------------------------------------------
# Verify
# ---------------------------------------------------------------------------

verify() {
    INSTALLED_VERSION="$("${INSTALL_DIR}/${BINARY_NAME}" --version 2>/dev/null || true)"
    if [ -z "${INSTALLED_VERSION}" ]; then
        warn "Could not verify installation. You may need to restart your shell."
    else
        success "${INSTALLED_VERSION} installed successfully!"
    fi
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

main() {
    parse_args "$@"

    printf "\n${BOLD}cortexmem installer${RESET}\n\n"

    detect_platform
    get_latest_version
    check_existing
    download_and_install
    if [ "${MODIFY_PATH}" = true ]; then
        add_to_path
    fi
    verify

    printf "\n${GREEN}${BOLD}Installation complete!${RESET}\n\n"
    printf "  Run ${BOLD}cortexmem setup${RESET} to configure your agent.\n\n"
    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*) ;;
        *)
            printf "  ${INSTALL_DIR} is not on your PATH. Add it with:\n"
            printf "    export PATH=\"${INSTALL_DIR}:\$PATH\"\n"
            printf "  or re-run the installer with --modify-path.\n\n"
            ;;
    esac
}

if [ "${CORTEXMEM_INSTALL_LIB:-}" != 1 ]; then
    main "$@"
fi

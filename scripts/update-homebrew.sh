#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:?Usage: update-homebrew.sh <version>}"
VERSION="${VERSION#v}"
REPO="pablocalofatti/cortexmem"
SUMS_DIR="$(mktemp -d)"
trap 'rm -rf "${SUMS_DIR}"' EXIT

gh release download "v${VERSION}" --repo "${REPO}" --pattern SHA256SUMS --dir "${SUMS_DIR}"
sha_for() { awk -v name="$1" '$2 == name {print $1}' "${SUMS_DIR}/SHA256SUMS"; }

ARGS=(-f event_type=cortexmem-release -f "client_payload[version]=${VERSION}")
for platform in darwin_arm64 linux_arm64 linux_x64; do
  SHA="$(sha_for "cortexmem-${platform/_/-}.tar.gz")"
  if [ -z "${SHA}" ]; then
    echo "SHA256SUMS has no entry for ${platform}" >&2
    exit 1
  fi
  ARGS+=(-f "client_payload[sha256_${platform}]=${SHA}")
done
DARWIN_X64_SHA="$(sha_for cortexmem-darwin-x64.tar.gz)"
if [ -n "${DARWIN_X64_SHA}" ]; then
  ARGS+=(-f "client_payload[sha256_darwin_x64]=${DARWIN_X64_SHA}")
else
  echo "warning: darwin-x64 archive missing; the tap update omits it" >&2
fi

echo "Triggering homebrew-tap update for v${VERSION}..."
gh api repos/pablocalofatti/homebrew-tap/dispatches "${ARGS[@]}"
echo "Done. Check https://github.com/pablocalofatti/homebrew-tap/actions"

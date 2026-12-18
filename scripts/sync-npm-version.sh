#!/bin/sh
# Sync npm/package.json version from Cargo.toml.
# Usage: sync-npm-version.sh [--check] [--tag vX.Y.Z] [--root DIR]
#   --check  fail instead of writing when versions differ
#   --tag    also require the git tag to match the Cargo.toml version

set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CHECK=false
TAG=""

while [ $# -gt 0 ]; do
    case "$1" in
        --check) CHECK=true ;;
        --tag)   TAG="${2:?--tag needs a value}"; shift ;;
        --root)  ROOT="${2:?--root needs a value}"; shift ;;
        *)       printf 'error: unknown argument %s\n' "$1" >&2; exit 2 ;;
    esac
    shift
done

CARGO_VERSION="$(awk '
    /^\[package\]/ { in_package = 1; next }
    /^\[/          { in_package = 0 }
    in_package && /^version[[:space:]]*=/ {
        gsub(/^version[[:space:]]*=[[:space:]]*"|".*$/, "")
        print
        exit
    }
' "${ROOT}/Cargo.toml")"

if [ -z "${CARGO_VERSION}" ]; then
    printf 'error: could not read [package] version from %s/Cargo.toml\n' "${ROOT}" >&2
    exit 1
fi

if [ -n "${TAG}" ] && [ "${TAG#v}" != "${CARGO_VERSION}" ]; then
    printf 'error: tag %s does not match Cargo.toml version %s\n' "${TAG}" "${CARGO_VERSION}" >&2
    exit 1
fi

PACKAGE_JSON="${ROOT}/npm/package.json"
NPM_VERSION="$(node -p "require(process.argv[1]).version" "${PACKAGE_JSON}")"

if [ "${NPM_VERSION}" = "${CARGO_VERSION}" ]; then
    printf 'npm/package.json version %s matches Cargo.toml\n' "${NPM_VERSION}"
    exit 0
fi

if [ "${CHECK}" = true ]; then
    printf 'error: npm/package.json version %s does not match Cargo.toml version %s\n' "${NPM_VERSION}" "${CARGO_VERSION}" >&2
    exit 1
fi

node -e '
const fs = require("fs");
const [file, version] = process.argv.slice(1);
const pkg = JSON.parse(fs.readFileSync(file, "utf8"));
pkg.version = version;
fs.writeFileSync(file, JSON.stringify(pkg, null, 2) + "\n");
' "${PACKAGE_JSON}" "${CARGO_VERSION}"
printf 'npm/package.json version set to %s\n' "${CARGO_VERSION}"

#!/usr/bin/env bash
# Checks that the release version is the same everywhere it is written, and prints it.
#
#   scripts/check-version.sh            # CI on every PR, and the tag job on main
#   scripts/check-version.sh vX.Y.Z     # release.yml: the tag must match too
#
# Checked: Cargo.toml = Cargo.lock = frontend/package.json = frontend/package-lock.json
# (the page reloads stale tabs by comparing its build version with the server's), a dated
# "## [X.Y.Z] - YYYY-MM-DD" section in CHANGELOG.md, and deploy/min-version (the floor this
# release publishes) not newer than the version itself. Needs bash, awk and node.
set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
	echo "::error file=$1::$2" >&2
	exit 1
}

cargo_version="$(awk -F'"' '/^version = "/ { print $2; exit }' Cargo.toml)"
lock_version="$(awk -F'"' '/^name = "cuemix-web"$/ { found = 1; next } found && /^version = "/ { print $2; exit }' Cargo.lock)"
# shellcheck disable=SC2016 # JavaScript, not shell
pkg_versions="$(node -e '
const fs = require("fs");
const pkg = JSON.parse(fs.readFileSync("frontend/package.json", "utf8"));
const lock = JSON.parse(fs.readFileSync("frontend/package-lock.json", "utf8"));
console.log(`${pkg.version} ${lock.version} ${(lock.packages && lock.packages[""] || {}).version}`);
')"
read -r pkg_version pkg_lock_version pkg_lock_root_version <<<"${pkg_versions}"

if [[ ! "${cargo_version}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
	fail Cargo.toml "version '${cargo_version}' is not X.Y.Z or X.Y.Z-pre"
fi
[[ "${lock_version}" == "${cargo_version}" ]] ||
	fail Cargo.lock "cuemix-web is ${lock_version} in Cargo.lock but ${cargo_version} in Cargo.toml (run scripts/bump-version.sh)"
[[ "${pkg_version}" == "${cargo_version}" ]] ||
	fail frontend/package.json "version ${pkg_version} does not match Cargo.toml ${cargo_version} (run scripts/bump-version.sh)"
[[ "${pkg_lock_version}" == "${cargo_version}" && "${pkg_lock_root_version}" == "${cargo_version}" ]] ||
	fail frontend/package-lock.json "version ${pkg_lock_version}/${pkg_lock_root_version} does not match Cargo.toml ${cargo_version} (run scripts/bump-version.sh)"

if [[ $# -ge 1 && "$1" != "v${cargo_version}" ]]; then
	fail Cargo.toml "tag $1 does not match Cargo.toml version ${cargo_version}"
fi

grep -Eq "^## \[${cargo_version//./\\.}\] - [0-9]{4}-[0-9]{2}-[0-9]{2}\$" CHANGELOG.md ||
	fail CHANGELOG.md "no '## [${cargo_version}] - YYYY-MM-DD' section (run scripts/bump-version.sh)"

floor="$(tr -d '[:space:]' <deploy/min-version)"
core="${cargo_version%%-*}"
if [[ ! "${floor}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
	[[ "$(printf '%s\n%s\n' "${floor}" "${core}" | sort -V | head -n 1)" != "${floor}" ]]; then
	fail deploy/min-version "deploy/min-version (${floor}) must be X.Y.Z and not newer than ${cargo_version}"
fi

echo "${cargo_version}"

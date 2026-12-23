import pathlib
import sys

UPDATER = "deploy/cuemix-update.sh"
COMMON = "deploy/lib/common.sh"
MAJOR = '"${version}" =~ ${major_0} && '
INSTALLED = '( "${installed}" == none || "${installed}" =~ ${major_0} ) && '
NEXT = '''  if [[ "${next}" =~ ${key_format} ]]; then'''
COMMENT = '''[[ "${comment}" == "cuemix-web ${name}" ]]'''

MUTATIONS = {
    "updater-major-check-off": (UPDATER, MAJOR, ""),
    "updater-next-key-ignored": (UPDATER, NEXT, "  if false; then"),
    "updater-prerelease-below-major": (UPDATER, "major_0='^0\\.[0-9]+\\.[0-9]+(-", "major_0='^(0\\.[0-9]+\\.[0-9]+|1\\.0\\.0-rc\\.1)(-"),
    "updater-key-format-off": (UPDATER, NEXT, '''  if [[ -n "${next}" ]]; then'''),
    "updater-comment-check-off": (UPDATER, COMMENT, "true"),
    "updater-floor-any-version": (UPDATER, '"min-version" "${raw}"', '"min-version" "0.0.0"'),
    "updater-one-key-any-version": (UPDATER, 'keys="$(accepted_keys "${version}" "${INSTALLED}" "${MINISIGN_PUBKEY}" "${MINISIGN_PUBKEY_NEXT}")"', 'keys="${MINISIGN_PUBKEY}"'),
    "updater-installed-check-off": (UPDATER, INSTALLED, ""),
    "updater-unreadable-is-none": (UPDATER, '    INSTALLED="unreadable"', '    INSTALLED="none"'),
    "installers-installed-check-off": (COMMON, INSTALLED, ""),
    "installers-unreadable-is-none": (COMMON, "printf 'unreadable'", "printf 'none'"),
    "updater-runs-binary-as-root": (UPDATER, 'unprivileged timeout 10', 'timeout 10'),
    "updater-runuser-not-found": (UPDATER, "PATH=/usr/sbin:/usr/bin:/sbin:/bin runuser", "PATH=/usr/bin:/bin runuser"),
    "installers-run-binary-as-root": (COMMON, 'unprivileged timeout 10', 'timeout 10'),
    "linux-service-binary-not-preferred": (COMMON, '[[ -e "${unit}" ]]', '[[ -e "${unit}" && ! -e "${bin}" ]]'),
    "installers-major-check-off": (COMMON, MAJOR, ""),
    "installers-next-key-ignored": (COMMON, NEXT, "  if false; then"),
    "installers-comment-check-off": (COMMON, COMMENT, "true"),
    "linux-next-key-not-read": ("deploy/linux-setup.sh", 'next="$(key_in_file "${PUBKEY_NEXT_FILE}")"', 'next=""'),
    "proxmox-next-key-not-passed": ("deploy/proxmox-setup.sh", 'CUEMIX_MINISIGN_PUBKEY_NEXT="$(key_in_file "${SCRIPT_DIR}/minisign-next.pub")"', 'CUEMIX_MINISIGN_PUBKEY_NEXT=""'),
    "updater-floor-0.0.0": (UPDATER, 'MIN_VERSION="0.10.1"', 'MIN_VERSION="0.0.0"'),
    "updater-floor-0.7.2": (UPDATER, 'MIN_VERSION="0.10.1"', 'MIN_VERSION="0.7.2"'),
    "updater-floor-not-remembered": (UPDATER, 'atomic_publish "${FLOOR_FILE}" "${FLOOR}"', 'true'),
    "updater-floor-memory-ignored": (UPDATER, '    floor="${raw}"\n  fi\n  printf', '    :\n  fi\n  printf'),
    "updater-floor-memory-lowered": (UPDATER, 'version_at_least "v${raw}" "${known}"', 'version_at_least "v${raw}" "${MIN_VERSION}"'),
    "updater-dry-run-remembers": (UPDATER, ' && "${DRY_RUN}" -eq 0 ]]; then\n      atomic_publish', ' ]]; then\n      DRY_RUN=0 atomic_publish'),
    "updater-downgrades": (UPDATER, '"${current}" != "unreadable" ]] && version_newer "${current}" "${VERSION}"', '"${current}" != "unreadable" ]] && false'),
    "updater-check-offers-older": (UPDATER, '|| version_newer "${VERSION}" "${current}"', '|| [[ "${VERSION}" != "${current}" ]]'),
    "updater-pre-takes-first": (UPDATER, 'if [[ -z "${best}" ]] || version_newer "${tag}" "${best}"; then', 'if [[ -z "${best}" ]]; then'),
    "updater-status-pre-takes-first": (UPDATER, 'if [[ -z "${LATEST_PRE}" ]] || version_newer "${tag}" "${LATEST_PRE}"; then', 'if [[ -z "${LATEST_PRE}" ]]; then'),
    "updater-prerelease-numbers-as-text": (UPDATER, '(( 10#${x} > 10#${y} ))', '[[ "${x}" > "${y}" ]]'),
    "updater-request-extra-tags": (UPDATER, 'if [[ ! "${raw}" =~ ${TAG_RE} ]]; then', 'raw="${raw%%[[:space:]]*}"\n  if [[ ! "${raw}" =~ ${TAG_RE} ]]; then'),
    "updater-request-any-size": (UPDATER, 'if (( ${#raw} > REQUEST_MAX_BYTES )); then', 'if false; then'),
    "updater-request-any-file": (UPDATER, 'if [[ -L "${file}" || ! -f "${file}" ]]; then', 'if false; then'),
    "updater-request-old-tag": (UPDATER, 'if ! tag_pinnable "${raw}"; then', 'if false; then'),
    "updater-request-directory-kept": (UPDATER, 'rm -rf --one-file-system -- "${RUN_REQUEST}"', 'rm -f -- "${RUN_REQUEST}"'),
    "updater-publish-directory-kept": (UPDATER, '  remove_planted_directory "${file}"\n', ''),
    "updater-check-directory-kept": (UPDATER, '    remove_planted_directory "${STATUS_FILE%/*}/update-check-request"\n', ''),
    "updater-umask-inherited": (UPDATER, "umask 022\n", ""),
    "updater-health-on-loopback": (UPDATER, "printf 'http://%s:%s/api/health' \"${host}\"", "printf 'http://%s:%s/api/health' 127.0.0.1"),
    "updater-health-any-host": (UPDATER, '|| ! "${host}" =~ ^', '|| -z "${host}" && ! "${host}" =~ ^'),
    "installers-floor-off": (COMMON, '    floor="${raw}"\n', '    :\n'),
    "installers-prerelease-numbers-as-text": (COMMON, '(( 10#${x} > 10#${y} ))', '[[ "${x}" > "${y}" ]]'),
    "installers-downgrade": (COMMON, '[[ "$1" != none && "$1" != unreadable ]] && version_newer "$1" "$2"', 'false'),
    "linux-floor-not-applied": ("deploy/linux-setup.sh", 'if version_newer "${floor}" "${TAG}"; then', 'if false; then'),
    "linux-umask-inherited": ("deploy/linux-setup.sh", "umask 022\n", ""),
    "proxmox-floor-not-applied": ("deploy/proxmox-setup.sh", 'if version_newer "${floor}" "${TAG}"; then', 'if false; then'),
    "proxmox-umask-inherited": ("deploy/proxmox-setup.sh", "set -euo pipefail\numask 022\n\nSCRIPT", "set -euo pipefail\n\nSCRIPT"),
    "proxmox-source-without-flag": ("deploy/proxmox-setup.sh", '404) die "no release is published yet; re-run with --from-source to build unsigned code from main" ;;', '404) build_from_source; exit 0 ;;'),
    "proxmox-source-flag-ignored": ("deploy/proxmox-setup.sh", 'CUEMIX_FROM_SOURCE="${FROM_SOURCE}"', 'CUEMIX_FROM_SOURCE=0'),
}

if len(sys.argv) == 1:
    print("\n".join(MUTATIONS))
    sys.exit(0)

name, root = sys.argv[1:]
path, old, new = MUTATIONS[name]
file = pathlib.Path(root) / path
text = file.read_text()
if text.count(old) != 1:
    sys.exit(f"mutation {name}: expected 1 match in {path}, found {text.count(old)}")
file.write_text(text.replace(old, new))

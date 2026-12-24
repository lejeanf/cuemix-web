import pathlib
import sys

UPDATER = "deploy/cuemix-update.sh"
COMMON = "deploy/lib/common.sh"
FORMAT = '''  if [[ "${key}" =~ ${key_format} ]]; then'''
COMMENT = '''[[ "${comment}" == "cuemix-web ${name}" ]]'''

MUTATIONS = {
    "updater-key-format-off": (UPDATER, FORMAT, '''  if [[ -n "${key}" ]]; then'''),
    "updater-comment-check-off": (UPDATER, COMMENT, "true"),
    "updater-floor-tag-not-checked": (UPDATER, '"min-version ${tag}"', '"min-version"'),
    "updater-floor-any-tag": (UPDATER, '"min-version ${tag}" "${raw}"', '"min-version v${raw}" "${raw}"'),
    "updater-floor-built-in-lowered": (UPDATER, 'MIN_VERSION="1.0.1"', 'MIN_VERSION="0.7.2"'),
    "updater-runs-binary-as-root": (UPDATER, 'unprivileged timeout 10', 'timeout 10'),
    "updater-runuser-not-found": (UPDATER, "PATH=/usr/sbin:/usr/bin:/sbin:/bin runuser", "PATH=/usr/bin:/bin runuser"),
    "common-key-format-off": (COMMON, FORMAT, '''  if [[ -n "${key}" ]]; then'''),
    "installers-comment-check-off": (COMMON, COMMENT, "true"),
    "linux-key-file-not-read": ("deploy/linux-setup.sh", 'key="$(key_in_file "${PUBKEY_FILE}")"', 'key=""'),
    "proxmox-key-not-passed": ("deploy/proxmox-setup.sh", 'CUEMIX_MINISIGN_PUBKEY="$(release_pubkey)"', 'CUEMIX_MINISIGN_PUBKEY=""'),
    "updater-floor-0.0.0": (UPDATER, 'MIN_VERSION="1.0.1"', 'MIN_VERSION="0.0.0"'),
    "updater-floor-1.0.0": (UPDATER, 'MIN_VERSION="1.0.1"', 'MIN_VERSION="1.0.0"'),
    "installers-floor-file-1.0.0": ("deploy/min-version", "1.0.1", "1.0.0"),
    "updater-floor-not-remembered": (UPDATER, 'atomic_publish "${FLOOR_FILE}" "${FLOOR}"', 'true'),
    "updater-floor-memory-ignored": (UPDATER, '    floor="${raw}"\n  fi\n  printf', '    :\n  fi\n  printf'),
    "updater-floor-memory-lowered": (UPDATER, 'version_at_least "v${raw}" "${known}"', 'version_at_least "v${raw}" "${MIN_VERSION}"'),
    "updater-dry-run-remembers": (UPDATER, ' && "${DRY_RUN}" -eq 0 ]]; then\n      atomic_publish', ' ]]; then\n      DRY_RUN=0 atomic_publish'),
    "updater-downgrades": (UPDATER, '"${newest}" != "unreadable" ]] && version_newer "${newest}" "${VERSION}"', '"${newest}" != "unreadable" ]] && false'),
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
    "linux-older-install-dir-kept": (
        "deploy/linux-setup.sh",
        'if [[ "${present}" == none || "${present}" == unreadable ]] || installed_is_newer "${installed}" "${present}"; then',
        'if [[ ! -x "${INSTALL_DIR}/cuemix-web" ]]; then',
    ),
    "linux-umask-inherited": ("deploy/linux-setup.sh", "umask 022\n", ""),
    "proxmox-floor-not-applied": ("deploy/proxmox-setup.sh", 'if version_newer "${floor}" "${TAG}"; then', 'if false; then'),
    "proxmox-umask-inherited": ("deploy/proxmox-setup.sh", "set -euo pipefail\numask 022\n\nSCRIPT", "set -euo pipefail\n\nSCRIPT"),
    "proxmox-source-without-flag": ("deploy/proxmox-setup.sh", '404) die "no release is published yet; re-run with --from-source to build unsigned code from main" ;;', '404) build_from_source; exit 0 ;;'),
    "updater-publish-follows-planted-link": (UPDATER, ' conv=excl', ''),
    "updater-signature-checked-as-nobody": (UPDATER, 'comment="$(minisign -V', 'comment="$(unprivileged minisign -V'),
    "updater-unreadable-downgrades": (UPDATER, 'newest="$(running_version)"', 'newest="unreadable"'),
    "linux-motu-link-combined": ("deploy/linux-setup.sh", 'if [[ "${MOTU_LINK}" -eq 1 && ( "${UNINSTALL}" -eq 1 || "${REFRESH_UPDATER}" -eq 1 ) ]]; then', 'if false; then'),
    "proxmox-older-binary-kept": ("deploy/proxmox-setup.sh", 'if [[ "${present}" == none || "${present}" == unreadable ]] || installed_is_newer "${installed}" "${present}"; then', 'if [[ ! -x "${BIN}" ]]; then'),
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

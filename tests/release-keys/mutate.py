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

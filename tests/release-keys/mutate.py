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
    "updater-floor-built-in-lowered": (UPDATER, 'MIN_VERSION="1.0.0"', 'MIN_VERSION="0.7.2"'),
    "updater-runs-binary-as-root": (UPDATER, 'unprivileged timeout 10', 'timeout 10'),
    "updater-runuser-not-found": (UPDATER, "PATH=/usr/sbin:/usr/bin:/sbin:/bin runuser", "PATH=/usr/bin:/bin runuser"),
    "common-key-format-off": (COMMON, FORMAT, '''  if [[ -n "${key}" ]]; then'''),
    "installers-comment-check-off": (COMMON, COMMENT, "true"),
    "linux-key-file-not-read": ("deploy/linux-setup.sh", 'key="$(key_in_file "${PUBKEY_FILE}")"', 'key=""'),
    "proxmox-key-not-passed": ("deploy/proxmox-setup.sh", 'CUEMIX_MINISIGN_PUBKEY="$(release_pubkey)"', 'CUEMIX_MINISIGN_PUBKEY=""'),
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

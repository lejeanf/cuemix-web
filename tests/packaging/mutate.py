import pathlib
import sys

SAVED = "the preset is saved"
ACTIVE = "the service is active"

MUTATIONS = {
    "docker-state-owned-by-root": (
        "docker",
        SAVED,
        "deploy/Dockerfile",
        "COPY --chown=65532:65532 deploy/docker-state/ /var/lib/cuemix-web/\n",
        "",
    ),
    "docker-no-data-volume": (
        "docker",
        "the preset survives a restart",
        "deploy/docker-compose.yml",
        "      - cuemix-data:/var/lib/cuemix-web\n",
        "",
    ),
    "deb-binary-only": (
        "deb",
        ACTIVE,
        "Cargo.toml",
        'maintainer-scripts = "deploy/deb"\n',
        "",
    ),
    "deb-state-owned-by-root": (
        "deb",
        SAVED,
        "deploy/deb/postinst",
        "install -d -m 0750 -o cuemix -g cuemix /var/lib/cuemix-web",
        "install -d -m 0755 /var/lib/cuemix-web",
    ),
    "deb-helper-sets-no-address": (
        "deb",
        "the MOTU link gets its address",
        "deploy/motu-linklocal.sh",
        'ip addr replace "@ADDR@" dev "$IF"\n',
        "",
    ),
    "deb-nm-takes-the-link": (
        "deb",
        "NetworkManager leaves the MOTU link alone",
        "deploy/99-motu-mk5.rules.template",
        'ENV{NM_UNMANAGED}="1"',
        'ENV{NM_UNMANAGED}="0"',
    ),
    "deb-nm-takes-every-link": (
        "deb",
        "no NetworkManager setting takes every cdc_ether device",
        "deploy/deb/postinst",
        "systemctl enable cuemix-web.service\n",
        "mkdir -p /etc/NetworkManager/conf.d\n"
        "printf 'unmanaged-devices=driver:cdc_ether\\n' >/etc/NetworkManager/conf.d/all.conf\n"
        "systemctl enable cuemix-web.service\n",
    ),
    "deb-held-package-overwritten": (
        "deb",
        "linux-setup.sh refuses a held .deb install",
        "deploy/linux-setup.sh",
        '!= *" ok installed" ]]',
        '!= "install ok installed" ]]',
    ),
    "deb-cleanup-stops-at-a-directory": (
        "deb",
        "dpkg installs over a planted request directory",
        "deploy/deb/postinst",
        "rm -rf --one-file-system -- /var/lib/cuemix-web/update-status.json",
        "rm -f /var/lib/cuemix-web/update-status.json",
    ),
    "linux-old-nm-setting-kept": (
        "linux",
        "an earlier NetworkManager exception is removed",
        "deploy/linux-setup.sh",
        'run rm -f -- "${OLD_NM_CONF}"',
        ':',
    ),
    "linux-publish-across-mounts": (
        "linux",
        "the status file is renamed into place",
        "deploy/cuemix-update.sh",
        'tmp="${dest_dir}/.publish.$$.${RANDOM}${RANDOM}"',
        'tmp="${PRIVATE_DIR}/publish.$$.${RANDOM}${RANDOM}"',
    ),
    "linux-state-owned-by-root": (
        "linux",
        SAVED,
        "deploy/linux-setup.sh",
        'run install -d -m 0750 -o "${SERVICE_USER}" -g "${SERVICE_USER}" -- "${STATE_DIR}"',
        'run install -d -m 0755 -- "${STATE_DIR}"',
    ),
    "linux-install-request-path-differs": (
        "linux",
        "the install request is picked up",
        "deploy/systemd/cuemix-update-request.path",
        "PathExists=/var/lib/cuemix-web/update-request\n",
        "PathExists=/var/lib/cuemix-web/install-request\n",
    ),
    "linux-check-request-path-differs": (
        "linux",
        "the check request is picked up",
        "deploy/systemd/cuemix-update-check-request.path",
        "PathExists=/var/lib/cuemix-web/update-check-request\n",
        "PathExists=/var/lib/cuemix-web/check-request\n",
    ),
    "linux-deb-over-setup-install": (
        "linux",
        "the .deb refuses a setup-script install",
        "deploy/deb/preinst",
        "  exit 1\n",
        "",
    ),
    "proxmox-state-owned-by-root": (
        "proxmox",
        SAVED,
        "deploy/proxmox-setup.sh",
        'install -d -o cuemix -g cuemix -m 0750 "${STATE_DIR}"',
        'install -d -m 0755 "${STATE_DIR}"',
    ),
    "proxmox-service-not-enabled": (
        "proxmox",
        "the service is enabled",
        "deploy/proxmox-setup.sh",
        "systemctl enable cuemix-web\n",
        "",
    ),
}

def main():
    if sys.argv[1] == "--list":
        for name, (variant, expected, *_) in MUTATIONS.items():
            if variant == sys.argv[2]:
                print(f"{name}\t{expected}")
        return
    name, root = sys.argv[1:]
    _, _, path, old, new = MUTATIONS[name]
    file = pathlib.Path(root) / path
    text = file.read_text()
    if text.count(old) != 1:
        sys.exit(f"mutation {name}: expected 1 match in {path}, found {text.count(old)}")
    file.write_text(text.replace(old, new))

main()

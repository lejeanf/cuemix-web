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

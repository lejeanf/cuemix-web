#!/usr/bin/env bash
set -uo pipefail

[[ -f /.dockerenv ]] || { echo "runs only inside the test machine (tests/packaging/run.sh)" >&2; exit 2; }

VARIANT="$1"
TAG="$2"
TREE=/smoke/tree
ASSETS=/smoke/assets
STATE=/var/lib/cuemix-web
SMOKE=(python3 /smoke/tree/tests/packaging/smoke.py)
CHECKS=0
FAILS=0
OUT=""

check() {
  local label="$1"
  shift
  CHECKS=$((CHECKS + 1))
  if OUT="$("$@" 2>&1)"; then
    printf 'ok    %s\n' "${label}"
  else
    FAILS=$((FAILS + 1))
    printf 'FAIL  %s\n' "${label}"
    printf '%s\n' "${OUT}" | tail -n 15 | sed 's/^/      | /'
  fi
}

eventually() {
  local _
  for _ in $(seq 1 60); do
    "$@" >/dev/null 2>&1 && return 0
    sleep 0.5
  done
  "$@"
}

refused_with() {
  local text="$1" out=""
  shift
  if out="$("$@" 2>&1)"; then
    printf 'succeeded:\n%s\n' "${out}"
    return 1
  fi
  grep -qF -- "${text}" <<<"${out}" || { printf '%s\n' "${out}"; return 1; }
}

publish() {
  local dir="/srv/github/download/${TAG}" file=""
  mkdir -p "${dir}" /run/smoke
  cp "${ASSETS}"/* "${dir}/"
  minisign -G -f -W -p /run/smoke/key.pub -s /run/smoke/key >/dev/null </dev/null || exit 2
  for file in "${dir}"/*.tar.gz "${dir}"/*.deb; do
    (cd "${dir}" && sha256sum "${file##*/}" >"${file}.sha256")
    minisign -S -s /run/smoke/key -m "${file}" -t "cuemix-web ${file##*/}" >/dev/null || exit 2
  done
  cp /run/smoke/key.pub "${TREE}/deploy/minisign.pub"
  sed -i "s|^MINISIGN_PUBKEY=.*|MINISIGN_PUBKEY=\"$(sed -n 2p /run/smoke/key.pub)\"|" "${TREE}/deploy/cuemix-update.sh"
  printf '%s\n' "${TAG}" >/srv/github/latest
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj /CN=smoke \
    -addext "subjectAltName=DNS:api.github.com,DNS:github.com" \
    -keyout /run/smoke/tls.key -out /usr/local/share/ca-certificates/smoke.crt 2>/dev/null || exit 2
  update-ca-certificates >/dev/null || exit 2
  printf '127.0.0.1 api.github.com github.com\n' >>/etc/hosts
  systemd-run --quiet --unit=smoke-github python3 "${TREE}/tests/release-keys/fake-github.py" \
    /usr/local/share/ca-certificates/smoke.crt /run/smoke/tls.key 127.0.0.1 18080 || exit 2
  eventually curl -fsS "https://api.github.com/repos/lejeanf/cuemix-web/releases/latest" >/dev/null || exit 2
}

link_gets_address() {
  local helper="$1"
  ip link show smoke0 >/dev/null 2>&1 || ip link add smoke0 type dummy || return 1
  ip addr flush dev smoke0
  "${helper}" smoke0 && ip -4 -o addr show dev smoke0 | grep -F '169.254.254.1/16'
}

rule_runs() {
  local rule="$1" helper="$2"
  grep -F "RUN+=\"${helper} \$name\"" "${rule}" && [[ -x "${helper}" ]]
}

runs_as_cuemix() {
  local pid=""
  pid="$(systemctl show -p MainPID --value cuemix-web)"
  [[ "$(stat -c %U "/proc/${pid}")" == cuemix ]]
}

nm_unmanaged() {
  local link="$1" vendor="$2"
  ip link show "${link}" >/dev/null 2>&1 || ip link add "${link}" type dummy || return 1
  printf 'SUBSYSTEM=="net", KERNEL=="%s", ENV{ID_VENDOR_ID}="%s", ENV{ID_USB_DRIVER}="cdc_ether"\n' \
    "${link}" "${vendor}" >/etc/udev/rules.d/90-smoke.rules
  udevadm control --reload-rules 2>/dev/null || true
  local out=""
  out="$(udevadm test "/sys/class/net/${link}" 2>&1)" || { printf '%s\n' "${out}"; return 1; }
  rm -f -- /etc/udev/rules.d/90-smoke.rules
  grep -qx 'NM_UNMANAGED=1' <<<"${out}"
}

network_manager_checks() {
  check "NetworkManager leaves the MOTU link alone" nm_unmanaged smoke0 07fd
  check "NetworkManager keeps other USB network devices" bash -c "$(declare -f nm_unmanaged); ! nm_unmanaged smoke1 0bda"
  check "no NetworkManager setting takes every cdc_ether device" \
    bash -c '! grep -rqs driver:cdc_ether /etc/NetworkManager /usr/lib/NetworkManager'
}

watch_state() {
  systemd-run --quiet --unit=smoke-watch --property=StandardOutput=file:/run/smoke/renames \
    python3 "${TREE}/tests/packaging/smoke.py" watch "${STATE}" || exit 2
  eventually grep -qx ready /run/smoke/renames || exit 2
}

renamed_into_place() {
  eventually grep -qx "moved $1" /run/smoke/renames || { cat /run/smoke/renames; return 1; }
  if grep -qx "created $1" /run/smoke/renames; then
    cat /run/smoke/renames
    return 1
  fi
}

service_checks() {
  check "the service is active" eventually systemctl is-active cuemix-web
  check "the service is enabled" systemctl is-enabled cuemix-web
  check "the service runs as cuemix" eventually runs_as_cuemix
  check "the preset is saved" "${SMOKE[@]}" save smoke
  check "the service restarts" systemctl restart cuemix-web
  check "the preset survives a restart" "${SMOKE[@]}" has smoke
  check "the preset is a file in the state directory" test -s "${STATE}/presets/smoke.json"
}

variant_linux() {
  publish
  check "--motu-link installs the link setup alone" "${TREE}/deploy/linux-setup.sh" --motu-link
  check "--motu-link installs no service" test ! -e /etc/systemd/system/cuemix-web.service
  check "the udev rule runs the helper" rule_runs /etc/udev/rules.d/99-motu-mk5.rules /usr/local/sbin/cuemix-motu-linklocal
  check "the MOTU link gets its address" link_gets_address /usr/local/sbin/cuemix-motu-linklocal
  mkdir -p /etc/NetworkManager/conf.d
  printf '[keyfile]\nunmanaged-devices=driver:cdc_ether\n' >/etc/NetworkManager/conf.d/99-cuemix-motu.conf
  check "linux-setup.sh installs" "${TREE}/deploy/linux-setup.sh"
  check "an earlier NetworkManager exception is removed" test ! -e /etc/NetworkManager/conf.d/99-cuemix-motu.conf
  network_manager_checks
  service_checks
  watch_state
  check "the web UI's check request is made" "${SMOKE[@]}" check-now
  check "the check request is picked up" eventually test ! -e "${STATE}/update-check-request"
  check "the web UI's install request is made" "${SMOKE[@]}" install
  check "the install request is picked up" eventually grep -q "^0 " "${STATE}/update-result"
  check "the result file is renamed into place" renamed_into_place update-result
  check "the status file is renamed into place" renamed_into_place update-status.json
  check "the .deb refuses a setup-script install" refused_with "already installed by deploy/linux-setup.sh" dpkg -i "${ASSETS}"/*.deb
}

variant_deb() {
  check "the .deb installs" dpkg -i "${ASSETS}"/*.deb
  service_checks
  check "the udev rule runs the helper" rule_runs /usr/lib/udev/rules.d/99-motu-mk5.rules /usr/lib/cuemix-web/motu-linklocal
  check "the MOTU link gets its address" link_gets_address /usr/lib/cuemix-web/motu-linklocal
  check "the web UI offers no update" "${SMOKE[@]}" no-updates
  check "linux-setup.sh refuses a .deb install" refused_with "installed from the .deb" "${TREE}/deploy/linux-setup.sh"
  network_manager_checks
  apt-mark hold cuemix-web >/dev/null
  check "linux-setup.sh refuses a held .deb install" refused_with "installed from the .deb" "${TREE}/deploy/linux-setup.sh" --dry-run
  apt-mark unhold cuemix-web >/dev/null
  check "dpkg installs over it" dpkg -i "${ASSETS}"/*.deb
  mkdir -p "${STATE}/update-request/inner"
  check "dpkg installs over a planted request directory" dpkg -i "${ASSETS}"/*.deb
  check "the planted request directory is gone" test ! -e "${STATE}/update-request"
  check "the preset survives a dpkg update" "${SMOKE[@]}" has smoke
  check "dpkg removes it" dpkg -r cuemix-web
  check "the service stops with the package" bash -c '! systemctl is-active cuemix-web'
  check "the preset file is kept" test -s "${STATE}/presets/smoke.json"
}

variant_proxmox() {
  publish
  export PATH="${TREE}/tests/packaging/stubs:${PATH}"
  ip link add vmbr0 type bridge || exit 2
  mkdir -p /etc/network/interfaces.d
  printf 'source /etc/network/interfaces.d/*\n' >/etc/network/interfaces
  cat >"${TREE}/deploy/proxmox.env" <<'ENV'
CTID=160
HOSTNAME="cuemix-web"
STORAGE="local-lvm"
WAN_BRIDGE="vmbr0"
WAN_IP="192.0.2.44/24"
WAN_GW="192.0.2.1"
MOTU_BRIDGE="vmbr2"
MOTU_IP="169.254.254.1/16"
ENV
  check "proxmox-setup.sh installs" "${TREE}/deploy/proxmox-setup.sh"
  service_checks
  check "proxmox-setup.sh --update succeeds" "${TREE}/deploy/proxmox-setup.sh" --update --ctid 160
  check "the preset survives an update" "${SMOKE[@]}" has smoke
}

"variant_${VARIANT}"
printf 'packaging %s: %s checks, %s failed\n' "${VARIANT}" "${CHECKS}" "${FAILS}"
[[ "${CHECKS}" -gt 0 && "${FAILS}" -eq 0 ]]

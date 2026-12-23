#!/usr/bin/env bash
set -uo pipefail

[[ -f /.dockerenv ]] || { echo "runs only inside the test container (tests/release-keys/run.sh)" >&2; exit 2; }

MUTATION="$1"
shift
TARGET="$(uname -m)-unknown-linux-musl"
BIN=/usr/local/bin/cuemix-web
HELPER=/usr/local/sbin/cuemix-update
KEYS=/run/keys
DOWNLOADS=/srv/github/download
CHECKS=0
FAILS=0
OUT=""
RC=0

ok() { CHECKS=$((CHECKS + 1)); printf 'ok    %s\n' "$1"; }
bad() {
  CHECKS=$((CHECKS + 1))
  FAILS=$((FAILS + 1))
  printf 'FAIL  %s\n' "$1"
  printf '%s\n' "${OUT}" | sed 's/^/      | /' | tail -n 8
}
expect() { if [[ "$2" == "$3" ]]; then ok "$1"; else bad "$1 (expected '$3', got '$2')"; fi; }
installed() {
  local version=""
  [[ -e "${BIN}" ]] || { echo none; return; }
  version="$("${BIN}" --version 2>/dev/null | sed 's/^cuemix-web //')"
  echo "${version:-unreadable}"
}
attempt() { OUT="$("$@" 2>&1)"; RC=$?; }
expect_installed() { expect "$1" "${RC}/$(installed)" "0/$2"; }
expect_refused() {
  if [[ "${RC}" -ne 0 && "$(installed)" == "$2" && "${OUT}" == *"signature check failed"* ]]; then
    ok "$1"
  else
    bad "$1 (expected a signature refusal keeping '$2', got exit ${RC}, '$(installed)')"
  fi
}
expect_nothing() {
  if [[ "${RC}" -ne 0 && "$(installed)" == "$2" ]]; then
    ok "$1"
  else
    bad "$1 (expected a refusal keeping '$2', got exit ${RC}, '$(installed)')"
  fi
}

make_key() {
  minisign -G -f -W -p "${KEYS}/$1.pub" -s "${KEYS}/$1.key" >/dev/null 2>&1 </dev/null \
    || { echo "cannot make a throwaway key" >&2; exit 2; }
}
public_key() { sed -n 2p "${KEYS}/$1.pub"; }
sign() { minisign -S -s "${KEYS}/$1.key" -m "$2" -t "$3" >/dev/null 2>&1 || { echo "cannot sign $2" >&2; exit 2; }; }

release() {
  local tag="$1" key="$2" comment="${3:-}" marker="${4:-}" reports="${5:-${1#v}}" dir="${DOWNLOADS}/$1" work="" file=""
  work="$(mktemp -d)"
  mkdir -p "${dir}" "${work}/deb/DEBIAN" "${work}/deb/usr/bin"
  printf '#!/bin/sh\necho "cuemix-web %s"\n%s\n' "${reports}" "${marker:+# ${marker}}" >"${work}/cuemix-web"
  chmod 0755 "${work}/cuemix-web"
  cp "${work}/cuemix-web" "${work}/deb/usr/bin/"
  printf 'Package: cuemix-web\nVersion: 1\nArchitecture: all\nMaintainer: test\nDescription: test\n' >"${work}/deb/DEBIAN/control"
  tar -czf "${dir}/cuemix-web-${tag}-${TARGET}.tar.gz" -C "${work}" cuemix-web
  dpkg-deb --build "${work}/deb" "${dir}/cuemix-web-${tag}-${TARGET}.deb" >/dev/null
  for file in "cuemix-web-${tag}-${TARGET}.tar.gz" "cuemix-web-${tag}-${TARGET}.deb"; do
    (cd "${dir}" && sha256sum "${file}" >"${file}.sha256")
    sign "${key}" "${dir}/${file}" "${comment:-cuemix-web ${file}}"
  done
  rm -rf -- "${work:?}"
}

latest() {
  local tag="$1" floor="${2:-}" key="${3:-}" comment="${4:-cuemix-web min-version $1}"
  printf '%s\n' "${tag}" >/srv/github/latest
  rm -f -- "${DOWNLOADS:?}/${tag:?}/min-version" "${DOWNLOADS:?}/${tag:?}/min-version.minisig"
  if [[ -n "${floor}" ]]; then
    printf '%s\n' "${floor}" >"${DOWNLOADS}/${tag}/min-version"
    sign "${key}" "${DOWNLOADS}/${tag}/min-version" "${comment}"
  fi
}

checkout() {
  local name="$1" key="${2:-new}" dir="/run/checkout/$1"
  rm -rf -- "/run/checkout/${name:?}"
  mkdir -p "${dir}"
  cp -r /repo/deploy /repo/scripts /repo/config.example.toml "${dir}/"
  rm -f -- "/run/checkout/${name:?}/deploy/linux-setup.env" "/run/checkout/${name:?}/deploy/proxmox.env"
  if [[ -n "${MUTATION}" ]]; then
    python3 /repo/tests/release-keys/mutate.py "${MUTATION}" "${dir}" || exit 2
  fi
  if [[ -f "${KEYS}/${key}.pub" ]]; then
    cp "${KEYS}/${key}.pub" "${dir}/deploy/minisign.pub"
    sed -i "s|^MINISIGN_PUBKEY=.*|MINISIGN_PUBKEY=\"$(public_key "${key}")\"|" "${dir}/deploy/cuemix-update.sh"
  else
    printf 'untrusted comment: test\n%s\n' "${key}" >"${dir}/deploy/minisign.pub"
    sed -i "s|^MINISIGN_PUBKEY=.*|MINISIGN_PUBKEY=\"${key}\"|" "${dir}/deploy/cuemix-update.sh"
  fi
}

host() {
  local version="$1" helper="$2"
  rm -f -- /usr/local/bin/cuemix-web /usr/local/bin/cuemix-web.prev /usr/local/sbin/cuemix-update
  mkdir -p /usr/local/sbin /var/lib/cuemix-web
  if [[ "${version}" == unreadable ]]; then
    printf '#!/bin/sh\nexit 1\n' >"${BIN}"
  else
    printf '#!/bin/sh\necho "cuemix-web %s"\n' "${version}" >"${BIN}"
  fi
  chmod 0755 "${BIN}"
  [[ -z "${helper}" ]] || install -m 0755 "${helper}" "${HELPER}"
  systemctl restart cuemix-web
}

setup() {
  mkdir -p "${KEYS}" "${DOWNLOADS}" /run/tls
  chmod 0700 "${KEYS}"
  make_key old
  make_key new
  make_key stranger
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj /CN=test \
    -addext "subjectAltName=DNS:api.github.com,DNS:github.com" \
    -keyout /run/tls/key.pem -out /run/tls/cert.pem 2>/dev/null
  export CURL_CA_BUNDLE=/run/tls/cert.pem
  printf '127.0.0.1 api.github.com github.com\n' >>/etc/hosts
  python3 /opt/fake-github.py /run/tls/cert.pem /run/tls/key.pem &
  SERVER=$!
  trap 'kill "${SERVER}" 2>/dev/null; rm -rf -- /run/keys' EXIT
  export PATH="/opt/stubs:${PATH}"
  release v0.11.1 old
  release v0.99.0 old
  release v0.99.1 new
  release v1.0.0 new
  release v1.0.0-rc.1 old
  release v1.0.1 new
  release v1.0.1-rc.1 new
  release v1.0.2 old
  release v1.0.3 stranger
  release v1.1.0 old
  release v2.0.0 old
  latest v1.0.0
  for _ in $(seq 1 50); do
    curl -fsS https://api.github.com/repos/lejeanf/cuemix-web/releases/latest >/dev/null 2>&1 && break
    sleep 0.1
  done
  checkout current
  CURRENT=/run/checkout/current/deploy/cuemix-update.sh
  checkout stale old
  STALE=/run/checkout/stale/deploy/cuemix-update.sh
}

rule() {
  local file="$1" key="$2" expected="$3" keys=""
  keys="$(bash -c 'source <(sed -n "/^accepted_keys() {\$/,/^}\$/p" "$1"); accepted_keys "$2"' _ \
    "/run/checkout/current/deploy/${file}" "${key}" 2>&1 | tr '\n' ' ')"
  expect "${file}: key '${key:0:6}' (${#key} chars)" "${keys% }" "${expected}"
}

group_rules() {
  local file="" value="" new=""
  new="$(public_key new)"
  for file in cuemix-update.sh lib/common.sh; do
    rule "${file}" "${new}" "${new}"
    rule "${file}" "$(public_key old)" "$(public_key old)"
    for value in "" "${new:0:55}" "${new}A" "ED${new:2}" RW "${new:0:20} ${new:21}" "not a key" $'\n'"${new}"; do
      rule "${file}" "${value}" ""
    done
  done
}

update_to() { attempt "${HELPER}" --version "$1"; }

group_updater() {
  local tag=""
  host 1.0.0 "${CURRENT}"
  latest v1.0.1
  attempt "${HELPER}"
  expect_installed "the newest release, signed by the release key, installs" 1.0.1
  latest v1.0.0

  for tag in v1.0.2 v1.1.0 v2.0.0; do
    host 1.0.0 "${CURRENT}"
    update_to "${tag}"
    expect_refused "${tag} signed by the earlier key" 1.0.0
  done
  host 1.0.0 "${CURRENT}"
  update_to v1.0.3
  expect_refused "v1.0.3 signed by an unknown key" 1.0.0

  host 1.0.0 "${CURRENT}"
  update_to v1.0.1-rc.1
  expect_installed "a pre-release signed by the release key installs" 1.0.1-rc.1

  for tag in v0.99.1 v0.99.0 v0.11.1 v1.0.0-rc.1; do
    host 1.0.1 "${CURRENT}"
    update_to "${tag}"
    expect "${tag} is below the built-in floor 1.0.0" "${RC}/$(installed)" 2/1.0.1
    attempt "${HELPER}" --version "${tag}" --force
    if [[ "${tag}" == v0.99.1 ]]; then
      expect_installed "${tag} signed by the release key, below the floor, with --force" 0.99.1
    else
      expect_refused "${tag} signed by the earlier key, with --force" 1.0.1
    fi
  done

  host 1.0.0 "${CURRENT}"
  printf 'v1.0.2\n' >/var/lib/cuemix-web/update-request
  attempt "${HELPER}" --run-request /var/lib/cuemix-web/update-request --result-file /var/lib/cuemix-web/update-result
  expect "web request for 1.0.2 signed by the earlier key" \
    "$(cut -d' ' -f1,3 /var/lib/cuemix-web/update-result)/$(installed)" "1 v1.0.2/1.0.0"

  host 1.0.0 "${CURRENT}"
  attempt env MINISIGN_PUBKEY="$(public_key stranger)" MINISIGN_PUBKEY_NEXT="$(public_key stranger)" "${HELPER}" --version v1.0.3
  expect_refused "keys from the environment are not used" 1.0.0
}

group_comments() {
  local archive=""
  release v1.1.1 new "cuemix-web cuemix-web-v1.1.2-${TARGET}.tar.gz"
  host 1.0.0 "${CURRENT}"
  update_to v1.1.1
  expect_refused "tag 1.1.1, trusted comment 1.1.2" 1.0.0

  release v1.1.3 new "cuemix-web cuemix-web-v1.0.1-${TARGET}.tar.gz" "" 1.0.1
  host 1.0.0 "${CURRENT}"
  update_to v1.1.3
  expect_refused "1.0.1 published under the tag 1.1.3" 1.0.0

  release v1.1.4 new "cuemix-web min-version"
  host 1.0.0 "${CURRENT}"
  update_to v1.1.4
  expect_refused "a release signed with the min-version comment" 1.0.0

  release v1.1.5 new "" "" 1.0.1
  host 1.0.0 "${CURRENT}"
  update_to v1.1.5
  expect "a 1.0.1 binary signed as 1.1.5" "${RC}/$(installed)" 1/1.0.0

  release v1.1.6 new
  archive="${DOWNLOADS:?}/v1.1.6/cuemix-web-v1.1.6-${TARGET:?}"
  rm -f -- "${archive:?}.tar.gz.minisig" "${archive:?}.deb.minisig"
  host 1.0.0 "${CURRENT}"
  update_to v1.1.6
  expect "unsigned release" "${RC}/$(installed)" 1/1.0.0
}

uid_probe() {
  # shellcheck disable=SC2016
  printf '#!/bin/sh\n[ "$(id -u)" != 0 ] || : >/run/ran-as-root\necho "cuemix-web 1.0.0"\n' >"${BIN}"
  rm -f -- /run/ran-as-root
}

expect_unprivileged() {
  local ran_as=unprivileged
  [[ ! -e /run/ran-as-root ]] || ran_as=root
  if [[ "${OUT}" == *"(installed: 1.0.0)"* && "${ran_as}" == unprivileged ]]; then
    ok "$1"
  else
    bad "$1 (expected an unprivileged run that reads 1.0.0, ran as ${ran_as})"
  fi
}

few_tools() {
  local tool=""
  rm -rf -- /run/few-tools
  mkdir -p /run/few-tools
  for tool in id env sed timeout "$@"; do ln -s "$(command -v "${tool}")" "/run/few-tools/${tool}"; done
}

uid_with() {
  few_tools "$@"
  # shellcheck disable=SC2016
  /usr/bin/env PATH=/run/few-tools /bin/bash -c '
    source <(sed -n "/^CHECK_[UG]ID=/p; /^unprivileged() {\$/,/^}\$/p" "$1")
    unprivileged id -u || echo "exit $?"' _ /run/checkout/current/deploy/cuemix-update.sh 2>&1
}

group_installed() {
  host 1.0.0 "${CURRENT}"
  uid_probe
  update_to v1.0.2
  expect_unprivileged "the updater reads the installed version without root"
  expect "setpriv drops root" "$(uid_with setpriv)" 65534
  expect "runuser drops root" "$(uid_with runuser)" 65534
  expect "no tool to drop root, nothing runs" "$(uid_with)" "exit 126"

  host unreadable "${CURRENT}"
  printf 'kept\n' >"${BIN}.prev"
  update_to v1.0.1
  expect_installed "installed version unreadable, 1.0.1 signed by the release key" 1.0.1
  expect "a binary that does not run never replaces the previous one" "$(cat "${BIN}.prev")" kept

  host 1.0.0 "${CURRENT}"
  rm -f -- /usr/local/bin/cuemix-web
  update_to v1.0.1
  expect "no installed binary: the updater installs nothing" "${RC}/$(installed)" 1/none
}

floor_case() {
  local label="$1" floor="$2" key="$3" comment="$4" expected="$5"
  if [[ -n "${comment}" ]]; then
    latest v1.0.1 "${floor}" "${key}" "${comment}"
  else
    latest v1.0.1 "${floor}" "${key}"
  fi
  host 1.0.1 "${CURRENT}"
  update_to v1.0.0
  expect "${label}" "${RC}/$(installed)" "${expected}"
}

group_floor() {
  floor_case "min-version 1.0.1 signed for the newest tag raises the floor" 1.0.1 new "" 2/1.0.1
  floor_case "min-version signed without a tag (the 0.x form) is ignored" 1.0.1 new "cuemix-web min-version" 0/1.0.0
  floor_case "min-version signed for another tag is ignored" 1.0.1 new "cuemix-web min-version v1.0.0" 0/1.0.0
  floor_case "min-version signed for a longer tag is ignored" 1.0.1 new "cuemix-web min-version v1.0.1-rc.1" 0/1.0.0
  floor_case "min-version signed by the earlier key is ignored" 1.0.1 old "" 0/1.0.0
  floor_case "min-version signed by an unknown key is ignored" 1.0.1 stranger "" 0/1.0.0
  floor_case "min-version 1.0.1-rc.1 is malformed and ignored" 1.0.1-rc.1 new "" 0/1.0.0
  latest v1.0.2 1.0.1 new "cuemix-web min-version v1.0.1"
  host 1.0.1 "${CURRENT}"
  update_to v1.0.0
  expect "the floor file of 1.0.1, served as the newest release 1.0.2, is ignored" "${RC}/$(installed)" 0/1.0.0
  latest v1.0.1
  host 1.0.1 "${CURRENT}"
  update_to v1.0.0
  expect "no min-version: the built-in floor 1.0.0" "${RC}/$(installed)" 0/1.0.0
  latest v1.0.1 0.1.0 new
  host 1.0.1 "${CURRENT}"
  update_to v0.99.1
  expect "min-version 0.1.0 never lowers the built-in floor" "${RC}/$(installed)" 2/1.0.1
}

same_helper() { cmp -s "${CURRENT}" "${HELPER}" && echo same; }

group_refresh() {
  latest v1.0.1
  host 1.0.0 "${STALE}"
  attempt "${HELPER}"
  expect_refused "an updater that pins another key refuses 1.0.1" 1.0.0
  attempt /run/checkout/current/deploy/linux-setup.sh --refresh-updater
  expect "linux-setup.sh --refresh-updater installs the current updater" "${RC}/$(same_helper)" 0/same
  attempt "${HELPER}"
  expect_installed "the refreshed updater installs 1.0.1" 1.0.1

  host 1.0.0 "${STALE}"
  attempt "${HELPER}"
  expect_refused "on Proxmox: an updater that pins another key refuses 1.0.1" 1.0.0
  attempt /run/checkout/current/deploy/proxmox-setup.sh --update --ctid 100
  expect_installed "on Proxmox: proxmox-setup.sh --update installs 1.0.1" 1.0.1
  expect "on Proxmox: the container holds the current updater" "$(same_helper)" same
}

group_rollback() {
  release v1.0.4 new "" UNHEALTHY
  host 1.0.0 "${CURRENT}"
  update_to v1.0.4
  expect "1.0.4 fails its health check and is rolled back" "${RC}/$(installed)" 5/1.0.0
  host 1.0.0 "${CURRENT}"
  update_to v1.0.1
  expect_installed "1.0.1 installed" 1.0.1
  kill "${SERVER}"
  python3 /opt/fake-github.py --health-only &
  SERVER=$!
  sleep 1
  attempt "${HELPER}" --rollback
  expect_installed "manual rollback from 1.0.1 with GitHub unreachable" 1.0.0
}

fresh() {
  latest "$2"
  rm -f -- /usr/local/bin/cuemix-web /usr/local/bin/cuemix-web.prev /etc/systemd/system/cuemix-web.service
  attempt "$1"
}

over() {
  latest "$3"
  host "$2" ""
  attempt "$1"
}

installs() {
  local install="$1" tag=""
  release v1.1.1 new "cuemix-web cuemix-web-v1.1.2-${TARGET}.tar.gz"
  checkout fresh
  fresh "${install}" v1.0.0
  expect_installed "${install}: 1.0.0 signed by the release key" 1.0.0
  for tag in v1.0.2 v1.0.0-rc.1 v0.99.0 v0.11.1; do
    fresh "${install}" "${tag}"
    expect_refused "${install}: ${tag} signed by the earlier key" none
  done
  fresh "${install}" v1.0.3
  expect_refused "${install}: 1.0.3 signed by an unknown key" none
  fresh "${install}" v1.1.1
  expect_refused "${install}: tag 1.1.1, trusted comment 1.1.2" none
  over "${install}" 0.11.0 v1.0.1
  expect_installed "${install} over 0.11.0: 1.0.1 signed by the release key" 1.0.1
  over "${install}" 0.11.0 v0.99.0
  expect_refused "${install} over 0.11.0: 0.99.0 signed by the earlier key" 0.11.0
  over "${install}" unreadable v1.0.1
  expect_installed "${install} over an unreadable version: 1.0.1 signed by the release key" 1.0.1
  checkout fresh "$(public_key new | cut -c1-40)"
  fresh "${install}" v1.0.0
  expect_nothing "${install} with a broken deploy/minisign.pub: 1.0.0 is not installed" none
  checkout fresh
  rm -f -- /run/checkout/fresh/deploy/minisign.pub
  fresh "${install}" v1.0.0
  expect_nothing "${install} without deploy/minisign.pub: 1.0.0 is not installed" none
  checkout fresh
}

linux_install() { /run/checkout/fresh/deploy/linux-setup.sh; }

proxmox_install() {
  sed -i '/^main "\$@"$/d' /run/checkout/fresh/deploy/proxmox-setup.sh
  bash -c 'source /run/checkout/fresh/deploy/proxmox-setup.sh; WORKDIR="$(mktemp -d)"; CTID=100; provision_container'
}

group_linux() {
  mkdir -p /usr/lib/systemd/system
  touch /usr/lib/systemd/system/avahi-daemon.service
  installs linux_install
}

group_proxmox() {
  installs proxmox_install
}

equality() {
  attempt /run/checkout/equality/scripts/check-release-keys.sh
  expect "key check: $1" "$([[ "${RC}" -eq 0 ]] && echo pass || echo fail)" "$2"
}

group_equality() {
  local deploy=/run/checkout/equality/deploy
  checkout equality
  equality "the key file and the updater agree" pass
  sed -i "s|^MINISIGN_PUBKEY=.*|MINISIGN_PUBKEY=\"$(public_key stranger)\"|" "${deploy}/cuemix-update.sh"
  equality "another key in the updater" fail
  checkout equality
  rm -f -- "${deploy}/minisign.pub"
  equality "no minisign.pub" fail
  checkout equality
  sed -i '1s/[0-9A-F]*$/0123456789ABCDEF/' "${deploy}/minisign.pub"
  equality "the ID in the comment is not the key's" fail
  checkout equality
  cp "${KEYS}/old.pub" "${deploy}/minisign-next.pub"
  equality "a minisign-next.pub left over" fail
  checkout equality
  printf 'MINISIGN_PUBKEY_NEXT="%s"\n' "$(public_key old)" >>"${deploy}/cuemix-update.sh"
  equality "a second key left in the updater" fail
  checkout equality
  sed -i '/^accepted_keys() {$/,/^}$/ s/key_format/key_shape/g' "${deploy}/lib/common.sh"
  equality "accepted_keys differs between the updater and the installers" fail
}

setup
TOTAL_FAILS=0
for group in "$@"; do
  CHECKS=0
  FAILS=0
  latest v1.0.0
  "group_${group}"
  printf 'group %s: %s checks, %s failed\n' "${group}" "${CHECKS}" "${FAILS}"
  [[ "${CHECKS}" -gt 0 ]] || FAILS=1
  TOTAL_FAILS=$((TOTAL_FAILS + FAILS))
done
[[ "${TOTAL_FAILS}" -eq 0 ]]

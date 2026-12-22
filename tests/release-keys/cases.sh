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
  local tag="$1" floor="${2:-}" key="${3:-}"
  printf '%s\n' "${tag}" >/srv/github/latest
  rm -f -- "${DOWNLOADS:?}/${tag:?}/min-version" "${DOWNLOADS:?}/${tag:?}/min-version.minisig"
  if [[ -n "${floor}" ]]; then
    printf '%s\n' "${floor}" >"${DOWNLOADS}/${tag}/min-version"
    sign "${key}" "${DOWNLOADS}/${tag}/min-version" "cuemix-web min-version"
  fi
}

checkout() {
  local name="$1" next="$2" dir="/run/checkout/$1"
  rm -rf -- "/run/checkout/${name:?}"
  mkdir -p "${dir}"
  cp -r /repo/deploy /repo/scripts /repo/config.example.toml "${dir}/"
  rm -f -- "/run/checkout/${name:?}/deploy/linux-setup.env" "/run/checkout/${name:?}/deploy/proxmox.env"
  if [[ -n "${MUTATION}" ]]; then
    python3 /repo/tests/release-keys/mutate.py "${MUTATION}" "${dir}" || exit 2
  fi
  cp "${KEYS}/old.pub" "${dir}/deploy/minisign.pub"
  sed -i "s|^MINISIGN_PUBKEY=.*|MINISIGN_PUBKEY=\"$(public_key old)\"|" "${dir}/deploy/cuemix-update.sh"
  sed -i "s|^MINISIGN_PUBKEY_NEXT=.*|MINISIGN_PUBKEY_NEXT=\"${next}\"|" "${dir}/deploy/cuemix-update.sh"
  if [[ -n "${next}" ]]; then
    printf 'untrusted comment: test\n%s\n' "${next}" >"${dir}/deploy/minisign-next.pub"
  else
    rm -f -- "/run/checkout/${name:?}/deploy/minisign-next.pub"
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

old_helper() {
  if [[ -f /old-helper.sh ]]; then
    echo "old helper: the one given to run.sh" >&2
    sed "s|^MINISIGN_PUBKEY=.*|MINISIGN_PUBKEY=\"$(public_key old)\"|" /old-helper.sh
  else
    echo "old helper: the updater-one-key-any-version mutation" >&2
    MUTATION=updater-one-key-any-version checkout old "" || exit 2
    cat /run/checkout/old/deploy/cuemix-update.sh
  fi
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
  release v0.10.0 old
  release v0.10.1 old
  release v0.10.2 new
  release v0.10.3 stranger
  release v1.0.0 new
  release v1.0.0-rc.1 old
  release v1.0.0-rc.2 new
  release v1.0.1 old
  release v1.0.2 stranger
  release v0.99.0 old
  release v0.99.1 new
  release v2.0.0 old
  release v10.0.0 old
  latest v0.10.1
  for _ in $(seq 1 50); do
    curl -fsS https://api.github.com/repos/lejeanf/cuemix-web/releases/latest >/dev/null 2>&1 && break
    sleep 0.1
  done
  checkout current "$(public_key new)"
  CURRENT=/run/checkout/current/deploy/cuemix-update.sh
  old_helper >/run/old-helper || exit 2
}

rule() {
  local file="$1" version="$2" installed="$3" current="$4" next="$5" expected="$6" keys=""
  keys="$(bash -c 'source <(sed -n "/^accepted_keys() {\$/,/^}\$/p" "$1"); accepted_keys "$2" "$3" "$4" "$5"' _ \
    "/run/checkout/current/deploy/${file}" "${version}" "${installed}" "${current}" "${next}" 2>&1 | tr '\n' ' ')"
  expect "${file}: version '${version}' on '${installed}', key '${current:0:6}', next key '${next:0:6}' (${#next} chars)" "${keys% }" "${expected}"
}

group_rules() {
  local file="" value="" old="" new=""
  old="$(public_key old)"
  new="$(public_key new)"
  for file in cuemix-update.sh lib/common.sh; do
    for value in 0.1.0 0.10.1 0.99.99 0.11.0-rc.1; do
      rule "${file}" "${value}" 0.10.0 "${old}" "${new}" "${new} ${old}"
      rule "${file}" "${value}" none "${old}" "${new}" "${new} ${old}"
    done
    for value in 1.0.0 1.0.0-rc.1 1.0.1 2.0.0 10.0.0 00.1.0 "" 0 0.1 v0.1.0 x.1.0 "0.1.0/../1.0.0" $'0.1.0\n1.0.0'; do
      rule "${file}" "${value}" 0.10.0 "${old}" "${new}" "${new}"
      rule "${file}" "${value}" none "${old}" "${new}" "${new}"
    done
    for value in 1.0.0 1.0.0-rc.1 2.0.0 10.0.0 00.1.0 "" unreadable None "none " v0.10.0 0.10; do
      rule "${file}" 0.99.0 "${value}" "${old}" "${new}" "${new}"
      rule "${file}" 0.99.0 "${value}" "${old}" "" ""
    done
    for value in "" "${new:0:55}" "${new}A" "ED${new:2}" RW "${new:0:20} ${new:21}" "not a key"; do
      rule "${file}" 0.10.1 0.10.0 "${old}" "${value}" "${old}"
      rule "${file}" 1.0.0 0.10.0 "${old}" "${value}" ""
    done
    rule "${file}" 0.10.1 0.10.0 "" "${new}" "${new}"
    rule "${file}" 0.10.1 0.10.0 "" "" ""
  done
}

update_to() { attempt "${HELPER}" --version "$1"; }

group_updater() {
  local tag=""
  host 0.10.0 /run/old-helper
  attempt "${HELPER}"
  expect_installed "case 1: old helper installs 0.10.1 signed by the old key" 0.10.1

  host 0.10.1 "${CURRENT}"
  latest v1.0.0
  attempt "${HELPER}"
  expect_installed "case 2: new helper installs 1.0.0 signed by the new key" 1.0.0
  latest v0.10.1
  host 0.10.0 "${CURRENT}"
  attempt "${HELPER}"
  expect_installed "new helper installs 0.10.1 signed by the old key" 0.10.1

  for tag in v1.0.0-rc.1 v1.0.1 v2.0.0 v10.0.0; do
    host 0.10.1 "${CURRENT}"
    update_to "${tag}"
    expect_refused "case 4: ${tag} signed by the old key" 0.10.1
  done

  host 0.10.1 "${CURRENT}"
  update_to v0.10.2
  expect_installed "case 5: 0.10.2 signed by the new key" 0.10.2
  update_to v1.0.0-rc.2
  expect_installed "1.0.0-rc.2 signed by the new key" 1.0.0-rc.2

  for tag in v0.10.3 v1.0.2; do
    host 0.10.1 "${CURRENT}"
    update_to "${tag}"
    expect_refused "${tag} signed by an unknown key" 0.10.1
  done

  host 0.10.1 "${CURRENT}"
  printf 'v1.0.1\n' >/var/lib/cuemix-web/update-request
  attempt "${HELPER}" --run-request /var/lib/cuemix-web/update-request --result-file /var/lib/cuemix-web/update-result
  expect "web request for 1.0.1 signed by the old key" \
    "$(cut -d' ' -f1,3 /var/lib/cuemix-web/update-result)/$(installed)" "1 v1.0.1/0.10.1"

  host 0.10.1 "${CURRENT}"
  attempt env MINISIGN_PUBKEY_NEXT="$(public_key stranger)" MINISIGN_PUBKEY="$(public_key stranger)" "${HELPER}" --version v1.0.2
  expect_refused "keys from the environment are not used" 0.10.1
}

group_comments() {
  local archive=""
  release v1.1.0 new "cuemix-web cuemix-web-v1.1.1-${TARGET}.tar.gz"
  host 0.10.1 "${CURRENT}"
  update_to v1.1.0
  expect_refused "case 6: tag 1.1.0, trusted comment 1.1.1, new key" 0.10.1

  release v0.11.0 old "cuemix-web cuemix-web-v0.11.1-${TARGET}.tar.gz"
  host 0.10.1 "${CURRENT}"
  update_to v0.11.0
  expect_refused "tag 0.11.0, trusted comment 0.11.1, old key" 0.10.1

  release v0.11.2 old "cuemix-web cuemix-web-v1.0.1-${TARGET}.tar.gz" "" 1.0.1
  host 0.10.1 "${CURRENT}"
  update_to v0.11.2
  expect_refused "1.0.1 of the old key published under the tag 0.11.2" 0.10.1

  release v1.2.0 old "cuemix-web cuemix-web-v0.10.1-${TARGET}.tar.gz"
  host 0.10.1 "${CURRENT}"
  update_to v1.2.0
  expect_refused "0.10.1 of the old key published under the tag 1.2.0" 0.10.1

  release v0.11.3 old "" "" 1.0.1
  host 0.10.1 "${CURRENT}"
  update_to v0.11.3
  expect "1.0.1 binary signed as 0.11.3 by the old key" "${RC}/$(installed)" 1/0.10.1

  release v0.11.4 old
  archive="${DOWNLOADS:?}/v0.11.4/cuemix-web-v0.11.4-${TARGET:?}"
  rm -f -- "${archive:?}.tar.gz.minisig" "${archive:?}.deb.minisig"
  host 0.10.1 "${CURRENT}"
  update_to v0.11.4
  expect "unsigned release" "${RC}/$(installed)" 1/0.10.1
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

release_with() {
  few_tools "$@"
  # shellcheck disable=SC2016
  /usr/bin/env PATH=/run/few-tools /bin/bash -c '
    source <(sed -n "/^unprivileged() {\$/,/^}\$/p; /^installed_release() {\$/,/^}\$/p" "$1")
    installed_release "$2" /run/no-unit' _ /run/checkout/current/deploy/lib/common.sh "${BIN}"
}

uid_with() {
  local file="$1"
  shift
  few_tools "$@"
  # shellcheck disable=SC2016
  /usr/bin/env PATH=/run/few-tools /bin/bash -c '
    source <(sed -n "/^CHECK_[UG]ID=/p; /^unprivileged() {\$/,/^}\$/p" "$1")
    unprivileged id -u || echo "exit $?"' _ "/run/checkout/current/deploy/${file}" 2>&1
}

group_installed() {
  local version="" args="" file=""
  latest v0.99.0
  for version in 1.0.0 1.0.0-rc.2; do
    for args in "" "--force" "--version v0.99.0" "--version v0.99.0 --force"; do
      host "${version}" "${CURRENT}"
      # shellcheck disable=SC2086
      attempt "${HELPER}" ${args}
      expect_refused "installed ${version}, 0.99.0 signed by the old key, options '${args}'" "${version}"
    done
  done
  host 1.0.0 "${CURRENT}"
  : >/var/lib/cuemix-web/update-request
  attempt "${HELPER}" --run-request /var/lib/cuemix-web/update-request --result-file /var/lib/cuemix-web/update-result
  expect "installed 1.0.0, web request for the newest release, 0.99.0 signed by the old key" \
    "$(cut -d' ' -f1 /var/lib/cuemix-web/update-result)/$(installed)" 1/1.0.0
  host 1.0.0 "${CURRENT}"
  update_to v0.99.1
  expect_installed "installed 1.0.0, 0.99.1 signed by the new key" 0.99.1

  host unreadable "${CURRENT}"
  update_to v0.10.1
  expect_refused "installed version unreadable, 0.10.1 signed by the old key" unreadable
  printf 'kept\n' >"${BIN}.prev"
  update_to v1.0.0
  expect_installed "installed version unreadable, 1.0.0 signed by the new key" 1.0.0
  expect "a binary that does not run never replaces the previous one" "$(cat "${BIN}.prev")" kept
  host 1.0.0 "${CURRENT}"
  uid_probe
  update_to v0.99.0
  expect_unprivileged "the updater reads the installed version without root"
  host 0.10.0 "${CURRENT}"
  expect "installed version read with setpriv" "$(release_with setpriv)" 0.10.0
  expect "installed version read with runuser" "$(release_with runuser)" 0.10.0
  expect "no tool to drop root: the installed version is unreadable" "$(release_with)" unreadable
  for file in cuemix-update.sh lib/common.sh; do
    expect "${file}: setpriv drops root" "$(uid_with "${file}" setpriv)" 65534
    expect "${file}: runuser drops root" "$(uid_with "${file}" runuser)" 65534
    expect "${file}: no tool to drop root, nothing runs" "$(uid_with "${file}")" "exit 126"
  done
  host none "${CURRENT}"
  update_to v0.10.1
  expect_refused "installed binary reports 'none', 0.10.1 signed by the old key" none
  rm -f -- /usr/local/bin/cuemix-web
  update_to v0.10.1
  expect "no installed binary: the updater installs nothing" "${RC}/$(installed)" 1/none

  latest v1.0.0 0.99.2 old
  host 1.0.0 "${CURRENT}"
  update_to v0.99.1
  expect "installed 1.0.0: min-version signed by the old key is ignored" "${RC}/$(installed)" 0/0.99.1
  latest v1.0.0 0.99.2 new
  host 1.0.0 "${CURRENT}"
  update_to v0.99.1
  expect "installed 1.0.0: min-version signed by the new key raises the floor" "${RC}/$(installed)" 2/1.0.0
}

floor_case() {
  local label="$1" floor="$2" key="$3" expected="$4"
  latest v1.0.0 "${floor}" "${key}"
  host 0.10.1 "${CURRENT}"
  update_to v0.10.0
  expect "${label}" "${RC}/$(installed)" "${expected}"
}

group_floor() {
  floor_case "case 8: min-version 1.0.0 signed by the new key raises the floor" 1.0.0 new 2/0.10.1
  floor_case "case 8: min-version 1.0.0 signed by the old key is ignored" 1.0.0 old 0/0.10.0
  floor_case "min-version 0.10.1 signed by the old key raises the floor" 0.10.1 old 2/0.10.1
  floor_case "min-version 0.10.1 signed by the new key raises the floor" 0.10.1 new 2/0.10.1
  floor_case "min-version 1.0.0 signed by an unknown key is ignored" 1.0.0 stranger 0/0.10.0
  floor_case "min-version 1.0.0-rc.1 is malformed and ignored" 1.0.0-rc.1 new 0/0.10.0
  floor_case "min-version 0.1.0 never lowers the floor" 0.1.0 new 0/0.10.0
}

group_next() {
  local next="" label="" new=""
  new="$(public_key new)"
  for next in "" "${new:0:40}" garbage; do
    label="next key '${next:0:7}' (${#next} chars)"
    checkout next "${next}"
    host 0.10.0 /run/checkout/next/deploy/cuemix-update.sh
    update_to v0.10.1
    expect_installed "${label}: 0.10.1 signed by the old key" 0.10.1
    update_to v0.10.2
    expect_refused "${label}: 0.10.2 signed by the new key" 0.10.1
    update_to v1.0.0
    expect_refused "${label}: 1.0.0 signed by the new key" 0.10.1
    update_to v1.0.1
    expect_refused "${label}: 1.0.1 signed by the old key" 0.10.1
  done
}

same_helper() { cmp -s "${CURRENT}" "${HELPER}" && echo same; }

group_refresh() {
  latest v1.0.0
  host 0.10.1 /run/old-helper
  attempt "${HELPER}"
  expect_refused "cases 3 and 8: old helper refuses 1.0.0" 0.10.1
  attempt /run/checkout/current/deploy/linux-setup.sh --refresh-updater
  expect "case 8: linux-setup.sh --refresh-updater installs the new helper" "${RC}/$(same_helper)" 0/same
  attempt "${HELPER}"
  expect_installed "case 8: the refreshed helper installs 1.0.0" 1.0.0

  host 0.10.1 /run/old-helper
  attempt "${HELPER}"
  expect_refused "case 8 on Proxmox: old helper refuses 1.0.0" 0.10.1
  attempt /run/checkout/current/deploy/proxmox-setup.sh --update --ctid 100
  expect_installed "case 8 on Proxmox: proxmox-setup.sh --update installs 1.0.0" 1.0.0
  expect "case 8 on Proxmox: the container holds the new helper" "$(same_helper)" same
}

group_rollback() {
  release v1.0.3 new "" UNHEALTHY
  host 0.10.1 "${CURRENT}"
  update_to v1.0.3
  expect "case 7: 1.0.3 fails its health check and is rolled back" "${RC}/$(installed)" 5/0.10.1
  host 0.10.1 "${CURRENT}"
  update_to v1.0.0
  expect_installed "case 7: 1.0.0 installed" 1.0.0
  kill "${SERVER}"
  python3 /opt/fake-github.py --health-only &
  SERVER=$!
  sleep 1
  attempt "${HELPER}" --rollback
  expect_installed "case 7: manual rollback from 1.0.0 with GitHub unreachable" 0.10.1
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

installs_over() {
  local install="$1"
  checkout fresh "$(public_key new)"
  over "${install}" 0.10.0 v0.10.1
  expect_installed "${install} over 0.10.0: 0.10.1 signed by the old key" 0.10.1
  over "${install}" 1.0.0 v0.99.0
  expect_refused "${install} over 1.0.0: 0.99.0 signed by the old key" 1.0.0
  host 1.0.0 ""
  uid_probe
  latest v0.99.0
  attempt "${install}"
  expect_unprivileged "${install} reads the installed version without root"
  over "${install}" unreadable v0.10.1
  expect_refused "${install} over an unreadable version: 0.10.1 signed by the old key" unreadable
  over "${install}" none v0.10.1
  expect_refused "${install} over a binary that reports 'none': 0.10.1 signed by the old key" none
  over "${install}" unreadable v1.0.0
  expect_installed "${install} over an unreadable version: 1.0.0 signed by the new key" 1.0.0
  latest v0.10.1
  rm -f -- /usr/local/bin/cuemix-web
  attempt "${install}"
  expect_refused "${install} with the service unit but no binary: 0.10.1 signed by the old key" none
}

fresh_installs() {
  local install="$1" next="" label=""
  release v1.1.0 new "cuemix-web cuemix-web-v1.1.1-${TARGET}.tar.gz"
  for next in "$(public_key new)" "" garbage; do
    checkout fresh "${next}"
    label="${install}, next key '${next:0:7}'"
    fresh "${install}" v0.10.1
    expect_installed "${label}: 0.10.1 signed by the old key" 0.10.1
    fresh "${install}" v1.0.1
    expect_refused "${label}: 1.0.1 signed by the old key" none
    fresh "${install}" v1.0.0-rc.1
    expect_refused "${label}: 1.0.0-rc.1 signed by the old key" none
    fresh "${install}" v1.0.0
    if [[ "${next}" == RW* ]]; then
      expect_installed "${label}: 1.0.0 signed by the new key" 1.0.0
      fresh "${install}" v1.1.0
      expect_refused "${label}: tag 1.1.0, trusted comment 1.1.1" none
      fresh "${install}" v1.0.2
      expect_refused "${label}: 1.0.2 signed by an unknown key" none
    else
      expect_refused "${label}: 1.0.0 signed by the new key" none
    fi
  done
}

linux_install() { /run/checkout/fresh/deploy/linux-setup.sh; }

proxmox_install() {
  sed -i '/^main "\$@"$/d' /run/checkout/fresh/deploy/proxmox-setup.sh
  bash -c 'source /run/checkout/fresh/deploy/proxmox-setup.sh; WORKDIR="$(mktemp -d)"; CTID=100; provision_container'
}

group_linux() {
  mkdir -p /usr/lib/systemd/system
  touch /usr/lib/systemd/system/avahi-daemon.service
  fresh_installs linux_install
  installs_over linux_install
  over linux_install 1.0.0 v1.0.0
  printf 'INSTALL_DIR=/opt/elsewhere\n' >/run/checkout/fresh/deploy/linux-setup.env
  over linux_install 1.0.0 v0.99.0
  expect_refused "linux_install to another INSTALL_DIR beside 1.0.0: 0.99.0 signed by the old key" 1.0.0
  mkdir -p /opt/elsewhere
  printf '#!/bin/sh\necho "cuemix-web 0.10.0"\n' >/opt/elsewhere/cuemix-web
  chmod 0755 /opt/elsewhere/cuemix-web
  over linux_install 1.0.0 v0.99.0
  expect_refused "linux_install over 0.10.0 while the service runs 1.0.0: 0.99.0 signed by the old key" 1.0.0
}

group_proxmox() {
  fresh_installs proxmox_install
  installs_over proxmox_install
}

equality() {
  attempt /run/checkout/equality/scripts/check-release-keys.sh
  expect "key check: $1" "$([[ "${RC}" -eq 0 ]] && echo pass || echo fail)" "$2"
}

equality_checkout() {
  checkout equality "$(public_key new)"
  cp "${KEYS}/new.pub" /run/checkout/equality/deploy/minisign-next.pub
}

group_equality() {
  local deploy=/run/checkout/equality/deploy
  equality_checkout
  equality "both keys agree" pass
  sed -i "s|^MINISIGN_PUBKEY_NEXT=.*|MINISIGN_PUBKEY_NEXT=\"$(public_key stranger)\"|" "${deploy}/cuemix-update.sh"
  equality "another next key in the updater" fail
  equality_checkout
  sed -i "s|^MINISIGN_PUBKEY=.*|MINISIGN_PUBKEY=\"$(public_key stranger)\"|" "${deploy}/cuemix-update.sh"
  equality "another key in the updater" fail
  equality_checkout
  rm -f -- /run/checkout/equality/deploy/minisign-next.pub
  equality "no minisign-next.pub" fail
  equality_checkout
  rm -f -- /run/checkout/equality/deploy/minisign.pub
  equality "no minisign.pub" fail
  equality_checkout
  sed -i '1s/[0-9A-F]*$/0123456789ABCDEF/' "${deploy}/minisign-next.pub"
  equality "the ID in the comment is not the key's" fail
  equality_checkout
  cp "${deploy}/minisign.pub" "${deploy}/minisign-next.pub"
  sed -i "s|^MINISIGN_PUBKEY_NEXT=.*|MINISIGN_PUBKEY_NEXT=\"$(public_key old)\"|" "${deploy}/cuemix-update.sh"
  equality "the same key twice" fail
  equality_checkout
  sed -i 's/== none/== fresh/' "${deploy}/lib/common.sh"
  equality "accepted_keys differs between the updater and the installers" fail
}

setup
TOTAL_FAILS=0
for group in "$@"; do
  CHECKS=0
  FAILS=0
  latest v0.10.1
  "group_${group}"
  printf 'group %s: %s checks, %s failed\n' "${group}" "${CHECKS}" "${FAILS}"
  [[ "${CHECKS}" -gt 0 ]] || FAILS=1
  TOTAL_FAILS=$((TOTAL_FAILS + FAILS))
done
[[ "${TOTAL_FAILS}" -eq 0 ]]

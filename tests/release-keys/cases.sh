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
  [[ -n "${tag}" ]] || return 0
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

forget_host() {
  rm -rf -- /var/lib/cuemix-update /var/lib/cuemix-web /etc/cuemix-web
  rm -f -- /srv/github/list
}

host() {
  local version="$1" helper="$2"
  rm -f -- /usr/local/bin/cuemix-web /usr/local/bin/cuemix-web.prev /usr/local/sbin/cuemix-update
  forget_host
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
  release v1.0.1 new
  release v1.0.1-rc.1 old
  release v1.0.2 new
  release v1.0.2-rc.1 new
  release v1.0.3 old
  release v1.0.4 stranger
  release v1.1.0 old
  release v2.0.0 old
  release v1.2.0-rc.1 new
  release v1.2.0-rc.2 new
  release v1.2.0 new
  latest v1.0.1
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

newer() {
  local file="$1" a="$2" b="$3" expected="$4" got=""
  got="$(bash -c 'source <(sed -n "/^version_newer() {\$/,/^}\$/p" "$1"); declare -F version_newer >/dev/null || exit 0; if version_newer "$2" "$3"; then echo yes; else echo no; fi' _ \
    "/run/checkout/current/deploy/${file}" "${a}" "${b}" 2>&1)"
  expect "${file}: ${a} is newer than ${b}" "${got}" "${expected}"
}

group_rules() {
  local file="" value="" new=""
  new="$(public_key new)"
  for file in cuemix-update.sh lib/common.sh; do
    newer "${file}" 1.0.1 1.0.0 yes
    newer "${file}" 1.0.0 1.0.1 no
    newer "${file}" 1.10.0 1.9.9 yes
    newer "${file}" 1.0.0 0.99.99 yes
    newer "${file}" 1.0.1 1.0.1 no
    newer "${file}" 1.0.0 1.0.0-rc.1 yes
    newer "${file}" 1.0.0-rc.1 1.0.0 no
    newer "${file}" 1.0.0-rc.10 1.0.0-rc.2 yes
    newer "${file}" 1.0.0-rc.2 1.0.0-rc.10 no
    newer "${file}" 1.0.0-beta.1 1.0.0-alpha.9 yes
    newer "${file}" 1.0.0-alpha.1 1.0.0-alpha yes
    newer "${file}" 1.0.0-alpha 1.0.0-1 yes
    newer "${file}" 1.0.0-1 1.0.0-alpha no
    newer "${file}" v1.1.0-rc.1 v1.0.0 yes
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
  host 1.0.1 "${CURRENT}"
  latest v1.0.2
  attempt "${HELPER}"
  expect_installed "the newest release, signed by the release key, installs" 1.0.2
  latest v1.0.1

  for tag in v1.0.3 v1.1.0 v2.0.0; do
    host 1.0.1 "${CURRENT}"
    update_to "${tag}"
    expect_refused "${tag} signed by the earlier key" 1.0.1
  done
  host 1.0.1 "${CURRENT}"
  update_to v1.0.4
  expect_refused "v1.0.4 signed by an unknown key" 1.0.1

  host 1.0.1 "${CURRENT}"
  update_to v1.0.2-rc.1
  expect_installed "a pre-release signed by the release key installs" 1.0.2-rc.1

  for tag in v1.0.0 v0.99.1 v0.99.0 v0.11.1 v1.0.1-rc.1; do
    host 1.0.2 "${CURRENT}"
    update_to "${tag}"
    expect "${tag} is below the built-in floor 1.0.1" "${RC}/$(installed)" 2/1.0.2
    attempt "${HELPER}" --version "${tag}" --force
    if [[ "${tag}" == v1.0.0 || "${tag}" == v0.99.1 ]]; then
      expect_installed "${tag} signed by the release key, below the floor, with --force" "${tag#v}"
    else
      expect_refused "${tag} signed by the earlier key, with --force" 1.0.2
    fi
  done

  host 1.0.1 "${CURRENT}"
  printf 'v1.0.3\n' >/var/lib/cuemix-web/update-request
  attempt "${HELPER}" --run-request /var/lib/cuemix-web/update-request --result-file /var/lib/cuemix-web/update-result
  expect "web request for 1.0.3 signed by the earlier key" \
    "$(cut -d' ' -f1,3 /var/lib/cuemix-web/update-result)/$(installed)" "1 v1.0.3/1.0.1"

  host 1.0.1 "${CURRENT}"
  attempt env MINISIGN_PUBKEY="$(public_key stranger)" "${HELPER}" --version v1.0.4
  expect_refused "keys from the environment are not used" 1.0.1
}

group_comments() {
  local archive=""
  release v1.1.1 new "cuemix-web cuemix-web-v1.1.2-${TARGET}.tar.gz"
  host 1.0.1 "${CURRENT}"
  update_to v1.1.1
  expect_refused "tag 1.1.1, trusted comment 1.1.2" 1.0.1

  release v1.1.3 new "cuemix-web cuemix-web-v1.0.2-${TARGET}.tar.gz" "" 1.0.2
  host 1.0.1 "${CURRENT}"
  update_to v1.1.3
  expect_refused "1.0.2 published under the tag 1.1.3" 1.0.1

  release v1.1.4 new "cuemix-web min-version"
  host 1.0.1 "${CURRENT}"
  update_to v1.1.4
  expect_refused "a release signed with the min-version comment" 1.0.1

  release v1.1.5 new "" "" 1.0.2
  host 1.0.1 "${CURRENT}"
  update_to v1.1.5
  expect "a 1.0.2 binary signed as 1.1.5" "${RC}/$(installed)" 1/1.0.1

  release v1.1.6 new
  archive="${DOWNLOADS:?}/v1.1.6/cuemix-web-v1.1.6-${TARGET:?}"
  rm -f -- "${archive:?}.tar.gz.minisig" "${archive:?}.deb.minisig"
  host 1.0.1 "${CURRENT}"
  update_to v1.1.6
  expect "unsigned release" "${RC}/$(installed)" 1/1.0.1
}

uid_probe() {
  # shellcheck disable=SC2016
  printf '#!/bin/sh\n[ "$(id -u)" != 0 ] || : >/run/ran-as-root\necho "cuemix-web 1.0.1"\n' >"${BIN}"
  rm -f -- /run/ran-as-root
}

expect_unprivileged() {
  local ran_as=unprivileged
  [[ ! -e /run/ran-as-root ]] || ran_as=root
  if [[ "${OUT}" == *"(installed: 1.0.1)"* && "${ran_as}" == unprivileged ]]; then
    ok "$1"
  else
    bad "$1 (expected an unprivileged run that reads 1.0.1, ran as ${ran_as})"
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
  host 1.0.1 "${CURRENT}"
  uid_probe
  update_to v1.0.3
  expect_unprivileged "the updater reads the installed version without root"
  expect "setpriv drops root" "$(uid_with setpriv)" 65534
  expect "runuser drops root" "$(uid_with runuser)" 65534
  expect "no tool to drop root, nothing runs" "$(uid_with)" "exit 126"

  host unreadable "${CURRENT}"
  printf 'kept\n' >"${BIN}.prev"
  update_to v1.0.2
  expect_installed "installed version unreadable, 1.0.2 signed by the release key" 1.0.2
  expect "a binary that does not run never replaces the previous one" "$(cat "${BIN}.prev")" kept

  host 1.0.1 "${CURRENT}"
  rm -f -- /usr/local/bin/cuemix-web
  update_to v1.0.2
  expect "no installed binary: the updater installs nothing" "${RC}/$(installed)" 1/none

  unreadable_beside_running_service
  minisign_uid
}

unreadable_beside_running_service() {
  local health="" label="installed version unreadable, the service reports 1.2.0"
  latest v1.0.2
  python3 /opt/fake-github.py --health-only &
  health=$!
  sleep 1
  host unreadable "${CURRENT}"
  printf '{"status":"ok","version":"1.2.0"}' >/run/health.json
  attempt "${HELPER}"
  expect "${label}: 1.0.2 is not installed" "${RC}/$(installed)" 0/unreadable
  : >"${REQUEST}"
  run_request
  expect "${label}: an empty web request installs nothing" "$(result_code)/$(installed)" 0/unreadable
  update_to v1.0.2
  expect_installed "${label}: --version still installs" 1.0.2
  host unreadable "${CURRENT}"
  printf '{"status":"ok","version":"1.2.0"}' >/run/health.json
  attempt "${HELPER}" --force
  expect_installed "${label}: --force still installs" 1.0.2
  host unreadable "${CURRENT}"
  # shellcheck disable=SC2016
  printf '{"status":"ok","version":"a[$(touch /run/injected)]"}' >/run/health.json
  attempt "${HELPER}"
  expect "a health answer that is not a version is ignored" \
    "${RC}/$(installed)/$([[ -e /run/injected ]] && echo run || echo inert)" 0/1.0.2/inert
  kill "${health}"
}

minisign_uid() {
  host 1.0.1 "${CURRENT}"
  mv -- /usr/bin/minisign /usr/bin/minisign.real
  # shellcheck disable=SC2016
  printf '#!/bin/sh\nid -u >>/tmp/minisign-uids\nexec /usr/bin/minisign.real "$@"\n' >/usr/bin/minisign
  chmod 0755 /usr/bin/minisign
  rm -f -- /tmp/minisign-uids
  : >/tmp/minisign-uids
  chmod 0666 /tmp/minisign-uids
  update_to v1.0.2
  expect "the updater checks signatures as root" "${RC}/$(sort -u /tmp/minisign-uids | tr '\n' ' ')" "0/0 "
  mv -f -- /usr/bin/minisign.real /usr/bin/minisign
}

floor_case() {
  local label="$1" floor="$2" key="$3" comment="$4" expected="$5"
  if [[ -n "${comment}" ]]; then
    latest v1.0.2 "${floor}" "${key}" "${comment}"
  else
    latest v1.0.2 "${floor}" "${key}"
  fi
  host 1.0.2 "${CURRENT}"
  update_to v1.0.1
  expect "${label}" "${RC}/$(installed)" "${expected}"
}

group_floor() {
  floor_case "min-version 1.0.2 signed for the newest tag raises the floor" 1.0.2 new "" 2/1.0.2
  floor_case "min-version signed without a tag (the 0.x form) is ignored" 1.0.2 new "cuemix-web min-version" 0/1.0.1
  floor_case "min-version signed for another tag is ignored" 1.0.2 new "cuemix-web min-version v1.0.1" 0/1.0.1
  floor_case "min-version signed for a longer tag is ignored" 1.0.2 new "cuemix-web min-version v1.0.2-rc.1" 0/1.0.1
  floor_case "min-version signed by the earlier key is ignored" 1.0.2 old "" 0/1.0.1
  floor_case "min-version signed by an unknown key is ignored" 1.0.2 stranger "" 0/1.0.1
  floor_case "min-version 1.0.2-rc.1 is malformed and ignored" 1.0.2-rc.1 new "" 0/1.0.1
  latest v1.0.3 1.0.2 new "cuemix-web min-version v1.0.2"
  host 1.0.2 "${CURRENT}"
  update_to v1.0.1
  expect "the floor file of 1.0.2, served as the newest release 1.0.3, is ignored" "${RC}/$(installed)" 0/1.0.1
  latest v1.0.2
  host 1.0.2 "${CURRENT}"
  update_to v1.0.1
  expect "no min-version: the built-in floor 1.0.1" "${RC}/$(installed)" 0/1.0.1
  latest v1.0.2 0.1.0 new
  host 1.0.2 "${CURRENT}"
  update_to v0.99.1
  expect "min-version 0.1.0 never lowers the built-in floor" "${RC}/$(installed)" 2/1.0.2
  latest v1.0.2 1.0.0 new
  host 1.0.2 "${CURRENT}"
  update_to v1.0.0
  expect "min-version 1.0.0 never lowers the built-in floor" "${RC}/$(installed)" 2/1.0.2
  host 0.9.0 "${CURRENT}"
  latest v0.99.0
  attempt "${HELPER}"
  expect "latest release 0.99.0 without a min-version asset: below the built-in floor" "${RC}/$(installed)" 2/0.9.0
  update_to v0.99.0
  expect "0.99.0 asked for by tag: below the built-in floor" "${RC}/$(installed)" 2/0.9.0
}

floor_file() { cat /var/lib/cuemix-update/floor 2>/dev/null || echo none; }
STATUS=/var/lib/cuemix-web/update-status.json
REQUEST=/var/lib/cuemix-web/update-request
RESULT=/var/lib/cuemix-web/update-result

check_status() { attempt "${HELPER}" "$@" --check --status-file "${STATUS}"; }
status_field() { sed -n "s/.*\"$1\":\"\{0,1\}\([^\",]*\).*/\1/p" "${STATUS}" 2>/dev/null; }
run_request() { attempt timeout 60 "${HELPER}" --run-request "${REQUEST}" --result-file "${RESULT}"; }
result_code() { cut -d' ' -f1 "${RESULT}" 2>/dev/null || echo none; }

group_remember() {
  host 1.0.1 "${CURRENT}"
  latest v1.0.2 1.0.2 new
  check_status
  expect "a verified floor is remembered on the host" "$(floor_file)" 1.0.2
  latest v1.0.1
  update_to v1.0.1
  expect "remembered floor, release without min-version: 1.0.1 refused" "${RC}/$(installed)" 2/1.0.1
  printf 'v1.0.1\n' >"${REQUEST}"
  run_request
  expect "remembered floor: web request for 1.0.1 refused" "$(result_code)/$(installed)" 2/1.0.1
  check_status
  expect "remembered floor reaches the status file" "$(status_field min_version)" v1.0.2
  latest v1.0.2 1.0.1 new
  check_status
  expect "a lower signed floor does not replace the remembered one" "$(floor_file)" 1.0.2
  host 1.0.1 "${CURRENT}"
  latest v1.0.2 1.0.2 stranger
  check_status
  expect "a floor signed by an unknown key is not remembered" "$(floor_file)" none
  latest v1.0.2 1.0.2 new
  attempt "${HELPER}" --dry-run --version v1.0.2
  expect "a dry run remembers nothing" "${RC}/$(floor_file)" 0/none
  host 1.0.1 "${CURRENT}"
  mkdir -m 0700 /var/lib/cuemix-update
  printf '9.0.0; x\n' >/var/lib/cuemix-update/floor
  latest v1.0.2
  update_to v1.0.2
  expect_installed "a garbled remembered floor is ignored" 1.0.2
}

group_newer() {
  host 1.0.2 "${CURRENT}"
  latest v1.0.1
  attempt "${HELPER}"
  expect "installed 1.0.2, older latest: nothing installed" "${RC}/$(installed)" 0/1.0.2
  attempt "${HELPER}" --force
  expect "installed 1.0.2, older latest, --force: nothing installed" "${RC}/$(installed)" 0/1.0.2
  check_status
  expect "installed 1.0.2, older latest: --check reports up to date" "${RC}/$(status_field update_available)" 0/false
  : >"${REQUEST}"
  run_request
  expect "installed 1.0.2, older latest, empty web request: nothing installed" "$(result_code)/$(installed)" 0/1.0.2
  update_to v1.0.1
  expect_installed "--version still installs an older release" 1.0.1
  latest v1.0.2
  check_status
  expect "installed 1.0.1, newer latest: --check reports an update" "${RC}/$(status_field update_available)" 10/true
  attempt "${HELPER}" --force
  expect_installed "newer latest is installed" 1.0.2
  attempt "${HELPER}" --force
  expect "--force reinstalls the installed version" "${RC}/$(grep -c 'updated cuemix-web 1.0.2 -> 1.0.2' <<<"${OUT}")" 0/1

  host 1.2.0-rc.2 "${CURRENT}"
  latest v1.0.2
  attempt "${HELPER}"
  expect "installed 1.2.0-rc.2, older stable latest: nothing installed" "${RC}/$(installed)" 0/1.2.0-rc.2
  latest v1.2.0
  attempt "${HELPER}"
  expect_installed "installed 1.2.0-rc.2, latest 1.2.0: installed" 1.2.0

  host 1.0.1 "${CURRENT}"
  printf 'v1.0.2\nv1.2.0-rc.1\nv1.2.0-rc.2\n' >/srv/github/list
  check_status --pre
  expect "--pre: the status names the highest pre-release" "$(status_field latest_pre)" v1.2.0-rc.2
  attempt "${HELPER}" --pre
  expect_installed "--pre installs the highest release, not the first listed" 1.2.0-rc.2
  host 1.2.0 "${CURRENT}"
  printf 'v1.0.2\nv1.2.0-rc.2\n' >/srv/github/list
  attempt "${HELPER}" --pre
  expect "--pre: nothing listed is newer" "${RC}/$(installed)" 0/1.2.0
}

refused_request() {
  local label="$1"
  run_request
  expect "${label}: refused" "$(result_code)/$(installed)" 2/1.0.1
  expect "${label}: the result names no tag" "$(wc -w <"${RESULT}" 2>/dev/null || echo none)" 2
  expect "${label}: request removed" "$([[ -e "${REQUEST}" || -L "${REQUEST}" ]] && echo left || echo gone)" gone
}

group_requests() {
  latest v1.0.1
  host 1.0.1 "${CURRENT}"
  printf 'v1.0.2 v1.2.0\n' >"${REQUEST}"
  refused_request "two tags"
  host 1.0.1 "${CURRENT}"
  printf 'v1.0.2\nv1.2.0\n' >"${REQUEST}"
  refused_request "two lines"
  host 1.0.1 "${CURRENT}"
  printf 'v1.0.2%100s' '' >"${REQUEST}"
  refused_request "oversize file"
  host 1.0.1 "${CURRENT}"
  printf 'v1.0.2' >/run/elsewhere
  ln -s /run/elsewhere "${REQUEST}"
  refused_request "symlink"
  expect "symlink: target untouched" "$(cat /run/elsewhere)" v1.0.2
  host 1.0.1 "${CURRENT}"
  mkfifo "${REQUEST}"
  refused_request "FIFO"
  host 1.0.1 "${CURRENT}"
  printf 'v0.99.1\n' >"${REQUEST}"
  refused_request "tag below the floor"
  host 1.0.1 "${CURRENT}"
  printf 'v1.0.0\n' >"${REQUEST}"
  refused_request "1.0.0, below the floor"
  host 1.0.1 "${CURRENT}"
  mkdir -p "${REQUEST}/inner"
  refused_request "planted directory"
  host 1.0.1 "${CURRENT}"
  printf 'v1.0.2\n' >"${REQUEST}"
  run_request
  expect "a good request installs" "$(result_code)/$(installed)" 0/1.0.2
}

health_of() {
  local bind="$1" expected="$2" got=""
  mkdir -p /etc/cuemix-web
  printf '[network]\nhttp_bind = %s\n' "${bind}" >/etc/cuemix-web/config.toml
  got="$(bash -c 'source "$1"; health_url' _ "${CURRENT}" 2>&1)"
  expect "health URL for http_bind = ${bind}" "${got}" "${expected}"
  rm -rf -- /etc/cuemix-web
}

group_hostside() {
  health_of '"0.0.0.0:8080"' http://127.0.0.1:8080/api/health
  health_of '"127.0.0.2:8081" # lan' http://127.0.0.2:8081/api/health
  health_of "'192.0.2.7:9000'" http://192.0.2.7:9000/api/health
  health_of '"[::]:9000"' 'http://[::1]:9000/api/health'
  health_of '"[2001:db8::7]:9000"' 'http://[2001:db8::7]:9000/api/health'
  health_of '"evil.example/x:80"' http://127.0.0.1:80/api/health
  health_of 'junk' http://127.0.0.1:8080/api/health

  latest v1.0.2
  host 1.0.1 "${CURRENT}"
  rm -f -- /run/umasks
  # shellcheck disable=SC2016
  attempt bash -c 'umask 077; exec "$1"' _ "${HELPER}"
  expect_installed "umask 077 in the calling shell" 1.0.2
  expect "umask 077 in the calling shell: system tools run with umask 022" "$(sort -u /run/umasks | tr '\n' ' ')" "0022 "

  host 1.0.1 "${CURRENT}"
  mkdir -p /etc/cuemix-web
  printf '[network]\nhttp_bind = "127.0.0.2:8081"\n' >/etc/cuemix-web/config.toml
  python3 /opt/fake-github.py --health-only 127.0.0.2 8081 &
  local health=$!
  sleep 1
  update_to v1.0.2
  expect_installed "health check on the configured bind address" 1.0.2
  kill "${health}"

  host 1.0.1 "${CURRENT}"
  mkdir -p "${RESULT}/inner" "${STATUS}/inner"
  printf 'v1.0.2\n' >"${REQUEST}"
  attempt "${HELPER}" --run-request "${REQUEST}" --result-file "${RESULT}" --status-file "${STATUS}"
  expect "planted directories at the result and status files are replaced" \
    "$(result_code)/$(status_field installed)" 0/1.0.2

  host 1.0.2 "${CURRENT}"
  mkdir -p /var/lib/cuemix-web/update-check-request/inner
  check_status
  expect "planted directory at the check request is removed" \
    "$([[ -e /var/lib/cuemix-web/update-check-request ]] && echo left || echo gone)" gone

  planted_temporary
}

planted_temporary() {
  host 1.0.1 "${CURRENT}"
  printf 'untouched\n' >/run/victim
  # shellcheck disable=SC2016
  attempt bash -c '
    source "$1"
    RANDOM=7
    ln -s /run/victim "/var/lib/cuemix-web/.publish.$$.${RANDOM}${RANDOM}"
    RANDOM=7
    atomic_publish "$2" planted' _ "${CURRENT}" "${RESULT}"
  expect "a symlink planted at the temporary name is not written through" \
    "$(cat /run/victim)/$([[ -e "${RESULT}" ]] && echo published || echo refused)" untouched/refused
  # shellcheck disable=SC2016
  attempt bash -c 'source "$1"; atomic_publish "$2" published' _ "${CURRENT}" "${RESULT}"
  expect "a published file is a world-readable regular file with no temporary left" \
    "$(cat "${RESULT}")/$(stat -c '%F %a' "${RESULT}")/$(find /var/lib/cuemix-web -name '.publish.*' -type f | wc -l)" \
    "published/regular file 644/0"
}

same_helper() { cmp -s "${CURRENT}" "${HELPER}" && echo same; }

group_refresh() {
  latest v1.0.2
  host 1.0.1 "${STALE}"
  attempt "${HELPER}"
  expect_refused "an updater that pins another key refuses 1.0.2" 1.0.1
  attempt /run/checkout/current/deploy/linux-setup.sh --refresh-updater
  expect "linux-setup.sh --refresh-updater installs the current updater" "${RC}/$(same_helper)" 0/same
  attempt "${HELPER}"
  expect_installed "the refreshed updater installs 1.0.2" 1.0.2

  host 1.0.1 "${STALE}"
  attempt "${HELPER}"
  expect_refused "on Proxmox: an updater that pins another key refuses 1.0.2" 1.0.1
  attempt /run/checkout/current/deploy/proxmox-setup.sh --update --ctid 100
  expect_installed "on Proxmox: proxmox-setup.sh --update installs 1.0.2" 1.0.2
  expect "on Proxmox: the container holds the current updater" "$(same_helper)" same
}

group_rollback() {
  release v1.0.5 new "" UNHEALTHY
  host 1.0.1 "${CURRENT}"
  update_to v1.0.5
  expect "1.0.5 fails its health check and is rolled back" "${RC}/$(installed)" 5/1.0.1
  host 1.0.1 "${CURRENT}"
  update_to v1.0.2
  expect_installed "1.0.2 installed" 1.0.2
  kill "${SERVER}"
  python3 /opt/fake-github.py --health-only &
  SERVER=$!
  sleep 1
  attempt "${HELPER}" --rollback
  expect_installed "manual rollback from 1.0.2 with GitHub unreachable" 1.0.1
  host 1.0.2 "${CURRENT}"
  printf '#!/bin/sh\necho "cuemix-web 1.0.0"\n' >"${BIN}.prev"
  chmod 0755 "${BIN}.prev"
  attempt "${HELPER}" --rollback
  expect_installed "manual rollback restores a kept 1.0.0, below the floor" 1.0.0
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
  fresh "${install}" v1.0.1
  expect_installed "${install}: 1.0.1 signed by the release key" 1.0.1
  for tag in v1.0.3 v1.0.1-rc.1 v0.99.0 v0.11.1; do
    fresh "${install}" "${tag}"
    expect_refused "${install}: ${tag} signed by the earlier key" none
  done
  fresh "${install}" v1.0.4
  expect_refused "${install}: 1.0.4 signed by an unknown key" none
  fresh "${install}" v1.1.1
  expect_refused "${install}: tag 1.1.1, trusted comment 1.1.2" none
  over "${install}" 0.11.0 v1.0.2
  expect_installed "${install} over 0.11.0: 1.0.2 signed by the release key" 1.0.2
  over "${install}" 0.11.0 v0.99.0
  expect_refused "${install} over 0.11.0: 0.99.0 signed by the earlier key" 0.11.0
  over "${install}" unreadable v1.0.2
  expect_installed "${install} over an unreadable version: 1.0.2 signed by the release key" 1.0.2
  checkout fresh "$(public_key new | cut -c1-40)"
  fresh "${install}" v1.0.1
  expect_nothing "${install} with a broken deploy/minisign.pub: 1.0.1 is not installed" none
  checkout fresh
  rm -f -- /run/checkout/fresh/deploy/minisign.pub
  fresh "${install}" v1.0.1
  expect_nothing "${install} without deploy/minisign.pub: 1.0.1 is not installed" none
  checkout fresh
}

linux_install() { /run/checkout/fresh/deploy/linux-setup.sh; }

proxmox_install() {
  sed -i '/^main "\$@"$/d' /run/checkout/fresh/deploy/proxmox-setup.sh
  bash -c 'source /run/checkout/fresh/deploy/proxmox-setup.sh; parse_args "$@"; WORKDIR="$(mktemp -d)"; CTID=100; provision_container' _ "$@"
}

expect_below_floor() {
  if [[ "${RC}" -ne 0 && "$(installed)" == "$2" && "${OUT}" == *"older than v$3"* ]]; then
    ok "$1"
  else
    bad "$1 (expected a floor refusal keeping '$2', got exit ${RC}, '$(installed)')"
  fi
}

floors_and_downgrades() {
  local install="$1" umasks=""
  checkout fresh
  forget_host
  fresh "${install}" v0.99.1
  expect_below_floor "${install}: a latest release below the floor" none 1.0.1
  fresh "${install}" v1.0.0
  expect_below_floor "${install}: a latest 1.0.0, signed by the release key" none 1.0.1
  mkdir -m 0700 /var/lib/cuemix-update
  printf '1.0.2\n' >/var/lib/cuemix-update/floor
  fresh "${install}" v1.0.1
  expect_below_floor "${install}: a latest release below the remembered floor" none 1.0.2
  forget_host
  latest v1.0.1
  host 1.0.2 ""
  forget_host
  attempt "${install}"
  expect "${install}: an older latest never replaces 1.0.2" "${RC}/$(installed)" 0/1.0.2
  expect "${install}: and says so" "$(grep -c 'is newer than the latest release' <<<"${OUT}")" 1
  over "${install}" 1.2.0 v1.0.2
  expect "${install}: 1.0.2 never replaces 1.2.0" "${RC}/$(installed)" 0/1.2.0
  over "${install}" 1.2.0-rc.10 v1.2.0-rc.2
  expect "${install}: 1.2.0-rc.2 never replaces 1.2.0-rc.10" "${RC}/$(installed)" 0/1.2.0-rc.10
  forget_host
  latest v1.0.1
  rm -f -- /usr/local/bin/cuemix-web /etc/systemd/system/cuemix-web.service /run/umasks
  attempt bash -c 'umask 077; "$@"' _ bash -c "$(declare -f "${install}"); ${install}"
  umasks="$(sort -u /run/umasks 2>/dev/null | tr '\n' ' ')"
  expect "${install} under umask 077: system tools run with umask 022" "${RC}/${umasks}" "0/0022 "
}

reads_installed_unprivileged() {
  local install="$1"
  checkout fresh
  host 1.0.1 ""
  rm -f -- /tmp/first-uid
  printf '#!/bin/sh\n[ -e /tmp/first-uid ] || id -u >/tmp/first-uid\necho "cuemix-web 1.2.0"\n' >"${BIN}"
  latest v1.0.1
  attempt "${install}"
  expect "${install} reads the installed version without root" \
    "$(cat /tmp/first-uid 2>/dev/null)/$(grep -c 'cuemix-web 1.2.0 is newer' <<<"${OUT}")" 65534/1
}

group_linux() {
  mkdir -p /usr/lib/systemd/system
  touch /usr/lib/systemd/system/avahi-daemon.service
  floors_and_downgrades linux_install
  installs linux_install
  reads_installed_unprivileged linux_install
  over linux_install 1.0.1 v1.0.1
  printf 'INSTALL_DIR=/opt/elsewhere\n' >/run/checkout/fresh/deploy/linux-setup.env
  over linux_install 1.0.2 v1.0.1
  expect "linux_install to another INSTALL_DIR beside a newer running service: refused" \
    "$([[ "${RC}" -ne 0 ]] && echo refused)/$(grep -c 'not downgrading' <<<"${OUT}")/$(installed)" refused/1/1.0.2
  mkdir -p /opt/elsewhere
  printf '#!/bin/sh\necho "cuemix-web 1.0.1"\n' >/opt/elsewhere/cuemix-web
  chmod 0755 /opt/elsewhere/cuemix-web
  over linux_install 1.0.2 v1.0.1
  expect "linux_install to an INSTALL_DIR holding an older binary than the running one: refused" \
    "$([[ "${RC}" -ne 0 ]] && echo refused)/$(grep -c 'not downgrading' <<<"${OUT}")/$(grep -c '^ExecStart=/usr/local/bin/' /etc/systemd/system/cuemix-web.service)" refused/1/1
  rm -rf -- /opt/elsewhere
  motu_link_alone
}

motu_link_alone() {
  local option="" rule=/etc/udev/rules.d/99-motu-mk5.rules
  checkout fresh
  for option in --uninstall --refresh-updater; do
    host 1.0.1 ""
    rm -f -- "${rule}"
    attempt /run/checkout/fresh/deploy/linux-setup.sh --motu-link "${option}"
    expect "--motu-link ${option} is refused" \
      "${RC}/$([[ -e "${rule}" ]] && echo installed || echo nothing)/$(installed)" 2/nothing/1.0.1
  done
}

older_binary_beside_running_service() {
  local unit=/etc/systemd/system/cuemix-web.service
  checkout fresh
  latest v1.0.1
  host 1.0.1 ""
  mkdir -p /opt/elsewhere
  printf '#!/bin/sh\necho "cuemix-web 1.2.0"\n' >/opt/elsewhere/cuemix-web
  chmod 0755 /opt/elsewhere/cuemix-web
  printf '[Service]\nExecStart=/opt/elsewhere/cuemix-web --config /etc/cuemix-web/config.toml\n' >"${unit}"
  attempt proxmox_install
  expect "proxmox_install with an older ${BIN} beside a newer running service: refused" \
    "$([[ "${RC}" -ne 0 ]] && echo refused)/$(grep -c 'not downgrading' <<<"${OUT}")/$(grep -c '^ExecStart=/opt/elsewhere/' "${unit}")" refused/1/1
  rm -rf -- /opt/elsewhere "${unit}"
}

source_builds() {
  checkout fresh "$(public_key new)"
  printf '127.0.0.1 static.rust-lang.org nodejs.org\n' >>/etc/hosts
  fresh proxmox_install ""
  expect "no release and no --from-source: nothing is built" \
    "$([[ "${RC}" -ne 0 ]] && echo refused)/$(grep -c 'building from main' <<<"${OUT}")/$(grep -c -- '--from-source' <<<"${OUT}")" refused/0/1
  rm -f -- /usr/local/bin/cuemix-web /etc/systemd/system/cuemix-web.service
  attempt proxmox_install --from-source
  expect "--from-source builds from main" "$(grep -c 'building from main' <<<"${OUT}")" 1
  attempt /run/checkout/current/deploy/proxmox-setup.sh --update --ctid 100 --from-source
  expect "--from-source is refused with --update" "${RC}/$(grep -c 'from-source' <<<"${OUT}")" 1/1
}

group_proxmox() {
  floors_and_downgrades proxmox_install
  installs proxmox_install
  reads_installed_unprivileged proxmox_install
  older_binary_beside_running_service
  source_builds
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
  latest v1.0.1
  "group_${group}"
  printf 'group %s: %s checks, %s failed\n' "${group}" "${CHECKS}" "${FAILS}"
  [[ "${CHECKS}" -gt 0 ]] || FAILS=1
  TOTAL_FAILS=$((TOTAL_FAILS + FAILS))
done
[[ "${TOTAL_FAILS}" -eq 0 ]]

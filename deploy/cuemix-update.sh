#!/usr/bin/env bash

set -euo pipefail
umask 022

REPO="lejeanf/cuemix-web"
API_BASE="https://api.github.com/repos/${REPO}"
RELEASE_BASE="https://github.com/${REPO}/releases/download"
RELEASE_PAGE="https://github.com/${REPO}/releases/tag"

BIN="/usr/local/bin/cuemix-web"
PREV="${BIN}.prev"
NEW="${BIN}.new"
CONF_FILE="/etc/cuemix-web/config.toml"
SERVICE="cuemix-web"
DEFAULT_PORT=8080
HEALTH_TIMEOUT=15
LOCK_FILE="/run/cuemix-update.lock"
PRIVATE_DIR="/var/lib/cuemix-update"
MIN_VERSION="1.0.0"
FLOOR=""
FLOOR_FILE="${PRIVATE_DIR}/floor"
MINISIGN_PUBKEY="RWTxWgSl7IUZDBxrtECGrknytSBEpWhayE2Ih4+JE32hDyzpVFkezjGo"
CHECK_UID=65534
CHECK_GID=65534
LOCK_WAIT=0
FEATURES='"pin","check"'
TAG_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
RELEASE_TAG_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
REQUEST_MAX_BYTES=64
RELEASES_FETCH=30
RELEASES_KEEP=20

EXIT_UPDATE_AVAILABLE=10
EXIT_USAGE=2
EXIT_LOCKED=4
EXIT_ROLLED_BACK=5
EXIT_ROLLBACK_FAILED=6

DRY_RUN=0
CHECK=0
ROLLBACK=0
PRE=0
FORCE=0
PIN_SET=0
PIN=""
STATUS_FILE=""
RUN_REQUEST=""
RESULT_FILE=""
REQUEST_TAG=""
RELEASES_JSON="[]"
LATEST_STABLE=""
LATEST_PRE=""
CHANNEL=""
TAG=""
VERSION=""
INSTALLED="unreadable"
TARGET=""
WORKDIR=""
PAYLOAD=""
PAYLOAD_KIND=""
NEW_SRC=""

if [[ -t 1 && -z "${NO_COLOR:-}" ]]; then
  C_RED=$'\033[31m'; C_GREEN=$'\033[32m'; C_YELLOW=$'\033[33m'
  C_BOLD=$'\033[1m'; C_RESET=$'\033[0m'
else
  C_RED=""; C_GREEN=""; C_YELLOW=""; C_BOLD=""; C_RESET=""
fi

syslog_note() {
  if [[ "${DRY_RUN}" -eq 0 ]] && command -v logger >/dev/null 2>&1; then
    logger -t cuemix-update -- "$*" 2>/dev/null || true
  fi
}

log_info() { printf '%s[info]%s  %s\n' "${C_GREEN}" "${C_RESET}" "$*"; syslog_note "$*"; }
log_warn() { printf '%s[warn]%s  %s\n' "${C_YELLOW}" "${C_RESET}" "$*" >&2; syslog_note "warning: $*"; }
log_err()  { printf '%s[error]%s %s\n' "${C_RED}" "${C_RESET}" "$*" >&2; syslog_note "error: $*"; }
log_step() { printf '\n%s==> %s%s\n' "${C_BOLD}" "$*" "${C_RESET}"; }
dry()      { printf '%s[dry-run]%s %s\n' "${C_YELLOW}" "${C_RESET}" "$*"; }
fail()     { local code="$1"; shift; log_err "$*"; exit "${code}"; }
die()      { fail 1 "$@"; }

run() {
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    dry "$*"
    return 0
  fi
  "$@"
}

# shellcheck disable=SC2329
cleanup() {
  local rc=$?
  if [[ -n "${WORKDIR}" && -d "${WORKDIR}" ]]; then
    rm -rf -- "${WORKDIR}"
  fi
  exit "${rc}"
}

usage() {
  cat <<'USAGE'
cuemix-web manual updater

Downloads a cuemix-web release from GitHub, verifies its sha256, swaps the
binary in (the previous one is kept as cuemix-web.prev), restarts the service
and checks /api/health. A failed update is rolled back automatically.

Usage:
  sudo cuemix-update [options]

Options:
  --check                 Print installed and available versions, change nothing.
                          Exit 0 when up to date, 10 when an update is available.
  --pre                   Consider pre-releases too (newest release overall).
                          Default: [update] channel in config.toml ("stable", or
                          "prerelease" which implies --pre).
  --status-file PATH      With --check (or --run-request): also write the result as
                          JSON to PATH (read by the web UI): installed and latest
                          versions, the newest releases, and the "features" this
                          updater supports.
  --version vX.Y.Z[-pre]  Install this exact release tag, newer or older than the
                          installed one (older = a downgrade; the same sha256,
                          health check and rollback apply).
  --run-request FILE      What the web UI's request unit runs: FILE is untrusted
                          input written by the unprivileged web service. At most
                          64 bytes: empty (newest release of the channel) or one
                          release tag vX.Y.Z[-pre]; anything else is refused. FILE
                          is removed, the install runs, and the exit code is
                          written to --result-file.
  --result-file PATH      With --run-request: "CODE TIMESTAMP [TAG]" is written here.
  --force                 Reinstall even when that version is already installed, or
                          install a release older than the floor (releases that lack a
                          security or serious bug fix; the web UI can never do this).
  --wait-lock             Wait up to 60 s for another cuemix-update to finish instead
                          of exiting with code 4 (used by --run-request).
  --rollback              Restore the previous binary (cuemix-web.prev).
  -n, --dry-run           Print what would happen, change nothing.
  -h, --help              Show this help and exit.

Exit codes:
  0   success, or already up to date
  10  --check: an update is available
  1   error (nothing changed, or the change was reverted)
  2   usage error
  4   another cuemix-update is running
  5   update failed and was rolled back to the previous version
  6   rollback failed: the service needs manual attention

Requires root. Installed binary: /usr/local/bin/cuemix-web. The HTTP port is
read from [network] http_bind in /etc/cuemix-web/config.toml (default 8080).
Configuration and state (/etc/cuemix-web, /var/lib/cuemix-web) are never touched.
USAGE
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      -h|--help) usage; exit 0 ;;
      -n|--dry-run) DRY_RUN=1 ;;
      --check) CHECK=1 ;;
      --rollback) ROLLBACK=1 ;;
      --pre) PRE=1 ;;
      --force) FORCE=1 ;;
      --wait-lock) LOCK_WAIT=60 ;;
      --version)
        [[ $# -ge 2 ]] || fail "${EXIT_USAGE}" "--version requires a tag, e.g. --version v0.2.0"
        PIN="$2"
        PIN_SET=1
        shift
        ;;
      --version=*) PIN="${1#--version=}"; PIN_SET=1 ;;
      --status-file)
        [[ $# -ge 2 ]] || fail "${EXIT_USAGE}" "--status-file requires a path"
        STATUS_FILE="$2"
        shift
        ;;
      --run-request)
        [[ $# -ge 2 ]] || fail "${EXIT_USAGE}" "--run-request requires a path"
        RUN_REQUEST="$2"
        shift
        ;;
      --result-file)
        [[ $# -ge 2 ]] || fail "${EXIT_USAGE}" "--result-file requires a path"
        RESULT_FILE="$2"
        shift
        ;;
      *) log_err "unknown option: $1"; usage >&2; exit "${EXIT_USAGE}" ;;
    esac
    shift
  done
}

validate_args() {
  if [[ "${ROLLBACK}" -eq 1 && ( "${CHECK}" -eq 1 || "${PRE}" -eq 1 || "${PIN_SET}" -eq 1 || "${FORCE}" -eq 1 ) ]]; then
    fail "${EXIT_USAGE}" "--rollback cannot be combined with --check, --pre, --version or --force"
  fi
  if [[ "${PRE}" -eq 1 && "${PIN_SET}" -eq 1 ]]; then
    fail "${EXIT_USAGE}" "--pre and --version are mutually exclusive"
  fi
  if [[ "${CHECK}" -eq 1 && "${FORCE}" -eq 1 ]]; then
    fail "${EXIT_USAGE}" "--force has no effect with --check"
  fi
  if [[ -n "${STATUS_FILE}" && "${CHECK}" -eq 0 && -z "${RUN_REQUEST}" ]]; then
    fail "${EXIT_USAGE}" "--status-file only works with --check or --run-request"
  fi
  if [[ -n "${RUN_REQUEST}" ]]; then
    if [[ "${CHECK}" -eq 1 || "${ROLLBACK}" -eq 1 || "${PRE}" -eq 1 || "${PIN_SET}" -eq 1 || "${FORCE}" -eq 1 || "${DRY_RUN}" -eq 1 ]]; then
      fail "${EXIT_USAGE}" "--run-request cannot be combined with --check, --rollback, --pre, --version, --force or --dry-run"
    fi
    [[ -n "${RESULT_FILE}" ]] || fail "${EXIT_USAGE}" "--run-request requires --result-file"
  elif [[ -n "${RESULT_FILE}" ]]; then
    fail "${EXIT_USAGE}" "--result-file only works with --run-request"
  fi
  if [[ "${PIN_SET}" -eq 1 ]]; then
    [[ "${PIN}" == v* ]] || PIN="v${PIN}"
    [[ "${PIN}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] \
      || fail "${EXIT_USAGE}" "invalid version '${PIN}' (expected vX.Y.Z or vX.Y.Z-pre)"
  fi
}

require_root() {
  if [[ "$(id -u)" -ne 0 ]]; then
    die "this script must run as root (try: sudo $0 $*)"
  fi
}

require_commands() {
  local cmd
  for cmd in curl sha256sum tar install mv systemctl flock timeout mktemp awk head tr wc dd; do
    command -v "${cmd}" >/dev/null 2>&1 || die "required command not found: ${cmd}"
  done
}

acquire_lock() {
  exec 9>"${LOCK_FILE}" || die "cannot open lock file ${LOCK_FILE}"
  if [[ "${LOCK_WAIT}" -gt 0 ]]; then
    flock -w "${LOCK_WAIT}" 9 || fail "${EXIT_LOCKED}" "another cuemix-update is still running after ${LOCK_WAIT}s (lock: ${LOCK_FILE})"
  else
    flock -n 9 || fail "${EXIT_LOCKED}" "another cuemix-update is already running (lock: ${LOCK_FILE})"
  fi
}

unprivileged() {
  if [[ "$(id -u)" -ne 0 ]]; then
    "$@"
  elif command -v setpriv >/dev/null 2>&1; then
    env -i PATH=/usr/bin:/bin setpriv --reuid="${CHECK_UID}" --regid="${CHECK_GID}" --clear-groups --no-new-privs -- "$@"
  elif command -v runuser >/dev/null 2>&1; then
    env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin runuser -u nobody -- "$@"
  else
    return 126
  fi
}

binary_version() {
  local out=""
  if [[ -x "$1" ]]; then
    out="$(unprivileged timeout 10 "$1" --version 2>/dev/null || true)"
  fi
  out="${out%%$'\n'*}"
  if [[ "${out}" =~ ^cuemix-web[[:space:]]+([^[:space:]]+)$ ]]; then
    printf '%s' "${BASH_REMATCH[1]}"
    return 0
  fi
  return 1
}

installed_version() {
  binary_version "${BIN}" || die "cuemix-web is not installed at ${BIN}; run deploy/linux-setup.sh first"
}

read_installed() {
  local version=""
  version="$(binary_version "${BIN}" || true)"
  if [[ "${version}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    INSTALLED="${version}"
  else
    INSTALLED="unreadable"
  fi
}

health_url() {
  local line="" bind="" host="" port=""
  if [[ -r "${CONF_FILE}" ]]; then
    line="$(sed -n '/^[[:space:]]*\[network\][[:space:]]*$/,/^[[:space:]]*\[/ s/^[[:space:]]*http_bind[[:space:]]*=//p' "${CONF_FILE}" | head -n 1 || true)"
    bind="${line%%#*}"
    bind="${bind//[\"\' ]/}"
  fi
  port="${bind##*:}"
  [[ "${bind}" == *:* && "${port}" =~ ^[0-9]{1,5}$ ]] || { bind=""; port="${DEFAULT_PORT}"; }
  host="${bind%:*}"
  if [[ "${host}" == "[::]" ]]; then
    host="[::1]"
  elif [[ "${host}" == "0.0.0.0" || ! "${host}" =~ ^([0-9]{1,3}(\.[0-9]{1,3}){3}|\[[0-9A-Fa-f:.]+\])$ ]]; then
    host="127.0.0.1"
  fi
  printf 'http://%s:%s/api/health' "${host}" "${port}"
}

running_version() {
  local body="" version_re='"version"[[:space:]]*:[[:space:]]*"([0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?)"'
  body="$(curl -gfsS --max-time 3 "$(health_url)" 2>/dev/null || true)"
  if [[ "${body}" =~ ${version_re} ]]; then
    printf '%s' "${BASH_REMATCH[1]}"
  else
    printf 'unreadable'
  fi
}

config_channel() {
  local line="" ch=""
  if [[ -r "${CONF_FILE}" ]]; then
    line="$(sed -n '/^[[:space:]]*\[update\][[:space:]]*$/,/^[[:space:]]*\[/ s/^[[:space:]]*channel[[:space:]]*=//p' "${CONF_FILE}" | head -n 1 || true)"
    ch="${line%%#*}"
    ch="${ch//[\" ]/}"
  fi
  case "${ch}" in
    prerelease|pre|alpha|beta) printf 'prerelease' ;;
    *) printf 'stable' ;;
  esac
}

apply_channel() {
  CHANNEL="$(config_channel)"
  if [[ "${PRE}" -eq 0 && "${PIN_SET}" -eq 0 && "${CHANNEL}" == "prerelease" ]]; then
    PRE=1
  fi
  if [[ "${PRE}" -eq 1 ]]; then
    CHANNEL="prerelease"
  fi
}

json_tag() {
  if [[ -n "$1" ]]; then
    printf '"%s"' "$1"
  else
    printf 'null'
  fi
}

private_dir() {
  if [[ ! -e "${PRIVATE_DIR}" && ! -L "${PRIVATE_DIR}" ]]; then
    mkdir -m 0700 -- "${PRIVATE_DIR}" || die "cannot create ${PRIVATE_DIR}"
  fi
  if [[ -L "${PRIVATE_DIR}" || ! -d "${PRIVATE_DIR}" ]]; then
    die "${PRIVATE_DIR} must be a real directory"
  fi
  if [[ "$(stat -c %u -- "${PRIVATE_DIR}")" != "$(id -u)" ]] || (( 0$(stat -c %a -- "${PRIVATE_DIR}") & 022 )); then
    die "${PRIVATE_DIR} must be owned by the user running this script and not writable by others"
  fi
}

remove_planted_directory() {
  if [[ -d "$1" && ! -L "$1" ]]; then
    log_warn "removing the directory planted at $1"
    rm -rf --one-file-system -- "$1"
  fi
}

atomic_publish() {
  local file="$1" text="$2" tmp="" dest_dir=""
  dest_dir="$(dirname -- "${file}")"
  [[ "${dest_dir}" != "${PRIVATE_DIR}" ]] || private_dir
  remove_planted_directory "${file}"
  tmp="${dest_dir}/.publish.$$.${RANDOM}${RANDOM}"
  if ! printf '%s\n' "${text}" | dd of="${tmp}" conv=excl status=none; then
    die "cannot create a temporary file for ${file}"
  fi
  if ! mv -fT -- "${tmp}" "${file}"; then
    rm -f -- "${tmp}"
    die "cannot publish ${file}"
  fi
}

write_status() {
  local installed="$1" update="$2" json=""
  [[ -n "${STATUS_FILE}" ]] || return 0
  [[ "${installed}" =~ ^[0-9A-Za-z.+-]+$ ]] || installed="unknown"
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    dry "would write ${STATUS_FILE}"
    return 0
  fi
  json="$(printf '{"installed":"%s","latest":"%s","tag":"%s","channel":"%s","update_available":%s,"checked_at":"%s","release_url":"%s/%s","features":[%s],"latest_stable":%s,"latest_pre":%s,"min_version":"v%s","releases":%s}' \
    "${installed}" "${VERSION}" "${TAG}" "${CHANNEL}" "${update}" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "${RELEASE_PAGE}" "${TAG}" \
    "${FEATURES}" "$(json_tag "${LATEST_STABLE}")" "$(json_tag "${LATEST_PRE}")" "${FLOOR:-${MIN_VERSION}}" "${RELEASES_JSON}")"
  atomic_publish "${STATUS_FILE}" "${json}"
}

api_tag() {
  local path="$1" json="" tag=""
  json="$(curl -fsSL -H 'Accept: application/vnd.github+json' "${API_BASE}/${path}" 2>/dev/null)" \
    || die "GitHub API request failed (${path}); check network access and that the release exists"
  tag="$(printf '%s\n' "${json}" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1 || true)"
  [[ -n "${tag}" ]] || die "no release tag in the GitHub API response for ${path}"
  printf '%s' "${tag}"
}

release_rows() {
  local json=""
  json="$(curl -fsSL -H 'Accept: application/vnd.github+json' "${API_BASE}/releases?per_page=${RELEASES_FETCH}" 2>/dev/null)" || return 1
  printf '%s\n' "${json}" | awk '
    /^  \{[[:space:]]*$/ { tag = ""; draft = "false"; pre = "false"; pub = ""; next }
    /^    "tag_name": *"/ { v = $0; sub(/^    "tag_name": *"/, "", v); sub(/".*$/, "", v); tag = v; next }
    /^    "draft": *(true|false)/ { draft = ($0 ~ /true/) ? "true" : "false"; next }
    /^    "prerelease": *(true|false)/ { pre = ($0 ~ /true/) ? "true" : "false"; next }
    /^    "published_at": *"/ { v = $0; sub(/^    "published_at": *"/, "", v); sub(/".*$/, "", v); pub = v; next }
    /^  \},?[[:space:]]*$/ { if (tag != "" && draft == "false") printf "%s\t%s\t%s\n", tag, pre, pub; tag = "" }
  ' || true
}

highest_tag() {
  local rows="" tag="" rest="" best=""
  rows="$(release_rows)" || die "GitHub API request failed (releases); check network access"
  while IFS=$'\t' read -r tag rest; do
    [[ "${tag}" =~ ${RELEASE_TAG_RE} ]] || continue
    if [[ -z "${best}" ]] || version_newer "${tag}" "${best}"; then
      best="${tag}"
    fi
  done <<<"${rows}"
  [[ -n "${best}" ]] || die "no release tag in the GitHub API response for releases"
  printf '%s' "${best}"
}

resolve_target() {
  if [[ "${PIN_SET}" -eq 1 ]]; then
    TAG="$(api_tag "releases/tags/${PIN}")"
  elif [[ "${PRE}" -eq 1 ]]; then
    TAG="$(highest_tag)"
  else
    TAG="$(api_tag 'releases/latest')"
  fi
  [[ "${TAG}" =~ ${RELEASE_TAG_RE} ]] || die "unexpected release tag from GitHub: ${TAG}"
  VERSION="${TAG#v}"
}

fetch_releases() {
  local rows="" tag="" pre="" published="" published_json="" items="" count=0
  RELEASES_JSON="[]"
  LATEST_STABLE=""
  LATEST_PRE=""
  if ! rows="$(release_rows)"; then
    log_warn "could not list the releases from GitHub; the status will not offer a version choice"
    return 0
  fi
  if [[ -z "${rows}" ]]; then
    log_warn "no release found in the GitHub list; the status will not offer a version choice"
    return 0
  fi
  effective_floor
  while IFS=$'\t' read -r tag pre published; do
    [[ "${tag}" =~ ${TAG_RE} ]] || continue
    tag_pinnable "${tag}" || continue
    if [[ "${pre}" == "true" || "${tag}" == *-* ]]; then
      pre="true"
    else
      pre="false"
    fi
    if [[ "${published}" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$ ]]; then
      published_json="\"${published}\""
    else
      published_json="null"
    fi
    if [[ "${pre}" == "true" ]]; then
      if [[ -z "${LATEST_PRE}" ]] || version_newer "${tag}" "${LATEST_PRE}"; then LATEST_PRE="${tag}"; fi
    else
      if [[ -z "${LATEST_STABLE}" ]] || version_newer "${tag}" "${LATEST_STABLE}"; then LATEST_STABLE="${tag}"; fi
    fi
    if (( count < RELEASES_KEEP )); then
      [[ -z "${items}" ]] || items+=","
      items+="$(printf '{"tag":"%s","version":"%s","prerelease":%s,"published_at":%s}' "${tag}" "${tag#v}" "${pre}" "${published_json}")"
      count=$((count + 1))
    fi
  done <<<"${rows}"
  RELEASES_JSON="[${items}]"
  log_info "listed ${count} releases (latest stable: ${LATEST_STABLE:-none}, latest pre-release: ${LATEST_PRE:-none})"
}

detect_target() {
  local machine=""
  machine="$(uname -m)"
  case "${machine}" in
    x86_64) TARGET="x86_64-unknown-linux-musl" ;;
    aarch64|arm64) TARGET="aarch64-unknown-linux-musl" ;;
    armv7l|armv6l)
      TARGET="armv7-unknown-linux-musleabihf"
      if [[ "${machine}" == "armv6l" ]]; then
        log_warn "armv6l (e.g. Raspberry Pi Zero/1): the armv7 build may not run; check the release notes"
      fi
      ;;
    *) die "unsupported architecture: ${machine} (supported: x86_64, aarch64, armv7l)" ;;
  esac
}

fetch_asset() {
  local name="$1" url="${RELEASE_BASE}/${TAG}/$1"
  curl -fsSL -o "${WORKDIR}/${name}" "${url}" 2>/dev/null || return 1
  curl -fsSL -o "${WORKDIR}/${name}.sha256" "${url}.sha256" 2>/dev/null || return 1
  curl -fsSL --max-filesize 4096 -o "${WORKDIR}/${name}.minisig" "${url}.minisig" 2>/dev/null || return 1
}

accepted_keys() {
  local key="$1" key_format='^RW[A-Za-z0-9+/]{54}$'
  if [[ "${key}" =~ ${key_format} ]]; then
    printf '%s\n' "${key}"
  fi
}

verify_signature() {
  local file="$1" name="$2" version="$3" keys="" key="" comment=""
  keys="$(accepted_keys "${MINISIGN_PUBKEY}")"
  [[ -n "${keys}" ]] || { log_err "this cuemix-update has no valid release signing key, so ${version} cannot be checked (README, Updating)"; return 1; }
  command -v minisign >/dev/null 2>&1 || { log_err "minisign is not installed (apt-get install minisign)"; return 1; }
  while IFS= read -r key; do
    comment="$(minisign -V -P "${key}" -m "${file}" -x "${file}.minisig" -Q 2>/dev/null </dev/null)" || continue
    if [[ "${comment}" == "cuemix-web ${name}" ]]; then
      return 0
    fi
  done <<<"${keys}"
  return 1
}

fetch_payload() {
  local tarball="cuemix-web-${TAG}-${TARGET}.tar.gz"
  local deb="cuemix-web-${TAG}-${TARGET}.deb"
  log_step "Download ${TAG} (${TARGET})"
  if fetch_asset "${tarball}"; then
    PAYLOAD="${tarball}"
    PAYLOAD_KIND="tar"
  else
    log_warn "${tarball} is not available; falling back to the .deb payload"
    fetch_asset "${deb}" || die "neither ${tarball} nor ${deb} (with its .sha256 and .minisig) could be downloaded for ${TAG}"
    PAYLOAD="${deb}"
    PAYLOAD_KIND="deb"
  fi
  if ! verify_signature "${WORKDIR}/${PAYLOAD}" "${PAYLOAD}" "${VERSION}"; then
    die "signature check failed for ${PAYLOAD}: it was not signed under this name by the cuemix-web release key (installed: ${INSTALLED}); nothing was installed"
  fi
  if ! (cd -- "${WORKDIR}" && sha256sum -c "${PAYLOAD}.sha256" >/dev/null); then
    die "sha256 verification failed for ${PAYLOAD}; nothing was installed"
  fi
  log_info "downloaded ${PAYLOAD}: signature and sha256 verified"
}

extract_payload() {
  local dir="${WORKDIR}/payload"
  mkdir -m 0755 -- "${dir}"
  case "${PAYLOAD_KIND}" in
    tar)
      tar -xzf "${WORKDIR}/${PAYLOAD}" -C "${dir}" --no-same-owner --no-same-permissions -- cuemix-web \
        || die "cannot unpack ${PAYLOAD}"
      NEW_SRC="${dir}/cuemix-web"
      ;;
    deb)
      command -v dpkg-deb >/dev/null 2>&1 || die "dpkg-deb is needed to unpack the .deb payload"
      dpkg-deb -x "${WORKDIR}/${PAYLOAD}" "${dir}" || die "cannot unpack ${PAYLOAD}"
      NEW_SRC="${dir}/usr/bin/cuemix-web"
      ;;
  esac
  if [[ -L "${NEW_SRC}" || ! -f "${NEW_SRC}" ]]; then
    die "release payload ${PAYLOAD} does not contain cuemix-web as a regular file"
  fi
  chmod 0755 -- "${NEW_SRC}"
}

verify_new_binary() {
  local reported=""
  reported="$(binary_version "${NEW_SRC}" || true)"
  if [[ "${reported}" != "${VERSION}" ]]; then
    die "the new binary reports '${reported:-nothing}' instead of ${VERSION}; nothing was installed"
  fi
  log_info "new binary runs and reports ${reported}"
}

atomic_replace() {
  run install -m 0755 -- "$1" "${NEW}"
  run mv -f -- "${NEW}" "${BIN}"
}

restart_service() {
  run systemctl restart "${SERVICE}"
}

wait_healthy() {
  local expected="$1" url="" body="" esc="" vre="" deadline=0
  url="$(health_url)"
  esc="${expected//./\\.}"
  vre="\"version\"[[:space:]]*:[[:space:]]*\"${esc}\""
  deadline=$((SECONDS + HEALTH_TIMEOUT))
  while :; do
    body="$(curl -gfsS --max-time 3 "${url}" 2>/dev/null || true)"
    if [[ "${body}" =~ \"status\"[[:space:]]*:[[:space:]]*\"ok\" && "${body}" =~ ${vre} ]]; then
      log_info "health check passed: ${url} -> ${body}"
      return 0
    fi
    if (( SECONDS >= deadline )); then
      break
    fi
    sleep 1
  done
  log_err "health check failed after ${HEALTH_TIMEOUT}s: ${url} answered '${body:-no response}' (expected status ok, version ${expected})"
  return 1
}

print_journal() {
  log_warn "last 30 journal lines of ${SERVICE}:"
  journalctl -u "${SERVICE}" -n 30 --no-pager || true
}

rollback_after_failure() {
  local target="$1" reason="$2" prev_version=""
  log_err "update to ${target} failed: ${reason}"
  [[ -f "${PREV}" ]] || { print_journal; fail "${EXIT_ROLLBACK_FAILED}" "no ${PREV} to restore; fix ${SERVICE} manually"; }
  log_warn "restoring the previous binary from ${PREV}"
  atomic_replace "${PREV}"
  prev_version="$(binary_version "${PREV}" || true)"
  if restart_service && wait_healthy "${prev_version}"; then
    print_journal
    fail "${EXIT_ROLLED_BACK}" "rolled back to ${prev_version}; ${target} was not kept (see journal above)"
  fi
  print_journal
  fail "${EXIT_ROLLBACK_FAILED}" "rollback to ${prev_version:-unknown} did not become healthy; check: systemctl status ${SERVICE}"
}

do_check() {
  local current="" hint="sudo cuemix-update" update="false"
  current="$(installed_version)"
  read_installed
  resolve_target
  log_info "installed: ${current}   available: ${VERSION} (${TAG}, channel ${CHANNEL})"
  if [[ "${PIN_SET}" -eq 1 ]]; then
    [[ "${current}" == "${VERSION}" ]] || update="true"
  elif [[ "${INSTALLED}" == "unreadable" ]] || version_newer "${VERSION}" "${current}"; then
    update="true"
  fi
  if [[ -n "${STATUS_FILE}" ]]; then
    remove_planted_directory "${STATUS_FILE%/*}/update-check-request"
    fetch_releases
  fi
  write_status "${current}" "${update}"
  if [[ "${update}" == "false" ]]; then
    log_info "up to date"
    exit 0
  fi
  if [[ "${PRE}" -eq 1 ]]; then
    hint+=" --pre"
  fi
  if [[ "${PIN_SET}" -eq 1 ]]; then
    hint+=" --version ${PIN}"
  fi
  log_info "update available; install it with: ${hint}"
  exit "${EXIT_UPDATE_AVAILABLE}"
}

version_at_least() {
  local tag="${1#v}" floor="${2#v}" core="" pre="" i=0
  local -a a=() b=()
  core="${tag%%-*}"
  [[ "${tag}" == *-* ]] && pre="${tag#*-}"
  IFS=. read -r -a a <<<"${core}"
  IFS=. read -r -a b <<<"${floor}"
  for i in 0 1 2; do
    if (( 10#${a[i]:-0} > 10#${b[i]:-0} )); then return 0; fi
    if (( 10#${a[i]:-0} < 10#${b[i]:-0} )); then return 1; fi
  done
  [[ -z "${pre}" ]]
}

version_newer() {
  local va="${1#v}" vb="${2#v}" a_pre="" b_pre="" x="" y="" i=0 LC_ALL=C
  local -a a_core=() b_core=() a_ids=() b_ids=()
  [[ "${va}" != *-* ]] || a_pre="${va#*-}"
  [[ "${vb}" != *-* ]] || b_pre="${vb#*-}"
  IFS=. read -r -a a_core <<<"${va%%-*}"
  IFS=. read -r -a b_core <<<"${vb%%-*}"
  for i in 0 1 2; do
    if (( 10#${a_core[i]:-0} > 10#${b_core[i]:-0} )); then return 0; fi
    if (( 10#${a_core[i]:-0} < 10#${b_core[i]:-0} )); then return 1; fi
  done
  [[ "${a_pre}" != "${b_pre}" ]] || return 1
  [[ -n "${a_pre}" ]] || return 0
  [[ -n "${b_pre}" ]] || return 1
  IFS=. read -r -a a_ids <<<"${a_pre}"
  IFS=. read -r -a b_ids <<<"${b_pre}"
  for (( i = 0; i < ${#a_ids[@]} && i < ${#b_ids[@]}; i++ )); do
    x="${a_ids[i]}" y="${b_ids[i]}"
    [[ "${x}" != "${y}" ]] || continue
    if [[ "${x}" =~ ^[0-9]+$ && "${y}" =~ ^[0-9]+$ ]]; then
      (( 10#${x} > 10#${y} ))
      return
    fi
    [[ ! "${x}" =~ ^[0-9]+$ ]] || return 1
    [[ ! "${y}" =~ ^[0-9]+$ ]] || return 0
    [[ "${x}" > "${y}" ]]
    return
  done
  (( ${#a_ids[@]} > ${#b_ids[@]} ))
}

local_floor() {
  local floor="${MIN_VERSION}" raw=""
  if [[ -f "${FLOOR_FILE}" && ! -L "${FLOOR_FILE}" ]]; then
    raw="$(head -c 64 -- "${FLOOR_FILE}" 2>/dev/null | tr -d '[:space:]' || true)"
  fi
  if [[ "${raw}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] && version_at_least "v${raw}" "${floor}"; then
    floor="${raw}"
  fi
  printf '%s' "${floor}"
}

tag_pinnable() {
  version_at_least "$1" "${FLOOR:-$(local_floor)}"
}

effective_floor() {
  local raw="" dir="" tag="" known=""
  [[ -z "${FLOOR}" ]] || return 0
  known="$(local_floor)"
  FLOOR="${known}"
  tag="$(curl -fsSL --max-time 10 -H 'Accept: application/vnd.github+json' "${API_BASE}/releases/latest" 2>/dev/null \
    | sed -n 's/^  "tag_name": *"\([^"]*\)".*/\1/p' | head -n 1 || true)"
  [[ "${tag}" =~ ${TAG_RE} ]] || return 0
  dir="$(mktemp -d)" || return 0
  chmod 0711 -- "${dir}"
  if curl -fsSL --max-time 10 --max-filesize 64 -o "${dir}/min-version" "${RELEASE_BASE}/${tag}/min-version" 2>/dev/null \
    && curl -fsSL --max-time 10 --max-filesize 4096 -o "${dir}/min-version.minisig" "${RELEASE_BASE}/${tag}/min-version.minisig" 2>/dev/null; then
    chmod 0644 -- "${dir}/min-version" "${dir}/min-version.minisig"
    raw="$(head -c 64 -- "${dir}/min-version" | tr -d '[:space:]')"
    raw="${raw#v}"
    if [[ ! "${raw}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
      log_warn "the newest release's min-version is not one X.Y.Z version; ignoring it"
      raw=""
    elif ! verify_signature "${dir}/min-version" "min-version ${tag}" "${raw}"; then
      log_warn "the newest release's min-version is not signed by the release key for ${tag}; ignoring it"
      raw=""
    fi
  fi
  rm -rf -- "${dir}"
  if [[ -n "${raw}" ]] && version_at_least "v${raw}" "${known}"; then
    FLOOR="${raw}"
    if [[ "${FLOOR}" != "${known}" && "${DRY_RUN}" -eq 0 ]]; then
      atomic_publish "${FLOOR_FILE}" "${FLOOR}"
    fi
  fi
  if [[ "${FLOOR}" != "${MIN_VERSION}" ]]; then
    log_info "the newest release raises the floor: releases older than v${FLOOR} are refused"
  fi
}

read_request() {
  local file="$1" raw=""
  REQUEST_TAG=""
  if [[ -L "${file}" || ! -f "${file}" ]]; then
    log_err "update request refused: it is not a regular file"
    return 1
  fi
  raw="$({ timeout 5 dd if="${file}" iflag=nofollow,nonblock bs=$((REQUEST_MAX_BYTES + 1)) count=1 status=none 2>/dev/null | LC_ALL=C tr -c 'A-Za-z0-9.\n\r\t -' '?'; } || true; printf x)"
  raw="${raw%x}"
  if (( ${#raw} > REQUEST_MAX_BYTES )); then
    log_err "update request refused: larger than ${REQUEST_MAX_BYTES} bytes"
    return 1
  fi
  raw="${raw#"${raw%%[![:space:]]*}"}"
  raw="${raw%"${raw##*[![:space:]]}"}"
  if [[ -z "${raw}" ]]; then
    return 0
  fi
  if [[ ! "${raw}" =~ ${TAG_RE} ]]; then
    log_err "update request refused: it does not hold exactly one release tag (vX.Y.Z[-pre])"
    return 1
  fi
  if ! tag_pinnable "${raw}"; then
    log_err "update request refused: releases older than v$(local_floor) lack security or serious bug fixes"
    return 1
  fi
  REQUEST_TAG="${raw}"
}

write_result() {
  local text=""
  text="$1 $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  if [[ -n "$2" ]]; then
    text+=" $2"
  fi
  atomic_publish "${RESULT_FILE}" "${text}"
}

do_run_request() {
  local self="" rc=0 ok=1
  local -a args=()
  self="$(readlink -f -- "${BASH_SOURCE[0]}" 2>/dev/null || true)"
  [[ -n "${self}" && -x "${self}" ]] || self="$0"
  if [[ ! -e "${RUN_REQUEST}" && ! -L "${RUN_REQUEST}" ]]; then
    log_info "no update request at ${RUN_REQUEST}; nothing to do"
    exit 0
  fi
  read_request "${RUN_REQUEST}" || ok=0
  rm -rf --one-file-system -- "${RUN_REQUEST}" 2>/dev/null || true
  if [[ "${ok}" -eq 1 ]]; then
    if [[ -n "${REQUEST_TAG}" ]]; then
      args=(--version "${REQUEST_TAG}")
      log_info "update requested from the web UI: ${REQUEST_TAG}"
    else
      log_info "update requested from the web UI: newest release of the channel"
    fi
    "${self}" --wait-lock ${args[@]+"${args[@]}"} || rc=$?
  else
    rc="${EXIT_USAGE}"
  fi
  write_result "${rc}" "${REQUEST_TAG}"
  if [[ -n "${STATUS_FILE}" ]]; then
    "${self}" --wait-lock --check --status-file "${STATUS_FILE}" || true
  fi
  exit 0
}

do_rollback() {
  local current="" prev_version=""
  [[ -f "${PREV}" ]] || die "no previous binary at ${PREV}; nothing to roll back to"
  current="$(binary_version "${BIN}" || true)"
  prev_version="$(binary_version "${PREV}" || true)"
  [[ -n "${prev_version}" ]] || die "${PREV} does not run (--version failed); refusing to roll back"
  log_step "Roll back ${SERVICE}"
  log_info "rolling back: ${current:-unknown} -> ${prev_version}"
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    dry "would install ${PREV} over ${BIN}, restart ${SERVICE}, then check $(health_url) for ${prev_version}"
    exit 0
  fi
  atomic_replace "${PREV}"
  if restart_service && wait_healthy "${prev_version}"; then
    log_info "rolled back to ${prev_version}"
    exit 0
  fi
  print_journal
  fail "${EXIT_ROLLBACK_FAILED}" "rollback to ${prev_version} was applied but the service is not healthy; check: systemctl status ${SERVICE}"
}

do_update() {
  local current="" newest="" tarball=""
  [[ -e "${BIN}" || -L "${BIN}" ]] || die "cuemix-web is not installed at ${BIN}; run deploy/linux-setup.sh first"
  read_installed
  current="${INSTALLED}"
  resolve_target
  log_info "installed: ${current}   available: ${VERSION} (${TAG})"
  effective_floor
  newest="${current}"
  if [[ "${newest}" == "unreadable" && "${FORCE}" -eq 0 ]]; then
    newest="$(running_version)"
  fi
  if [[ "${PIN_SET}" -eq 0 && "${newest}" != "unreadable" ]] && version_newer "${newest}" "${VERSION}"; then
    log_info "cuemix-web ${newest} is newer than ${VERSION}; nothing to do (--version installs an older release)"
    exit 0
  fi
  if ! version_at_least "${TAG}" "${FLOOR}"; then
    if [[ "${FORCE}" -eq 0 ]]; then
      fail "${EXIT_USAGE}" "${TAG} is older than v${FLOOR}, the oldest release with every security and serious bug fix; refusing (a root shell can override with --version ${TAG} --force)"
    fi
    log_warn "${TAG} is older than v${FLOOR} and lacks security or serious bug fixes; installing anyway (--force)"
  fi
  if [[ "${current}" == "${VERSION}" && "${FORCE}" -eq 0 ]]; then
    log_info "cuemix-web ${VERSION} is already installed; nothing to do (use --force to reinstall)"
    exit 0
  fi
  detect_target
  tarball="cuemix-web-${TAG}-${TARGET}.tar.gz"

  if [[ "${DRY_RUN}" -eq 1 ]]; then
    log_step "Plan (dry run)"
    dry "download ${tarball} (or the .deb) and its .sha256 from ${RELEASE_BASE}/${TAG}/"
    dry "verify the minisign signature and sha256, unpack, and require the new binary to report ${VERSION}"
    dry "keep ${BIN} as ${PREV}, install the new binary as ${NEW}, mv -f over ${BIN}"
    dry "systemctl restart ${SERVICE}; poll $(health_url) for ${HEALTH_TIMEOUT}s"
    dry "on failure: restore ${PREV}, restart, check health, print journal, exit ${EXIT_ROLLED_BACK}"
    exit 0
  fi

  WORKDIR="$(mktemp -d)"
  chmod 0711 -- "${WORKDIR}"
  fetch_payload
  extract_payload
  verify_new_binary

  log_step "Install ${VERSION}"
  if [[ "${current}" == "unreadable" ]]; then
    log_warn "the installed binary does not run; it is not kept as ${PREV}"
  else
    run install -m 0755 -- "${BIN}" "${PREV}.tmp"
    run mv -f -- "${PREV}.tmp" "${PREV}"
    log_info "previous binary kept as ${PREV} (${current})"
  fi
  atomic_replace "${NEW_SRC}"

  log_step "Restart ${SERVICE} and check health"
  if restart_service && wait_healthy "${VERSION}"; then
    log_info "updated cuemix-web ${current} -> ${VERSION}"
    log_info "release notes: ${RELEASE_PAGE}/${TAG}"
    exit 0
  fi
  rollback_after_failure "${VERSION}" "restart or health check failed"
}

main() {
  trap cleanup EXIT
  parse_args "$@"
  validate_args
  require_root "$@"
  require_commands
  if [[ -n "${RUN_REQUEST}" ]]; then
    do_run_request
  fi
  acquire_lock
  apply_channel

  if [[ "${DRY_RUN}" -eq 1 ]]; then
    log_warn "dry run: no changes will be made"
  fi

  if [[ "${ROLLBACK}" -eq 1 ]]; then
    do_rollback
  elif [[ "${CHECK}" -eq 1 ]]; then
    do_check
  else
    do_update
  fi
}

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  main "$@"
fi

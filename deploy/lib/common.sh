# shellcheck shell=bash

# shellcheck disable=SC2034
UPDATE_UNITS=(cuemix-update-check.service cuemix-update-check.timer cuemix-update-check-request.path cuemix-update-request.path cuemix-update-request.service)

if [[ -t 1 && -z "${NO_COLOR:-}" ]]; then
  C_RED=$'\033[31m'; C_GREEN=$'\033[32m'; C_YELLOW=$'\033[33m'
  C_BOLD=$'\033[1m'; C_RESET=$'\033[0m'
else
  C_RED=""; C_GREEN=""; C_YELLOW=""; C_BOLD=""; C_RESET=""
fi

log_info() { printf '%s[info]%s  %s\n' "${C_GREEN}" "${C_RESET}" "$*"; }
log_warn() { printf '%s[warn]%s  %s\n' "${C_YELLOW}" "${C_RESET}" "$*" >&2; }
log_err()  { printf '%s[error]%s %s\n' "${C_RED}" "${C_RESET}" "$*" >&2; }
log_step() { printf '\n%s==> %s%s\n' "${C_BOLD}" "$*" "${C_RESET}"; }
die()      { log_err "$*"; exit 1; }

run() {
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    printf '%s[dry-run]%s %s\n' "${C_YELLOW}" "${C_RESET}" "$*"
    return 0
  fi
  "$@"
}

cleanup() {
  local rc=$?
  if [[ -n "${WORKDIR}" && -d "${WORKDIR}" ]]; then
    rm -rf -- "${WORKDIR}"
  fi
  exit "${rc}"
}
trap cleanup EXIT

install_if_changed() {
  local src="$1" dst="$2" mode="$3"
  if [[ -f "${dst}" ]] && cmp -s -- "${src}" "${dst}"; then
    log_info "unchanged: ${dst}"
    return 1
  fi
  run install -m "${mode}" -- "${src}" "${dst}"
  log_info "installed: ${dst}"
  return 0
}

key_in_file() {
  { sed -n '2p' "$1" 2>/dev/null || true; } | tr -d '[:space:]'
}

unprivileged() {
  if [[ "$(id -u)" -ne 0 ]]; then
    "$@"
  elif command -v setpriv >/dev/null 2>&1; then
    env -i PATH=/usr/bin:/bin setpriv --reuid=65534 --regid=65534 --clear-groups --no-new-privs -- "$@"
  elif command -v runuser >/dev/null 2>&1; then
    env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin runuser -u nobody -- "$@"
  else
    return 126
  fi
}

installed_release() {
  local bin="$1" unit="$2" version=""
  if [[ -e "${unit}" ]]; then
    bin="$(sed -n '/^ExecStart=/ { s/^ExecStart=\([^ ]*\).*/\1/p; q; }' "${unit}")"
  elif [[ ! -e "${bin}" && ! -L "${bin}" ]]; then
    printf 'none'
    return 0
  fi
  version="$(unprivileged timeout 10 "${bin}" --version 2>/dev/null </dev/null || true)"
  version="${version#cuemix-web }"
  if [[ "${version}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    printf '%s' "${version}"
  else
    printf 'unreadable'
  fi
}

accepted_keys() {
  local version="$1" installed="$2" current="$3" next="$4"
  local key_format='^RW[A-Za-z0-9+/]{54}$' major_0='^0\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
  if [[ "${next}" =~ ${key_format} ]]; then
    printf '%s\n' "${next}"
  fi
  if [[ "${version}" =~ ${major_0} && ( "${installed}" == none || "${installed}" =~ ${major_0} ) && "${current}" =~ ${key_format} ]]; then
    printf '%s\n' "${current}"
  fi
}

HOST_FLOOR_FILE=/var/lib/cuemix-update/floor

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

host_floor() {
  local floor="$1" raw=""
  if [[ -f "$2" && ! -L "$2" ]]; then
    raw="$(head -c 64 -- "$2" 2>/dev/null | tr -d '[:space:]' || true)"
  fi
  if [[ "${raw}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] && version_newer "${raw}" "${floor}"; then
    floor="${raw}"
  fi
  printf '%s' "${floor}"
}

installed_is_newer() {
  [[ "$1" != none && "$1" != unreadable ]] && version_newer "$1" "$2"
}

verify_release() {
  local file="$1" name="$2" version="$3" installed="$4" current="$5" next="$6" key="" comment=""
  while IFS= read -r key; do
    [[ -n "${key}" ]] || continue
    comment="$(minisign -V -P "${key}" -m "${file}" -x "${file}.minisig" -Q 2>/dev/null </dev/null)" || continue
    if [[ "${comment}" == "cuemix-web ${name}" ]]; then
      return 0
    fi
  done <<<"$(accepted_keys "${version}" "${installed}" "${current}" "${next}")"
  return 1
}

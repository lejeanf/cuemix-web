# shellcheck shell=bash
# Shared by deploy/linux-setup.sh and deploy/proxmox-setup.sh (sourced; both need a
# repository checkout anyway). cuemix-update.sh stays self-contained: it is copied alone.
#
# The sourcing script defines DRY_RUN and WORKDIR before using run() or exiting.

# Hourly release check and installs requested from the web UI (deploy/systemd).
# shellcheck disable=SC2034 # read by the sourcing script
UPDATE_UNITS=(cuemix-update-check.service cuemix-update-check.timer cuemix-update-check-request.path cuemix-update-request.path cuemix-update-request.service)

# ---------------------------------------------------------------------------
# Logging (colors only on an interactive terminal, honours NO_COLOR)
# ---------------------------------------------------------------------------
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

# run CMD... : execute, or only print the command under --dry-run.
run() {
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    printf '%s[dry-run]%s %s\n' "${C_YELLOW}" "${C_RESET}" "$*"
    return 0
  fi
  "$@"
}

cleanup() {
  # Capture the exit status first and re-exit with it: bash otherwise lets
  # the last trap command decide the script's exit status.
  local rc=$?
  if [[ -n "${WORKDIR}" && -d "${WORKDIR}" ]]; then
    rm -rf -- "${WORKDIR}"
  fi
  exit "${rc}"
}
trap cleanup EXIT

# install_if_changed SRC DST MODE : install unless DST already has the same
# content. Returns 1 when nothing changed.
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

accepted_keys() {
  local key="$1" key_format='^RW[A-Za-z0-9+/]{54}$'
  if [[ "${key}" =~ ${key_format} ]]; then
    printf '%s\n' "${key}"
  fi
}

verify_release() {
  local file="$1" name="$2" release_key="$3" key="" comment=""
  while IFS= read -r key; do
    [[ -n "${key}" ]] || continue
    comment="$(minisign -V -P "${key}" -m "${file}" -x "${file}.minisig" -Q 2>/dev/null </dev/null)" || continue
    if [[ "${comment}" == "cuemix-web ${name}" ]]; then
      return 0
    fi
  done <<<"$(accepted_keys "${release_key}")"
  return 1
}

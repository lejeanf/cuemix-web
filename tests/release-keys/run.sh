#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: tests/release-keys/run.sh [--mutants] [--old-helper FILE]

Runs the updater and the setup scripts in throwaway containers, against a fake
GitHub and throwaway signing keys. Needs docker.

  --mutants          Break the code in each way listed in mutate.py; every
                     mutation must turn at least one check red.
  --old-helper FILE  Use FILE as the updater installed before the new key.
USAGE
}

DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd -- "${DIR}/../.." && pwd)"
IMAGE="cuemix-release-keys-test"
JOBS="${JOBS:-4}"
SHARDS=("rules floor equality remember" "updater comments refresh installed" "next proxmox newer" "linux requests hostside rollback")
MUTANTS=0
OLD_HELPER=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --mutants) MUTANTS=1 ;;
    --old-helper)
      [[ -f "${2:-}" ]] || { echo "--old-helper needs a file" >&2; exit 2; }
      OLD_HELPER=(-v "$(cd -- "$(dirname -- "$2")" && pwd)/$(basename -- "$2"):/old-helper.sh:ro")
      shift
      ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
  shift
done

export MSYS_NO_PATHCONV=1
if [[ -n "${MSYSTEM:-}" ]]; then
  DIR="$(cygpath -m "${DIR}")"
  REPO="$(cygpath -m "${REPO}")"
fi

docker build -q -t "${IMAGE}" "${DIR}" >/dev/null
LOGS="$(mktemp -d)"
trap 'rm -rf -- "${LOGS:?}"; docker image rm "${IMAGE}" >/dev/null 2>&1 || true' EXIT

run_groups() {
  local log="$1" mutation="$2"
  shift 2
  docker run --rm -v "${REPO}:/repo:ro" ${OLD_HELPER[@]+"${OLD_HELPER[@]}"} "${IMAGE}" \
    bash /repo/tests/release-keys/cases.sh "${mutation}" "$@" >"${LOGS}/${log}" 2>&1
}

wait_for_slot() {
  while (( $(jobs -rp | wc -l) >= JOBS )); do sleep 0.1; done
}

if [[ "${MUTANTS}" -eq 0 ]]; then
  for i in "${!SHARDS[@]}"; do
    wait_for_slot
    read -r -a groups <<<"${SHARDS[i]}"
    { run_groups "shard${i}" "" "${groups[@]}" || touch "${LOGS}/failed"; } &
  done
  wait
  for i in "${!SHARDS[@]}"; do cat "${LOGS}/shard${i}"; done
  if [[ -e "${LOGS}/failed" ]]; then
    echo "release keys: FAILED"
    exit 1
  fi
  echo "release keys: all groups passed"
  exit 0
fi

groups_for() {
  case "$1" in
    updater-*) echo rules updater comments floor next installed remember newer requests hostside ;;
    linux-*) echo linux ;;
    proxmox-*) echo proxmox ;;
    *) echo rules linux proxmox ;;
  esac
}

must_be_red_for() {
  case "$1" in
    installers-*) echo linux proxmox ;;
  esac
}

mapfile -t mutations < <(docker run --rm -v "${REPO}:/repo:ro" "${IMAGE}" python3 /repo/tests/release-keys/mutate.py)
(( ${#mutations[@]} > 0 )) || { echo "no mutation listed" >&2; exit 1; }
for mutation in "${mutations[@]}"; do
  wait_for_slot
  read -r -a groups <<<"$(groups_for "${mutation}")"
  run_groups "${mutation}" "${mutation}" "${groups[@]}" &
done
wait
survivors=0
for mutation in "${mutations[@]}"; do
  log="${LOGS}/${mutation}"
  read -r -a groups <<<"$(groups_for "${mutation}")"
  if [[ "$(grep -c '^group .* checks, ' "${log}" || true)" -ne "${#groups[@]}" ]]; then
    cat "${log}"
    echo "${mutation}: not every group finished"
    exit 1
  fi
  red="$(grep -c '^FAIL' "${log}" || true)"
  missed=""
  for group in $(must_be_red_for "${mutation}"); do
    grep -Eq "^group ${group}: .* checks, [1-9][0-9]* failed" "${log}" || missed+=" ${group}"
  done
  if (( red == 0 )) || [[ -n "${missed}" ]]; then
    echo "SURVIVED  ${mutation}${missed:+ (green in:${missed})}"
    survivors=$((survivors + 1))
    continue
  fi
  echo "caught    ${mutation}: ${red} checks red"
  sed -n 's/^group \(.*\): .* checks, \([1-9][0-9]*\) failed$/            \2 in \1/p' "${log}"
  sed -n 's/^FAIL  \(.*\) (expected.*/              \1/p' "${log}" | grep -E '^ *(case|min-version|tag|linux|proxmox)' | head -n 6 || true
done
echo "mutations: ${#mutations[@]}, survived: ${survivors}"
(( survivors == 0 ))

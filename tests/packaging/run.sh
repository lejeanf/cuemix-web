#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: tests/packaging/run.sh docker|deb|linux|proxmox [--mutants]

Installs cuemix-web one way, saves a preset, restarts and reads it back. Needs
docker, cargo-deb and PACKAGE_BINARY (a static x86_64 musl cuemix-web).

  --mutants   Break that install in each way listed in mutate.py; each mutation
              must fail the check it names.
USAGE
}

VARIANT="${1:-}"
case "${VARIANT}" in
  docker|deb|linux|proxmox) ;;
  -h|--help) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac
MUTANTS=0
[[ "${2:-}" != --mutants ]] || MUTANTS=1

DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd -- "${DIR}/../.." && pwd)"
TARGET=x86_64-unknown-linux-musl
IMAGE=cuemix-packaging-machine
MACHINE=cuemix-packaging
APP=cuemix-web:smoke
: "${PACKAGE_BINARY:?set PACKAGE_BINARY to a static x86_64 musl cuemix-web}"
PACKAGE_BINARY="$(realpath -- "${PACKAGE_BINARY}")"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "${REPO}/Cargo.toml" | head -n 1)"
TAG="v${VERSION}"
WORK="$(mktemp -d)"
COMPOSE=()

cleanup() {
  docker rm -f "${MACHINE}" >/dev/null 2>&1 || true
  if (( ${#COMPOSE[@]} > 0 )); then
    "${COMPOSE[@]}" down -v >/dev/null 2>&1 || true
  fi
  rm -rf -- "${WORK:?}"
}
trap cleanup EXIT

stage() {
  local mutation="$1" tree="${WORK}/tree"
  rm -rf -- "${tree:?}"
  mkdir -p "${tree}"
  (cd "${REPO}" && git ls-files -z --cached --others --exclude-standard | xargs -0 cp --parents -t "${tree}")
  [[ -z "${mutation}" ]] || python3 "${DIR}/mutate.py" "${mutation}" "${tree}"
}

smoke() { python3 "${DIR}/smoke.py" "$@"; }

check() {
  local label="$1"
  shift
  if "$@"; then
    printf 'ok    %s\n' "${label}"
  else
    printf 'FAIL  %s\n' "${label}"
    return 1
  fi
}

run_docker() {
  local tree="${WORK}/tree" compose="${WORK}/compose" rc=0
  mkdir -p "${tree}/dist/amd64" "${compose}/config"
  install -m 0755 "${PACKAGE_BINARY}" "${tree}/dist/amd64/cuemix-web"
  docker build -q --platform linux/amd64 -t "${APP}" -f "${tree}/deploy/Dockerfile" "${tree}" >/dev/null
  cp "${tree}/deploy/docker-compose.yml" "${compose}/docker-compose.yml"
  printf 'services:\n  cuemix-web:\n    image: %s\n    pull_policy: never\n' "${APP}" >"${compose}/override.yml"
  COMPOSE=(docker compose -p cuemix-smoke -f "${compose}/docker-compose.yml" -f "${compose}/override.yml")
  "${COMPOSE[@]}" down -v >/dev/null 2>&1
  {
    check "the container starts" "${COMPOSE[@]}" up -d &&
      check "the server answers" smoke up &&
      check "the preset is saved" smoke save smoke &&
      check "the container is removed" "${COMPOSE[@]}" down &&
      check "the container is recreated" "${COMPOSE[@]}" up -d &&
      check "the preset survives a restart" smoke has smoke
  } || rc=1
  [[ "${rc}" -eq 0 ]] || "${COMPOSE[@]}" logs --tail 20
  "${COMPOSE[@]}" down -v >/dev/null 2>&1
  return "${rc}"
}

run_machine() {
  local tree="${WORK}/tree" assets="${WORK}/assets" name="cuemix-web-${TAG}-${TARGET}" _
  mkdir -p "${assets}" "${tree}/target/${TARGET}/release"
  install -m 0755 "${PACKAGE_BINARY}" "${tree}/target/${TARGET}/release/cuemix-web"
  tar -czf "${assets}/${name}.tar.gz" -C "${tree}/target/${TARGET}/release" cuemix-web
  env -u CARGO_TARGET_DIR "${tree}/deploy/deb/build.sh" "${TARGET}" "${assets}/${name}.deb" >/dev/null
  rm -rf -- "${tree:?}/target"

  docker rm -f "${MACHINE}" >/dev/null 2>&1 || true
  docker run -d --privileged --cgroupns=private --tmpfs /run --tmpfs /run/lock --name "${MACHINE}" "${IMAGE}" >/dev/null
  for _ in $(seq 1 60); do
    case "$(docker exec "${MACHINE}" systemctl is-system-running 2>/dev/null || true)" in
      running|degraded) break ;;
    esac
    sleep 0.5
  done
  docker exec "${MACHINE}" mkdir -p /smoke
  docker cp "${tree}" "${MACHINE}:/smoke/tree"
  docker cp "${assets}" "${MACHINE}:/smoke/assets"
  local rc=0
  docker exec "${MACHINE}" bash /smoke/tree/tests/packaging/inside.sh "${VARIANT}" "${TAG}" || rc=$?
  [[ "${rc}" -eq 0 ]] || docker exec "${MACHINE}" journalctl -u cuemix-web -n 20 --no-pager || true
  docker rm -f "${MACHINE}" >/dev/null
  return "${rc}"
}

run_once() {
  stage "$1"
  if [[ "${VARIANT}" == docker ]]; then
    run_docker
  else
    run_machine
  fi
}

[[ "${VARIANT}" == docker ]] || docker build -q -t "${IMAGE}" "${DIR}/machine" >/dev/null

if [[ "${MUTANTS}" -eq 0 ]]; then
  set +e
  (set -e; run_once "")
  rc=$?
  set -e
  if (( rc == 0 )); then
    echo "packaging ${VARIANT}: passed"
  else
    echo "packaging ${VARIANT}: FAILED"
  fi
  exit "${rc}"
fi

listing="$(python3 "${DIR}/mutate.py" --list "${VARIANT}")"
[[ -n "${listing}" ]] || { echo "no mutation listed for ${VARIANT}" >&2; exit 1; }
survivors=0
total=0
while IFS=$'\t' read -r mutation expected <&3; do
  total=$((total + 1))
  log="${WORK}/${mutation}.log"
  set +e
  (set -e; run_once "${mutation}") >"${log}" 2>&1
  rc=$?
  set -e
  if (( rc != 0 )) && grep -qxF "FAIL  ${expected}" "${log}"; then
    echo "caught    ${mutation}: ${expected}"
  else
    cat "${log}"
    echo "SURVIVED  ${mutation} (expected a failure of: ${expected})"
    survivors=$((survivors + 1))
  fi
done 3<<<"${listing}"
echo "mutations: ${total}, survived: ${survivors}"
(( survivors == 0 ))

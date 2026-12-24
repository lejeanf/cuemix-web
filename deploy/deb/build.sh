#!/usr/bin/env bash
set -euo pipefail

[[ $# -eq 2 ]] || { echo "usage: deploy/deb/build.sh TARGET OUTPUT.deb" >&2; exit 2; }
target="$1"
output="$2"
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

assets=target/deb-assets
rm -rf -- "${assets}"
mkdir -p -- "${assets}"
sed 's|^ExecStart=/usr/local/bin/cuemix-web |ExecStart=/usr/bin/cuemix-web |' deploy/cuemix-web.service >"${assets}/cuemix-web.service"
grep -q '^ExecStart=/usr/bin/cuemix-web ' "${assets}/cuemix-web.service" \
  || { echo "deploy/cuemix-web.service has no ExecStart to rewrite" >&2; exit 1; }
sed 's|@HELPER@|/usr/lib/cuemix-web/motu-linklocal|' deploy/99-motu-mk5.rules.template >"${assets}/99-motu-mk5.rules"
sed 's|@ADDR@|169.254.254.1/16|' deploy/motu-linklocal.sh >"${assets}/motu-linklocal"

cargo deb --no-build --no-strip --target "${target}" --output "${output}"

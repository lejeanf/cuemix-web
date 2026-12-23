#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
	echo "::error file=$1::$2" >&2
	exit 1
}

check_key() {
	local file="$1" variable="$2" key="" pinned="" stated="" id=""
	[[ -f "${file}" ]] || fail "${file}" "${file} is missing (README, Releases)"
	key="$(sed -n '2p' "${file}" | tr -d '[:space:]')"
	pinned="$(sed -n "s/^${variable}=\"\([^\"]*\)\"\$/\1/p" deploy/cuemix-update.sh)"
	stated="$(sed -n '1s/^untrusted comment: minisign public key \([0-9A-F]*\)$/\1/p' "${file}")"
	[[ "${key}" =~ ^RW[A-Za-z0-9+/]{54}$ ]] || fail "${file}" "line 2 of ${file} is not a minisign Ed25519 public key"
	[[ "${key}" == "${pinned}" ]] || fail deploy/cuemix-update.sh "${variable} must equal the key in ${file}"
	id="$(printf '%s' "${key}" | base64 -d | od -An -tx1 -j2 -N8 | awk '{ for (i = NF; i > 0; i--) printf "%s", toupper($i) }')"
	[[ -n "${stated}" && "$(printf '%16s' "${stated}" | tr ' ' 0)" == "${id}" ]] ||
		fail "${file}" "line 1 of ${file} names key '${stated}', but line 2 is key ${id}"
	echo "${file}: ${id} ${key}"
}

rule_in() {
	sed -n '/^accepted_keys() {$/,/^}$/p' "$1"
}

check_key deploy/minisign.pub MINISIGN_PUBKEY
[[ ! -e deploy/minisign-next.pub ]] ||
	fail deploy/minisign-next.pub "deploy/minisign-next.pub is left over: one release key signs every version"
! grep -q '^MINISIGN_PUBKEY_NEXT=' deploy/cuemix-update.sh ||
	fail deploy/cuemix-update.sh "MINISIGN_PUBKEY_NEXT is left over: one release key signs every version"
rule="$(rule_in deploy/cuemix-update.sh)"
[[ -n "${rule}" && "${rule}" == "$(rule_in deploy/lib/common.sh)" ]] ||
	fail deploy/lib/common.sh "accepted_keys differs between deploy/cuemix-update.sh and deploy/lib/common.sh"
echo "accepted_keys: same $(wc -l <<<"${rule}") lines in deploy/cuemix-update.sh and deploy/lib/common.sh"

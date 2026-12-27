#!/bin/bash
# Works with the update key in ANIMA_UPDATE_KEY, which make-update-key.sh made.
#
#   scripts/sign-update.sh public           its public half, for update-key.txt
#   scripts/sign-update.sh VERSION FOLDER   describes the update for macOS in the
#                                           folder in update.json, and signs that
set -euo pipefail
fail() { echo "::error::$*" >&2; exit 1; }
[ -n "${ANIMA_UPDATE_KEY:-}" ] ||
  fail "The secret ANIMA_UPDATE_KEY is missing. scripts/make-update-key.sh makes it and keeps a copy for you."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The key is 32 random bytes. OpenSSL wants to be told what they are.
(
  umask 077
  { printf '\x30\x2e\x02\x01\x00\x30\x05\x06\x03\x2b\x65\x70\x04\x22\x04\x20'
    base64 --decode <<< "$ANIMA_UPDATE_KEY"; } > "$work/key.der"
) || fail "ANIMA_UPDATE_KEY is not a key."
[ "$(wc -c < "$work/key.der")" -eq 48 ] || fail "ANIMA_UPDATE_KEY is not a key."

# The one that comes with macOS does not know this kind of key.
openssl=
for o in openssl /opt/homebrew/opt/openssl@3/bin/openssl /usr/local/opt/openssl@3/bin/openssl; do
  if "$o" pkey -inform DER -in "$work/key.der" -pubout -outform DER -out "$work/public.der" 2>/dev/null; then
    openssl=$o
    break
  fi
done
[ -n "$openssl" ] || fail "OpenSSL 3 is needed."

if [ "${1:-}" = public ]; then
  tail -c 32 "$work/public.der" | base64
  exit
fi
version=${1:?usage: $0 VERSION FOLDER}
cd "${2:?usage: $0 VERSION FOLDER}"
file=Anima-$version-macOS-update.zip
[ -f "$file" ] || fail "There is no $file."
hash=$("$openssl" dgst -sha256 -r "$file" | cut -d ' ' -f 1)
size=$(($(wc -c < "$file")))
printf '{"version":"%s","files":{"macos":{"name":"%s","size":%s,"sha256":"%s"}}}\n' \
  "$version" "$file" "$size" "$hash" > update.json
"$openssl" pkeyutl -sign -rawin -keyform DER -inkey "$work/key.der" -in update.json -out "$work/update.sig"
base64 < "$work/update.sig" | tr -d '\n' > update.sig
cat update.json

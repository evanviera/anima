#!/bin/bash
# Finds missing or wrong signing secrets before a release is built.
set -euo pipefail
fail() { echo "::error::$*" >&2; exit 1; }
missing=()
for name in APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID KEYCHAIN_PASSWORD; do
  [ -n "${!name:-}" ] || missing+=("$name")
done
[ ${#missing[@]} = 0 ] || fail "These secrets are missing: ${missing[*]}"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
(umask 077; base64 --decode <<< "$APPLE_CERTIFICATE" > "$work/certificate.p12" 2>/dev/null) ||
  fail "APPLE_CERTIFICATE is not base64."
# Keychain Access writes the older kind of file.
read_certificates() { openssl pkcs12 "$@" -in "$work/certificate.p12" -nokeys -passin env:APPLE_CERTIFICATE_PASSWORD; }
read_certificates > "$work/all.pem" 2>/dev/null || read_certificates -legacy > "$work/all.pem" 2>/dev/null ||
  fail "APPLE_CERTIFICATE does not open with APPLE_CERTIFICATE_PASSWORD."
awk -v dir="$work" '/BEGIN CERT/ { n++ } n { print > (dir "/one." n ".pem") }' "$work/all.pem"
for one in "$work"/one.*.pem; do
  [ -f "$one" ] || continue
  subject=$(openssl x509 -in "$one" -noout -subject -nameopt multiline)
  if [[ $subject == *"Developer ID Application: "*"($APPLE_TEAM_ID)"* ]]; then
    openssl x509 -in "$one" -noout -checkend 86400 >/dev/null || fail "The certificate has expired."
    echo "The certificate is fine. $(openssl x509 -in "$one" -noout -enddate)"
    exit 0
  fi
done
fail "APPLE_CERTIFICATE holds no Developer ID Application certificate of the team in APPLE_TEAM_ID."

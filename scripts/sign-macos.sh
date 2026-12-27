#!/bin/bash
# Signs Anima.app with a Developer ID, has it notarized by Apple, and puts it
# into a disk image, and into a zip file for updates:
# scripts/sign-macos.sh Anima.zip FOLDER
#
# With ANIMA_NOTARY_PROFILE it uses the certificate in the keychain of this Mac
# and the Apple account that notarytool keeps there under that name. Without it
# everything comes from the environment, by the names of the GitHub secrets.
# WITHOUT_NOTARIZING=1 stops short of asking Apple, to try out the rest.
set -euo pipefail
zip=${1:?usage: $0 ANIMA.ZIP FOLDER}
out=${2:?usage: $0 ANIMA.ZIP FOLDER}
: "${APPLE_TEAM_ID:?}"
notarize=true
if [ "${WITHOUT_NOTARIZING:-}" = 1 ]; then notarize=false; fi
profile=${ANIMA_NOTARY_PROFILE:-}
if [ -z "$profile" ]; then
  : "${APPLE_CERTIFICATE:?}" "${APPLE_CERTIFICATE_PASSWORD:?}" "${KEYCHAIN_PASSWORD:?}"
  if $notarize; then : "${APPLE_ID:?}" "${APPLE_PASSWORD:?}"; fi
fi

fail() { echo "::error::$*" >&2; exit 1; }
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Which keychain to look into. Empty for the ones of this Mac.
in_keychain=()

# Puts the certificate and the account of the secrets into a keychain that is
# gone afterwards.
own_keychain() {
  keychain=$work/signing.keychain-db
  before=$(security list-keychains -d user | tr -d '"')
  clean_up() {
    # shellcheck disable=SC2086
    security list-keychains -d user -s $before || true
    security delete-keychain "$keychain" 2>/dev/null || true
    rm -rf "$work"
  }
  trap clean_up EXIT
  security create-keychain -p "$KEYCHAIN_PASSWORD" "$keychain"
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$keychain"
  (umask 077; base64 --decode <<< "$APPLE_CERTIFICATE" > "$work/certificate.p12")
  security import "$work/certificate.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" -f pkcs12 -T /usr/bin/codesign
  rm "$work/certificate.p12"
  # Apple's certificate between theirs and ours, in case it was not exported.
  if curl -fsS --retry 3 -o "$work/apple.cer" https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer; then
    security import "$work/apple.cer" -k "$keychain" >/dev/null 2>&1 || true
  fi
  security set-key-partition-list -S apple-tool:,apple: -s -k "$KEYCHAIN_PASSWORD" "$keychain" >/dev/null
  # shellcheck disable=SC2086
  security list-keychains -d user -s "$keychain" $before
  in_keychain=(--keychain "$keychain")
  profile=anima
  if $notarize; then
    # Checks the account before anything takes long.
    xcrun notarytool store-credentials anima --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" \
      --team-id "$APPLE_TEAM_ID" --keychain "$keychain" >/dev/null ||
      fail "Apple does not accept APPLE_ID, APPLE_PASSWORD (an app-specific password) and APPLE_TEAM_ID together."
  fi
}

echo "== The certificate"
if [ -z "$profile" ]; then own_keychain; fi
identity=$(security find-identity -v -p codesigning ${keychain:+"$keychain"} |
  awk -v team="($APPLE_TEAM_ID)" '/"Developer ID Application: / && index($0, team) { print $2; exit }')
[ -n "$identity" ] || fail "There is no valid Developer ID Application certificate of the team $APPLE_TEAM_ID."

# The bash of macOS takes an empty list for a missing one, hence the "+".
sign() { codesign --force --timestamp ${in_keychain[@]+"${in_keychain[@]}"} --sign "$identity" "$@"; }
notarytool() {
  local what=$1
  shift
  xcrun notarytool "$what" "$@" --keychain-profile "$profile" ${in_keychain[@]+"${in_keychain[@]}"}
}

notarized() {
  local answer id status
  answer=$(notarytool submit "$1" \
    --wait --timeout 60m --output-format json) || true
  id=$(plutil -extract id raw -o - - <<< "$answer" 2>/dev/null) || id=
  status=$(plutil -extract status raw -o - - <<< "$answer" 2>/dev/null) || status=
  echo "$(basename "$1"): ${status:-no answer}"
  [ "$status" = Accepted ] && return
  echo "$answer"
  if [ -n "$id" ]; then
    notarytool log "$id" || true
  fi
  fail "Apple did not notarize $(basename "$1"). Its reasons are above."
}

echo "== The app"
ditto -x -k "$zip" "$work/image"
app=$work/image/Anima.app
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
# Without this the system keeps the microphone from a signed app.
cat > "$work/entitlements.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.device.audio-input</key><true/>
</dict>
</plist>
PLIST
sign --options runtime --entitlements "$work/entitlements.plist" "$app"
codesign --verify --strict --verbose=2 "$app"
if $notarize; then
  ditto -c -k --keepParent "$app" "$work/Anima.zip"
  notarized "$work/Anima.zip"
  xcrun stapler staple "$app"
  spctl --assess --type execute --verbose=2 "$app"
fi

echo "== The update"
ditto -c -k --keepParent "$app" "$out/Anima-$version-macOS-update.zip"

echo "== The disk image"
dmg=$out/Anima-$version-macOS.dmg
ln -s /Applications "$work/image/Applications"
# Now and then the system still holds on to the folder.
for try in 1 2 3 4 5; do
  hdiutil create -volname Anima -srcfolder "$work/image" -fs HFS+ -format UDZO -ov -quiet "$dmg" && break
  [ "$try" -lt 5 ] || fail "The disk image could not be made."
  sleep 5
done
sign "$dmg"
codesign --verify --strict --verbose=2 "$dmg"
if $notarize; then
  notarized "$dmg"
  xcrun stapler staple "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
fi
(cd "$out" && shasum -a 256 "$(basename "$dmg")")

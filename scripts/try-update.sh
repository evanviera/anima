#!/bin/bash
# Lets a signed Anima update itself, on macOS, from the files in a folder:
# scripts/try-update.sh FOLDER
set -euo pipefail
# With it, cd says where it went, and that ends up in the path below.
unset CDPATH
folder=$(cd "${1:?usage: $0 FOLDER}" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "::error::$*" >&2; exit 1; }
app=$work/here/Anima.app
ditto -x -k "$folder"/Anima-*-macOS-update.zip "$work/here"
update() { ANIMA_UPDATES="file://$1" "$app/Contents/MacOS/anima" update --again; }
which() { stat -f %i "$app"; }
before=$(which)

echo "== Something that is not signed"
cp -R "$folder" "$work/changed"
sed -i '' 's/"size"/ "size"/' "$work/changed/update.json"
if update "$work/changed"; then fail "It took news that somebody had changed."; fi

echo "== A damaged download"
cp -R "$folder" "$work/damaged"
for zip in "$work"/damaged/*-update.zip; do
  printf 'x' | dd of="$zip" bs=1 seek=5000 conv=notrunc 2>/dev/null
done
if update "$work/damaged"; then fail "It took a damaged download."; fi
[ "$(which)" = "$before" ] || fail "The app was replaced all the same."

echo "== The update"
update "$folder"
[ "$(which)" != "$before" ] || fail "The app was not replaced."
codesign --verify --strict --verbose=2 "$app"
"$app/Contents/MacOS/anima" --version
[ "$(ls -A "$work/here")" = Anima.app ] || fail "Something was left behind: $(ls -A "$work/here")"

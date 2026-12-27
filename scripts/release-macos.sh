#!/bin/bash
# Builds, signs, notarizes and publishes Anima for macOS, all on this Mac:
#
#   scripts/release-macos.sh            the release of the version in Cargo.toml
#   scripts/release-macos.sh --draft    the same, but leaves it as a draft
#   scripts/release-macos.sh --check    only looks whether everything is there,
#                                       and asks for what is missing
#
# It releases the commit that is checked out, which has to be on GitHub. It
# needs a "Developer ID Application" certificate in the keychain and two things
# that it asks for once: the Apple account, which Apple's own tool keeps in the
# keychain, and where the file with the update key is, which is remembered in
# the settings of this copy of the repository.
set -euo pipefail
# With it, cd says where it went, and that ends up in what is read from it.
unset CDPATH
cd "$(dirname "$0")/.."
export ANIMA_NOTARY_PROFILE=${ANIMA_NOTARY_PROFILE:-anima}
draft=false
check=false
for arg in "$@"; do
  case $arg in
    --draft) draft=true ;;
    --check) check=true ;;
    *) sed -n '2,/^set/s/^# \{0,1\}//p' "$0"; exit 1 ;;
  esac
done

say() { echo "== $*"; }
fail() { echo "Stopped: $*" >&2; exit 1; }
asking() { [ -t 0 ] && [ -t 1 ]; }

say "What this Mac has"
# Rust from Homebrew can only build for this kind of Mac.
[ -x "$HOME/.cargo/bin/rustup" ] && PATH=$HOME/.cargo/bin:$PATH
command -v rustup >/dev/null || fail "rustup is missing. Get it from https://rustup.rs"
command -v gh >/dev/null || fail "GitHub's command line tool is missing. Get it with: brew install gh"
gh auth status --hostname github.com >/dev/null 2>&1 || fail "you are not signed in to GitHub. Do so with: gh auth login"
rustup target add x86_64-apple-darwin aarch64-apple-darwin 2>/dev/null
security find-identity -v -p codesigning | grep -m 1 -o '"Developer ID Application: .*"' ||
  fail "there is no Developer ID Application certificate in the keychain."

APPLE_TEAM_ID=$(security find-identity -v -p codesigning |
  sed -n 's/.*"Developer ID Application: .*(\([A-Z0-9]\{10\}\))"$/\1/p' | head -1)
export APPLE_TEAM_ID
account() { xcrun notarytool history --keychain-profile "$ANIMA_NOTARY_PROFILE" >/dev/null 2>&1; }
missing=()
if ! account; then
  if asking; then
    echo "Apple has to know who asks it to check Anima. Its own tool keeps this in the keychain."
    echo "The password is an app-specific one from account.apple.com."
    xcrun notarytool store-credentials "$ANIMA_NOTARY_PROFILE" --team-id "$APPLE_TEAM_ID" || true
  fi
  account || missing+=("the Apple account")
fi

# The key in a file, if there is one.
key_in() { grep -E '^[A-Za-z0-9+/]{43}=$' "$1" 2>/dev/null | head -1 || true; }
fits() {
  local key
  key=$(key_in "$1")
  [ -n "$key" ] && [ "$(ANIMA_UPDATE_KEY=$key scripts/sign-update.sh public)" = "$(cat crates/anima-app/src/update-key.txt)" ]
}
key_file=${ANIMA_UPDATE_KEY_FILE:-$(git config --local anima.updatekey || true)}
if [ -z "$key_file" ]; then
  for v in /Volumes/*[Ss]ign*; do
    [ -d "$v" ] || continue
    key_file=$({ find "$v" -maxdepth 5 -type f -name 'Anima update key*' 2>/dev/null || true; } | head -1)
    [ -z "$key_file" ] || break
  done
fi
if ! fits "$key_file" && asking; then
  key_file=$(osascript -e 'tell current application to activate' \
    -e 'POSIX path of (choose file with prompt "Choose the file with the update key of Anima (\"Anima update key.txt\")")') || key_file=
  [ -z "$key_file" ] || fits "$key_file" || echo "That is not the key that Anima is built for."
fi
if fits "$key_file"; then
  git config --local anima.updatekey "$key_file"
  echo "The update key is in $key_file"
else
  missing+=("the update key")
fi
if [ ${#missing[@]} -gt 0 ]; then
  fail "missing: $(printf '%s, ' "${missing[@]}" | sed 's/, $//'). Run scripts/release-macos.sh --check in a terminal, and it asks for it."
fi
echo "Everything is there."
if $check; then exit; fi

say "What is released"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
tag=v$version
commit=$(git rev-parse HEAD)
[ -z "$(git status --porcelain)" ] || fail "there are changes that are not committed."
git fetch --quiet origin
[ -n "$(git branch --remotes --contains "$commit")" ] || fail "this commit is not on GitHub yet. Push it first."
state=$(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null || true)
[ "$state" != false ] || fail "Anima $version is released already. Raise the version in Cargo.toml first."
echo "Anima $version, $(git log -1 --format='%h %s')"

say "Tests"
cargo test --quiet --workspace --locked

say "Building for Intel and Apple Silicon"
out=target/release-macos
rm -rf "$out"
mkdir -p "$out/unsigned" "$out/signed"
cargo build --release --locked --target x86_64-apple-darwin --target aarch64-apple-darwin
scripts/bundle-macos.sh "$out/unsigned"
scripts/sign-macos.sh "$out/unsigned/Anima.zip" "$out/signed"
ANIMA_UPDATE_KEY=$(key_in "$key_file") scripts/sign-update.sh "$version" "$out/signed"
# With a copy, so that nothing it does can end up in the release.
cp -R "$out/signed" "$out/try"
scripts/try-update.sh "$out/try"

say "To GitHub"
if [ -n "$state" ]; then
  gh release edit "$tag" --target "$commit" --title "Anima $version" --notes-file release-notes.md
else
  gh release create "$tag" --draft --target "$commit" --title "Anima $version" --notes-file release-notes.md
fi
# update.json last, though nobody sees any of it before it is published.
gh release upload "$tag" "$out"/signed/*.dmg "$out"/signed/*-update.zip "$out"/signed/update.sig "$out"/signed/update.json --clobber
if $draft; then
  echo "The draft is under Releases on GitHub. Publish it there, or with: gh release edit $tag --draft=false --latest"
else
  gh release edit "$tag" --draft=false --latest
fi

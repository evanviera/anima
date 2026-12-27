#!/bin/bash
# Puts everything that a signed macOS release needs into the secrets of the
# repository. Run it on the Mac that has the certificate:
#
#   scripts/add-signing-secrets.sh [--release] [CERTIFICATE.p12]
#
# It asks for passwords in windows that hide them. They go straight to GitHub
# and are neither shown nor stored. With --release it starts a release at the
# end. Works with the bash of macOS, and without the rest of the repository. To
# run it on its own, download it to a file first: "bash <(curl ...)" does
# nothing, and looks as if it had worked, when the download fails.
set -euo pipefail
repo=${ANIMA_REPO:-evanviera/anima}
release=false
file=
for arg in "$@"; do
  case $arg in
    --release) release=true ;;
    *) file=$arg ;;
  esac
done

say() { echo "== $*"; }
fail() { echo "Stopped: $*" >&2; exit 1; }

# ask QUESTION [hidden]: what was typed in. Cancel ends everything.
ask() {
  osascript - "$1" "${2:-}" <<'SCRIPT' || fail "nothing was entered."
on run argv
  set question to item 1 of argv
  if item 2 of argv is "hidden" then
    set answer to display dialog question with title "Anima" default answer "" with hidden answer
  else
    set answer to display dialog question with title "Anima" default answer ""
  end if
  return text returned of answer
end run
SCRIPT
}

pick() {
  osascript -e 'POSIX path of (choose file with prompt "Choose the .p12 file with your Developer ID certificate")' ||
    fail "no file was chosen."
}

say "GitHub"
if ! command -v gh >/dev/null; then
  command -v brew >/dev/null || fail "GitHub's command line tool is missing. Get it from https://cli.github.com and start again."
  brew install gh
fi
gh auth status --hostname github.com >/dev/null 2>&1 || gh auth login --hostname github.com --git-protocol https --web
gh api "repos/$repo/actions/secrets/public-key" >/dev/null || fail "this GitHub account may not change the secrets of $repo."

say "The certificate"
if [ -z "$file" ]; then
  # Files that start with ._ are leftovers of the system.
  found=$(find /Volumes/*[Ss]ign* -maxdepth 5 \( -iname '*.p12' -o -iname '*.pfx' \) ! -name '._*' 2>/dev/null || true)
  if [ -n "$found" ] && [ "$(wc -l <<< "$found")" -eq 1 ]; then file=$found; else file=$(pick); fi
fi
[ -f "$file" ] || fail "there is no file $file."
echo "Using $file"

certificates() { openssl pkcs12 "$@" -in "$file" -nokeys -passin env:P12_PASSWORD 2>/dev/null; }
kind="This is the one that was chosen when the file was exported, not an Apple password."
question="The password of $(basename "$file"). $kind"
for try in 1 2 3; do
  P12_PASSWORD=$(ask "$question" hidden)
  export P12_PASSWORD
  # Keychain Access writes the older kind of file.
  all=$(certificates || certificates -legacy) && break
  [ "$try" -lt 3 ] || fail "the file does not open with that password."
  question="That password does not open $(basename "$file"). $kind"
done
team=
while IFS= read -r line; do
  if [ "$line" = "-----BEGIN CERTIFICATE-----" ]; then one=; fi
  one="${one:-}$line
"
  [ "$line" = "-----END CERTIFICATE-----" ] || continue
  name=$(openssl x509 -noout -subject -nameopt multiline <<< "$one" | sed -n 's/^ *commonName *= //p')
  case $name in "Developer ID Application: "*) ;; *) continue ;; esac
  openssl x509 -noout -checkend 86400 <<< "$one" >/dev/null || fail "the certificate \"$name\" has expired."
  team=$(sed -n 's/.*(\([A-Z0-9]\{10\}\))$/\1/p' <<< "$name")
  echo "$name"
done <<< "$all"
[ -n "$team" ] || fail "the file holds no \"Developer ID Application\" certificate."

say "The Apple account"
# Only Apple can tell whether these are right, and only with Xcode's tools.
can_check=false
if xcode-select -p >/dev/null 2>&1 && xcrun --find notarytool >/dev/null 2>&1; then can_check=true; fi
question="The email address of your Apple ID:"
for try in 1 2 3; do
  apple_id=$(ask "$question")
  password=$(ask "An app-specific password for $apple_id, not your normal one. It looks like abcd-efgh-ijkl-mnop. You can make one at account.apple.com under Sign-In and Security." hidden)
  $can_check || break
  xcrun notarytool history --apple-id "$apple_id" --password "$password" --team-id "$team" >/dev/null 2>&1 && break
  [ "$try" -lt 3 ] || fail "Apple does not accept this Apple ID and app-specific password for the team $team."
  question="Apple does not accept that. Once more, the email address of your Apple ID:"
done
[ -n "$apple_id" ] && [ -n "$password" ] || fail "the Apple ID or its password is empty."

say "To GitHub"
put() { gh secret set "$1" --repo "$repo"; }
base64 < "$file" | put APPLE_CERTIFICATE
printf %s "$P12_PASSWORD" | put APPLE_CERTIFICATE_PASSWORD
printf %s "$apple_id" | put APPLE_ID
printf %s "$password" | put APPLE_PASSWORD
printf %s "$team" | put APPLE_TEAM_ID
openssl rand -base64 24 | put KEYCHAIN_PASSWORD
gh secret list --repo "$repo"

if $release; then
  say "The release"
  gh workflow run release-macos.yml --repo "$repo" --ref main
  echo "Started. It appears under https://github.com/$repo/actions"
else
  say "Done"
fi

#!/bin/bash
# Makes the key that signs updates of Anima, keeps it in a file of your choice
# and puts a copy into the secrets of the repository:
#
#   scripts/make-update-key.sh [--new] [FILE]
#
# Once there is a key it only copies it to GitHub again. Copies of Anima take
# updates by the key they were built with and no other, so --new, which makes
# another one, cuts off everybody who has Anima already. Works with the bash of
# macOS, and without the rest of the repository. The key is never shown.
set -euo pipefail
repo=${ANIMA_REPO:-evanviera/anima}
name="Anima update key.txt"
new=false
file=
for arg in "$@"; do
  case $arg in
    --new) new=true ;;
    *) file=$arg ;;
  esac
done

say() { echo "== $*"; }
fail() { echo "Stopped: $*" >&2; exit 1; }

# The key in a file, if there is one.
key_in() { grep -E '^[A-Za-z0-9+/]{43}=$' "$1" 2>/dev/null | head -1; }

# A place for a new file, on the volume for signing if it is there.
place() {
  osascript - "$name" "$1" <<'SCRIPT' || fail "no place for the key was chosen."
on run argv
  tell current application to activate
  set question to "Where should the update key of Anima be kept? Whoever has it can sign updates, so choose a place as safe as that of your certificate."
  if item 2 of argv is "" then
    return POSIX path of (choose file name with prompt question default name (item 1 of argv))
  end if
  return POSIX path of (choose file name with prompt question default name (item 1 of argv) default location ((POSIX file (item 2 of argv)) as alias))
end run
SCRIPT
}

say "GitHub"
if ! command -v gh >/dev/null; then
  command -v brew >/dev/null || fail "GitHub's command line tool is missing. Get it from https://cli.github.com and start again."
  brew install gh
fi
gh auth status --hostname github.com >/dev/null 2>&1 || gh auth login --hostname github.com --git-protocol https --web
secrets=$(gh secret list --repo "$repo") || fail "this GitHub account may not change the secrets of $repo."

say "The key"
volume=
for v in /Volumes/*[Ss]ign*; do
  if [ -d "$v" ]; then volume=$v; break; fi
done
if [ -z "$file" ] && [ -n "$volume" ]; then
  # There are always folders that it may not look into.
  file=$({ find "$volume" -maxdepth 5 -type f -name "${name%.txt}*" 2>/dev/null || true; } | head -1)
fi
if [ -n "$file" ] && [ -e "$file" ] && ! $new; then
  [ -n "$(key_in "$file")" ] || fail "there is no update key in $file."
  echo "Using $file"
else
  if grep -q '^ANIMA_UPDATE_KEY[[:space:]]' <<< "$secrets" && ! $new; then
    fail "GitHub has an update key already, but its file is not here. Mount the volume it is on, or name the file: $0 FILE"
  fi
  [ -n "$file" ] && ! [ -e "$file" ] || file=$(place "$volume")
  [ -n "$file" ] || fail "no place for the key was chosen."
  [ ! -e "$file" ] || fail "$file exists already, and a key is never written over. Choose another name."
  (
    umask 077
    {
      echo "# The key that signs updates of Anima (https://github.com/$repo), made on $(date +%Y-%m-%d)."
      echo "# Keep it secret, and keep a second copy: without it nobody who has Anima gets updates any more."
      echo "# scripts/make-update-key.sh puts it into the secret ANIMA_UPDATE_KEY of the repository."
      openssl rand -base64 32
    } > "$file"
  ) || fail "$file could not be written."
  [ -n "$(key_in "$file")" ] || fail "the key did not arrive in $file."
  echo "Made $file"
fi

say "To GitHub"
printf %s "$(key_in "$file")" | gh secret set ANIMA_UPDATE_KEY --repo "$repo"
say "Done"
echo "The key is in $file. Keep a second copy somewhere else, such as in your password manager."

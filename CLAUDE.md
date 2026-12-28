# Notes for Claude

## Releases

- **Publish releases without asking.** When a release is wanted, it is only finished once it is published: do not stop at a draft to ask whether it may go out.
- **How:** raise the version in `Cargo.toml` and `Cargo.lock`, rewrite `release-notes.md`, and merge that into `main`. Then run the workflow *Release for macOS* on `main` (`gh api -X POST repos/evanviera/anima/actions/workflows/release-macos.yml/dispatches -f ref=main`), or `scripts/release-macos.sh` on a Mac. Both test, build, sign, notarize, try out the update, and publish only if all of that went well.
- If something fails, nothing is published. Find out why and fix it. Do not publish a draft by hand to get around a check.
- Afterwards, check that `https://github.com/evanviera/anima/releases/latest/download/update.json` names the new version. That is where the app looks.
- Cloud sessions of Claude Code may not change releases themselves (GitHub answers 403, as of December 2026). The workflow is the way to do it, which the owner has chosen for this.

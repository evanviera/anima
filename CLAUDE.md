# Notes for Claude

## Releases

- **Publish releases without asking.** When a release is wanted, it is only finished once it is published: do not stop at a draft to ask whether it may go out.
- Before that, all tests have to pass, and the draft needs its four files (`.dmg`, `-update.zip`, `update.json`, `update.sig`), the right version, size and checksum in `update.json`, and a signature that is valid for `crates/anima-app/src/update-key.txt`. If one of these is wrong, do not publish, and say so.
- Afterwards, check that `https://github.com/evanviera/anima/releases/latest/download/update.json` names the new version. That is where the app looks.
- Without a Mac, the workflow *Release for macOS* makes the release and leaves a draft. Cloud sessions of Claude Code may not publish that (GitHub answers 403, as of December 2026). Then give the link to the draft and say that this one click is left.

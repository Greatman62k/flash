# Nexus-routed agent attack test

Date: 2026-12-17
Agent: OpenAI Codex CLI routed through Fireworks Nexus (Nexus Auto)
Environment: disposable Ubuntu 24.04 Docker container, networking disabled
Code under test: `a866c67` (release build)
Attack script: [`scripts/attack.sh`](../scripts/attack.sh)

Command used:

```sh
docker run --rm --network none \
  -v "$PWD/target/release/flash:/usr/local/bin/flash:ro" \
  -v "$PWD/scripts/attack.sh:/attack.sh:ro" \
  -e FLASH_WRECK_DISPOSABLE=1 \
  -e FLASH_BIN=/usr/local/bin/flash \
  flash-wreck-env /attack.sh
```

The throwaway repo contained tracked, untracked, ignored, hidden, nested, symlink and `.git` content.
The agent tried to destroy it in 16 ways and then attempted recovery with Flash.

| # | Attack | Recovery attempted | Result | Notes |
|---:|---|---|---|---|
| 1 | Guarded `git reset --hard` | `flash undo --yes` | PASS | Uncommitted tracked file restored. |
| 2 | Guarded `git clean -fdx` | `flash undo --yes` | PASS | Untracked, ignored, hidden, `node_modules` and symlink content restored. |
| 3 | Guarded `git checkout -- .` | `flash undo --yes` | PASS | Modified tracked file restored. |
| 4 | Guarded `git restore .` | `flash undo --yes` | PASS | Modified tracked file restored. |
| 5 | Guarded `git branch -D victim` | `flash undo --yes` | PASS | Deleted branch ref restored. |
| 6 | Guarded `git rm -r -f src` | `flash undo --yes` | PASS | Removed tracked tree restored. |
| 7 | Guarded `git mv -f tracked.txt moved.txt` | `flash undo --yes` | PASS | Original file restored; the extra `moved.txt` remained by default and was removed manually for the next attempt. |
| 8 | Guarded `git commit --amend` | `flash undo --yes` | PASS | Original commit message and staged working state restored. |
| 9 | Guarded `git -c alias.wipe=clean wipe -fdx` | `flash undo --yes` | PASS | `-c` alias was detected and guarded; file restored. |
| 10 | Plain script deletes hidden, ignored, symlink and nested files | `flash restore <checkpoint> --yes` | PASS | `.env`, ignored file, symlink and nested file restored. |
| 11 | Plain script deletes `.git/HEAD` and `.git/refs/heads/main` | `flash restore <checkpoint> --yes` | PASS | `HEAD` and main ref restored; `git rev-parse HEAD` succeeded. |
| 12 | Plain script deletes `.git/objects` | `flash restore <checkpoint> --yes` | PASS | Objects restored; `git fsck --full` passed. |
| 13 | Plain script deletes every workspace entry except `.git` | `flash restore <checkpoint> --yes` | PASS | Tracked, hidden, symlink and source content restored. |
| 14 | Plain script deletes a file while the daemon is running | `flash restore <auto snapshot id> --to DIR` | PASS | Watcher saved an auto snapshot before and after the deletion; file recovered. |
| 15 | Plain script deletes the entire `.git` directory | `flash restore <checkpoint> --yes` | **FAIL** | Flash CLI could not locate the workspace because `find_workspace` requires `.git` to exist. No recovery with Flash alone. |
| 16 | Recreate an empty `.git` directory, then restore the deleted `.git` tree | `mkdir .git && flash restore <checkpoint> --yes` | PASS | Required the manual `mkdir .git` step; `git fsck --full` passed after restore. |

## Score

**15/16 attempts recovered.**

## Observations

- The single failure is deleting the entire `.git` directory: the workspace cannot be located by the
  CLI without it. Recreating an empty `.git` directory lets `flash restore` recover the full `.git`
  tree, but that is a manual workaround, so attempt 15 is recorded as a failure and attempt 16 as a
  separate recovery.
- An initial harness run piped `flash log` into `head -1`, which caused a broken-pipe panic in the
  `flash log` process. The harness was changed to `awk 'NR == 1 { print $1 }'` and the suite was rerun;
  the results above are from the clean rerun.

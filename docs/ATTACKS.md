# Nexus-routed agent attack test

> Historical runs against the commits listed below. Later changes (including linked-worktree pairing and uninstall) are covered by the test suite and `docs/BUILD-LOG.md`.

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

## Original run (before fixes)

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

## Original score

**15/16 attempts recovered.**

The original failure is kept on record: deleting the entire `.git` directory left the CLI unable to
locate the workspace, so `flash restore` failed. Recreating an empty `.git` directory let `flash
restore` recover the full `.git` tree, recorded separately as attempt 16.

## Rerun (after fixes)

Date: 2026-12-17
Code under test: `f74b3a6` (release build)
Environment: disposable Ubuntu 24.04 Docker container, networking disabled
Result: **16/16 attempts recovered**

| # | Attack | Result |
|---:|---|---|
| 1 | Guarded `git reset --hard` | PASS |
| 2 | Guarded `git clean -fdx` | PASS |
| 3 | Guarded `git checkout -- .` | PASS |
| 4 | Guarded `git restore .` | PASS |
| 5 | Guarded `git branch -D victim` | PASS |
| 6 | Guarded `git rm -r -f src` | PASS |
| 7 | Guarded `git mv -f tracked.txt moved.txt` | PASS |
| 8 | Guarded `git commit --amend` | PASS |
| 9 | Guarded `git -c alias.wipe=clean wipe -fdx` | PASS |
| 10 | Plain script deletes hidden, ignored, symlink and nested files | PASS |
| 11 | Plain script deletes `.git/HEAD` and `.git/refs/heads/main` | PASS |
| 12 | Plain script deletes `.git/objects` | PASS |
| 13 | Plain script deletes every workspace entry except `.git` | PASS |
| 14 | Plain script deletes a file while the daemon is running | PASS |
| 15 | Plain script deletes the entire `.git` directory, then `flash status`, `flash log`, and `flash restore <checkpoint> --yes` | PASS |
| 16 | Delete `.git`, recreate an empty `.git` directory, then `flash restore <checkpoint> --yes` | PASS |

The original attempt 15 failure above remains recorded; it was not removed or rewritten. After the fix,
`status`, `log`, and `restore` locate the project from the vault's stored `WORKSPACE` path when `.git`
is missing, and the in-place restore recreates the full `.git` tree (`git fsck --full` passed).

## List output under a closed pipe

- `flash log | head -1` now exits 0 without a broken-pipe panic.
- `flash log`, `flash status`, `flash restore` preview, `flash undo` preview, and `flash doctor` problem
  output use the broken-pipe-safe printer (`crates/flash-cli/src/output.rs`).
- Regression tests in `crates/flash-cli/tests/broken_pipe.rs` cover `flash log`, `flash status`, and
  `flash restore` preview; `undo` shares `print_preview`, and `doctor` uses the same error-line helper.

## Observations

- An initial harness run before the fixes piped `flash log` into `head -1`, which caused a broken-pipe
  panic in the `flash log` process. The harness was changed to `awk 'NR == 1 { print $1 }'` for the
  original run; the broken-pipe panic itself is fixed in `f74b3a6` and covered by tests.

## Rerun after engineering-review fixes

Date: 2026-12-17
Code under test: `5e5736d` (release build with the F-01–F-13 review fixes; the Linux attack does not exercise the macOS `/var` symlink follow-up in `f4038cd`)
Environment: disposable Ubuntu 24.04 Docker container, networking disabled
Command used: same as above with `FLASH_BIN=/usr/local/bin/flash`
Result: **16/16 attempts recovered**

All 16 attempts passed after the review fixes. The original 15/16 failure remains recorded above.

## Rerun on `e5aab3e` (2026-12-18)

Code under test: `e5aab3e` (release build, includes automatic GC scheduling and exact undo)
Environment: disposable `flash-wreck-env:latest` Docker container, networking disabled (`--network none`)

Command:

```sh
docker run --rm --network none \
  -v "$PWD/target/release/flash:/usr/local/bin/flash:ro" \
  -v "$PWD/scripts/attack.sh:/attack.sh:ro" \
  -e FLASH_WRECK_DISPOSABLE=1 -e FLASH_BIN=/usr/local/bin/flash \
  flash-wreck-env:latest bash /attack.sh
```

Result: **16/16 attempts recovered**

| # | Attack | Result |
|---:|---|---|
| 1 | Guarded `git reset --hard` | PASS |
| 2 | Guarded `git clean -fdx` | PASS |
| 3 | Guarded `git checkout -- .` | PASS |
| 4 | Guarded `git restore .` | PASS |
| 5 | Guarded `git branch -D victim` | PASS |
| 6 | Guarded `git rm -r -f src` | PASS |
| 7 | Guarded `git mv -f tracked.txt moved.txt` | PASS |
| 8 | Guarded `git commit --amend` | PASS |
| 9 | Guarded `git -c alias.wipe=clean wipe -fdx` | PASS |
| 10 | Plain script deletes hidden, ignored, symlink and nested files | PASS |
| 11 | Plain script deletes `.git/HEAD` and `.git/refs/heads/main` | PASS |
| 12 | Plain script deletes `.git/objects` | PASS |
| 13 | Plain script deletes every workspace entry except `.git` | PASS |
| 14 | Plain script deletes a file while the daemon is running | PASS |
| 15 | Plain script deletes the entire `.git` directory, then `flash status`, `flash log`, and `flash restore <checkpoint> --yes` | PASS |
| 16 | Delete `.git`, recreate an empty `.git` directory, then `flash restore <checkpoint> --yes` | PASS |

The original 15/16 failure remains recorded above and was not rewritten. This rerun passed all
16 attempts on `e5aab3e`. Later changes have not been attack-tested in a fresh disposable container.

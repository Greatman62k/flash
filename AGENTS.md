# Flash: rules for coding agents

Read `FLASH_PLAN.md` fully before writing code. It is the source of truth.
Flash protects people's code. A bug that loses data is worse than a missing feature.

## Safety invariants (never break these)
1. A guarded Git command runs only after its checkpoint is saved and verified. Any error blocks it.
2. A stored object's content always matches its name: write to a temp file, hash that copy, fsync, rename.
3. Nothing references an object until it is safely on disk (`F_FULLFSYNC` once per batch on macOS).
4. Never hardlink between the vault and a workspace. Clone or copy only.
5. Never overwrite or delete what was not captured first.
6. Never report "protected" or "verified" when a known problem exists.
7. Vault directories are 0700, files are 0600. No network code. Nothing leaves the machine.

## Safety while developing
- Never run destructive Git commands or `rm -rf` in this repository or in the home folder.
- Every test uses its own temp directory and its own `FLASH_HOME`.
- Tests never change the real PATH, shell files or user services.
- Agent wrecking tests run only in a disposable container or VM.

## Code
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass on Linux and macOS.
- `#![forbid(unsafe_code)]`. No async runtime.
- No `unwrap`, `expect` or `panic!` outside tests. Errors say what failed, why, and what to do.
- Paths are bytes, not assumed UTF-8.
- No `utils.rs` or `helpers.rs`. Files under 400 lines, functions under 60.
- A new dependency needs a one-line reason in `docs/DECISIONS.md`.

## Workflow
- Work through the remaining tasks in dependency order without waiting for the owner. No extras.
- For each task: write the failing test first for anything that saves, restores, deletes or
  classifies, implement, run `make check`, commit, push, wait for CI on Linux and macOS to pass,
  log the result in `docs/BUILD-LOG.md`, then start the next task.
- Make routine technical choices yourself and record them in `docs/DECISIONS.md`.
- If something cannot be verified here, log it and continue. Never mark it verified.
- Stop and ask the owner only if a safety rule or promised behaviour would have to change, CI still
  fails after 3 real attempts, a secret/account/money/physical machine is needed, an action would
  delete data or rewrite Git history, or submission is ready.
- Never force-push or weaken a test. Small commits, Conventional Commits.
- Report what you did not verify. Log each task in `docs/BUILD-LOG.md`: task, agent, model if known,
  result. Never invent entries.

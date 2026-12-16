# Flashtrail: rules for coding agents

Read `docs/SPEC.md` fully before writing code. It is the source of truth.
Flashtrail protects people's code. A bug that loses data is worse than a missing feature.

## Safety invariants (never break these)
1. A guarded Git command runs only after its checkpoint is committed. Any error blocks it.
2. A stored object's content always matches its hash. Write to a temp file, hash that copy, fsync, rename.
3. Never hardlink between the store and a working tree. Clone or copy only.
4. The database references an object only after the object is safely on disk.
5. `undo` and in-place restore take a checkpoint of the current state first.
6. Garbage collection never removes the latest state or anything a pinned checkpoint uses.
7. Stored files never leave the machine. Store directories are 0700, files are not readable by others.
8. Never claim in code, output or README anything a test has not shown.

## Safety while developing
- Never run destructive Git commands or `rm -rf` in this repository or in $HOME.
- Every test creates its own temp directory and sets `FLASHTRAIL_HOME` inside it.
- Tests never modify the real PATH, shell files or user services.
- Agent wrecking tests run only inside a disposable container or VM.

## Code
- Rust stable. `cargo fmt` and `cargo clippy --all-targets -- -D warnings` must pass.
- No `unwrap`, `expect` or `panic!` outside tests. Errors say what failed, on which path, and what to do.
- Paths are `OsStr`/bytes, never assumed to be UTF-8.
- Platform code lives only in `src/service/` and clearly marked `cfg` blocks.
- `engine/` knows nothing about the CLI or the shim.
- Keep functions small and modules focused. Comment the reason, not the syntax.
- A new dependency needs one line in `docs/DECISIONS.md` explaining why.

## Workflow
- One milestone task at a time, in the order in SPEC. No extras.
- Write the failing test first for anything that saves, restores, deletes or classifies.
- Small commits, Conventional Commits (`feat:`, `fix:`, `test:`, `docs:`).
- Never weaken or delete a test to make it pass.
- If the SPEC is wrong or unclear, stop and ask. Record the answer in `docs/DECISIONS.md`.
- Done means: fmt, clippy and tests pass, and you report what you did not verify.
- After each task add a line to `docs/BUILD_LOG.md`: date, task, agent, model (only if known), result.

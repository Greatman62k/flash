# Build log

| Date | Task | Agent | Model | Result |
|---|---|---|---|---|
| 2026-12-16 | Milestone 1: skeleton and CI | Codex |  | Local fmt, clippy, and tests pass; remote GitHub Actions and Nexus connectivity not verified. |
| 2026-12-17 | T02: Workspace skeleton, CI, Makefile | Codex |  | `make check` passes on Linux; macOS CI not verified locally. |
| 2026-12-17 | T03: Types, errors, tree encoding | Codex |  | `make check` passes locally; 8 new engine tests pass; macOS CI not run for T03. |
| 2026-12-17 | T04: Vault objects, clone-or-copy, HEAD, lock | Codex |  | CI passed on Ubuntu and macOS after fixing macOS full-fsync error mapping; 7 new vault tests pass. |

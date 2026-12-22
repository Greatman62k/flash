# Installation details

This page was moved out of the main README without changes to its content, so the README can stay short. The short version is in the [README](../README.md#install).

## Installation and first run

Prebuilt binaries are available for Linux x86_64 and macOS arm64/x86_64. You need Git, `curl`, and
`sha256sum` or `shasum -a 256`. Download the installer, inspect it, then run it:

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/Greatman62k/flash/main/install.sh -o install.sh
less install.sh
sh install.sh
flash setup          # once per machine: wrapper, shell hooks, run shims, home registration and service
```

The installer verifies the release checksum and installs to `~/.local/bin/flash` without requiring
root or editing shell files. To pin a release, set `FLASH_VERSION` (for example
`FLASH_VERSION=v0.1.0 sh install.sh`). If `~/.local/bin` is not on your `PATH`, add it or run
`~/.local/bin/flash setup`.

On success, `flash setup` prints the exact `flash home:` path where Flash keeps its local state and
snapshots. Later, `flash status` prints both the Flash home and the current project's vault path;
`flash status --json` exposes them as `flash_home` and `vault`.

Alternative: build from source with Rust 1.91 or newer:

```sh
cargo install --locked --git https://github.com/Greatman62k/flash.git --bin flash
flash setup
```

On an interactive terminal, `flash setup` prints `… Setting up Flash, please wait`, then a `…`
running line and a `✓` completed line for each step. It also shows a `Detecting coding agents`
step, lists the detected agents on the `agent hooks:` line (or `none detected`), and prints a
separate `Installing agent hook: <name>` running/done pair for each detected agent. `flash on`
does the same with `… Loading your project, please wait`, and `flash uninstall`, `flash
checkpoint`, `flash restore`, `flash undo` and `flash doctor` show their own waiting header or
running lines. `flash status`, `flash off` and `flash allow-once` use colour on a terminal;
`flash log`, `flash run`, `flash daemon` and `flash agent-instructions` stay plain because they
print data, pass output through to another command, or run as a service. When output is piped or
`TERM=dumb`, everything stays plain for scripts and CI.

`install.sh` shows coloured `…`/`✓` steps on an interactive terminal (`Detecting platform`,
`Finding the Flash release`, `Downloading Flash <version>`, `Verifying checksum` and
`Installing Flash to <dir>`). It prints plain output when piped, in CI, with `TERM=dumb`, or with
`NO_COLOR` set.

Reload your shell with `exec $SHELL -l` (or open a new terminal) so the Git wrapper is active,
then in your project:

```sh
flash on             # save a baseline snapshot and confirm the watcher is active
flash doctor         # check that protection is working
```

`flash setup` writes shell startup files. An already-open shell keeps its old `PATH` until it is
reloaded; `exec $SHELL -l` reloads in place without leaving the project directory.

On an interactive terminal, `flash setup` also offers to run `flash on` when the current directory
is inside a project (showing the detected project path) and to start a new login shell with
`$SHELL -l` so the wrapper is active without typing the reload command. A child process cannot
replace the shell that started it; exiting that new login shell returns to the previous one.

If `flash on` runs before `flash setup`, an interactive terminal asks whether to run `flash setup` now
or continue without setup. Without a terminal it continues with a warning; run `flash setup` for the
Git wrapper, shell hooks, run shims and service.

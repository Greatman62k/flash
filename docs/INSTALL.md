# Installation details

This page was moved out of the main README without changes to its content, so the README can stay short. The short version is in the [README](../README.md#install).

## Installation and first run

Flash works on **Linux** (64-bit Intel or AMD) and **Mac**. It does not work on Windows.
You need Git and `curl` installed.

### Step 1: Open a terminal

The terminal is the app where you type commands. On a Mac, open the app called **Terminal**.
On Linux, look for **Terminal** in your apps.

### Step 2: Install Flash

Copy this whole line, paste it into the terminal, and press **Enter**:

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/Greatman62k/flash/main/install.sh -o install.sh && sh install.sh && ~/.local/bin/flash setup
```

This downloads the installer, installs Flash and sets it up. Setup may ask you a question or two.
For each one, type `y` for yes and press **Enter**. Pressing **Enter** alone means no.

The question that starts with **"Start a new login shell now"** switches Flash on in this
terminal, so say `y` and you do not need to close it.

Want to check the installer before running it? [Read install.sh](../install.sh).

### Step 3: Only if you were not asked, or you said no

Close the terminal and open it again.

### Step 4: Turn Flash on for your project

Try it on a practice folder or a copy of your project first. Type `cd ` (with a space after it),
drag your project folder into the terminal window, and press **Enter**. Then type these, one at
a time, pressing **Enter** after each:

```sh
flash on
flash doctor
```

`flash on` saves a first copy of your project. `flash doctor` checks your setup.

### If a guarded Git command deletes your work

In the same project folder, type:

```sh
flash undo
```

Flash shows what will change and asks first. Type `y` and press **Enter**.

`flash undo` reverses only the **last guarded Git command** and returns the whole workspace to its state before
that command. Use it only when that is the command you want to reverse: it can remove commits and edits made
after the checkpoint.

### If plain `rm` or a script deletes a file

Use the file history to find a saved version from before the deletion, then restore only that path:

```sh
flash log app.py
flash restore ID app.py
```

Replace `app.py` with the deleted path and `ID` with the snapshot ID from before it was deleted. This keeps
later work in other files. `flash restore` shows what will change and asks first.

If you are unsure which paths changed, `flash changes --since ID` compares a saved snapshot with the current
project. It reports deletions, possible moves, removed lines, permission-only changes and files that could not be compared line by line;
it does not restore anything. `--lines` prints removed text and may reveal secrets.

### To choose exactly what comes back

First, list your saved copies. The newest is at the top:

```sh
flash log
```

Each line starts with a short ID, then how long ago it was saved, then what happened.
A line ending in `git checkout app.py` holds your files as they were **just before** that
command. (To see the copies of one file only, type `flash log app.py`.)

Copy the ID. Then type this, with your ID in place of `ID` and your file name in place of
`app.py`:

```sh
flash restore ID app.py
```

Read what will change, type `y` and press **Enter**. Only that file is restored. If you leave
out the file name, the **whole project** goes back to that copy.

**Only know the time?** You can bring back one file as it was then, without an ID:

```sh
flash restore --at "2026-12-22 11:30" app.py
```

This picks the newest copy saved at or before that time. The time is **UTC**. Convert your local
time to UTC before entering it, accounting for daylight-saving time where applicable.

Not sure? Put the copy in a new, separate folder and look at it first:

```sh
flash restore ID --to ../recovered
```

More help: [recovering work](RECOVERY.md).

### If something looks wrong

**It says `flash: command not found`.** Paste the line for your computer, press **Enter**,
then close the terminal and open it again.

Mac:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
```

Linux:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
```

**`flash doctor` mentions `sh -c` or `bash -c`.** Some programs can run Git in a way that skips
Flash. To cover an AI agent, start it through Flash, for example `flash run -- claude`.

**You want to remove Flash.** Type `flash uninstall`. Your saved copies are kept.

### If you moved the Flash binary

Run `flash setup` from its new location. If links still point at the old one, setup changes nothing and lists all
of them in one message, with the command that removes them. Run that command, then `flash setup` again. If the
system-wide Git wrapper was left behind too, the message gives its two `sudo` commands.

### For developers

The installer verifies the release checksum and installs to `~/.local/bin/flash` without requiring
root or editing shell files (`flash setup` does write shell startup files). You also need `sha256sum`
or `shasum -a 256`. To pin a release, set `FLASH_VERSION` (for example
`FLASH_VERSION=v0.1.0 sh install.sh`).

On success, `flash setup` prints the exact `flash home:` path where Flash keeps its local state and
snapshots. Later, `flash status` prints both the Flash home and the current project's vault path;
`flash status --json` exposes them as `flash_home` and `vault`.

To build from source instead, use Rust 1.91 or newer:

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

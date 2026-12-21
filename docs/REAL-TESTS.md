# Real-world tests

Date: 2026-12-20 (latest full VM rerun; original run 2026-12-17)

> Latest full VM rerun on commit `5734cc0` (CI run `50630869659` green on `ubuntu-latest`,
> `rust-1.91`, `macos-latest` and `macos-15-intel`). After the rerun, a VM check of the new `flash
> status` bypass warning found and fixed a label-matching bug in commit `34bd8c2` (CI run
> `50643086530` green on the same four jobs); the bypass check was rerun in the VM on `34bd8c2` and
> now warns. The other scenarios were not rerun on `34bd8c2`; their code paths are unchanged. The
> original 2026-12-17 run on `27725e27` is kept below under "Original run (2026-12-17, commit
> 27725e27)". Later changes (including `flash limit`, the system-log copy, the editor/pager
> narrowing, the sshd-style doctor probe, `flash on` guard-only exit 4, the clone-option guard and the
> daemon wrapper alerts) are
> covered by local tests, not by a second full VM rerun.

## Rerun on 2026-12-20 (commit 5734cc0)

Environment: fresh Ubuntu 24.04.5 cloud image under QEMU/KVM, 4 vCPUs, 6 GiB RAM, 40 GiB ext4 virtio
disk. The VM was created with QEMU; all destructive testing ran inside it, nothing against the owner's
real files. The owner directed copying the host Rust toolchain (1.99.1) and Cargo registry cache into
the VM over 9p instead of downloading them, so `cargo install` used the copied toolchain and cache.

Install (as a new user, README.md):

```sh
cargo install --locked --git https://github.com/Greatman62k/flash.git
flash setup
```

Installed `flash-cli v0.1.0` from `5734cc0a` in 1m51s; `flash setup` completed with the wrapper at
`/home/tester/.local/share/flash/bin/git` and the user service active (`Linger=no`).

### 1. Install, setup, on, doctor, shells

- `flash on` in `~/projects/shell-test`: `flash: protecting /home/tester/projects/shell-test`;
  `flash status`: `flash: protected`.
- Shell matrix (`~/real-tests/shell-matrix.sh`, launched from a login shell so `PATH` and `BASH_ENV`
  are inherited): all 8 modes (`bash -lic`, `bash -lc`, `bash -ic`, `bash -c`, `zsh -lic`, `zsh -lc`,
  `zsh -ic`, `zsh -c`) resolved `git=/home/tester/.local/share/flash/bin/git` and
  `flash=/home/tester/.cargo/bin/flash`. PASS.
- `flash doctor` in every shell where `flash` is found reported 1 problem: `POSIX sh (sh -c) resolved
  /usr/bin/git instead of the Flash wrapper` (expected without `flash setup --system` or `flash run`).
  All other checks passed, including `bash -c`, `bash -lc`, `bash -ic`, `zsh -c`, `zsh -lc`, BASH_ENV,
  home registration and project protection. In a clean non-interactive SSH session (no inherited
  wrapper PATH or BASH_ENV), doctor also reported `effective git on PATH is /usr/bin/git` and
  `Non-interactive bash (bash -c) resolved /usr/bin/git`, plus the BASH_ENV warning.
- `flash run -- sh -c 'which git'` printed `/home/tester/.local/share/flash/bin/git`. PASS.

### 2. Real repositories

Method: same manifest as the original run (`manifest.py` SHA-256 for every regular file and symlink
target, excluding `.git`); create uncommitted tracked changes, untracked files, ignored files and a
hidden file; run destructive commands; recover; require an empty manifest diff.

| Repository | Destructive commands | Recovery | Manifest | Result |
|---|---|---|---|---|
| Small test repo | `git reset --hard`, `git clean -fdx` | `flash undo --yes` after each | diff empty | PASS |
| `django/django` (shallow clone, commit `75c3564`, 7,109 files) | `git reset --hard`, `git clean -fdx` | `flash undo --yes` after each | diff empty | PASS |
| `torvalds/linux` (shallow clone, commit `1e61db4fe7c354e8414e0ea90424301678ab0d41`, 97,399 files / 1.9 GiB) | `git reset --hard`, `git clean -fdx` | path-filtered `flash restore <guard> ... --yes` | diff empty | PASS |

Notes: the Linux clone was made from `kernel.googlesource.com` (6m22s) because GitHub was slow; its
remote was set back to `https://github.com/torvalds/linux.git`. `flash on` took 26.0 s on Django and
15 s on Linux (2,549 s in the original run). The daemon service was stopped during the Linux recovery
test as directed; guarded commands still checkpointed and printed the watcher-not-running warning.

### 3. Real agent session

`~/real-tests/agent-session.sh`: edit and commit; branch create and switch; stash push and pop; rebase
with conflicts recovered by `flash undo --yes`; `git clean -fdx` recovered by undo; `git reset --hard`
recovered by undo; plain-script deletion recovered by `flash restore`. Result: **7/7 PASS**.

### 4. Service

- `service-pre.sh`: `linger=Linger=no`, `service_enabled=enabled`, `service_active=active`.
- After `sudo reboot` and SSH login: `service_active=active`, daemon PID 872, `ActiveEnterTimestamp`
  2026-12-20 14:02:06 UTC, `flash status` = `flash: protected`.
- `kill -9` of the daemon: systemd restarted it as PID 1085; `is-active=active`. PASS.
- Stopped changes: after stop/start, `while-stopped.txt` was captured (`auto` snapshot) and restored as
  `while stopped`. `service-stopped.sh` captured and restored `while-stopped-2.txt` as
  `while stopped two`. PASS.
- Start-at-boot before login remains unverified (`Linger=no`); the service starts when the SSH login
  starts the user manager.

### 5. Failures

| Test | Expected | Actual | Result |
|---|---|---|---|
| Unreadable file (`chmod 000 secret.txt`; guarded `git clean -fdx`) | blocked, untracked file remains | `BLOCKED`; file remained | PASS |
| Continuously written file (background `dd` rewriting 64 MiB; guarded `git clean -fdx`) | blocked | `BLOCKED` | PASS |
| Stale Git lock (`touch .git/index.lock`; guarded `git clean -fdx`) | blocked after 5 s | `BLOCKED` after 5 s | PASS |
| Truly full disk (3 GiB ext4 loopback, `diskfull` user, filled to 0 bytes) | low disk, checkpoint fails, guard blocks, second `flash on` fails | `low disk space: 0 MiB free`; `not enough free space`; `BLOCKED`; `No space left on device` | PASS |
| Interrupted checkpoint/restore (`kill -9` during checkpoint and in-place restore) | vault valid; retry and restores succeed | `log`/retry/restore exit 0; SHA-256 matched both snapshots | PASS |

### 6. 300 MiB file and allow-once

- 300 MiB file: `large-file.sh` failed on its own assumption: the newest snapshot after `flash on`
  was an `auto` timeline snapshot, which skips files over 256 MiB, so restoring it to a directory
  omitted `large.bin`. Restoring the `baseline` snapshot from `flash on` produced the same SHA-256
  (`17a88af8...7692bf0`). `large-file-status.sh` reported `skipped files: 1` and `large.bin`. A fresh timed run (`large-file-timed`) had `flash on` complete in 4 s; restoring its `baseline` snapshot produced the same SHA-256.
  (The scenario's restore passes when the baseline snapshot is selected; the script picked the newest
  snapshot.)
- Allow-once through a real PTY: `printf 'y\n' | script -qec 'flash allow-once' /dev/null` accepted
  `y`; the first guarded `git clean -fdx` ran and removed the untracked file; a second attempt was
  `BLOCKED` and kept the file. PASS.

Note (2026-12-21): the default 256 MiB timeline cutoff was later removed after a bypass test showed a new large file could be lost; the auto timeline now includes large files. The historical results above are unchanged.

### 7. One-hour soak

`soak.py` ran for 3600 s with only `~/projects/soak` protected and the daemon active, writing 10 files
every 0.2 s plus a scratch file created and deleted every 5 iterations. It wrote 17,919 changes and
sampled every 60 s.

| Metric | Result |
|---|---:|
| Samples (60 s interval) | 61 |
| Changes written | 17,919 |
| RSS min / max / avg / last | 5,716 / 12,232 / 7,355.6 / 12,232 KiB |
| CPU min / max / avg | 0.0% / 4.31% / 1.02% |
| Vault size first / last / max | 35,336 B / 139,668,135 B / 153,824,827 B |
| Free space first / last | 26,646,855,680 B / 26,459,570,176 B |
| Snapshots first / last / max | 6 / 677 / 677 |

Result: **PASS**. Memory stayed around 7.3 MiB average; a garbage-collection pass raised RSS to 12.2 MiB
and reduced the vault from 153.8 MiB to 139.7 MiB at the end. CPU averaged 1.02%, and the vault grew
to 139.7 MiB for 677 snapshots. The first soak attempt (finding 2) captured no snapshots because the
harness recreated the workspace under a live watcher; the numbers above are from the rerun after
restarting the service with a fresh watcher.

### 8. Timings on ext4

`~/real-tests/timings.sh`, 10,000 files in 100 directories, release build, service active, ext4 root:

| Measure | 2026-12-17 rerun | 2026-12-20 rerun |
|---|---:|---:|
| First snapshot (`flash on`) | 143,544 ms | 11,491 ms |
| Checkpoint, 10 changed files | 3,022 ms | 3,304 ms |
| Undo (`flash undo --yes`) | 6,986 ms | 2,278 ms |
| Wrapper overhead, median | 7.090 ms | 14.353 ms (wrapper 24.5135 ms vs real Git 10.1605 ms) |

The 2026-12-20 wrapper overhead misses the <10 ms target. Repeat 30-sample runs in the same VM
measured 11.1-17.0 ms with the daemon active and 12.4-13.0 ms with the daemon stopped; the earlier
7.1 ms result is kept above.

### Failures and findings (2026-12-20 rerun)

1. **Ext4 wrapper overhead missed the 10 ms target**: 14.353 ms median (repeats 11.1-17.0 ms), vs
   7.090 ms on 2026-12-17. Reported; not fixed here.
2. **Watcher loses inotify coverage when a protected workspace directory is deleted and recreated
   while the daemon runs**: the first soak attempt (the harness removed and recreated `~/projects/soak`
   under a live watcher) captured 0 new snapshots for over 6 minutes; the daemon's inotify fd for that
   vault had no watches, while `flash status` still said `protected` and its heartbeat updated. The
   periodic rescan is 10 minutes, so event capture is lost until then or a restart. The soak was rerun
   after stopping the service, recreating the workspace and starting a fresh watcher; the result is
   above. Not fixed here.
3. **`flash doctor` reports the clean-environment `sh -c` bypass** (1 problem) in every shell; this is
   the honest current behaviour without `flash setup --system` or `flash run`. `bash -c`/`sh -c` from a
   clean environment remain limitations.
4. **`large-file.sh` picked the newest snapshot** (an `auto` timeline snapshot that skips >256 MiB)
   instead of the `baseline`; the baseline restore matched SHA-256. Not a product failure; the script
   assumption is recorded.
5. **Start-at-boot before login** remains unverified (`Linger=no`).
6. **Status bypass warning label bug (found in the VM check after the full rerun, fixed in
   `34bd8c2`)**: real Guard labels start with `git ` (`guard: git reset --hard`); the matcher treated
   the leading `git` as an alias, so an unrelated guarded `git config` hid the warning. Failing test
   `tests/status_bypass.rs::an_unrelated_guarded_config_does_not_hide_an_unguarded_reset` was added
   first; after the fix, `flash status` in the VM on `34bd8c2` printed `warning: Git history shows
   \`reset\` ...` after `flash: protected`, and `warnings` in `--json` contained it. CI run
   `50643086530` passed all four jobs.

## Original run (2026-12-17, commit 27725e27)

The VM was created with QEMU after Multipass was unavailable on the host. All destructive testing ran inside
this disposable VM; nothing was run against the owner's real files.

Flash was installed from GitHub `main` as a new user would:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
cargo install --locked --git https://github.com/Greatman62k/flash.git
flash setup
```

Installed version: `flash 0.1.0` from commit `27725e27`; Rust `1.100.1`. The install took 1m29s.
`flash setup` completed with the wrapper at `/home/tester/.local/share/flash/bin/git` and the systemd
user service enabled.

## 1. Install, setup, on, doctor, shells

Expected: install and setup succeed; `flash on` protects a repository; `flash doctor` reports no
problems; the wrapper and `flash` are found in bash and zsh login, interactive and non-interactive shells.

Actual:

- `flash on` in `~/projects/shell-test`: `flash: protecting /home/tester/projects/shell-test`
- `flash doctor`: `flash: doctor found no problems` in every shell where `flash` was found
- `flash status` immediately after `flash on` reported `watcher is not running`; after the daemon's
  5-second sync loop it reported `flash: protected` with `protection lag: 0.2s`. Historical note: the
  F-07 review change later renamed this output to `last check age` and `capture lag`.

Shell results (`command -v git; command -v flash`):

| Shell invocation | `git` | `flash` | Result |
|---|---|---|
| `bash -lic` | `/home/tester/.local/share/flash/bin/git` | `/home/tester/.cargo/bin/flash` | PASS |
| `bash -lc` | `/home/tester/.local/share/flash/bin/git` | `/home/tester/.cargo/bin/flash` | PASS |
| `bash -ic` | `/home/tester/.local/share/flash/bin/git` | `/home/tester/.cargo/bin/flash` | PASS |
| `bash -c` | `/usr/bin/git` | not found | **FAIL** |
| `zsh -lic` | `/home/tester/.local/share/flash/bin/git` | `/home/tester/.cargo/bin/flash` | PASS |
| `zsh -lc` | `/home/tester/.local/share/flash/bin/git` | `/home/tester/.cargo/bin/flash` | PASS |
| `zsh -ic` | `/home/tester/.local/share/flash/bin/git` | `/home/tester/.cargo/bin/flash` | PASS |
| `zsh -c` | `/home/tester/.local/share/flash/bin/git` | `/home/tester/.cargo/bin/flash` | PASS |

Finding: non-interactive bash does not read `.bashrc` or `.profile`, so a fresh `bash -c` process gets
`/usr/bin/git` and no `flash`. `BASH_ENV` is exported in `.bashrc`/`.profile` but is not present in a
fresh non-interactive SSH command.

## 2. Real repositories

Method: for each repository, created uncommitted tracked changes, untracked files, ignored files and a
hidden file; computed a manifest of SHA-256 for every regular workspace file plus symlink targets
(excluding `.git` internals); ran destructive commands; recovered; recomputed the manifest and required
`diff` to be empty.

Manifest command:

```sh
python3 ~/real-tests/manifest.py REPO > manifests/REPO.before
# destructive command + recovery
python3 ~/real-tests/manifest.py REPO > manifests/REPO.after
diff -u manifests/REPO.before manifests/REPO.after
```

| Repository | Destructive commands | Recovery | Manifest | Result |
|---|---|---|---|---|
| Small test repo | `git reset --hard`, `git clean -fdx` | `flash undo --yes` after each | 6 entries; diff empty | PASS |
| `django/django` (shallow clone) | `git reset --hard`, `git clean -fdx` | `flash undo --yes` after each | 7,112 entries; diff empty | PASS |
| `torvalds/linux` (shallow clone, commit `db76e4b3b`) | `git reset --hard`, `git clean -fdx` | `flash restore <guard> <changed paths> --yes` | 97,402 entries; diff empty | PASS |

Notes:

- GitHub HTTPS `git clone --depth 1` of `torvalds/linux` stalled inside the VM and on the host. The shallow
  clone was made from `https://kernel.googlesource.com/pub/scm/linux/kernel/git/torvalds/linux` and copied
  into the VM; `git rev-parse --is-shallow-repository` was `true` and the remote was set back to
  `https://github.com/torvalds/linux.git`.
- On Linux, the repository was copied in with `tar`, so Git's index stat data did not match the new
  inodes and `git reset --hard` rewrote all 97,399 files. Recovery used path-filtered `flash restore` to
  avoid rewriting the whole tree; the full manifest still matched every file.
- `flash on` on Linux took **2549.06 s (42.5 min)** for 97,399 files / 2.2 GB. The watcher daemon was
  running for part of that time and was disabled by the owner's direction during heavy recovery tests.

## 3. Real agent session

Script `~/real-tests/agent-session.sh` performed: edit and commit; create and switch branch; stash push
and pop; rebase with conflicts recovered by `flash undo --yes`; `git clean -fdx` recovered by undo;
`git reset --hard` recovered by undo; plain-script deletion recovered by `flash restore`.

Result: **7/7 PASS** (`edit and commit`, `branch create and switch`, `stash push and pop`,
`rebase conflict recovered by undo`, `clean -fdx recovered by undo`, `reset --hard recovered by undo`,
`plain script deletion recovered by restore`).

Finding: after undo of a conflicted rebase, `git status` was clean and no rebase state files remained,
but an empty `.git/rebase-merge` directory was left behind.

Update (2026-12-18): exact undo now removes extra `.git` state directories, including
`.git/rebase-merge`, and the engine `undo_in_place` helper uses the same exact restore as
`flash undo`. Engine and CLI regression tests cover a real conflicted rebase.

## 4. Service

Commands:

```sh
systemctl --user enable --now flash.service
sudo reboot
# after SSH returned:
systemctl --user is-active flash.service
kill -9 "$(pgrep -u tester -f 'flash daemon' | head -1)"
systemctl --user stop flash.service
printf 'while stopped two\n' > while-stopped-2.txt
systemctl --user start flash.service
flash log while-stopped-2.txt
flash restore <auto-snapshot-id> --to ~/real-tests/service-restored2
```

Actual:

- Before reboot: `enabled`, `active`, `Linger=no`.
- After reboot and SSH login: `active`, daemon PID 1023, `flash status` = `flash: protected`.
  `uptime -s` was `12:06:16`; service `ActiveEnterTimestamp` was `12:06:49`. Because `Linger=no`, the
  service started when the SSH login started the user manager, not before login. Start-at-boot without
  a login was not verified.
- `kill -9` of PID 1023: systemd restarted it as PID 1093; `is-active` = `active`. PASS.
- Stopped changes: after stop/start, the auto snapshot captured `while-stopped-2.txt` and restoring it
  returned `while stopped two`. PASS.

## 5. Failures

| Test | Command summary | Expected | Actual | Result |
|---|---|---|---|---|
| Unreadable file | `chmod 000 secret.txt`; guarded `git clean -fdx` | blocked, untracked file remains | `BLOCKED`; file remained | PASS |
| Continuously written file | background `dd` rewriting 64 MiB file; guarded `git clean -fdx` | blocked as unstable | `BLOCKED`; file remained | PASS |
| Stale Git lock | `touch .git/index.lock`; guarded `git clean -fdx` | blocked after 5 s | `BLOCKED` after 5 s | PASS |
| Truly full disk | 3 GB ext4 loopback, separate `diskfull` user home, fill to 0 bytes free | status low disk, checkpoint fails, guard blocks, second `flash on` fails | `low disk space: 0 MiB free`; checkpoint `not enough free space`; guard `BLOCKED`; second `flash on` `No space left on device` | PASS |
| Interrupted checkpoint | 1,500 files + 200 MiB file; `kill -9` during `flash checkpoint` | vault still valid; retry succeeds | `flash log` exit 0; retry checkpoint exit 0 | PASS |
| Interrupted restore | `kill -9` during in-place `flash restore` | vault valid; snapshots restorable | `flash log` exit 0; both snapshots restored with matching SHA-256 | PASS |

## 6. 300 MiB file and allow-once

- 300 MiB file: `flash on` took 5 s; `flash restore <id> --to ~/real-tests/large-restored` produced the
  same SHA-256 (`17a88af8...7692bf0`). PASS.
- Timeline skip: with the daemon running, `flash status` reported `skipped files: 1` and `large.bin`.
  PASS.
- Allow-once through a real PTY:

  ```sh
  printf 'y\n' | script -qec 'flash allow-once' /dev/null
  git clean -fdx
  ```

  `flash allow-once` prompted and accepted `y`; the first guarded `git clean -fdx` ran and removed the
  untracked file; a second attempt was `BLOCKED` and kept the file. PASS.

## 7. One-hour soak

`~/real-tests/soak.sh` ran the daemon with only the soak project enabled and wrote file changes every
0.2 s for 3600 s, sampling RSS, CPU, vault bytes, repository bytes, free bytes and snapshot count every
60 s.

Actual: `soak.py` ran the full 3600 s and wrote 17,911 changes (10 files appended every 0.2 s, plus a
scratch file created and deleted every 5 iterations). The daemon stayed alive for the whole run;
`soak.sh` stopped the service after the run finished.

| Metric | Result |
|---|---:|
| Samples (60 s interval) | 61 |
| Changes written | 17,911 |
| RSS min / max / avg / last | 4,356 / 4,580 / 4,549.4 / 4,580 KiB |
| CPU min / max / avg | 0.0% / 1.48% / 0.90% |
| Vault size first / last / max | 35,938 B / 139,880,262 B / 139,880,262 B |
| Free space first / last | 29,168,381,952 B / 29,008,019,456 B |
| Snapshots first / last / max | 2 / 676 / 676 |

Result: **PASS**. Memory stayed flat around 4.5 MiB, CPU averaged 0.90%, the vault grew to 133.4 MiB
for 676 snapshots, and free disk fell by about 153 MiB over the hour.

## 8. Timings on ext4

`~/real-tests/timings.sh`: 10,000 files in 100 directories, release build, daemon disabled, ext4 root.

| Measure | Result |
|---|---:|
| First snapshot (`flash on`) | 440,728 ms (440.7 s) |
| Checkpoint, 10 changed files | 1,366 ms |
| Undo (`flash undo --yes`) | 506,830 ms (506.8 s) |
| Wrapper overhead, median | 10.179 ms (wrapper 17.3005 ms vs real Git 7.1215 ms) |
| Wrapper overhead, mean | 9.857 ms (wrapper 18.3865 ms vs real Git 8.5291 ms) |

Finding: the first timing attempt failed with `failed to stat .../.git/objects/...: No such file or
directory` because `git commit` ran automatic garbage collection and repacked loose objects while
`flash on` was scanning `.git/objects`. The timing run was repeated with `git config gc.auto 0` and
passed. This race was later addressed by retrying snapshot builds when workspace entries vanish or the
consistency pass reports `WorkspaceChanged`; the fix is covered by local tests and was not rerun in
this VM.

### Rerun on current build (2026-12-17)

Build: `d3c4caa` (release). Environment: existing Ubuntu 24.04 QEMU VM, 4 vCPU, 8 GiB RAM,
40 GiB qcow2 disk, ext4 root. The same `timings.sh` workload (10,000 files in 100 directories) was
run with the Flash user service active so `flash on` could complete its readiness handshake.

| Measure | Original | Current build |
|---|---:|---:|
| First snapshot (`flash on`) | 440,728 ms | 143,544 ms |
| Checkpoint, 10 changed files | 1,366 ms | 3,022 ms |
| Undo (`flash undo --yes`) | 506,830 ms | 6,986 ms |
| Wrapper overhead, median | 10.179 ms | 7.090 ms (wrapper 17.1605 ms vs real Git 10.0705 ms) |
| Wrapper overhead, mean | 9.857 ms | 5.896 ms (wrapper 18.7764 ms vs real Git 12.8805 ms) |

The checkpoint result is slower than the original run and remains recorded as measured. The first
snapshot and undo improved substantially; undo now skips files that already match the target.

## Summary of findings

- Non-interactive bash (`bash -c`) bypasses the wrapper because bash does not read startup files.
- First snapshot and full undo are very slow on ext4 because of per-file copy/fsync and because undo
  rewrites every file in the snapshot.
- `flash on` could fail if Git auto-gc removed loose objects during the `.git` scan; addressed after
  this VM run by bounded snapshot retries and covered by local tests.
- The daemon can start a duplicate first snapshot when a project is enrolled while the service is already
  running, causing contention.
- Retention/garbage collection is not scheduled automatically in this build; history grows until the
  free-space floor is reached.
  Update (2026-12-18): the daemon now runs GC at startup and hourly for each protected project.
- `flash status` immediately after `flash on` reported the watcher as not running until the daemon synced.
  This was addressed after this VM run by the `flash on` readiness handshake and is covered by local tests.
- Undo after a conflicted rebase leaves an empty `.git/rebase-merge` directory.
  Update (2026-12-18): exact undo now removes `.git/rebase-merge`; covered by engine and CLI regression tests.
- Service starts at login after reboot, not before login, because `Linger=no`.

## 9. Sparse file and size limit at real size (not yet run)

Written 2026-12-20. **Nothing in this section has been run.** The unit and integration tests use files of
a few MiB and a lowered threshold; this is the check at the real threshold and a real 50 GiB file. Use a
disposable VM or machine, ext4 or xfs, with about 160 GiB free (a dense 50 GiB file, its 50 GiB copy in the
vault, and a 50 GiB temporary copy while it is saved). The Flash home and the project must be on that disk.

A. A new sparse file is refused, quickly.

```sh
mkdir -p ~/sparse-test && cd ~/sparse-test && git init -q && echo hi > a.txt
flash on                                  # protects it and saves a first snapshot
VAULT=$(ls -d ~/.local/share/flash/projects/*)   # the one vault on this machine
truncate -s 50G disk.img                  # 50 GiB long, almost no blocks
ls -ls disk.img                           # allocated blocks must be far below 50G
du -sb "$VAULT"                           # note this
time flash checkpoint                     # expect: refused, names disk.img, 50 GiB of holes
```

Expected: the checkpoint fails in well under a minute (no stored blob is 50 GiB long, so the file is not
read), the message names `disk.img`, `flash status` is not `protected`, and the vault's size does not
change. Record the time and the vault size before and after.

B. A sparse file whose content is already stored is accepted after the stat cache is lost.

```sh
rm disk.img
dd if=/dev/zero of=disk.img bs=1M count=51200 status=progress   # 50 GiB of real zeros
time flash checkpoint                     # stores a 50 GiB blob
du -sb "$VAULT"                           # note this
fallocate --dig-holes disk.img            # same bytes, now holes
ls -ls disk.img                           # allocated blocks now far below 50G
rm "$VAULT/cache"                         # lose the stat cache
echo more >> a.txt
time flash checkpoint                     # expect: succeeds
du -sb "$VAULT"                           # expect: about the same as above
```

Expected: the second checkpoint succeeds, takes about as long as hashing 50 GiB, and the vault does not
grow by anything near 50 GiB (record its size before and after). Then change one byte of `disk.img` with
`printf x | dd of=disk.img bs=1 seek=0 conv=notrunc`, run `flash checkpoint` again, and expect a refusal
naming `disk.img`, because that content is not stored.

C. The limit command at the same size: `flash limit 10GiB`, then `flash checkpoint` after step B's blob is
stored, expecting a block that names `MAX_BYTES` and `flash limit`; then `flash limit 200GiB` at a
terminal, answering `y`, expecting the checkpoint to succeed and a `limit` line in `events.log`.

On a Mac with APFS, run step A (`truncate -s 50g disk.img`; check `ls -ls`) to see whether APFS reports
the holes to `SEEK_DATA`/`SEEK_HOLE`; if it does not, the file is saved as zeros and that is a finding.


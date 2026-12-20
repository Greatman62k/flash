# Real-world tests

## Rerun — 2026-12-20 (build `b67e1aa`)

Environment: QEMU/KVM Ubuntu 24.04, 4 vCPUs, 6 GiB RAM (the host has 7.6 GiB total),
40 GiB qcow2 disk. The VM disk was an overlay of the prior Ubuntu 24.04 test VM
because Rust 1.100.1 and the Cargo cache were already installed there. Before
testing, the old Flash installation was removed with `flash uninstall --purge --yes` and old `~/projects` and `~/real-tests` were deleted. This was not a
pristine base-image VM.

Installed from GitHub `main` with `cargo install --locked --git
https://github.com/Greatman62k/flash.git` (`b67e1aab`), 2m05s.

| Test | Result |
|---|---|
| `flash setup`, wrapper, active service, shell matrix (bash/zsh login/interactive/non-interactive) | PASS; all eight modes resolved the wrapper and `flash` |
| `flash doctor` | `POSIX sh (sh -c)` reported as a problem (expected without a system wrapper); a transient `watcher is behind` appeared right after `flash on` on the shell-test project, then cleared |
| Small repo: `reset --hard` and `clean -fdx` recovery, full SHA-256 manifest | PASS |
| `django/django` shallow clone (`75c3564`, 7,109 files): same recovery | PASS |
| `torvalds/linux` shallow clone (`db76e4b3b`, 97,399 files, 2.2 GiB): `flash on`, `reset --hard`, `clean -fdx`, full SHA-256 manifest | PASS for recovery. `flash on` baseline took 3m31s and exited 1 with `baseline saved; watcher not active`; `flash status` became `protected` about a minute later |
| Agent session: edit/commit, branch, stash, rebase conflict, clean, reset, script deletion | 7/7 PASS |
| Service: reboot/login start, `kill -9` restart, stopped-period changes | Reboot/login active (Linger=no); `kill -9` restarted; the old `service-post.sh` hit a race immediately after restart (`flash log` before the auto snapshot existed), then `service-stopped.sh` recovered `while stopped two` PASS |
| Failures: unreadable file, continuous writer, stale Git lock, full 3 GiB ext4 filesystem, interrupted checkpoint and restore | PASS |
| 300 MiB file | First run failed because guarded `git config` auto-enrolled the repo before `flash on`; `flash on` saw an existing head and did not take a baseline, and the timeline skipped `large.bin` (>256 MiB), so the newest snapshot lacked it. `flash checkpoint` captured it and the restored SHA-256 matched (`17a88af8...7692bf0`) |
| `flash allow-once` through a real PTY | PASS; first blocked command ran, second was `BLOCKED` and kept the file |
| Timings (10,000 files, ext4, service active) | first snapshot 9,889 ms; 10-change checkpoint 3,111 ms; undo 2,257 ms; wrapper overhead median 17.48 ms |
| Linked worktree of a protected main repo | PASS: `flash on` protected; paired `reset --hard` + `flash undo` restored the file; `git gc --prune=now` blocked; `flash doctor` reported `Worktree pairs` ok. Creating the worktree outside the project with the wrapper was blocked; it was created with the saved real Git |
| `flash uninstall` and `flash uninstall --purge --yes` | PASS: default removed service, hooks, wrapper and registration and kept snapshots; purge removed the empty home and data; service inactive |

### Log evidence for the two findings

**300 MiB file / auto-enrolment.** After guarded `git config` commands, the vault
already existed. `flash on` printed `flash: protecting /home/tester/projects/large-file-logs`
and exited 0, but `flash log` showed only:

```
63734923... auto 1797767997894
962580be... guard 1797767997810 guard: git config user.name Tester
7d9da59f... guard 1797767997764 guard: git config user.email tester@example.com
```

`flash status` reported `skipped files: 1` / `large.bin`; restoring the newest
snapshot produced only `base.txt`. `flash checkpoint` then printed
`flash: checkpoint 64952915...` and restoring that snapshot produced a
`large.bin` whose SHA-256 matched the original (`17a88af8...7692bf0`).

**97k-file Linux `flash on` readiness.** The first run (with many other
projects enrolled) printed `flash: baseline saved; watcher not active` and exited
1 after 3m31s, then `flash status` became `protected` about a minute later. A
rerun after setup/purge with only the Linux and large-file projects enrolled
took 2m34s and exited 0 with `flash: protecting /home/tester/projects/linux`.
Immediately after that, `flash status --json` showed
`"protected":false,"exit_code":1,"reason":"watcher is stopped or behind","last_check_age_ms":17012`;
the `WATCHER` file was updating and subsequent `flash status` calls reported
`flash: protected`. The readiness result therefore depends on load/timing for
97k files.

Not run on this build: the 1-hour soak, the demo scripts inside the VM, `flash setup --system`/root systemd installation, and a pristine base-image VM run.


Date: 2026-12-17

> These VM tests ran on commit `27725e27`. The engineering-review fixes made after that commit
> (see `docs/BUILD-LOG.md` and `docs/DECISIONS.md`) changed watcher status output, timeline
> exclusions, `flash on` readiness handling, restore permissions/targets, and guard coverage. Those
> later changes are covered by local and CI tests, not by a second full VM run.
Environment: fresh Ubuntu 24.04.5 cloud image under QEMU/KVM, 4 vCPUs, 8 GB RAM, 40 GB ext4 virtio disk.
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

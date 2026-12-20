# Containers and supervised daemons

Flash has two coverage paths. Its Git wrapper takes a synchronous checkpoint before a guarded Git
command. The background daemon watches ordinary filesystem changes and keeps the timeline current.
A container without systemd/launchd can use the Git guard without a service, but it must supervise
`flash daemon` to get the filesystem timeline.

## Build an image for a fixed runtime UID

Install Flash and Git in the image first. Then, as root:

```dockerfile
ENV FLASH_HOME=/var/lib/flash
RUN flash setup --no-service --system-home \
 && chown -R 10001:10001 /var/lib/flash
ENV PATH="/var/lib/flash/bin:${PATH}"
ENV BASH_ENV=/var/lib/flash/env.sh
USER 10001:10001
```

`--system-home` writes `/etc/flash/HOME`, a root-owned pointer readable by runtime UIDs that have
no passwd entry. It is intentionally not writable by those UIDs. The selected `/var/lib/flash`
directory must be writable by the runtime UID, which is why the example changes ownership after
registration. Use an absolute `FLASH_HOME`. The image-build user needs a passwd entry for the ordinary
per-user setup step; the system pin is an additional root-controlled registration for the runtime
account. A runtime UID without a passwd entry has no per-user startup files: `flash doctor` marks
those shell hooks as skipped and probes the inherited image `PATH` and `BASH_ENV` instead. Keep both
variables configured in the image as shown above.

Do not use `--system-home` from an unprivileged runtime container. If `/etc/flash/HOME` is missing,
Flash fails closed and tells the operator to rebuild/reconfigure the image as root; it will not trust
a runtime `FLASH_HOME` environment variable as a substitute. Accounts with passwd entries continue
to use their per-user registration.

`flash setup --no-service` records the choice in `$FLASH_HOME/SERVICE_SKIPPED` and does not try to
install a user service. `flash doctor` reports Background service as `skip` and explains that the
daemon needs a supervisor while its heartbeat is absent; once the supervised daemon has a fresh
heartbeat, the check reports it as healthy. This command does not stop an already-installed service; use the service
manager to stop one that was installed previously, or run `flash uninstall` to
stop and remove it.

## Run the daemon under supervisord

```ini
[program:flash-daemon]
command=/usr/local/bin/flash daemon
directory=/
autostart=true
autorestart=true
startsecs=2
stopsignal=TERM
stopasgroup=true
killasgroup=true
stdout_logfile=/dev/fd/1
stdout_logfile_maxbytes=0
stderr_logfile=/dev/fd/2
stderr_logfile_maxbytes=0
```

The daemon is a foreground process. In the current implementation, SIGTERM uses the default
termination behaviour and exits with status 143; a fresh daemon can start again, and the leftover
heartbeat becomes stale by timestamp. Configure the supervisor to restart the daemon if it exits.
The daemon's own lock prevents two copies from serving the same Flash home.

## Run under systemd

For a host or container with a systemd manager, the minimal service process is:

```ini
[Unit]
Description=Flash filesystem timeline watcher
After=local-fs.target

[Service]
Type=simple
ExecStart=/usr/local/bin/flash daemon
Restart=always
RestartSec=2
KillSignal=SIGTERM

[Install]
WantedBy=default.target
```

Use the service manager's supported user/system scope for the account that owns `$FLASH_HOME`. The
existing `flash setup` service installer remains the preferred native systemd/launchd integration
on supported desktop systems; the unit above is an example for deployments managing the daemon
themselves.

## Run under s6

A minimal s6-rc longrun `run` script can simply exec the foreground daemon:

```sh
#!/bin/sh
exec /usr/local/bin/flash daemon
```

Let s6 supervise and restart it. The same rule applies to other process supervisors: run one daemon
per Flash home, keep it in the foreground, and let the supervisor handle restart and logs.

## Status and expected coverage

`flash status` reports these exit codes:

| Exit | State | Meaning |
|---:|---|---|
| 0 | `protected` | Watcher and guard are healthy. |
| 1 | `not_protected` | Protection is off, no vault exists, or another known blocking problem applies. |
| 2 | — | Command-line usage error (reserved by Clap). |
| 3 | `degraded` | Watcher is running but its coverage is degraded. |
| 4 | `guard_only` | The Git wrapper is installed and synchronous checkpoints work, but the watcher is absent. |
| 5 | `timeline_only` | The watcher is healthy, but guarded Git commands are blocked in this checkout or the Git wrapper is missing. |

Guard-only is not full filesystem protection: edits made outside guarded Git commands are not
continuously captured until the daemon is running. `flash on` still reports that the watcher is not
active if no daemon has completed reconciliation, and exits 4 (the `flash status` guard-only code) when
the Git wrapper is installed and the checkout is not blocked, 1 otherwise.

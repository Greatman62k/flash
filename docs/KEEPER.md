# Keeper (experimental)

A second copy of snapshots, held by another user. The protocol can add and read, never delete.

## Set it up on Linux

The supplied `flash-keeper.service` runs the keeper as a separate system user. The `flash` binary must be
in a root-owned location the protected user cannot replace. As root, from the repository root:

```sh
install -m 755 target/release/flash /usr/local/bin/flash
useradd --system --no-create-home flash-keeper
install -m 644 flash-keeper.service /etc/systemd/system/flash-keeper.service
```

Edit `ExecStart` in `/etc/systemd/system/flash-keeper.service`: replace `1000` after `--uid` with the
protected user's numeric id from `id -u`. `User=flash-keeper` selects the keeper process account; `--uid`
selects the protected user allowed to connect. Then enable and start the service:

```sh
systemctl daemon-reload
systemctl enable --now flash-keeper.service
```

Systemd creates `/run/flash-keeper` and `/var/lib/flash-keeper` with the service user's ownership. The
unit restarts the keeper after a failure and starts it at boot once enabled.

An example macOS launchd property list is supplied as `flash-keeper.plist`. It runs as `_flashkeeper`
and uses `/private/var/db/flash-keeper` for its socket, store and log. Set `--uid` to the protected
user's id; `UserName` selects the keeper process account. Account creation, directory ownership,
installation and launchd activation are manual; this plist has not been run on macOS.

As yourself, inside a protected project:

```sh
KEEPER_UID="$(id -u flash-keeper)"
flash keeper push --socket /run/flash-keeper/sock --keeper-uid "$KEEPER_UID"
flash keeper list --socket /run/flash-keeper/sock --keeper-uid "$KEEPER_UID"
flash keeper restore ID --to ~/recovered --socket /run/flash-keeper/sock --keeper-uid "$KEEPER_UID"
```

Each client command requires `--keeper-uid`. Flash checks the kernel-reported socket peer against that exact uid
before sending project data or accepting a list or restore response. On macOS, get it with `id -u _flashkeeper`.
The service's `--uid` is different: it is the protected client uid that the keeper accepts.

`flash keeper push` saves and copies the current project snapshot, then records the socket for that project.
The daemon copies later snapshots on a background worker. Local saves do not wait for the keeper; while a copy is
running, only the newest pending snapshot is retained. Failed copies are retried every 30 seconds, and a newer
snapshot replaces the pending retry. `flash status` shows the last successful keeper copy and warns when local
history is ahead or the configured socket differs from the socket that last accepted a copy.

The keeper prunes its own store: it keeps every snapshot it received in the last seven days, then the first
snapshot received for each UTC day and project for the next 30 days. It uses the time the keeper received a
snapshot, not the timestamp inside the snapshot. Cleanup runs on startup, when an idle connection arrives, and
hourly. The retained log is synced before unreferenced objects are collected; an unreadable or malformed log
stops cleanup without sweeping objects.

On macOS, use `/private/var/db/flash-keeper/sock` as the `--socket` value from the launchd plist.

## Current limits

- The service examples need manual account and directory setup; neither service has been tested on its target OS.
- Retention removes older copies after 37 days. If the quota is reached while the recent seven-day window is full,
  new copies are refused.
- One protected user and four active connections. Each request has a size-based deadline, and upload bodies are read into separate temporary files without holding the store lock. Four slow clients can still occupy every slot until their deadlines expire.
- A program of yours can fill the quota with recent junk, which stops new copies; it cannot displace the first
  snapshot retained for an older project day.
- `sudo` or root can destroy the store. It is on the same disk.

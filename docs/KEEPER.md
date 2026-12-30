# Keeper (experimental)

A second copy of snapshots, held by another user. The protocol can add and read, never delete.

## Try it on Linux, in a disposable VM

As root, with the `flash` binary in a root-owned place (your user must not be able to replace it):

```sh
install -m 755 target/release/flash /usr/local/bin/flash
useradd --system flash-keeper
install -d -o flash-keeper -m 755 /run/flash-keeper
install -d -o flash-keeper -m 700 /var/lib/flash-keeper
runuser -u flash-keeper -- /usr/local/bin/flash keeper serve \
  --socket /run/flash-keeper/sock --store /var/lib/flash-keeper/store --uid "$(id -u YOU)"
```

As yourself, inside a protected project:

```sh
flash keeper push --socket /run/flash-keeper/sock
flash keeper list --socket /run/flash-keeper/sock
flash keeper restore ID --to ~/recovered --socket /run/flash-keeper/sock
```

## Not done yet

- Nothing is copied automatically. Only what you `push` is kept.
- No service files. `/run` is emptied at reboot.
- No cleanup: when the quota is reached, new copies are refused.
- One protected user and one connection at a time. A program of yours can hold the connection and delay copies.
- A program of yours can fill the quota with junk, which stops new copies but removes none.
- `sudo` or root can destroy the store. It is on the same disk.

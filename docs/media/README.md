# About these media files

The GIFs in this folder are rendered from a **real recorded session**, not mocked up.

1. `record-session.sh` runs real commands with a real Flash binary in a temporary home and
   project, and writes everything they print to `session.out`.
2. `make_gifs.py` turns `session.out` into `undo.gif`, `restore.gif` and `blocked.gif`.

Only cosmetic changes are made when rendering: temporary paths are shortened to `~`, and 64-character
ids are shortened to 12 characters. The typing animation and the captions are added by the renderer.

To re-record after a change to Flash:

```sh
cargo build -p flash-cli --features test-seams
docs/media/record-session.sh target/debug/flash docs/media/session.out
pip install pillow
python3 docs/media/make_gifs.py
```

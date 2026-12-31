#!/usr/bin/env python3
"""Write a Markdown tree of Flash's Git-tracked source files."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUTPUT = ROOT / "docs" / "REPO-TREE.md"
OUTPUT_RELATIVE = OUTPUT.relative_to(ROOT).as_posix()
SCRIPT_RELATIVE = Path(__file__).relative_to(ROOT).as_posix()
OMITTED_PREFIXES = ("calm/site/", "target/")


def tracked_paths() -> list[str]:
    result = subprocess.run(
        ["git", "ls-files", "--cached", "-z"],
        cwd=ROOT,
        check=False,
        capture_output=True,
    )
    if result.returncode:
        detail = os.fsdecode(result.stderr).strip()
        raise SystemExit(f"git ls-files failed: {detail or result.returncode}")

    paths = {os.fsdecode(path) for path in result.stdout.split(b"\0") if path}
    # Include the generator and its output on the first run, before they are staged.
    paths.update((SCRIPT_RELATIVE, OUTPUT_RELATIVE))
    return sorted(
        path
        for path in paths
        if not any(path.startswith(prefix) for prefix in OMITTED_PREFIXES)
    )


def render(paths: list[str]) -> str:
    tree: dict[str, dict | None] = {}
    for path in paths:
        parts = Path(path).parts
        node = tree
        for part in parts[:-1]:
            child = node.setdefault(part, {})
            if child is None:
                raise SystemExit(f"path is both a file and directory: {path}")
            node = child
        if parts[-1] in node and node[parts[-1]] is not None:
            raise SystemExit(f"path is both a file and directory: {path}")
        node[parts[-1]] = None

    lines = [
        "# Repository tree",
        "",
        "Generated with `python3 scripts/build-repo-tree.py` from Git-tracked files.",
        "Generated CALM site files and build output are omitted.",
        "",
        "```text",
        "flash/",
    ]

    def append_children(node: dict[str, dict | None], prefix: str) -> None:
        entries = sorted(
            node.items(), key=lambda item: (item[1] is None, item[0].casefold())
        )
        for index, (name, child) in enumerate(entries):
            last = index == len(entries) - 1
            branch = "└── " if last else "├── "
            is_dir = child is not None
            lines.append(f"{prefix}{branch}{name}{'/' if is_dir else ''}")
            if child is not None:
                append_children(child, prefix + ("    " if last else "│   "))

    append_children(tree, "")
    lines.extend(("```", ""))
    return "\n".join(lines)


def main() -> None:
    OUTPUT.write_text(render(tracked_paths()), encoding="utf-8")
    print(f"Wrote {OUTPUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()

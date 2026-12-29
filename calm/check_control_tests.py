#!/usr/bin/env python3
"""Check that tests named by CALM controls exist and optionally pass."""

import argparse
import json
import pathlib
import re
import subprocess
import sys


ROOT = pathlib.Path(__file__).resolve().parent.parent
TEST_FUNCTION = re.compile(
    r"#\[test\]\s*(?:#\[[^\]]*\]\s*)*fn (?P<name>[A-Za-z0-9_]+)\("
)
PASSED_ONE_TEST = re.compile(r"test result: ok\. 1 passed;")


def load_tests() -> list[tuple[str, pathlib.Path, str]]:
    checks = []
    for config_path in sorted((ROOT / "calm/controls").glob("*.config.json")):
        try:
            config = json.loads(config_path.read_text(encoding="utf-8"))
            tests = config["tests"]
        except (OSError, json.JSONDecodeError, KeyError, TypeError) as error:
            raise ValueError(f"{config_path.relative_to(ROOT)}: invalid control config: {error}") from error
        if not isinstance(tests, list):
            raise ValueError(f"{config_path.relative_to(ROOT)}: tests must be an array")
        for test in tests:
            try:
                test_path = (ROOT / test["file"]).resolve()
                test_name = test["name"]
            except (KeyError, TypeError) as error:
                raise ValueError(f"{config_path.relative_to(ROOT)}: malformed test entry: {test!r}") from error
            if not isinstance(test_name, str) or not isinstance(test["file"], str):
                raise ValueError(f"{config_path.relative_to(ROOT)}: test file and name must be strings")
            checks.append((config_path.name, test_path, test_name))
    return checks


def test_exists(path: pathlib.Path, name: str) -> bool:
    if not path.is_file():
        return False
    try:
        source = path.read_text(encoding="utf-8")
    except (OSError, UnicodeError):
        return False
    return any(match.group("name") == name for match in TEST_FUNCTION.finditer(source))


def run_test(path: pathlib.Path, name: str) -> tuple[bool, str]:
    package = path.parts[-3]
    result = subprocess.run(
        [
            "cargo",
            "test",
            "--locked",
            "-q",
            "-p",
            package,
            "--test",
            path.stem,
            "--",
            "--exact",
            name,
        ],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    output = result.stdout + result.stderr
    return result.returncode == 0 and PASSED_ONE_TEST.search(output) is not None, output


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", action="store_true", help="run each named test after checking it exists")
    args = parser.parse_args()
    try:
        checks = load_tests()
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1

    failures = []
    for config_name, path, name in checks:
        try:
            relative_path = path.relative_to(ROOT)
        except ValueError:
            failures.append(f"{config_name}: test path is outside the repository: {path}")
            continue
        if not test_exists(path, name):
            failures.append(f"{config_name}: missing {relative_path}::{name}")
            continue
        if args.run:
            passed, output = run_test(path, name)
            if not passed:
                failures.append(f"{config_name}: did not pass {relative_path}::{name}\n{output[-3000:]}")
            else:
                print(f"passed {relative_path}::{name}", flush=True)

    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    suffix = " and passed" if args.run else ""
    print(f"all {len(checks)} control tests found{suffix}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

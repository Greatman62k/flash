#!/bin/sh
# Install a prebuilt Flash release for Linux x86_64 or macOS arm64/x86_64.
# Downloads from GitHub Releases, verifies SHA256SUMS, and installs only to
# ~/.local/bin/flash. It never edits shell startup files.
set -eu

REPO="Greatman62k/flash"
BASE_URL="https://github.com/${REPO}/releases"
CARGO_INSTALL="cargo install --locked --git https://github.com/${REPO}.git --bin flash"

interactive=0
color=0
if [ -t 1 ] || [ "${FLASH_TEST_UI_TTY:-}" = "1" ]; then
  if [ "${TERM:-}" != "dumb" ] && [ -z "${CI:-}" ] && [ "${FLASH_UI:-}" != "plain" ]; then
    interactive=1
  fi
fi
if [ "$interactive" = 1 ] && [ -z "${NO_COLOR:-}" ]; then
  color=1
fi
esc=$(printf '\033')
if [ "$color" = 1 ]; then
  green="${esc}[32m"
  muted="${esc}[2m"
  red="${esc}[31m"
  reset="${esc}[0m"
else
  green=""
  muted=""
  red=""
  reset=""
fi
current_step=""
step_running() {
  current_step=$1
  if [ "$interactive" = 1 ]; then
    printf '%s… %s%s\n' "$muted" "$1" "$reset"
  fi
}
step_done() {
  if [ "$interactive" = 1 ]; then
    printf '%s✓ %s%s\n' "$green" "$1" "$reset"
  fi
  current_step=""
}
step_failed() {
  if [ "$interactive" = 1 ] && [ -n "$1" ]; then
    printf '%s✗ %s%s\n' "$red" "$1" "$reset" >&2
  fi
  current_step=""
}

fail() {
  step_failed "$current_step"
  printf 'flash install: %s\n' "$*" >&2
  exit 1
}

unsupported() {
  step_failed "$current_step"
  printf 'flash install: no prebuilt binary for %s/%s.\n' "${os:-unknown}" "${arch:-unknown}" >&2
  printf 'Prebuilt releases support Linux x86_64, macOS arm64 and macOS x86_64.\n' >&2
  printf 'Install from source with:\n  %s\n' "$CARGO_INSTALL" >&2
  exit 1
}

[ -n "${HOME:-}" ] || fail "HOME is not set"
command -v curl >/dev/null 2>&1 || fail "curl is required to download a Flash release"
command -v tar >/dev/null 2>&1 || fail "tar is required to unpack a Flash release"
command -v mktemp >/dev/null 2>&1 || fail "mktemp is required to unpack a Flash release"

step_running "Detecting platform"
os=$(uname -s 2>/dev/null || true)
arch=$(uname -m 2>/dev/null || true)
target=""
case "$os" in
  Linux)
    case "$arch" in
      x86_64|amd64) target="x86_64-unknown-linux-gnu" ;;
      *) unsupported ;;
    esac
    ;;
  Darwin)
    case "$arch" in
      arm64|aarch64) target="aarch64-apple-darwin" ;;
      x86_64) target="x86_64-apple-darwin" ;;
      *) unsupported ;;
    esac
    ;;
  *) unsupported ;;
esac
step_done "Detecting platform"

step_running "Finding the Flash release"
if [ -n "${FLASH_VERSION:-}" ]; then
  case "$FLASH_VERSION" in
    v*) tag="$FLASH_VERSION"; version="${FLASH_VERSION#v}" ;;
    *) version="$FLASH_VERSION"; tag="v$FLASH_VERSION" ;;
  esac
else
  latest_url=$(curl --proto '=https' --tlsv1.2 -fsSL -o /dev/null -w '%{url_effective}' "$BASE_URL/latest") ||
    fail "could not find the latest Flash release"
  tag="${latest_url%/}"
  tag="${tag##*/}"
  case "$tag" in
    v*) version="${tag#v}" ;;
    *) fail "could not read the latest Flash release version from $latest_url" ;;
  esac
fi
case "$version" in
  ''|*[!A-Za-z0-9._-]*) fail "invalid FLASH_VERSION '$version'" ;;
esac
step_done "Finding the Flash release"

asset="flash-${version}-${target}.tar.gz"
asset_url="$BASE_URL/download/$tag/$asset"
sums_url="$BASE_URL/download/$tag/SHA256SUMS"

work=$(mktemp -d "${TMPDIR:-/tmp}/flash-install.XXXXXX") ||
  fail "could not create a temporary directory"
cleanup() {
  rm -rf "$work"
}
trap cleanup 0 1 2 15

step_running "Downloading Flash $version"
curl --proto '=https' --tlsv1.2 -fsSL -o "$work/$asset" "$asset_url" ||
  fail "could not download $asset_url"
curl --proto '=https' --tlsv1.2 -fsSL -o "$work/SHA256SUMS" "$sums_url" ||
  fail "could not download $sums_url"
step_done "Downloading Flash $version"

step_running "Verifying checksum"
expected=$(awk -v file="$asset" '
  {
    name = $2
    sub(/^\*/, "", name)
    if (name == file) { print $1; exit }
  }
' "$work/SHA256SUMS")
[ -n "$expected" ] || fail "no checksum for $asset in SHA256SUMS"

if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "$work/$asset" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
  actual=$(shasum -a 256 "$work/$asset" | awk '{print $1}')
else
  fail "need sha256sum or shasum to verify the download"
fi
[ "$actual" = "$expected" ] ||
  fail "checksum mismatch for $asset (expected $expected, got $actual)"
step_done "Verifying checksum"

install_dir="$HOME/.local/bin"
step_running "Installing Flash to $install_dir"
tar -xzf "$work/$asset" -C "$work" || fail "could not extract $asset"
[ -f "$work/flash" ] || fail "the release archive did not contain a flash binary"
mkdir -p "$install_dir" || fail "could not create $install_dir"
tmp_bin="$install_dir/.flash.tmp.$$"
cp "$work/flash" "$tmp_bin" || fail "could not copy flash into $install_dir"
chmod 755 "$tmp_bin" || fail "could not make $tmp_bin executable"
mv -f "$tmp_bin" "$install_dir/flash" || {
  rm -f "$tmp_bin"
  fail "could not install $install_dir/flash"
}
step_done "Installing Flash to $install_dir"

printf '%sInstalled Flash %s to %s%s\n' "$green" "$version" "$install_dir/flash" "$reset"
setup_command="flash setup"
case ":${PATH:-}:" in
  *":$install_dir:"*) ;;
  *)
    setup_command="$install_dir/flash setup"
    printf 'Note: %s is not on your PATH yet; `flash setup` adds it for new shells.\n' \
      "$install_dir"
    ;;
esac
printf 'Run `%s` to install the Git wrapper, shell hooks, run shims, home registration and service.\n' \
  "$setup_command"

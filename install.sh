#!/bin/sh
# Install a prebuilt Flash release for Linux x86_64 or macOS arm64/x86_64.
# Downloads from GitHub Releases, verifies SHA256SUMS, and installs only to
# ~/.local/bin/flash. It never edits shell startup files.
set -eu

REPO="Greatman62k/flash"
BASE_URL="https://github.com/${REPO}/releases"
CARGO_INSTALL="cargo install --locked --git https://github.com/${REPO}.git --bin flash"

fail() {
  printf 'flash install: %s\n' "$*" >&2
  exit 1
}

unsupported() {
  printf 'flash install: no prebuilt binary for %s/%s.\n' "${os:-unknown}" "${arch:-unknown}" >&2
  printf 'Prebuilt releases support Linux x86_64, macOS arm64 and macOS x86_64.\n' >&2
  printf 'Install from source with:\n  %s\n' "$CARGO_INSTALL" >&2
  exit 1
}

[ -n "${HOME:-}" ] || fail "HOME is not set"
command -v curl >/dev/null 2>&1 || fail "curl is required to download a Flash release"
command -v tar >/dev/null 2>&1 || fail "tar is required to unpack a Flash release"
command -v mktemp >/dev/null 2>&1 || fail "mktemp is required to unpack a Flash release"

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

asset="flash-${version}-${target}.tar.gz"
asset_url="$BASE_URL/download/$tag/$asset"
sums_url="$BASE_URL/download/$tag/SHA256SUMS"

work=$(mktemp -d "${TMPDIR:-/tmp}/flash-install.XXXXXX") ||
  fail "could not create a temporary directory"
cleanup() {
  rm -rf "$work"
}
trap cleanup 0 1 2 15

curl --proto '=https' --tlsv1.2 -fsSL -o "$work/$asset" "$asset_url" ||
  fail "could not download $asset_url"
curl --proto '=https' --tlsv1.2 -fsSL -o "$work/SHA256SUMS" "$sums_url" ||
  fail "could not download $sums_url"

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

tar -xzf "$work/$asset" -C "$work" || fail "could not extract $asset"
[ -f "$work/flash" ] || fail "the release archive did not contain a flash binary"

install_dir="$HOME/.local/bin"
mkdir -p "$install_dir" || fail "could not create $install_dir"
tmp_bin="$install_dir/.flash.tmp.$$"
cp "$work/flash" "$tmp_bin" || fail "could not copy flash into $install_dir"
chmod 755 "$tmp_bin" || fail "could not make $tmp_bin executable"
mv -f "$tmp_bin" "$install_dir/flash" || {
  rm -f "$tmp_bin"
  fail "could not install $install_dir/flash"
}

printf 'Installed Flash %s to %s\n' "$version" "$install_dir/flash"
case ":${PATH:-}:" in
  *":$install_dir:"*) ;;
  *)
    printf 'Note: %s is not on your PATH; add it or run %s directly.\n' \
      "$install_dir" "$install_dir/flash"
    ;;
esac
printf 'Run `flash setup` to install the Git wrapper, shell hooks, run shims, home registration and service.\n'

#!/bin/sh
# Tests for the prebuilt-release installer. Uses a fake uname and curl so it
# never touches the network or the real HOME.
set -eu

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
INSTALL="$REPO/install.sh"
CARGO_INSTALL='cargo install --locked --git https://github.com/Greatman62k/flash.git --bin flash'

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}

pass() {
  printf 'PASS: %s\n' "$*"
}

assert_contains() {
  case "$1" in
    *"$2"*) ;;
    *) fail "$3 (missing '$2' in: $1)" ;;
  esac
}

[ -f "$INSTALL" ] || fail "install.sh not found at $INSTALL"
sh -n "$INSTALL" || fail "install.sh has a shell syntax error"
if grep -q 'sudo' "$INSTALL"; then
  fail "install.sh must not mention or use sudo"
fi

checksum() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

TMP=$(mktemp -d "${TMPDIR:-/tmp}/flash-install-test.XXXXXX")
trap 'rm -rf "$TMP"' 0 1 2 15
RELEASE="$TMP/release"
FAKEBIN="$TMP/fakebin"
mkdir -p "$RELEASE" "$FAKEBIN"

cat > "$FAKEBIN/uname" <<'FAKE'
#!/bin/sh
case "${1:-}" in
  -s) printf '%s\n' "${FAKE_OS:?}" ;;
  -m) printf '%s\n' "${FAKE_ARCH:?}" ;;
  *) printf '%s\n' "${FAKE_OS:?}" ;;
esac
FAKE
cat > "$FAKEBIN/curl" <<'FAKE'
#!/bin/sh
out=""
url=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out=$2; shift 2 ;;
    -w) shift 2 ;;
    --proto) shift 2 ;;
    -*) shift ;;
    *) url=$1; shift ;;
  esac
done
case "$url" in
  https://github.com/Greatman62k/flash/releases/latest)
    printf 'https://github.com/Greatman62k/flash/releases/tag/%s\n' "${FAKE_LATEST_TAG:?}"
    ;;
  https://github.com/Greatman62k/flash/releases/download/*)
    name=${url##*/}
    src="$FAKE_RELEASE_DIR/$name"
    [ -f "$src" ] || { printf 'fake curl: missing %s\n' "$name" >&2; exit 22; }
    if [ -n "$out" ] && [ "$out" != /dev/null ]; then
      cp "$src" "$out"
    else
      cat "$src"
    fi
    ;;
  *)
    printf 'fake curl: unexpected URL %s\n' "$url" >&2
    exit 22
    ;;
esac
FAKE
chmod 755 "$FAKEBIN/uname" "$FAKEBIN/curl"

for version in 0.1.0 0.2.0; do
  for target in x86_64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin; do
    stage="$TMP/stage-$version-$target"
    mkdir -p "$stage"
    cat > "$stage/flash" <<FLASH
#!/bin/sh
printf 'flash $version $target\\n'
FLASH
    chmod 755 "$stage/flash"
    tar -czf "$RELEASE/flash-$version-$target.tar.gz" -C "$stage" flash
  done
done
(
  cd "$RELEASE"
  : > SHA256SUMS
  for archive in *.tar.gz; do
    printf '%s  %s\n' "$(checksum "$archive")" "$archive" >> SHA256SUMS
  done
)

case_count=0
run_case() {
  os=$1
  arch=$2
  version=$3
  release_dir=$4
  case_count=$((case_count + 1))
  home="$TMP/home-$case_count"
  mkdir -p "$home"
  printf 'export KEEP=1\n' > "$home/.bashrc"
  printf 'export KEEP=2\n' > "$home/.zshrc"
  printf 'export KEEP=3\n' > "$home/.profile"
  code=0
  if [ -n "$version" ]; then
    out=$(env PATH="$FAKEBIN:/usr/bin:/bin" HOME="$home" \
      FAKE_OS="$os" FAKE_ARCH="$arch" FAKE_RELEASE_DIR="$release_dir" \
      FAKE_LATEST_TAG=v0.1.0 FLASH_VERSION="$version" sh "$INSTALL" 2>&1) || code=$?
  else
    out=$(env PATH="$FAKEBIN:/usr/bin:/bin" HOME="$home" \
      FAKE_OS="$os" FAKE_ARCH="$arch" FAKE_RELEASE_DIR="$release_dir" \
      FAKE_LATEST_TAG=v0.1.0 sh "$INSTALL" 2>&1) || code=$?
  fi
  case "$out" in
    *"$(printf '\033')"*) fail "non-interactive install.sh emitted ANSI escapes: $out" ;;
  esac
  [ "$(cat "$home/.bashrc")" = "export KEEP=1" ] || fail "install.sh edited .bashrc"
  [ "$(cat "$home/.zshrc")" = "export KEEP=2" ] || fail "install.sh edited .zshrc"
  [ "$(cat "$home/.profile")" = "export KEEP=3" ] || fail "install.sh edited .profile"
}

# Linux x86_64, latest release.
run_case Linux x86_64 "" "$RELEASE"
[ "$code" -eq 0 ] || fail "Linux x86_64 install failed: $out"
assert_contains "$out" "/.local/bin/flash setup" "installer did not give a setup command that works without PATH"
[ -x "$TMP/home-$case_count/.local/bin/flash" ] || fail "flash was not installed to ~/.local/bin"
installed=$("$TMP/home-$case_count/.local/bin/flash")
assert_contains "$installed" "flash 0.1.0 x86_64-unknown-linux-gnu" "latest Linux target was wrong"
pass "Linux x86_64 latest release installs to ~/.local/bin and says flash setup"

# Interactive terminal: step lines and colour.
interactive_home="$TMP/home-interactive"
mkdir -p "$interactive_home"
code=0
interactive_out=$(env CI= NO_COLOR= TERM=xterm-256color FLASH_TEST_UI_TTY=1 \
  PATH="$FAKEBIN:/usr/bin:/bin" HOME="$interactive_home" \
  FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_RELEASE_DIR="$RELEASE" \
  FAKE_LATEST_TAG=v0.1.0 sh "$INSTALL" 2>&1) || code=$?
[ "$code" -eq 0 ] || fail "interactive install failed: $interactive_out"
esc=$(printf '\033')
assert_contains "$interactive_out" "… Detecting platform" "interactive installer missing platform running step"
assert_contains "$interactive_out" "✓ Detecting platform" "interactive installer missing platform done step"
assert_contains "$interactive_out" "… Finding the Flash release" "interactive installer missing release running step"
assert_contains "$interactive_out" "… Downloading Flash 0.1.0" "interactive installer missing download running step"
assert_contains "$interactive_out" "… Verifying checksum" "interactive installer missing checksum running step"
assert_contains "$interactive_out" "… Installing Flash to $interactive_home/.local/bin" "interactive installer missing install running step"
case "$interactive_out" in
  *"$esc[32m"*) ;;
  *) fail "interactive installer did not color completed steps: $interactive_out" ;;
esac
pass "interactive installer shows colored step lines"

# macOS arm64 and x86_64.
run_case Darwin arm64 "" "$RELEASE"
[ "$code" -eq 0 ] || fail "macOS arm64 install failed: $out"
installed=$("$TMP/home-$case_count/.local/bin/flash")
assert_contains "$installed" "flash 0.1.0 aarch64-apple-darwin" "macOS arm64 target was wrong"
pass "macOS arm64 selects aarch64-apple-darwin"

run_case Darwin x86_64 "" "$RELEASE"
[ "$code" -eq 0 ] || fail "macOS x86_64 install failed: $out"
installed=$("$TMP/home-$case_count/.local/bin/flash")
assert_contains "$installed" "flash 0.1.0 x86_64-apple-darwin" "macOS x86_64 target was wrong"
pass "macOS x86_64 selects x86_64-apple-darwin"

# FLASH_VERSION pinning with and without the leading v.
run_case Linux x86_64 "0.2.0" "$RELEASE"
[ "$code" -eq 0 ] || fail "FLASH_VERSION=0.2.0 failed: $out"
installed=$("$TMP/home-$case_count/.local/bin/flash")
assert_contains "$installed" "flash 0.2.0 x86_64-unknown-linux-gnu" "FLASH_VERSION=0.2.0 did not pin"
pass "FLASH_VERSION=0.2.0 pins the version"

run_case Linux x86_64 "v0.2.0" "$RELEASE"
[ "$code" -eq 0 ] || fail "FLASH_VERSION=v0.2.0 failed: $out"
installed=$("$TMP/home-$case_count/.local/bin/flash")
assert_contains "$installed" "flash 0.2.0 x86_64-unknown-linux-gnu" "FLASH_VERSION=v0.2.0 did not pin"
pass "FLASH_VERSION=v0.2.0 pins the version"

# Unsupported platforms fail clearly and point to cargo.
run_case Linux aarch64 "" "$RELEASE"
[ "$code" -ne 0 ] || fail "unsupported Linux aarch64 unexpectedly succeeded"
assert_contains "$out" "$CARGO_INSTALL" "unsupported platform did not point to cargo install"
[ ! -e "$TMP/home-$case_count/.local/bin/flash" ] || fail "unsupported platform installed a binary"
pass "unsupported Linux aarch64 points to the cargo install command"

run_case FreeBSD x86_64 "" "$RELEASE"
[ "$code" -ne 0 ] || fail "unsupported FreeBSD unexpectedly succeeded"
assert_contains "$out" "$CARGO_INSTALL" "unsupported OS did not point to cargo install"
pass "unsupported OS points to the cargo install command"

# Checksum mismatch must fail and leave no binary.
BAD_RELEASE="$TMP/bad-release"
cp -R "$RELEASE" "$BAD_RELEASE"
printf 'x' >> "$BAD_RELEASE/flash-0.1.0-x86_64-unknown-linux-gnu.tar.gz"
run_case Linux x86_64 "" "$BAD_RELEASE"
[ "$code" -ne 0 ] || fail "checksum mismatch unexpectedly succeeded"
case "$out" in
  *checksum*|*Checksum*) ;;
  *) fail "checksum mismatch did not explain itself: $out" ;;
esac
[ ! -e "$TMP/home-$case_count/.local/bin/flash" ] || fail "checksum mismatch installed a binary"
pass "checksum mismatch fails without installing"

printf 'install.sh tests passed\n'

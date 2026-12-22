#!/usr/bin/env sh
# Install bob (CLI + bob-exec + tools/graft + bob-desktop) on macOS and Linux.
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/mircodz/bob/main/install.sh | sh
#   wget -qO- https://raw.githubusercontent.com/mircodz/bob/main/install.sh | sh
#
# Optional environment variables:
#   BOB_INSTALL_DIR  Destination directory (default: $HOME/.local/bin)
#   BOB_VERSION      Release tag to install, e.g. v0.1.140 (default: latest)
#   BOB_NO_DESKTOP   Set to 1 to skip installing bob-desktop

set -eu

REPO="mircodz/bob"
INSTALL_DIR="${BOB_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${BOB_VERSION:-latest}"
NO_DESKTOP="${BOB_NO_DESKTOP:-0}"

say() {
  printf '%s\n' "$*"
}

err() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

need_cmd() {
  command -v "$1" >/dev/null 2>&1
}

download() {
  url="$1"
  dest="$2"
  if need_cmd curl; then
    curl -fsSL --proto '=https' --tlsv1.2 -o "$dest" "$url"
  elif need_cmd wget; then
    wget -qO "$dest" "$url"
  else
    err "curl or wget is required to download bob"
  fi
}

sha256_file() {
  file="$1"
  if need_cmd sha256sum; then
    sha256sum "$file" | awk '{print $1}'
  elif need_cmd shasum; then
    shasum -a 256 "$file" | awk '{print $1}'
  elif need_cmd openssl; then
    openssl dgst -sha256 "$file" | awk '{print $NF}'
  else
    err "sha256sum, shasum, or openssl is required to verify downloads"
  fi
}

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Darwin)
      case "$arch" in
        arm64|aarch64) printf 'aarch64-apple-darwin' ;;
        *) err "no prebuilt bob binary for macOS $arch; build from source with: cargo install --locked --git https://github.com/$REPO bob" ;;
      esac
      ;;
    Linux)
      case "$arch" in
        x86_64|amd64) printf 'x86_64-unknown-linux-gnu' ;;
        *) err "no prebuilt bob binary for Linux $arch; build from source with: cargo install --locked --git https://github.com/$REPO bob" ;;
      esac
      ;;
    *)
      err "unsupported OS '$os' for install.sh (on Windows, use install.ps1)"
      ;;
  esac
}

checksum_for() {
  sums_file="$1"
  asset="$2"
  awk -v target="$asset" '
    NF >= 2 {
      name = $2
      sub(/^\*/, "", name)
      if (name == target) {
        print tolower($1)
        exit
      }
    }
  ' "$sums_file"
}

TARGET="$(detect_target)"

if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/$REPO/releases/latest/download"
else
  case "$VERSION" in
    v*) TAG="$VERSION" ;;
    *) TAG="v$VERSION" ;;
  esac
  BASE_URL="https://github.com/$REPO/releases/download/$TAG"
fi

TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t bob-install)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

say "Installing bob ($VERSION) for $TARGET into $INSTALL_DIR..."

SUMS_FILE="$TMP_DIR/SHA256SUMS"
download "$BASE_URL/SHA256SUMS" "$SUMS_FILE" || err "failed to download SHA256SUMS from $BASE_URL"

mkdir -p "$INSTALL_DIR"

install_bin() {
  bin_name="$1"
  required="$2"
  asset="${bin_name}-${TARGET}"
  expected="$(checksum_for "$SUMS_FILE" "$asset")"
  if [ -z "$expected" ]; then
    if [ "$required" = "1" ]; then
      err "SHA256SUMS does not list $asset"
    fi
    return 0
  fi

  staged="$TMP_DIR/$bin_name"
  say "  downloading $asset..."
  download "$BASE_URL/$asset" "$staged" || err "failed to download $asset"

  actual="$(sha256_file "$staged" | tr 'A-F' 'a-f')"
  if [ "$actual" != "$expected" ]; then
    err "checksum mismatch for $asset (expected $expected, got $actual)"
  fi

  bin_dir="$INSTALL_DIR"
  if [ "$bin_name" = "graft" ]; then
    bin_dir="$INSTALL_DIR/tools"
    if [ -L "$bin_dir" ]; then
      err "refusing to install into symlink $bin_dir"
    fi
    mkdir -p "$bin_dir"
    if [ -L "$bin_dir/$bin_name" ] || [ -d "$bin_dir/$bin_name" ]; then
      err "refusing to replace symlink or directory $bin_dir/$bin_name"
    fi
  fi
  chmod 0755 "$staged"
  mv -f "$staged" "$bin_dir/$bin_name"
}

install_bin "graft" 0
install_bin "bob-exec" 1
if [ "$NO_DESKTOP" != "1" ]; then
  install_bin "bob-desktop" 0
fi
install_bin "bob" 1

INSTALLED_VERSION="$("$INSTALL_DIR/bob" --version 2>/dev/null || true)"
say ""
say "Installed ${INSTALLED_VERSION:-bob} in $INSTALL_DIR."

case ":${PATH:-}:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    say ""
    say "$INSTALL_DIR is not in your PATH. Add it to your shell profile:"
    say "  export PATH=\"$INSTALL_DIR:\$PATH\""
    ;;
esac

say ""
say "Get started:"
say "  bob login copilot"
say "  bob          # start the CLI"
if [ -x "$INSTALL_DIR/bob-desktop" ]; then
  say "  bob desktop  # launch the desktop app"
fi

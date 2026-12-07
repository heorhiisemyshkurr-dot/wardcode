#!/bin/sh
# Installs WardCode on Linux and macOS:
#   curl -fsSL https://raw.githubusercontent.com/heorhiisemyshkurr-dot/wardcode/main/install.sh | sh
# Downloads wardcode from the latest GitHub release into ~/.local/bin.
# Settings (environment variables, all optional):
#   WARDCODE_INSTALL_DIR   another folder to install into
#   WARDCODE_DOWNLOAD_URL  another address of the file (a mirror, or a test server)
set -eu

REPO=heorhiisemyshkurr-dot/wardcode

fail() { echo "wardcode install: $*" >&2; exit 1; }

case "$(uname -s)/$(uname -m)" in
  Linux/x86_64 | Linux/amd64) asset=wardcode-linux-x86_64 ;;
  Darwin/arm64) asset=wardcode-macos-arm64 ;;
  *) fail "no ready-made build for $(uname -s) $(uname -m) yet. Build from source: cargo install --path crates/wardcode-cli" ;;
esac

dir=${WARDCODE_INSTALL_DIR:-$HOME/.local/bin}
url=${WARDCODE_DOWNLOAD_URL:-https://github.com/$REPO/releases/latest/download/$asset}

mkdir -p "$dir"
tmp="$dir/wardcode.download"
echo "Downloading $url"
if command -v curl >/dev/null 2>&1; then
  curl -fsSL "$url" -o "$tmp" || fail "download failed: $url"
elif command -v wget >/dev/null 2>&1; then
  wget -q "$url" -O "$tmp" || fail "download failed: $url"
else
  fail "needs curl or wget"
fi
size=$(wc -c < "$tmp" | tr -d ' ')
if [ "$size" -lt 100000 ]; then
  rm -f "$tmp"
  fail "the download from $url is not the program (too small). Is there a release yet?"
fi
chmod +x "$tmp"
mv -f "$tmp" "$dir/wardcode"
echo "Installed $dir/wardcode"

case ":$PATH:" in
  *":$dir:"*) echo "Run: wardcode" ;;
  *) echo "Add $dir to your PATH (for example in ~/.bashrc or ~/.zshrc: export PATH=\"$dir:\$PATH\"), then run: wardcode" ;;
esac
command -v docker >/dev/null 2>&1 || echo "WardCode also needs Docker: https://docs.docker.com/get-docker/"

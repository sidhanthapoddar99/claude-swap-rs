#!/usr/bin/env bash
# cswap installer for Linux and macOS: https://github.com/sidhanthapoddar99/claude-swap-rs
# Windows: use install.ps1 from the same place.
#
#   curl -fsSL https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.sh | bash
#
# After the binary is in place it runs `cswap setup`, which asks about the
# shells, missing agents, PATH shims and the cswap skill.
#
#   curl -fsSL …/install.sh | bash -s -- --yes      every recommended answer
#   curl -fsSL …/install.sh | bash -s -- --server   the same, for a headless box
#
# Flags:
#   --yes              take every recommended answer, ask nothing
#   --server           --yes for a machine with no screen
#   --agents <list>    also install these agents: claude,codex,agy,grok
#   --no-modify-rc     never touch shell rc files
#   --dir <path>       install directory (default ~/.local/bin)
set -euo pipefail

REPO="sidhanthapoddar99/claude-swap-rs"
INSTALL_DIR="${CSWAP_INSTALL_DIR:-$HOME/.local/bin}"
ASSUME="ask"
SETUP_ARGS=()

while [ $# -gt 0 ]; do
  case "$1" in
    --yes) ASSUME="yes" ;;
    --server) ASSUME="server" ;;
    --agents)
      if [ $# -lt 2 ]; then echo "--agents needs a value (such as: claude,codex)" >&2; exit 1; fi
      shift; SETUP_ARGS+=(--agents "$1")
      ;;
    --agents=*) SETUP_ARGS+=(--agents "${1#*=}") ;;
    --no-modify-rc) SETUP_ARGS+=(--no-shell) ;;
    --dir)
      if [ $# -lt 2 ]; then echo "--dir needs a path" >&2; exit 1; fi
      shift; INSTALL_DIR="$1"
      ;;
    --dir=*) INSTALL_DIR="${1#*=}" ;;
    *) echo "unknown flag: $1" >&2; exit 1 ;;
  esac
  shift
done

# --- detect platform -------------------------------------------------------
os="$(uname -s)"; arch="$(uname -m)"
case "$os/$arch" in
  Linux/x86_64)   target="x86_64-unknown-linux-musl" ;;
  Linux/aarch64)  target="aarch64-unknown-linux-musl" ;;
  Darwin/x86_64)  target="x86_64-apple-darwin" ;;
  Darwin/arm64)   target="aarch64-apple-darwin" ;;
  Darwin/aarch64) target="aarch64-apple-darwin" ;;
  Linux/arm64)    target="aarch64-unknown-linux-musl" ;;
  *) echo "There is no prebuilt cswap for $os/$arch. Build it with: cargo install --git https://github.com/$REPO" >&2; exit 1 ;;
esac

# --- download latest release ----------------------------------------------
asset="cswap-${target}.tar.gz"
url="https://github.com/${REPO}/releases/latest/download/${asset}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Downloading ${asset} (latest release)..."
curl -fsSL -o "$tmp/$asset" "$url"
curl -fsSL -o "$tmp/$asset.sha256" "$url.sha256"

echo "Verifying checksum..."
expected="$(awk '{print $1}' "$tmp/$asset.sha256")"
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmp/$asset" | awk '{print $1}')"
else
  actual="$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')"
fi
if [ "$expected" != "$actual" ]; then
  echo "The download does not match its checksum (expected $expected, got $actual). Nothing was installed." >&2
  exit 1
fi

cswap_bin="$INSTALL_DIR/cswap"
upgrading=false
if [ -f "$cswap_bin" ]; then
  upgrading=true
fi

mkdir -p "$INSTALL_DIR"
tar -xzf "$tmp/$asset" -C "$tmp"
install -m 755 "$tmp/cswap" "$cswap_bin"
echo "Installed $INSTALL_DIR/cswap ($("$INSTALL_DIR/cswap" --version 2>/dev/null || echo 'version unknown'))"

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "NOTE: $INSTALL_DIR is not on your PATH. Add it in your shell's rc file." ;;
esac

# --- guided setup ----------------------------------------------------------
# `cswap setup` does the rest, so both installers share one set of steps:
# shells, missing agents, PATH shims and the cswap skill. It ends with what
# changed and how to undo it.
if ! "$cswap_bin" setup --help >/dev/null 2>&1; then
  echo
  echo "This release has no guided setup yet. Start agents with 'cswap claude',"
  echo "'cswap codex' and so on, or add the shell line from 'cswap shell-init -h'."
  exit 0
fi

setup_status=0
if [ "$ASSUME" = "ask" ]; then
  # Under `curl | bash` stdin is the pipe, so the questions go to the
  # terminal itself. Without one, nothing is changed.
  if (exec </dev/tty) 2>/dev/null; then
    "$cswap_bin" setup ${SETUP_ARGS[@]+"${SETUP_ARGS[@]}"} </dev/tty || setup_status=$?
  else
    echo
    echo "No terminal to ask in, so nothing else was set up. Run one of these:"
    echo "  cswap setup          answer a few questions"
    echo "  cswap setup --yes    take every recommended answer"
  fi
else
  "$cswap_bin" setup "--$ASSUME" ${SETUP_ARGS[@]+"${SETUP_ARGS[@]}"} </dev/null || setup_status=$?
fi

if [ -d "$HOME/.local/share/cswap/profiles" ]; then
  echo "  cswap migrate           bring your cswap 0.6 profiles over"
fi

# Only call extension refresh when the installed release has the command.
if [ "$upgrading" = true ] &&
  help_text="$("$cswap_bin" --help 2>/dev/null)" &&
  grep -Eq '^[[:space:]]+extensions([[:space:]]|$)' <<< "$help_text"; then
  if ! "$cswap_bin" extensions refresh; then
    echo "cswap was installed. Run cswap extensions refresh to retry the failed extension refresh." >&2
  fi
fi

exit "$setup_status"

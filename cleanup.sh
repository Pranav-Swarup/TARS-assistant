#!/usr/bin/env bash
# Frees disk space after ./install.sh. TARS keeps working: it only needs ~/.local/bin/tars*,
# ~/tars/persistent and (for voice) ~/tars/models.
set -euo pipefail
cd "$(dirname "$0")"
say() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
ask() { local r; read -r -p "$1 [y/N] " r || true; [[ "$r" =~ ^[Yy] ]]; }
size() { du -sh "$1" 2>/dev/null | cut -f1; }

for d in core/target ui/target; do
  if [ -d "$d" ]; then say "Removing $d ($(size "$d"))"; rm -rf "$d"; fi
done

if [ -d "$HOME/.cargo/registry" ] && ask "Also remove downloaded Rust crates in ~/.cargo/registry ($(size "$HOME/.cargo/registry"))? Rebuilding re-downloads them."; then
  rm -rf "$HOME/.cargo/registry"
fi
if [ -d "$HOME/.rustup" ] && ask "Also uninstall the Rust toolchain ($(size "$HOME/.rustup"))? You'd need ./deps.sh again before editing. (Keeps rga working.)"; then
  command -v rustup >/dev/null && rustup self uninstall -y || rm -rf "$HOME/.rustup"
fi
say "Done."

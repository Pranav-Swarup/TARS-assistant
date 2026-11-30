#!/usr/bin/env bash
# Installs everything needed to BUILD TARS (run once, or again after you edit the code).
# Supports apt (Ubuntu/Debian), dnf (Fedora) and pacman (Arch).
set -euo pipefail

say() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m!!\033[0m %s\n' "$*"; }

if command -v apt-get >/dev/null; then
  say "Installing system packages (apt)"
  sudo apt-get update
  sudo apt-get install -y build-essential pkg-config curl git libgtk-4-dev cmake clang libclang-dev \
    ripgrep poppler-utils gnome-screenshot pipewire-bin unzip
elif command -v dnf >/dev/null; then
  say "Installing system packages (dnf)"
  sudo dnf install -y gcc gcc-c++ make pkgconf-pkg-config curl git gtk4-devel cmake clang clang-devel \
    ripgrep poppler-utils gnome-screenshot pipewire-utils unzip
elif command -v pacman >/dev/null; then
  say "Installing system packages (pacman)"
  sudo pacman -S --needed --noconfirm base-devel pkgconf curl git gtk4 cmake clang ripgrep poppler \
    gnome-screenshot pipewire unzip
else
  warn "Unknown package manager. Install by hand: a C/C++ toolchain, pkg-config, GTK 4 dev files,"
  warn "cmake, clang/libclang, ripgrep, poppler (pdftotext), pipewire tools, unzip."
fi

# Rust: the distro's rustc is often too old, so use rustup.
need_rust=1
if command -v cargo >/dev/null; then
  ver=$(rustc --version | awk '{print $2}')
  if [ "$(printf '%s\n1.85.0\n' "$ver" | sort -V | head -1)" = "1.85.0" ]; then need_rust=0; fi
fi
if [ "$need_rust" = 1 ]; then
  say "Installing Rust (rustup)"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
else
  say "Rust $(rustc --version | awk '{print $2}') is fine"
fi

# rga = ripgrep-all: lets TARS search *inside* PDFs, docx, zips. Optional but recommended.
if ! command -v rga >/dev/null && [ ! -x "$HOME/.cargo/bin/rga" ]; then
  say "Installing rga (search inside PDFs/docs). Takes a few minutes."
  cargo install --locked ripgrep_all || warn "rga failed to install; TARS will search file names only."
fi

say "Done. Next: ./install.sh"

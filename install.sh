#!/usr/bin/env bash
# Builds and installs TARS for the current user (no sudo needed, nothing outside your home folder).
#   ./install.sh               interactive
#   ./install.sh --yes         accept every default
#   ./install.sh --build-only  just compile
set -euo pipefail
cd "$(dirname "$0")"
REPO=$(pwd)
BIN="$HOME/.local/bin"
YES=0; BUILD_ONLY=0
for a in "$@"; do
  case "$a" in
    --yes|-y) YES=1 ;;
    --build-only) BUILD_ONLY=1 ;;
    *) echo "unknown option: $a"; exit 2 ;;
  esac
done

say() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m!!\033[0m %s\n' "$*"; }
ask() { # ask "question" default(y/n)
  local def=${2:-n} r
  if [ "$YES" = 1 ]; then [ "$def" = y ]; return; fi
  read -r -p "$1 [$( [ "$def" = y ] && echo Y/n || echo y/N )] " r || true
  r=${r:-$def}; [[ "$r" =~ ^[Yy] ]]
}

# ---------------------------------------------------------------- checks
[ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"
command -v cargo >/dev/null || { warn "Rust isn't installed. Run ./deps.sh first."; exit 1; }
pkg-config --exists gtk4 || { warn "GTK 4 dev files are missing. Run ./deps.sh first."; exit 1; }
command -v cmake >/dev/null || { warn "cmake is missing (needed for voice). Run ./deps.sh first."; exit 1; }

# ---------------------------------------------------------------- build
say "Building the core (tars)"
(cd core && cargo build --release)
say "Building the window (tars-ui). First time takes a few minutes (GTK + whisper.cpp)."
(cd ui && cargo build --release)
[ "$BUILD_ONLY" = 1 ] && { say "Built: core/target/release/tars, ui/target/release/tars-ui"; exit 0; }

# ---------------------------------------------------------------- install
say "Installing to $BIN"
mkdir -p "$BIN"
install -m755 core/target/release/tars "$BIN/tars"
install -m755 ui/target/release/tars-ui "$BIN/tars-ui"
for t in rga rga-preproc; do
  if ! command -v "$t" >/dev/null && [ -x "$HOME/.cargo/bin/$t" ]; then ln -sf "$HOME/.cargo/bin/$t" "$BIN/$t"; fi
done

say "Setting up the background service (wakes on demand, exits when idle)"
mkdir -p "$HOME/.config/systemd/user"
cp systemd/tars.socket systemd/tars.service "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
systemctl --user enable --now tars.socket
systemctl --user stop tars.service 2>/dev/null || true

# ---------------------------------------------------------------- first-run settings
"$BIN/tars" config >/dev/null
CFG="$HOME/tars/persistent/config.toml"
if [ "$YES" = 0 ]; then
  read -r -p "Your main work folder (folders inside it can be named without a path) [~/Documents]: " wd || true
  wd=${wd:-"~/Documents"}
  if [ "$wd" != "~/Documents" ]; then
    esc=$(printf '%s' "$wd" | sed 's/[\/&|]/\\&/g')
    sed -i "s|^work_dir = .*|work_dir = \"$esc\"|" "$CFG"
  fi
fi

# ---------------------------------------------------------------- voice model
MODEL="$HOME/tars/models/ggml-base.en-q5_1.bin"
if [ ! -f "$MODEL" ] && ask "Download the offline speech model for voice input (~57 MB)?" y; then
  mkdir -p "$(dirname "$MODEL")"
  curl -fL -o "$MODEL" https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en-q5_1.bin \
    || warn "Download failed; voice stays off until the model is in $MODEL"
fi

# ---------------------------------------------------------------- start at login
say "Starting the window in the background at login (so it opens instantly)"
mkdir -p "$HOME/.config/autostart"
cat > "$HOME/.config/autostart/tars-ui.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=TARS
Exec=$BIN/tars-ui --background
X-GNOME-Autostart-enabled=true
NoDisplay=true
DESK
pkill -x tars-ui 2>/dev/null || true
sleep 0.5
nohup "$BIN/tars-ui" --background >/dev/null 2>&1 &

# ---------------------------------------------------------------- GNOME niceties (all optional)
if command -v gsettings >/dev/null && gsettings list-schemas | grep -q org.gnome.mutter; then
  if ask "Open new windows in the centre of the screen (affects all apps)?" y; then
    gsettings set org.gnome.mutter center-new-windows true
  fi
  KB=org.gnome.settings-daemon.plugins.media-keys
  existing=$(gsettings get $KB custom-keybindings)
  if ! gsettings get $KB custom-keybindings | grep -q "/tars/" && \
     ask "Use Super+Tab to open TARS? (app switching stays on Alt+Tab)" y; then
    gsettings set org.gnome.desktop.wm.keybindings switch-applications "['<Alt>Tab']"
    gsettings set org.gnome.desktop.wm.keybindings switch-applications-backward "['<Shift><Alt>Tab']"
    P=/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/tars/
    new=$(python3 -c "import ast,sys; s=sys.argv[1].replace('@as ',''); l=ast.literal_eval(s); l.append(sys.argv[2]) if sys.argv[2] not in l else None; print(str(l))" "$existing" "$P")
    gsettings set $KB custom-keybindings "$new"
    gsettings set $KB.custom-keybinding:$P name 'TARS'
    gsettings set $KB.custom-keybinding:$P command "$BIN/tars-ui"
    gsettings set $KB.custom-keybinding:$P binding '<Super>Tab'
  fi
  if ask "Hold left Super to talk? (moves GNOME's Activities key to right Super; otherwise use Right Ctrl in settings)" n; then
    gsettings set org.gnome.mutter overlay-key 'Super_R'
  fi
fi

case ":$PATH:" in *":$BIN:"*) ;; *) warn "$BIN isn't on your PATH: add it to your shell rc to use 'tars' in a terminal." ;; esac

say "Installed. Press Super+Tab (or click the ▮▮▮▮ icon in the top bar) and type: pu yt"
say "Optional: ./cleanup.sh frees the build files (~1-3 GB)."

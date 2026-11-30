#!/usr/bin/env bash
# Removes TARS from this user account. Asks before deleting your settings.
set -euo pipefail
say() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
ask() { local r; read -r -p "$1 [y/N] " r || true; [[ "$r" =~ ^[Yy] ]]; }
BIN="$HOME/.local/bin"

say "Stopping and removing the service"
systemctl --user disable --now tars.socket 2>/dev/null || true
systemctl --user stop tars.service 2>/dev/null || true
rm -f "$HOME/.config/systemd/user/tars.socket" "$HOME/.config/systemd/user/tars.service"
systemctl --user daemon-reload

say "Removing the window and autostart"
pkill -x tars-ui 2>/dev/null || true
rm -f "$HOME/.config/autostart/tars-ui.desktop"

say "Removing commands"
for f in "$BIN"/*; do
  [ -L "$f" ] && [ "$(readlink "$f")" = "$BIN/tars" ] && rm -f "$f"   # renamed-assistant aliases
done
rm -f "$BIN/tars" "$BIN/tars-ui"

if command -v gsettings >/dev/null; then
  KB=org.gnome.settings-daemon.plugins.media-keys
  P=/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/tars/
  cur=$(gsettings get $KB custom-keybindings 2>/dev/null || echo "@as []")
  if echo "$cur" | grep -q "/tars/"; then
    new=$(python3 -c "import ast,sys; l=ast.literal_eval(sys.argv[1].replace('@as ','')); print(str([x for x in l if x!=sys.argv[2]]))" "$cur" "$P")
    gsettings set $KB custom-keybindings "$new"
    gsettings reset-recursively $KB.custom-keybinding:$P 2>/dev/null || true
    gsettings reset org.gnome.desktop.wm.keybindings switch-applications
    gsettings reset org.gnome.desktop.wm.keybindings switch-applications-backward
  fi
  gsettings reset org.gnome.mutter overlay-key 2>/dev/null || true
fi

rm -rf "$HOME/.cache/tars"
if ask "Delete your TARS settings, history and undo log (~/tars/persistent)?"; then rm -rf "$HOME/tars/persistent"; fi
if ask "Delete the speech model (~/tars/models)?"; then rm -rf "$HOME/tars/models"; fi
rmdir "$HOME/tars" 2>/dev/null || true
say "TARS is uninstalled."

#!/usr/bin/env bash
# Installs the island, adds it to the app menu and starts it on every login.
set -euo pipefail
cd "$(dirname "$0")"
pkill -x dynamic-island || true  # a running binary can't be replaced
cargo install --path . --force
mkdir -p ~/.local/share/icons/hicolor/512x512/apps ~/.local/share/applications ~/.config/autostart
install -m644 assets/icon.png ~/.local/share/icons/hicolor/512x512/apps/dynamic-island.png
entry="[Desktop Entry]
Type=Application
Name=Dynamic Island
Icon=dynamic-island
Exec=$HOME/.cargo/bin/dynamic-island"
echo "$entry" > ~/.local/share/applications/dynamic-island.desktop
printf '%s\nX-GNOME-Autostart-enabled=true\n' "$entry" > ~/.config/autostart/dynamic-island.desktop
setsid "$HOME/.cargo/bin/dynamic-island" >/dev/null 2>&1 &
echo "installed and started. It also starts on login."

#!/bin/sh
# Installs Supercalifragilisticexpialidocious Media Viewer for the current user (no root needed): binary, desktop entry, icon, and the .gif association.
set -e
ID=supercalifragilisticexpialidocious-media-viewer
BIN=smv
here="$(cd "$(dirname "$0")" && pwd)"
bin="${1:-$here/../$BIN}"
[ -f "$bin" ] || bin="$here/$BIN"
[ -f "$bin" ] || { echo "usage: $0 /path/to/$BIN"; exit 1; }
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/256x256/apps"
install -m755 "$bin" "$HOME/.local/bin/$BIN"
install -m644 "$here/$ID.desktop" "$HOME/.local/share/applications/$ID.desktop"
install -m644 "$here/$ID.png" "$HOME/.local/share/icons/hicolor/256x256/apps/$ID.png"
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
xdg-mime default "$ID.desktop" image/gif 2>/dev/null || true
echo "Installed to ~/.local/bin/$BIN (make sure ~/.local/bin is in your PATH)."

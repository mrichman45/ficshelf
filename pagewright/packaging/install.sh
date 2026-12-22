#!/bin/sh
# Installs Pagewright for the current user. No root needed.
#   ./install.sh              install or update
#   ./install.sh --uninstall  remove
set -eu
cd "$(dirname "$0")"
BIN="$HOME/.local/bin"; LIB="$HOME/.local/lib/pagewright"; SHARE="$HOME/.local/share"
refresh() { command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$SHARE/applications" 2>/dev/null || true; }
if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$BIN/pagewright" "$LIB/libpdfium.so" "$LIB/pagewright" "$LIB/.menu" "$SHARE/applications/pagewright.desktop" "$SHARE/icons/hicolor/256x256/apps/pagewright.png"
  rm -f "$SHARE/kio/servicemenus/pagewright.desktop"
  rmdir "$LIB" 2>/dev/null || true
  refresh; echo "Pagewright removed."; exit 0
fi
mkdir -p "$BIN" "$LIB" "$SHARE/applications" "$SHARE/icons/hicolor/256x256/apps"
install -m755 pagewright "$LIB/pagewright.new" && mv -f "$LIB/pagewright.new" "$LIB/pagewright"
install -m644 libpdfium.so "$LIB/libpdfium.so.new" && mv -f "$LIB/libpdfium.so.new" "$LIB/libpdfium.so"
ln -sf "$LIB/pagewright" "$BIN/pagewright"
install -m644 pagewright.png "$SHARE/icons/hicolor/256x256/apps/pagewright.png"
sed "s|^Exec=.*|Exec=\"$LIB/pagewright\" %F|" pagewright.desktop > "$SHARE/applications/pagewright.desktop"
refresh
# Right-click actions in KDE's file manager. Turn off in Pagewright under Settings.
[ -e "$LIB/.menu" ] || { "$LIB/pagewright" --menu on || true; touch "$LIB/.menu"; }
echo "Installed. Look for Pagewright in your app menu."
command -v tesseract >/dev/null 2>&1 || echo "Optional, for OCR:            sudo pacman -S tesseract tesseract-data-eng"
command -v soffice >/dev/null 2>&1 || echo "Optional, for Office to PDF:  sudo pacman -S libreoffice-fresh"

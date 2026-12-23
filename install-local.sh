#!/usr/bin/env bash
# Install (or remove) a locally built Pagewright (the PDF editor and the
# FicShelf library in one) under /usr/local on Linux. Replaces a FicShelf
# installed by an earlier copy of this script.
#
#   sudo ./install-local.sh              install the release build
#   sudo ./install-local.sh --uninstall  remove it again
#
# Only the program, its icons and its menu entries are touched. The library
# (database, covers, downloaded works) lives in ~/.local/share/org.ficshelf.app
# and is never removed by this script.

set -euo pipefail

PREFIX=/usr/local
APP_ID=org.ficshelf.app
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Pagewright, the PDF editor and this library in one. A build here names it
# pagewright. The release tarball keeps FicShelf's old path, ficshelf; in a
# source folder that file is an earlier build of FicShelf alone, so it is
# never used there (a failed build must not install a stale program).
BIN="$HERE/src-tauri/target/release/pagewright"
if [[ ! -d "$HERE/src-tauri/src" && ! -x "$BIN" ]]; then
  BIN="$HERE/src-tauri/target/release/ficshelf"
fi
ICONS="$HERE/src-tauri/icons-desktop"
APPS="$PREFIX/share/applications"
HICOLOR="$PREFIX/share/icons/hicolor"

if [[ $EUID -ne 0 ]]; then
  echo "Run this with sudo." >&2
  exit 1
fi

refresh() {
  update-desktop-database -q "$APPS" 2>/dev/null || true
  gtk-update-icon-cache -q -t "$HICOLOR" 2>/dev/null || true
}

# FicShelf as it was before it became part of Pagewright.
remove_old_ficshelf() {
  rm -f "$PREFIX/bin/ficshelf" "$PREFIX/bin/ficshelf-previous" "$APPS/ficshelf.desktop"
  for size in 32x32 128x128 256x256 512x512; do
    rm -f "$HICOLOR/$size/apps/ficshelf.png" "$HICOLOR/$size/apps/$APP_ID.png"
  done
}

uninstall() {
  remove_old_ficshelf
  rm -f "$PREFIX/bin/pagewright" "$PREFIX/bin/pagewright-previous" \
        "$APPS/pagewright.desktop" "$APPS/$APP_ID.desktop"
  for size in 32x32 128x128 256x256; do
    rm -f "$HICOLOR/$size/apps/pagewright.png"
  done
  refresh
  echo "Pagewright removed. Your library in ~/.local/share/$APP_ID was left alone."
}

if [[ "${1:-}" == "--uninstall" ]]; then
  uninstall
  exit 0
fi

# The library's window needs WebKitGTK; without it Pagewright cannot start
# at all. The pacman package (pagewright-…-x86_64.pkg.tar.zst on the release
# page) installs it and keeps it; this script cannot.
if ! ldconfig -p 2>/dev/null | grep -q 'libwebkit2gtk-4\.1\.so\.0'; then
  echo "WebKitGTK is not installed, and Pagewright needs it to start." >&2
  echo "Install it first:  sudo pacman -S --needed --asexplicit webkit2gtk-4.1" >&2
  echo "(or use the pacman package from the release page, which brings it along)" >&2
  exit 1
fi

if [[ ! -x "$BIN" ]]; then
  echo "No build found at $BIN" >&2
  echo "Build first:  npm install && npm run tauri build -- --no-bundle" >&2
  exit 1
fi

# Keep the version being replaced, for "Open previous version" (only when
# it really is a different program).
if [[ -x "$PREFIX/bin/pagewright" ]] && ! cmp -s "$PREFIX/bin/pagewright" "$BIN"; then
  install -Dm755 "$PREFIX/bin/pagewright" "$PREFIX/bin/pagewright-previous"
fi
install -Dm755 "$BIN" "$PREFIX/bin/pagewright"
remove_old_ficshelf
# "ficshelf" still opens the library: from a terminal, and when a FicShelf
# from before Pagewright updates itself to this and starts itself again.
install -Dm755 /dev/stdin "$PREFIX/bin/ficshelf" <<'WRAPPER'
#!/bin/sh
exec /usr/local/bin/pagewright --library "$@"
WRAPPER
install -Dm644 "$ICONS/32x32.png"      "$HICOLOR/32x32/apps/pagewright.png"
install -Dm644 "$ICONS/128x128.png"    "$HICOLOR/128x128/apps/pagewright.png"
install -Dm644 "$ICONS/128x128@2x.png" "$HICOLOR/256x256/apps/pagewright.png"

PREVIOUS=""
[[ -x "$PREFIX/bin/pagewright-previous" ]] && PREVIOUS="previous;"

# The menu entry. PDFs open in the editor, EPUBs in the library.
install -Dm644 /dev/stdin "$APPS/pagewright.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Pagewright
GenericName=PDF Editor and Reading Library
Comment=Edit PDFs, and read and organise EPUB, PDF and CBZ files
Exec=$PREFIX/bin/pagewright %F
Icon=pagewright
Terminal=false
Categories=Office;Viewer;
Keywords=pdf;editor;ebook;epub;comic;cbz;fanfiction;ao3;library;
StartupWMClass=pagewright
MimeType=application/epub+zip;application/pdf;
Actions=library;update;$PREVIOUS

# The right-click menu on Pagewright's menu entry and taskbar icon.
[Desktop Action library]
Name=Library
Icon=pagewright
Exec=$PREFIX/bin/pagewright --library

[Desktop Action update]
Name=Check for updates now
Icon=system-software-update
Exec=$PREFIX/bin/pagewright --update
DESKTOP
if [[ -n "$PREVIOUS" ]]; then
  cat >> "$APPS/pagewright.desktop" <<DESKTOP

[Desktop Action previous]
Name=Open previous version
Icon=document-open-recent
Exec=$PREFIX/bin/pagewright-previous
DESKTOP
fi

# Hidden; named after the library window's app id, which Wayland compositors
# (Plasma included) use to give that window Pagewright's name and icon.
install -Dm644 /dev/stdin "$APPS/$APP_ID.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Pagewright Library
Exec=$PREFIX/bin/pagewright --library %F
Icon=pagewright
Terminal=false
NoDisplay=true
StartupWMClass=$APP_ID
DESKTOP

refresh
echo "Installed. Pagewright is in your application menu; or run: pagewright"

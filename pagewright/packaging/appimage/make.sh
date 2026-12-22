#!/bin/sh
# Makes dist/Pagewright-x86_64.AppImage from dist/pagewright-linux-x64.tar.gz.
# Needs appimagetool (CachyOS: paru -S appimagetool-bin).
set -eu
cd "$(dirname "$0")/../.."
command -v appimagetool >/dev/null || { echo "appimagetool not found, so no AppImage was made (paru -S appimagetool-bin)"; exit 0; }
W=$(mktemp -d); A="$W/Pagewright.AppDir"
tar -C "$W" -xzf dist/pagewright-linux-x64.tar.gz
mkdir -p "$A/usr/lib/pagewright" "$A/usr/share/icons/hicolor/256x256/apps"
cp "$W/pagewright-linux/pagewright" "$W/pagewright-linux/libpdfium.so" "$A/usr/lib/pagewright/"
cp "$W/pagewright-linux/pagewright.png" "$A/pagewright.png"
cp "$W/pagewright-linux/pagewright.png" "$A/usr/share/icons/hicolor/256x256/apps/"
sed 's|^Exec=.*|Exec=pagewright %F|' "$W/pagewright-linux/pagewright.desktop" > "$A/pagewright.desktop"
cat > "$A/AppRun" <<'R'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/lib/pagewright/pagewright" "$@"
R
chmod +x "$A/AppRun"
ARCH=x86_64 appimagetool --no-appstream "$A" dist/Pagewright-x86_64.AppImage >/dev/null
rm -rf "$W"
echo "Made dist/Pagewright-x86_64.AppImage"

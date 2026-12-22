#!/bin/sh
# Makes dist/pagewright-linux-x64.pkg.tar.zst from dist/pagewright-linux-x64.tar.gz.
# Needs makepkg (Arch, CachyOS) and must not run as root.
set -eu
cd "$(dirname "$0")/../.."
VER=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
W=$(mktemp -d)
sed "s/@VERSION@/$VER/" packaging/arch/PKGBUILD > "$W/PKGBUILD"
cp dist/pagewright-linux-x64.tar.gz "$W/"
SUM=$(sha256sum "$W/pagewright-linux-x64.tar.gz" | cut -d' ' -f1)
sed -i "s/sha256sums=('SKIP')/sha256sums=('$SUM')/" "$W/PKGBUILD"
(cd "$W" && PKGEXT=.pkg.tar.zst makepkg -f --nodeps >/dev/null)
mv "$W"/pagewright-"$VER"-1-x86_64.pkg.tar.zst dist/pagewright-linux-x64.pkg.tar.zst
rm -rf "$W"
echo "Made dist/pagewright-linux-x64.pkg.tar.zst"

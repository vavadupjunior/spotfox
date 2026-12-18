#!/bin/sh
# Packs target/release/spotfox into dist/Spotfox-x86_64.AppImage: one file
# that runs on most Linux distributions, nothing to install.
#
#   cargo build --release && sh packaging/linux/build-appimage.sh
#
# The system's own libraries are used (glibc, OpenSSL 3, ALSA, fontconfig,
# OpenGL); build on the oldest distribution to support (Ubuntu 22.04).
set -eu
cd "$(dirname "$0")/../.."

app=target/appimage/Spotfox.AppDir
rm -rf "$app" && mkdir -p "$app/usr/bin" "$app/usr/share/applications" "$app/usr/share/icons/hicolor/512x512/apps"
install -m 0755 target/release/spotfox "$app/usr/bin/spotfox"
install -m 0644 packaging/linux/spotfox.desktop "$app/usr/share/applications/spotfox.desktop"
install -m 0644 packaging/linux/spotfox.png "$app/usr/share/icons/hicolor/512x512/apps/spotfox.png"
# What appimagetool expects at the top of the AppDir.
cp packaging/linux/spotfox.desktop "$app/spotfox.desktop"
cp packaging/linux/spotfox.png "$app/spotfox.png"
ln -sf spotfox.png "$app/.DirIcon"
ln -sf usr/bin/spotfox "$app/AppRun"

tool=target/appimage/appimagetool
if [ ! -x "$tool" ]; then
	curl -fsSL -o "$tool" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
	chmod +x "$tool"
fi
mkdir -p dist
# No FUSE in containers and CI: the tool runs from its extracted copy.
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$tool" --no-appstream "$app" dist/Spotfox-x86_64.AppImage
ls -l dist/Spotfox-x86_64.AppImage

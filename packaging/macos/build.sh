#!/bin/sh
# Builds Spotfox.app for both Mac processors (Apple Silicon and Intel, in one
# "universal" app) and packs it into dist/Spotfox-macOS.dmg. Runs on macOS.
#
#   sh packaging/macos/build.sh
set -eu
cd "$(dirname "$0")/../.."

rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
out=target/macos
app="$out/Spotfox.app"
rm -rf "$out" && mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

lipo -create -output "$app/Contents/MacOS/spotfox" \
	target/aarch64-apple-darwin/release/spotfox target/x86_64-apple-darwin/release/spotfox
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

# The icon, in every size macOS asks for.
set_dir="$out/Spotfox.iconset"
mkdir -p "$set_dir"
for size in 16 32 128 256 512; do
	sips -z $size $size packaging/macos/icon-1024.png --out "$set_dir/icon_${size}x${size}.png" >/dev/null
	double=$((size * 2))
	sips -z $double $double packaging/macos/icon-1024.png --out "$set_dir/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o "$app/Contents/Resources/Spotfox.icns"

# Without a paid Apple certificate, an "ad hoc" signature: required for the
# app to run on Apple Silicon at all.
codesign --force --deep --sign - "$app"

# The disk image: the app beside a shortcut to Applications, to drag it in.
stage="$out/dmg"
mkdir -p "$stage" dist
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f dist/Spotfox-macOS.dmg
hdiutil create -volname Spotfox -srcfolder "$stage" -fs HFS+ -format UDZO -ov dist/Spotfox-macOS.dmg >/dev/null
ls -l dist/Spotfox-macOS.dmg
lipo -info "$app/Contents/MacOS/spotfox"

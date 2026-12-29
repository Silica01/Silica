#!/bin/bash
# Builds "Silica Launcher.app" (tools/macos/game-launcher) onto the Desktop,
# or into the folder given as the first argument.
set -euo pipefail
src="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$src/../../.." && pwd)"   # the checkout the app starts
dest="${1:-$HOME/Desktop}"
app="$dest/Silica Launcher.app"
work="$src/../../../target/game-launcher"
# What the update button compares with the repository.
commit="$(git -C "$root" rev-parse HEAD 2>/dev/null || true)"
mkdir -p "$work" "$app/Contents/MacOS" "$app/Contents/Resources"
export CLANG_MODULE_CACHE_PATH="$work/cache"
swiftc -target arm64-apple-macosx15.0 -O -parse-as-library "$src/GameLauncher.swift" "$src/Setup.swift" "$src/Update.swift" "$src/FSR4.swift" "$src/Microphone.swift" -o "$work/SilicaLauncher"
mv -f "$work/SilicaLauncher" "$app/Contents/MacOS/SilicaLauncher"
# The background and the icon are drawn here by Artwork.swift. SILICA_LAUNCHER_ICON=<png> picks another icon.
swiftc -target arm64-apple-macosx15.0 -O "$src/Artwork.swift" -o "$work/artwork"
"$work/artwork" background "$app/Contents/Resources/Background.png" 1040 585 2
icon_src="${SILICA_LAUNCHER_ICON:-$work/icon.png}"
[ -n "${SILICA_LAUNCHER_ICON:-}" ] || "$work/artwork" tile "$icon_src" 1024
set_dir="$work/AppIcon.iconset"
rm -rf "$set_dir"; mkdir -p "$set_dir"
for s in 16 32 128 256 512; do
    sips -z $s $s "$icon_src" --out "$set_dir/icon_${s}x${s}.png" >/dev/null
    sips -z $((s * 2)) $((s * 2)) "$icon_src" --out "$set_dir/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o "$app/Contents/Resources/AppIcon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>SilicaLauncher</string>
    <key>CFBundleIdentifier</key><string>dev.silica.launcher.local</string>
    <key>CFBundleName</key><string>Silica Launcher</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>1.0</string>
    <key>LSMinimumSystemVersion</key><string>15.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>SilicaRoot</key><string>$root</string>
    <key>SilicaCommit</key><string>$commit</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
</dict>
</plist>
PLIST
xattr -cr "$app"
codesign --force --sign - "$app"
echo "built: $app"

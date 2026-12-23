#!/bin/bash
# Builds "Silica Launcher.app" (tools/macos/game-launcher/GameLauncher.swift) onto the Desktop,
# or into the folder given as the first argument.
set -euo pipefail
src="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$src/../../.." && pwd)"   # the checkout the app starts
dest="${1:-$HOME/Desktop}"
app="$dest/Silica Launcher.app"
work="$src/../../../target/game-launcher"
mkdir -p "$work" "$app/Contents/MacOS" "$app/Contents/Resources"
export CLANG_MODULE_CACHE_PATH="$work/cache"
swiftc -target arm64-apple-macosx15.0 -O -parse-as-library "$src/GameLauncher.swift" -o "$work/SilicaLauncher"
mv -f "$work/SilicaLauncher" "$app/Contents/MacOS/SilicaLauncher"
# App icon: SILICA_LAUNCHER_ICON=<png> picks a picture; without it the app keeps macOS's default icon.
icon_src="${SILICA_LAUNCHER_ICON:-}"
icon_key=""
if [ -f "$icon_src" ]; then
    set_dir="$work/AppIcon.iconset"
    rm -rf "$set_dir"; mkdir -p "$set_dir"
    for s in 16 32 128 256 512; do
        sips -z $s $s "$icon_src" --out "$set_dir/icon_${s}x${s}.png" >/dev/null
        sips -z $((s * 2)) $((s * 2)) "$icon_src" --out "$set_dir/icon_${s}x${s}@2x.png" >/dev/null
    done
    iconutil -c icns "$set_dir" -o "$app/Contents/Resources/AppIcon.icns"
    icon_key="<key>CFBundleIconFile</key><string>AppIcon</string>"
else
    echo "no SILICA_LAUNCHER_ICON given, the app keeps the default icon" >&2
fi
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
    $icon_key
</dict>
</plist>
PLIST
xattr -cr "$app"
codesign --force --sign - "$app"
echo "built: $app"

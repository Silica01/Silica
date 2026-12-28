# Sourced, with ROOT set (sh, bash and zsh). What the title needs to run without Wine as an ARM64 program:
#   NATIVE_LIB            the folder with both parts, empty if one is missing: the signed loader
#                         (wine/aarch64-unix/wine.app) and Apple's CrossArchitecture.framework (external/). WINE_ARM64_LIB
#                         names one; else target/native-parts/lib, else that of an ARM64 Wine built here.
#   SILICA_NATIVE_ARCH    arm64 with both parts on macOS 27 or newer, else x86_64 (through Rosetta), unless set.
NATIVE_LIB=
for native_part in "${WINE_ARM64_LIB:-}" "$ROOT/target/native-parts/lib" "$ROOT/target/wine-arm64/lib"; do
    if [ -n "$native_part" ] && [ -x "$native_part/wine/aarch64-unix/wine.app/Contents/MacOS/wine" ] &&
        [ -f "$native_part/external/CrossArchitecture.framework/Versions/A/CrossArchitecture" ]; then
        NATIVE_LIB=$native_part
        break
    fi
done
unset native_part
if [ -z "${SILICA_NATIVE_ARCH:-}" ]; then
    if [ -n "$NATIVE_LIB" ] && [ "$(sw_vers -productVersion | cut -d . -f 1)" -ge 27 ]; then
        SILICA_NATIVE_ARCH=arm64
    else
        SILICA_NATIVE_ARCH=x86_64
    fi
fi
export SILICA_NATIVE_ARCH

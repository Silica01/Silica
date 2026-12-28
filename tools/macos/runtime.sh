# Sourced, with ROOT set (sh, bash and zsh). SILICA_RUNTIME, unless set: nowine (tools/macos/nowine.sh) on macOS 27 or
# newer, wine before that, as Apple's CrossArchitecture.framework needs macOS 27. A checkout with a Wine from ./setup.sh
# stays with it until tools/macos/setup-native.sh has fetched the parts the title runs with without Wine.
if [ -z "${SILICA_RUNTIME:-}" ]; then
    SILICA_RUNTIME=wine
    if [ "$(sw_vers -productVersion | cut -d . -f 1)" -ge 27 ] &&
        { [ -d "$ROOT/target/native-parts/lib" ] || [ ! -d "$ROOT/target/wine-cx" ]; }; then
        SILICA_RUNTIME=nowine
    fi
fi
export SILICA_RUNTIME

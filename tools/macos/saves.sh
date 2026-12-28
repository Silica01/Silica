# Sourced, with ROOT set (sh, bash and zsh). The title's saves and settings lie in one folder, with Wine and without:
# SILICA_DATA_DIR, by default ~/Library/Application Support/Silica/data. If there is none yet, it is made as a copy of the
# one with the newest save among the Wine prefixes of this checkout; the prefix keeps its own, untouched.
export SILICA_DATA_DIR="${SILICA_DATA_DIR:-$HOME/Library/Application Support/Silica/data}"
if [ ! -e "$SILICA_DATA_DIR" ]; then
    saves_from=
    saves_newest=0
    for saves_dir in $(find "$ROOT/target" -maxdepth 1 -name 'wineprefix*' -exec sh -c 'printf "%s\n" "${1##*/}"' - {} \; 2> /dev/null); do
        saves_dir=$(find "$ROOT/target/$saves_dir/drive_c/users" -maxdepth 5 -path '*/AppData/Local/silica/data' -type d 2> /dev/null | head -n 1)
        [ -n "$saves_dir" ] || continue
        saves_time=$(find "$saves_dir" -path '*/saves/*' -type f -exec stat -f %m {} + | sort -n | tail -n 1)
        if [ "${saves_time:-0}" -gt "$saves_newest" ]; then saves_newest=$saves_time; saves_from=$saves_dir; fi
    done
    if [ -n "$saves_from" ]; then
        # Whole or not at all: under another name first.
        mkdir -p "$SILICA_DATA_DIR.part" &&
            rsync -a --exclude temp --exclude crashes.log "$saves_from/" "$SILICA_DATA_DIR.part/" &&
            mv "$SILICA_DATA_DIR.part" "$SILICA_DATA_DIR" &&
            echo "saves copied from $saves_from to $SILICA_DATA_DIR" >&2 ||
            { echo "the saves could not be copied from $saves_from to $SILICA_DATA_DIR" >&2; exit 1; }
    fi
    unset saves_from saves_newest saves_dir saves_time
fi

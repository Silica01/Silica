# Read by silica.sh and nowine.sh (. tools/macos/switch-set.sh, with ROOT the checkout).
# SILICA_SET=<name> reads the switches in tools/macos/sets/<name>.txt (one
# NAME=value a line, # comments), as a named set testers can compare runs by.
# A variable already set in the environment wins over the set.
if [ -n "${SILICA_SET:-}" ]; then
    case "$SILICA_SET" in
        *[!A-Za-z0-9_-]*) echo "SILICA_SET names a file in tools/macos/sets: $SILICA_SET" >&2; exit 1 ;;
    esac
    applied=
    set_file="$ROOT/tools/macos/sets/$SILICA_SET.txt"
    [ -f "$set_file" ] || { echo "no switch set $SILICA_SET: the sets are $(ls "$ROOT/tools/macos/sets" | sed 's/\.txt$//' | tr '\n' ' ')" >&2; exit 1; }
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            ''|'#'*) continue ;;
        esac
        name=${line%%=*}
        case "$name" in
            SILICA_*|WINE*) ;;
            *) echo "$set_file: not a SILICA_ or WINE variable: $line" >&2; exit 1 ;;
        esac
        if ! printenv "$name" > /dev/null; then
            export "$name=${line#*=}"
        fi
        applied="${applied:+$applied }$name=$(printenv "$name")"
    done < "$set_file"
    echo "switch set $SILICA_SET: $applied" >&2
fi

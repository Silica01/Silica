#!/bin/bash
# Samples the title with macOS's `sample` while it stands still: tools/macos/stall-sample.sh <log> <launcher's pid>.
# The log's "WinMac: stall: no frame for 500 ms" line (WINMAC_METAL_HITCH_MS) starts one; it shows every thread's native
# stack, Wine's side included, which the stack dump in the log cannot (it waits for the same locks). Files go beside
# the log as <log without .log>-stall-<n>.txt, at most WINMAC_STALL_SAMPLES (12) a run. play-logged.sh starts it.
set -u
log="${1:?the log}"; parent="${2:?the launcher pid}"
most="${WINMAC_STALL_SAMPLES:-12}"
[ "$most" -gt 0 ] 2>/dev/null || exit 0
seen=0; taken=0; pid=
while kill -0 "$parent" 2>/dev/null && [ "$taken" -lt "$most" ]; do
    sleep 0.1
    # Only what the log gained since the last look.
    size=$(stat -f %z "$log" 2>/dev/null || echo 0)
    [ "$size" -gt "$seen" ] || continue
    new=$(tail -c +"$((seen + 1))" "$log" | head -c "$((size - seen))" | LC_ALL=C grep -ac 'WinMac: stall: no frame')
    seen=$size
    [ "$new" -gt 0 ] || continue
    # The title: the largest process running our program (kept, since most stalls last about a second).
    [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null || pid=$(ps -Ao pid=,rss=,command= | LC_ALL=C awk '/winmac\.exe/ && !/awk|stall-sample|\/bin\/(ba|z)?sh / { if ($2 > m) { m = $2; p = $1 } } END { print p }')
    [ -n "$pid" ] || continue
    taken=$((taken + 1))
    out="${log%.log}-stall-$taken.txt"
    # A process that exits or cannot be read leaves the reason in the file.
    /usr/bin/sample "$pid" 1 5 -file "$out" > "$out.log" 2>&1 && rm -f "$out.log"
done

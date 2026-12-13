#!/bin/zsh
# usage: ab-run.sh warm VAR=val ...: starts the desktop launcher unattended, waits until pipelines_waiting < 5,
# measures 150 s more, closes the game, prints "<vars> -> <log>". Alternate on/off runs; median gpu_ms of the
# last 24 frame summaries with no pipelines waiting.
cd ~/Developer/WinMac
secs=$1; shift
until ! pgrep -q -f 'winmac.exe run|wineserver|play-logged'; do sleep 2; done; sleep 58
(env "$@" WINMAC_KEYS=menu:Enter zsh ~/Desktop/"WinMac starten.command" < /dev/null > /dev/null 2>&1 &)
sleep 5; L=$(ls -t bench-logs/play-*.log | head -1)
until grep -q 'Enter not pressed again' $L 2>/dev/null || ! pgrep -q -f 'play-logged|winmac'; do sleep 5; done
T0=$(date +%s)
if [ "$secs" = warm ]; then
  until [ $(( $(date +%s) - T0 )) -ge 1500 ] || ! pgrep -q -f 'winmac.exe run'; do
    w=$(sed 's/\x1b\[[0-9;]*m//g' $L | grep 'metal frame summary' | tail -1 | grep -oE 'pipelines_waiting=[0-9]+' | cut -d= -f2)
    [ $(( $(date +%s) - T0 )) -ge 120 ] && [ -n "$w" ] && [ "$w" -lt 5 ] && { T1=$(date +%s); until [ $(( $(date +%s) - T1 )) -ge 150 ] || ! pgrep -q -f "winmac.exe run"; do sleep 5; done; break; }; sleep 10; done
else
  until [ $(( $(date +%s) - T0 )) -ge $secs ] || ! pgrep -q -f 'winmac.exe run'; do sleep 5; done
fi
echo "$* -> $L"
pkill -f 'winmac.exe run'

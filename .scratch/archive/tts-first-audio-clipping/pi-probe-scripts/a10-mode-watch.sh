#!/bin/bash
# Log A10 getPlayerStatus mode/status transitions (poll 20 s, log changes only).
set -u
OUT=/home/mazhewitt/a10-mode-watch.txt
prev=""
end=$(( $(date +%s) + 43200 ))
while [ "$(date +%s)" -lt "$end" ]; do
  st=$(curl -sk --max-time 3 "https://192.168.2.182/httpapi.asp?command=getPlayerStatus" \
       | python3 -c 'import sys,json;
try: d=json.load(sys.stdin); print(d.get("mode","?"), d.get("status","?"))
except Exception: print("unreachable")' 2>/dev/null)
  if [ "$st" != "$prev" ]; then
    echo "$(date +%s.%N) $(date "+%F %T") $st" >> "$OUT"
    prev="$st"
  fi
  sleep 20
done

#!/usr/bin/env bash
# Throwaway probe for the live-radio-rewind-via-manifest-shim change (task 1.1).
# Shell variant — run inside the bbc netns on UTM (UK egress).
#   sudo ip netns exec bbc bash probe-station-coverage.sh > station-coverage.md
#
# For each BBC live-radio station: fetch master m3u8, swap .norewind.->.rewind. on
# the variant URL, fetch the rewind variant, count segments.

set -uo pipefail

STATIONS=(
  bbc_radio_one
  bbc_radio_two
  bbc_radio_three
  bbc_radio_fourfm
  bbc_radio_four_extra
  bbc_radio_five_live
  bbc_6music
  bbc_asian_network
  bbc_world_service
  bbc_1xtra
)

MASTER_BASE="https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks"

probe_one() {
  local sid="$1"
  local master_url="${MASTER_BASE}/${sid}.m3u8"
  local tmp
  tmp=$(mktemp)
  local master_status
  master_status=$(curl -sS --retry 2 --retry-delay 1 --max-time 20 -o "$tmp" -w '%{http_code}' "$master_url" || echo "ERR")
  if [[ "$master_status" != "200" ]]; then
    echo "${sid}|${master_status}|-|-|0|no|master non-2xx"
    rm -f "$tmp"
    return
  fi
  local variant
  variant=$(grep -v '^#' "$tmp" | grep -v '^$' | head -1)
  rm -f "$tmp"
  if [[ -z "$variant" ]]; then
    echo "${sid}|${master_status}|-|-|0|no|no variant URL in master"
    return
  fi
  if [[ "$variant" != *".norewind."* ]]; then
    echo "${sid}|${master_status}|missing|-|0|no|.norewind. not present in variant URL"
    return
  fi
  local rewind="${variant//.norewind./.rewind.}"
  local rwtmp
  rwtmp=$(mktemp)
  local rw_status
  rw_status=$(curl -sS --retry 2 --retry-delay 1 --max-time 20 -o "$rwtmp" -w '%{http_code}' "$rewind" || echo "ERR")
  if [[ "$rw_status" != "200" ]]; then
    echo "${sid}|${master_status}|present|${rw_status}|0|no|rewind non-2xx"
    rm -f "$rwtmp"
    return
  fi
  local segments
  segments=$(grep -cE '\.ts(\?|$)' "$rwtmp" || true)
  rm -f "$rwtmp"
  local capable="no"
  local note=""
  if [[ "${segments:-0}" -ge 100 ]]; then capable="**yes**"; else note="segment count < 100"; fi
  echo "${sid}|${master_status}|present|${rw_status}|${segments}|${capable}|${note}"
}

declare -a rows
for sid in "${STATIONS[@]}"; do
  >&2 echo "probing ${sid}..."
  rows+=("$(probe_one "$sid")")
done

NOW="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

echo "# Station coverage: \`.norewind\` → \`.rewind\` swap"
echo
echo "Generated: ${NOW}"
echo
echo "Run from UTM bbc netns (UK egress)."
echo
echo "| Station ID | Master | Variant has \`.norewind.\` | Rewind HTTP | Segments | Rewind-capable | Note |"
echo "|---|---|---|---|---|---|---|"
for row in "${rows[@]}"; do
  IFS='|' read -r sid master variantok rwstatus segs capable note <<<"$row"
  echo "| \`${sid}\` | ${master} | ${variantok} | ${rwstatus} | ${segs} | ${capable} | ${note} |"
done

echo
echo "## Stations without rewind support"
have_nonrewind=0
for row in "${rows[@]}"; do
  IFS='|' read -r sid master variantok rwstatus segs capable note <<<"$row"
  if [[ "$capable" != "**yes**" ]]; then
    echo "- \`${sid}\` — ${note:-rewind status=${rwstatus}, segments=${segs}}"
    have_nonrewind=1
  fi
done
if [[ "$have_nonrewind" -eq 0 ]]; then
  echo "_(none — every station in the catalog accepts the swap and returns ≥100 segments.)_"
fi

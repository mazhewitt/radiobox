#!/usr/bin/env bash
# xvf_flash.sh — recovery-gated DFU flasher for the single production XVF3800.
#
# openspec change: xvf3800-48khz-audio-profile (design §D3/§D4).
#
# WHY THIS EXISTS
#   There is exactly ONE XVF3800 — the production kitchen unit. No spare. This
#   script makes recovery-readiness a HARD GATE: it refuses to write the 48 kHz
#   firmware unless the unit's recovery path is proven present first.
#
# HOW THE XVF3800 RECOVERS (verified on the unit, 2026-06-04)
#   The chip exposes a USB Run-Time DFU interface with TWO partitions
#   (`dfu-util -l`): alt 1 "reSpeaker DFU Upgrade" and alt 0 "reSpeaker DFU
#   Factory". Flashing only writes alt 1 (`-a 1`); the FACTORY image (alt 0) is
#   never touched and keeps the DFU interface reachable even if an Upgrade
#   flash goes bad — so a bad 48k flash is recovered by simply re-running
#   dfu-util with the v2.0.6 restore bin. The flash is `dfu-util -R -e -a 1 -D`
#   (no mute-button / Safe-Mode gymnastics needed for a normal upgrade). The
#   mute-held-at-boot Safe-Mode DFU is only the deeper fallback if the device
#   ever fails to enumerate at all (true brick, e.g. a bad `save_configuration`
#   — Seeed repo issue #8); it is a manual, at-the-device step.
#
# THE GATE (prove-recovery), before any 48k flash, requires ALL of:
#   1. the Factory partition (alt 0) is present for THIS unit's serial,
#   2. the matching v2.0.6 restore bin is staged + checksum-OK,
#   3. a round-trip re-flash of v2.0.6 returns the chip to its archived
#      identity (proves the dfu-util flash loop works + the unit survives a
#      flash). On success a green marker is written, keyed to the unit serial.
#
# SUBCOMMANDS
#   archive            Read + archive the chip identity (VERSION/BLD_MSG/
#                      BLD_REPO_HASH/SERIAL) to a timestamped restore record.
#   prove-recovery     Verify the Factory partition + restore bin, round-trip
#                      re-flash v2.0.6, confirm identity unchanged, write a
#                      green marker tied to the unit. (tasks 5.2/5.3)
#   flash-48k          Flash respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin —
#                      REFUSED unless a matching green marker exists. (task 5.4)
#   rollback-16k       Re-flash the v2.0.6 restore bin (back to tee-16k target).
#   status             Print connected-unit identity + Factory partition +
#                      marker state.
#
# GLOBAL FLAGS
#   --dry-run          Touch no hardware. Identity reads come from
#                      $XVF_DRYRUN_IDENTITY_FILE and DFU "flashes" mutate that
#                      file instead of the chip, so the GATE LOGIC is fully
#                      exercisable in CI (task 5.5). See tests/test_xvf_flash.sh.
#
# ENV
#   XVF_HOST                 xvf_host binary (default /usr/local/bin/xvf_host)
#   XVF_FLASH_STATE_DIR      marker/restore-record dir
#                            (default /var/lib/radiobox/xvf-flash)
#   XVF_RESTORE_BIN          ua-io16-sqr v2.0.6 restore bin
#                            (default /opt/radiobox/xvf-firmware/<v2.0.6 bin>)
#   XVF_FW_48K               v2.0.9_48k bin
#                            (default /opt/radiobox/xvf-firmware/<v2.0.9_48k bin>)
#   XVF_DFU_FLASH_CMD        override the DFU flash command. Receives the bin
#                            path as $1. Default: dfu-util -R -e -a 1 -D <bin>.
#
# Run on the Pi as root (xvf_host + dfu-util need USB access).

set -euo pipefail

XVF_HOST="${XVF_HOST:-/usr/local/bin/xvf_host}"
XVF_FLASH_STATE_DIR="${XVF_FLASH_STATE_DIR:-/var/lib/radiobox/xvf-flash}"
XVF_FW_DIR="${XVF_FW_DIR:-/opt/radiobox/xvf-firmware}"
DRY_RUN=0

FW_48K_BASENAME="respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin"
FW_RESTORE_BASENAME="respeaker_xvf3800_usb_dfu_firmware_v2.0.6.bin"
# USB id of the XVF3800 (Seeed). Used for the Factory-partition recovery check.
XVF_USB_ID="2886:001a"

XVF_RESTORE_BIN="${XVF_RESTORE_BIN:-$XVF_FW_DIR/$FW_RESTORE_BASENAME}"
XVF_FW_48K="${XVF_FW_48K:-$XVF_FW_DIR/$FW_48K_BASENAME}"

# Known-good sha256 of the vendor bins (respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY
# @ master, fetched 2026-06-04). The flash refuses a staged bin whose hash drifts
# from these — guards against a corrupted download or a swapped file on the only
# mic we own. Override with XVF_SKIP_SHA_CHECK=1 only if you intentionally stage
# a different build.
EXPECTED_RESTORE_SHA256="c95fd3dec7597c72a24bc7e5212e6db136144956d5569f24b518ecfc1540ef09"
EXPECTED_FW48K_SHA256="8ef2284b20f22158a5a6469d0313deb9c859853ce47f6e31426ee8245ec0a160"

log()  { printf '%s %s\n' "[xvf_flash]" "$*" >&2; }
die()  { printf '%s ERROR: %s\n' "[xvf_flash]" "$*" >&2; exit 1; }

# ── hardware hooks ──────────────────────────────────────────────────────────
# Everything that touches the chip goes through these two functions so --dry-run
# can stub them. The REAL DFU invocation (mute-held-at-boot Safe-Mode) is
# vendor-specific; confirm it against the Seeed tooling during Phase 0 and pin
# it here (or via XVF_DFU_FLASH_CMD) — it is the ONE place that writes the chip.

# The per-unit USB serial (e.g. 114993701261100198) — the true unit identity,
# read from the snd by-id symlink. Empty if it can't be determined.
read_unit_serial() {
  if (( DRY_RUN )); then
    printf '%s' "${XVF_DRYRUN_SERIAL:-}"
    return 0
  fi
  # /dev/snd/by-id/usb-Seeed_Studio_reSpeaker_XVF3800_4-Mic_Array_<serial>-00
  local link
  link="$(ls /dev/snd/by-id/ 2>/dev/null | grep -i 'XVF3800' | head -1)"
  [[ -n "$link" ]] && printf '%s' "$link" | sed -E 's/.*_([0-9A-Za-z]+)-[0-9]+$/\1/'
}

# Print the chip identity as normalised `KEY=VALUE` lines. `xvf_host` prefixes
# each read with a `Device (USB)::device_init() ...` line and prints
# `KEY value...` (space-separated, trailing-padded) — so grep the KEY line out
# of the preamble before stripping. Fields are what ua-io16-sqr exposes
# (VERSION / BLD_MSG / BLD_REPO_HASH); SERIAL binds the marker to THIS unit.
read_identity() {
  if (( DRY_RUN )); then
    [[ -n "${XVF_DRYRUN_IDENTITY_FILE:-}" && -f "$XVF_DRYRUN_IDENTITY_FILE" ]] \
      || die "--dry-run needs XVF_DRYRUN_IDENTITY_FILE pointing at a fixture"
    grep -E '^(VERSION|BLD_MSG|BLD_REPO_HASH|SERIAL)=' "$XVF_DRYRUN_IDENTITY_FILE"
    return 0
  fi
  command -v "$XVF_HOST" >/dev/null 2>&1 || die "xvf_host not found at $XVF_HOST"
  # NOTE: xvf_host NUL-pads string fields (BLD_MSG), so the stream is "binary"
  # to grep — strip NULs and force text mode (`grep -a`) or the line is dropped.
  local v b h s
  v="$("$XVF_HOST" VERSION 2>/dev/null       | tr -d '\000' | grep -aE '^VERSION '       | tr -s ' ' | sed 's/^VERSION *//; s/ *$//')" || true
  b="$("$XVF_HOST" BLD_MSG 2>/dev/null        | tr -d '\000' | grep -aE '^BLD_MSG '       | tr -s ' ' | sed 's/^BLD_MSG *//; s/ *$//')" || true
  h="$("$XVF_HOST" BLD_REPO_HASH 2>/dev/null  | tr -d '\000' | grep -aE '^BLD_REPO_HASH ' | tr -s ' ' | sed 's/^BLD_REPO_HASH *//; s/ *$//')" || true
  s="$(read_unit_serial)"
  [[ -n "$v$b$h" ]] || die "could not read chip identity via $XVF_HOST (is the XVF3800 connected?)"
  printf 'VERSION=%s\nBLD_MSG=%s\nBLD_REPO_HASH=%s\nSERIAL=%s\n' "$v" "$b" "$h" "$s"
}

# True iff the connected XVF3800 exposes the Factory DFU partition (alt 0) —
# the recovery backstop that survives a bad Upgrade-partition (alt 1) flash.
# Read-only (`dfu-util -l`). The vendor names it "reSpeaker DFU Factory".
factory_partition_present() {
  if (( DRY_RUN )); then
    # In dry-run the backstop is assumed present unless a test forces it off.
    [[ "${XVF_DRYRUN_FACTORY_PRESENT:-1}" == "1" ]]
    return $?
  fi
  command -v dfu-util >/dev/null 2>&1 || die "dfu-util not installed (sudo apt install dfu-util)"
  dfu-util -l 2>/dev/null | grep -qiE 'alt=0,.*reSpeaker DFU Factory'
}

# Verify a staged bin's sha256 against the expected vendor hash. Skipped under
# --dry-run (fixtures are not the vendor bins) and when XVF_SKIP_SHA_CHECK=1.
# Test seam: under --dry-run, XVF_DRYRUN_EXPECTED_SHA256 turns the check back on
# against that hash, so the gate is exercisable without the real vendor bin.
verify_bin_sha() {
  local bin="$1" expected="$2"
  if (( DRY_RUN )); then
    [[ -n "${XVF_DRYRUN_EXPECTED_SHA256:-}" ]] || return 0
    expected="$XVF_DRYRUN_EXPECTED_SHA256"
  fi
  [[ "${XVF_SKIP_SHA_CHECK:-0}" == "1" ]] && { log "sha check skipped (XVF_SKIP_SHA_CHECK=1) for $(basename "$bin")"; return 0; }
  local got
  got="$({ sha256sum "$bin" 2>/dev/null || shasum -a 256 "$bin"; } | awk '{print $1}')"
  [[ "$got" == "$expected" ]] || die "sha256 mismatch for $(basename "$bin"): got $got, expected $expected. \
Re-stage the correct vendor bin, or set XVF_SKIP_SHA_CHECK=1 if you intend a different build."
}

# Flash a firmware bin to the Upgrade partition (alt 1) via dfu-util. The
# Factory partition (alt 0) is never written, so it remains the recovery
# backstop. Under --dry-run this mutates the identity fixture (simulating the
# post-flash identity) so the round-trip + gate can be tested end-to-end.
dfu_flash() {
  local bin="$1"
  [[ -f "$bin" ]] || die "firmware bin not found: $bin"
  if (( DRY_RUN )); then
    log "DRY-RUN: would dfu-util -R -e -a 1 -D $(basename "$bin")"
    # Simulate the flashed identity if the caller staged one alongside the bin
    # (fixture convention: <bin>.identity). Otherwise leave identity unchanged
    # (models a same-firmware re-flash, i.e. the recovery round-trip).
    if [[ -f "${bin}.identity" && -n "${XVF_DRYRUN_IDENTITY_FILE:-}" ]]; then
      cp "${bin}.identity" "$XVF_DRYRUN_IDENTITY_FILE"
    fi
    return 0
  fi
  if [[ -n "${XVF_DFU_FLASH_CMD:-}" ]]; then
    log "DFU flashing $(basename "$bin") via XVF_DFU_FLASH_CMD"
    XVF_DFU_FLASH_CMD_BIN="$bin" bash -c "$XVF_DFU_FLASH_CMD \"\$XVF_DFU_FLASH_CMD_BIN\""
    return $?
  fi
  command -v dfu-util >/dev/null 2>&1 || die "dfu-util not installed (sudo apt install dfu-util)"
  # Confirmed procedure (xmos_firmwares/dfu_guide.md): write the Upgrade
  # partition (-a 1) and reset (-R) back to run-time mode. The board restarts
  # itself; the USB sound card re-enumerates a few seconds later.
  log "DFU flashing $(basename "$bin"): dfu-util -R -e -a 1 -D ..."
  dfu-util -R -e -a 1 -D "$bin"
}

# ── identity / fingerprint / markers ────────────────────────────────────────

# A per-unit fingerprint derived from the readable identity. For a single-unit
# deployment this is sufficient to bind a recovery proof to "the chip currently
# connected": flash-48k reads identity (still 16k, post-recovery) and must find
# a green marker under the SAME fingerprint written by prove-recovery.
fingerprint_of() {
  # $1 = identity text (KEY=VALUE lines). Prefer the per-unit SERIAL (stable
  # across firmware flashes — a recovery proof binds to the physical unit, not
  # to whatever firmware happens to be on it). Fall back to VERSION+BLD_REPO_HASH
  # when no serial is available (e.g. dry-run fixtures without a SERIAL line).
  local serial
  serial="$(printf '%s' "$1" | sed -nE 's/^SERIAL=(.+)$/\1/p')"
  if [[ -n "$serial" ]]; then
    printf 'SERIAL=%s' "$serial" | { sha256sum 2>/dev/null || shasum -a 256; } | awk '{print $1}'
  else
    printf '%s' "$1" \
      | grep -E '^(VERSION|BLD_REPO_HASH)=' \
      | sort \
      | { sha256sum 2>/dev/null || shasum -a 256; } \
      | awk '{print $1}'
  fi
}

marker_path() { printf '%s/recovery-%s.green' "$XVF_FLASH_STATE_DIR" "$1"; }

ensure_state_dir() {
  mkdir -p "$XVF_FLASH_STATE_DIR"
}

# ── subcommands ─────────────────────────────────────────────────────────────

cmd_archive() {
  ensure_state_dir
  local id ts rec
  id="$(read_identity)"
  ts="$(date -u +%Y%m%dT%H%M%SZ)"
  rec="$XVF_FLASH_STATE_DIR/restore-record-${ts}.txt"
  {
    printf '# XVF3800 restore record (known-good restore point)\n'
    printf '# archived: %s\n' "$ts"
    printf '%s\n' "$id"
    printf 'FINGERPRINT=%s\n' "$(fingerprint_of "$id")"
  } > "$rec"
  ln -sf "$(basename "$rec")" "$XVF_FLASH_STATE_DIR/restore-record-latest.txt"
  log "archived identity → $rec"
  printf '%s\n' "$id"
}

cmd_prove_recovery() {
  [[ -f "$XVF_RESTORE_BIN" ]] || die "restore bin not found: $XVF_RESTORE_BIN (stage the v2.0.6 bin, task 5.1)"
  verify_bin_sha "$XVF_RESTORE_BIN" "$EXPECTED_RESTORE_SHA256"
  ensure_state_dir

  # Backstop check: the Factory partition (alt 0) must be present — that's what
  # makes a bad Upgrade-partition flash recoverable in the first place.
  if ! factory_partition_present; then
    die "RECOVERY BACKSTOP MISSING: the XVF3800 Factory DFU partition (alt 0) is \
not visible via 'dfu-util -l'. Without it a bad Upgrade flash is NOT trivially \
recoverable. Do NOT flash 48k. (Check the device is on the XMOS USB-C port near \
the 3.5mm jack, and dfu-util is installed.)"
  fi
  log "recovery backstop OK: Factory DFU partition (alt 0) present."

  local before fp
  before="$(read_identity)"
  fp="$(fingerprint_of "$before")"
  log "connected unit fingerprint: $fp"
  cmd_archive >/dev/null

  log "Recovery round-trip: re-flashing the v2.0.6 restore bin (proves the flash"
  log "loop works on THIS unit and the chip returns to its archived identity)..."
  dfu_flash "$XVF_RESTORE_BIN"

  local after
  after="$(read_identity)"
  if [[ "$after" != "$before" ]]; then
    log "identity BEFORE:"; printf '%s\n' "$before" >&2
    log "identity AFTER:";  printf '%s\n' "$after"  >&2
    die "recovery round-trip did NOT return the unit to its archived identity. \
DO NOT flash 48k. Investigate before proceeding."
  fi

  local marker
  marker="$(marker_path "$fp")"
  {
    printf '# XVF3800 recovery PROVEN green\n'
    printf 'PROVEN_AT=%s\n' "$(date -u +%Y%m%dT%H%M%SZ)"
    printf 'FINGERPRINT=%s\n' "$fp"
    printf 'RESTORE_BIN=%s\n' "$XVF_RESTORE_BIN"
    printf 'FACTORY_PARTITION=present\n'
    printf '%s\n' "$after"
  } > "$marker"
  log "GREEN: recovery proven for $fp → $marker"
  log "flash-48k is now permitted for this unit."
}

cmd_flash_48k() {
  [[ -f "$XVF_FW_48K" ]] || die "48k bin not found: $XVF_FW_48K (stage $FW_48K_BASENAME)"
  verify_bin_sha "$XVF_FW_48K" "$EXPECTED_FW48K_SHA256"

  local id fp marker
  id="$(read_identity)"
  fp="$(fingerprint_of "$id")"
  marker="$(marker_path "$fp")"

  if [[ ! -f "$marker" ]]; then
    die "REFUSING to flash 48k: no GREEN recovery marker for the connected unit \
(fingerprint $fp).
  → Run:  sudo $0 prove-recovery
This proves the only mic we own can be recovered from a bad flash BEFORE we \
take the irreversible step (design §D3/§D4)."
  fi
  # Re-verify the backstop is still present at flash time, not just at prove time.
  factory_partition_present || die "Factory DFU partition (alt 0) no longer visible — refusing to flash. Re-run prove-recovery."

  log "green recovery marker present for $fp ($marker); Factory backstop OK — proceeding."
  log "DFU flashing $FW_48K_BASENAME (Upgrade partition, alt 1)..."
  dfu_flash "$XVF_FW_48K"
  local after
  after="$(read_identity)"
  log "flashed. New identity:"; printf '%s\n' "$after" >&2
  log "Next: run 'make deploy-pi' (the satellite runs the 48 kHz direct topology; set pipewire_enabled: true in host_vars to activate the PipeWire engine)."
}

cmd_rollback_16k() {
  [[ -f "$XVF_RESTORE_BIN" ]] || die "restore bin not found: $XVF_RESTORE_BIN"
  verify_bin_sha "$XVF_RESTORE_BIN" "$EXPECTED_RESTORE_SHA256"
  log "DFU flashing the v2.0.6 restore bin (rollback to the 16 kHz recovery firmware)..."
  dfu_flash "$XVF_RESTORE_BIN"
  log "rolled back to the v2.0.6 (16 kHz) recovery firmware. NOTE: the deploy config assumes 48 kHz; re-flash flash-48k before the next 'make deploy-pi' for a normal satellite."
}

cmd_status() {
  local id fp marker
  id="$(read_identity)"
  fp="$(fingerprint_of "$id")"
  marker="$(marker_path "$fp")"
  printf '%s\n' "$id"
  printf 'FINGERPRINT=%s\n' "$fp"
  if factory_partition_present; then
    printf 'FACTORY_PARTITION=present (recovery backstop OK)\n'
  else
    printf 'FACTORY_PARTITION=ABSENT (recovery backstop missing!)\n'
  fi
  if [[ -f "$marker" ]]; then
    printf 'RECOVERY_MARKER=GREEN (%s)\n' "$marker"
  else
    printf 'RECOVERY_MARKER=ABSENT (flash-48k would be refused)\n'
  fi
}

# ── arg parsing ─────────────────────────────────────────────────────────────

SUBCMD=""
for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=1 ;;
    archive|prove-recovery|flash-48k|rollback-16k|status) SUBCMD="$arg" ;;
    -h|--help) sed -n '2,40p' "$0"; exit 0 ;;
    *) die "unknown argument: $arg (try --help)" ;;
  esac
done

[[ -n "$SUBCMD" ]] || die "no subcommand. One of: archive prove-recovery flash-48k rollback-16k status (--help)"

case "$SUBCMD" in
  archive)        cmd_archive ;;
  prove-recovery) cmd_prove_recovery ;;
  flash-48k)      cmd_flash_48k ;;
  rollback-16k)   cmd_rollback_16k ;;
  status)         cmd_status ;;
esac

#!/usr/bin/env bash
# xvf_aec_measure.sh — Measure AEC effectiveness at different volume levels.
#
# Plays a known signal through the system speakers while recording from the
# XVF3800's production mux (L=AEC'd beamform, R=AEC residuals). The user
# simultaneously plays a known reference WAV from their phone to simulate a
# voice source the AEC should NOT cancel.
#
# Run on the Pi as root (xvf_host + ALSA access).
#
# Usage:
#   sudo ./xvf_aec_measure.sh gen                       # generate test signals
#   sudo ./xvf_aec_measure.sh sweep <label> <duration>  # record while playing at multiple volumes
#   sudo ./xvf_aec_measure.sh record <label> <duration>  # record only (you control playback)
#   sudo ./xvf_aec_measure.sh play <wav> [vol%]          # play a WAV through plug_XVF3800
#   sudo ./xvf_aec_measure.sh vol <percent>              # set dongle volume (0-100)
#
# Workflow:
#   1. ./xvf_aec_measure.sh gen
#   2. Copy /tmp/aec_measure/phone_ref.wav to your phone
#   3. Start phone playback near the mic
#   4. ./xvf_aec_measure.sh sweep test1 8
#      (records 8s at each of 30%, 50%, 70%, 90% volume)
#   5. scp -r /tmp/aec_measure/ laptop:~/
#   6. python3 aec_analyse.py ~/aec_measure/

set -euo pipefail

ALSA_CAPTURE_DEVICE="${ALSA_CAPTURE_DEVICE:-hw:CARD=Array}"
ALSA_PLAYBACK_DEVICE="${ALSA_PLAYBACK_DEVICE:-plug_XVF3800}"
DONGLE_CARD="${DONGLE_CARD:-Dongle}"
XVF_HOST="${XVF_HOST:-/usr/local/bin/xvf_host}"
OUT_DIR="${AEC_MEASURE_DIR:-/tmp/aec_measure}"

mkdir -p "$OUT_DIR"

set_dongle_volume() {
    local pct="$1"
    amixer -c "$DONGLE_CARD" sset PCM "${pct}%" 2>/dev/null \
        || amixer -c "$DONGLE_CARD" sset Speaker "${pct}%" 2>/dev/null \
        || amixer -c "$DONGLE_CARD" sset Headphone "${pct}%" 2>/dev/null \
        || echo "WARNING: could not set dongle volume — set manually"
}

ensure_production_mux() {
    "$XVF_HOST" AUDIO_MGR_OP_L 8 0 2>/dev/null  # MUX_USER_CHOSEN_CHANNELS
    "$XVF_HOST" AUDIO_MGR_OP_R 7 3 2>/dev/null  # MUX_AEC_RESIDUALS
}

cmd="${1:-help}"

case "$cmd" in
    gen)
        echo "Generating test signals in $OUT_DIR ..."

        # Speaker signal: 20s pink noise (broad spectrum, music-like).
        sox -n -r 48000 -c 2 -b 16 "$OUT_DIR/speaker_pink_20s.wav" \
            synth 20 pinknoise pinknoise
        echo "  speaker_pink_20s.wav  (20s stereo pink noise for plug_XVF3800)"

        # Speaker signal: 20s of a swept tone (useful for seeing frequency-dependent AEC gaps).
        sox -n -r 48000 -c 2 -b 16 "$OUT_DIR/speaker_sweep_20s.wav" \
            synth 20 sine 100-4000 sine 100-4000
        echo "  speaker_sweep_20s.wav (20s stereo 100-4000 Hz sweep)"

        # Phone reference signal: repeated chirp pattern at 2.5 kHz.
        # Pattern: 200ms tone, 300ms silence, repeated 20 times = 10s.
        # Distinctive and easy to spot in recordings. 16 kHz mono for phone playback.
        local tmpdir
        tmpdir=$(mktemp -d)
        sox -n -r 16000 -c 1 -b 16 "$tmpdir/chirp.wav" synth 0.2 sine 2500
        sox -n -r 16000 -c 1 -b 16 "$tmpdir/gap.wav" synth 0.3 sine 0
        # Build 20 repetitions
        local parts=()
        for i in $(seq 1 20); do
            parts+=("$tmpdir/chirp.wav" "$tmpdir/gap.wav")
        done
        sox "${parts[@]}" "$OUT_DIR/phone_ref.wav"
        rm -rf "$tmpdir"
        echo "  phone_ref.wav         (10s repeated 2.5 kHz chirps for phone playback)"

        echo ""
        echo "Next steps:"
        echo "  1. Copy phone_ref.wav to your phone"
        echo "  2. Start phone playback near the mic"
        echo "  3. Run: sudo $0 sweep <label> <duration>"
        ;;

    vol)
        pct="${2:?Usage: $0 vol <percent>}"
        echo "Setting dongle volume to ${pct}%"
        set_dongle_volume "$pct"
        ;;

    play)
        wav="${2:?Usage: $0 play <wav> [vol%]}"
        vol="${3:-}"
        if [ -n "$vol" ]; then
            set_dongle_volume "$vol"
        fi
        echo "Playing $wav through $ALSA_PLAYBACK_DEVICE ..."
        aplay -D "$ALSA_PLAYBACK_DEVICE" "$wav"
        ;;

    record)
        label="${2:?Usage: $0 record <label> <duration>}"
        duration="${3:-10}"
        ensure_production_mux
        outfile="$OUT_DIR/${label}_prod.wav"
        echo "Recording ${duration}s from $ALSA_CAPTURE_DEVICE → $outfile"
        echo "  L = AEC'd beamform (what wake word sees)"
        echo "  R = AEC residuals (what AEC couldn't cancel)"
        arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 \
            -d "$duration" "$outfile"
        echo "Done: $outfile"
        ;;

    record-raw)
        label="${2:?Usage: $0 record-raw <label> <duration>}"
        duration="${3:-10}"
        echo "Switching to raw mux: L=MUX_RAW_MICS, R=MUX_FAR_END"
        "$XVF_HOST" AUDIO_MGR_OP_L 1 0  # MUX_RAW_MICS
        "$XVF_HOST" AUDIO_MGR_OP_R 4 0  # MUX_FAR_END
        outfile="$OUT_DIR/${label}_raw.wav"
        echo "Recording ${duration}s → $outfile"
        echo "  L = raw mic 0 (before AEC)"
        echo "  R = AEC far-end reference (what AEC tries to cancel)"
        arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 \
            -d "$duration" "$outfile"
        echo "Restoring production mux..."
        ensure_production_mux
        echo "Done: $outfile"
        ;;

    sweep)
        label="${2:?Usage: $0 sweep <label> <duration>}"
        duration="${3:-8}"
        speaker_wav="${4:-$OUT_DIR/speaker_pink_20s.wav}"

        if [ ! -f "$speaker_wav" ]; then
            echo "ERROR: $speaker_wav not found. Run '$0 gen' first."
            exit 1
        fi

        ensure_production_mux
        echo "=== AEC Measurement Sweep: $label ==="
        echo "Speaker signal: $speaker_wav"
        echo "Duration per level: ${duration}s"
        echo ""

        # Silence baseline (no playback).
        echo "--- Baseline: silence (no playback) ---"
        outfile="$OUT_DIR/${label}_vol0_prod.wav"
        arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 \
            -d "$duration" "$outfile" 2>/dev/null
        echo "  → $outfile"

        for vol in 30 50 70 90; do
            echo ""
            echo "--- Volume: ${vol}% ---"
            set_dongle_volume "$vol"
            sleep 0.5

            # Start playback in background.
            aplay -D "$ALSA_PLAYBACK_DEVICE" "$speaker_wav" &>/dev/null &
            play_pid=$!
            sleep 0.5  # let AEC adapt

            # Record production mux.
            outfile="$OUT_DIR/${label}_vol${vol}_prod.wav"
            echo "  Recording production mux (AEC'd + residuals)..."
            arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 \
                -d "$duration" "$outfile" 2>/dev/null
            echo "  → $outfile"

            # Record raw mux (for ERLE computation).
            echo "  Switching to raw mux..."
            "$XVF_HOST" AUDIO_MGR_OP_L 1 0  # MUX_RAW_MICS
            "$XVF_HOST" AUDIO_MGR_OP_R 4 0  # MUX_FAR_END
            sleep 0.3
            outfile="$OUT_DIR/${label}_vol${vol}_raw.wav"
            echo "  Recording raw mux (raw mic + far-end ref)..."
            arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 \
                -d "$duration" "$outfile" 2>/dev/null
            echo "  → $outfile"

            # Restore production mux.
            ensure_production_mux

            # Stop playback.
            kill "$play_pid" 2>/dev/null || true
            wait "$play_pid" 2>/dev/null || true
            sleep 0.5
        done

        echo ""
        echo "=== Sweep complete ==="
        echo "Files in: $OUT_DIR/"
        ls -la "$OUT_DIR/${label}_"* 2>/dev/null
        echo ""
        echo "Analyse with: python3 aec_analyse.py $OUT_DIR/ --label $label"
        ;;

    help|*)
        cat <<'USAGE'
Usage: xvf_aec_measure.sh <command> [args...]

Commands:
  gen                          Generate test signals in /tmp/aec_measure/
  sweep <label> <duration>     Record at 0/30/50/70/90% volume (automated)
  record <label> <duration>    Record production mux (manual playback control)
  record-raw <label> <duration>  Record raw mux (L=raw mic, R=far-end ref)
  play <wav> [vol%]            Play a WAV through plug_XVF3800
  vol <percent>                Set dongle output volume

Workflow:
  1. gen                   → creates speaker + phone test signals
  2. Copy phone_ref.wav to your phone
  3. Start phone playback near the mic
  4. sweep mytest 8        → records at each volume level
  5. scp results to laptop → python3 aec_analyse.py /tmp/aec_measure/

Environment:
  ALSA_CAPTURE_DEVICE   (default: hw:CARD=Array)
  ALSA_PLAYBACK_DEVICE  (default: plug_XVF3800)
  DONGLE_CARD           (default: Dongle)
  AEC_MEASURE_DIR       (default: /tmp/aec_measure)
USAGE
        ;;
esac

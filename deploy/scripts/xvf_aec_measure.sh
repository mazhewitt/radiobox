#!/usr/bin/env bash
# xvf_aec_measure.sh — Measure AEC effectiveness at different volume levels.
#
# Switches the XVF3800's output mux so its stereo capture endpoint exposes
# both ends of the AEC pipeline in a single recording:
#   L = MUX_PROCESSED_MICS[6]:0     — beamformed mic input (pre-AEC baseline)
#   R = MUX_USER_CHOSEN_CHANNELS[8]:0 — fully processed output (post-AEC,
#                                       what wake/ASR currently receive)
#
# ERLE drops out per window as 20*log10(rms(L)/rms(R)). The user
# simultaneously plays a known reference WAV from their phone to simulate
# a voice source the AEC should NOT cancel — its level in L vs R shows
# whether AEC is suppressing the user's voice along with the speaker.
#
# Run on the Pi as root (xvf_host + ALSA access). Stop the wake word
# service first — it reads from the same capture endpoint, and the
# experiment mux changes what that endpoint emits.
#
# Usage:
#   sudo ./xvf_aec_measure.sh gen                       # generate test signals
#   sudo ./xvf_aec_measure.sh sweep <label> <duration>  # record while playing at multiple volumes
#   sudo ./xvf_aec_measure.sh record <label> <duration> # record only (you control playback)
#   sudo ./xvf_aec_measure.sh mux-experiment            # switch mux for manual recording
#   sudo ./xvf_aec_measure.sh play <wav> [vol%]         # play a WAV through plug_tee
#   sudo ./xvf_aec_measure.sh vol <percent>             # set dongle volume (0-100)
#
# Workflow:
#   1. systemctl stop radiobox-wakeword.service
#   2. ./xvf_aec_measure.sh gen
#   3. Copy /tmp/aec_measure/phone_ref.wav to your phone
#   4. Start phone playback near the mic
#   5. ./xvf_aec_measure.sh sweep test1 8
#      (records 8s at each of 0%, 30%, 50%, 70%, 90% volume)
#   6. scp -r /tmp/aec_measure/ laptop:~/
#   7. python3 aec_analyse.py ~/aec_measure/
#   8. systemctl start radiobox-wakeword.service
#      (sweep restores production mux on exit, but restart wake just in case)

set -euo pipefail

ALSA_CAPTURE_DEVICE="${ALSA_CAPTURE_DEVICE:-hw:CARD=Array}"
ALSA_PLAYBACK_DEVICE="${ALSA_PLAYBACK_DEVICE:-plug_tee}"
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

# Experiment mux: L = beamformed mic (pre-AEC, the baseline), R = fully
# processed output (post-AEC, what wake/ASR currently receive). Captures
# both ends of the AEC pipeline simultaneously so ERLE drops out as
# 20*log10(rms(L)/rms(R)) per window — no two-pass mux switching needed.
#
# CAVEAT: MUX_PROCESSED_MICS is inferred to be pre-AEC from XMOS naming
# convention. If L turns out to already be AEC'd in this firmware (i.e.
# rms(L) ≈ rms(R) even at high volume), fall back to MUX_MICS_W_GAIN[3]
# or a raw mic for the baseline.
set_experiment_mux() {
    "$XVF_HOST" AUDIO_MGR_OP_L 6 0 2>/dev/null  # MUX_PROCESSED_MICS (pre-AEC)
    "$XVF_HOST" AUDIO_MGR_OP_R 8 0 2>/dev/null  # MUX_USER_CHOSEN_CHANNELS (post-AEC)
}

cmd="${1:-help}"

case "$cmd" in
    gen)
        echo "Generating test signals in $OUT_DIR ..."

        # Speaker signal: 20s pink noise (broad spectrum, music-like).
        sox -n -r 48000 -c 2 -b 16 "$OUT_DIR/speaker_pink_20s.wav" \
            synth 20 pinknoise pinknoise
        echo "  speaker_pink_20s.wav  (20s stereo pink noise for plug_tee)"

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
        set_experiment_mux
        outfile="$OUT_DIR/${label}.wav"
        echo "Recording ${duration}s from $ALSA_CAPTURE_DEVICE → $outfile"
        echo "  L = MUX_PROCESSED_MICS    (pre-AEC beamform baseline)"
        echo "  R = MUX_USER_CHOSEN_CHANNELS (post-AEC, what wake/ASR get)"
        arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 \
            -d "$duration" "$outfile"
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

        # Switch to experiment mux: L=pre-AEC beamform, R=post-AEC processed.
        # Both ends of the AEC pipeline in one stereo recording.
        set_experiment_mux
        echo "=== AEC Measurement Sweep: $label ==="
        echo "Mux: L=MUX_PROCESSED_MICS (pre-AEC), R=MUX_USER_CHOSEN_CHANNELS (post-AEC)"
        echo "Speaker signal: $speaker_wav"
        echo "Duration per level: ${duration}s"
        echo ""

        # Silence baseline (no playback). Shows the noise floor on both
        # channels; should be near identical and quiet.
        echo "--- Baseline: silence (no playback) ---"
        outfile="$OUT_DIR/${label}_vol0.wav"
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

            outfile="$OUT_DIR/${label}_vol${vol}.wav"
            echo "  Recording (L=pre-AEC, R=post-AEC)..."
            arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 \
                -d "$duration" "$outfile" 2>/dev/null
            echo "  → $outfile"

            # Stop playback.
            kill "$play_pid" 2>/dev/null || true
            wait "$play_pid" 2>/dev/null || true
            sleep 0.5
        done

        # Restore production mux so wake word loop sees its normal output.
        ensure_production_mux

        echo ""
        echo "=== Sweep complete ==="
        echo "Files in: $OUT_DIR/"
        ls -la "$OUT_DIR/${label}_vol"* 2>/dev/null
        echo ""
        echo "Analyse with: python3 aec_analyse.py $OUT_DIR/ --label $label"
        ;;

    mux-experiment)
        set_experiment_mux
        echo "Experiment mux set: L=MUX_PROCESSED_MICS[6]:0 (pre-AEC), R=MUX_USER_CHOSEN_CHANNELS[8]:0 (post-AEC)"
        echo "Wake word loop should be stopped/paused while this mux is active."
        ;;

    help|*)
        cat <<'USAGE'
Usage: xvf_aec_measure.sh <command> [args...]

Commands:
  gen                          Generate test signals in /tmp/aec_measure/
  sweep <label> <duration>     Record at 0/30/50/70/90% volume (automated)
                                 Each recording: L=pre-AEC, R=post-AEC
  record <label> <duration>    Single recording with experiment mux
  mux-experiment               Switch mux to L=pre-AEC / R=post-AEC
  play <wav> [vol%]            Play a WAV through plug_tee
  vol <percent>                Set dongle output volume

Mux channels during the experiment:
  L = MUX_PROCESSED_MICS[6]:0       beamformed mic input (pre-AEC baseline)
  R = MUX_USER_CHOSEN_CHANNELS[8]:0 fully processed output (post-AEC,
                                    what wake word and ASR currently get)

Workflow:
  1. systemctl stop radiobox-wakeword.service  (frees the capture device)
  2. gen                   → creates speaker + phone test signals
  3. Copy phone_ref.wav to your phone
  4. Start phone playback near the mic
  5. sweep mytest 8        → records at each volume level
  6. scp results to laptop → python3 aec_analyse.py /tmp/aec_measure/
  7. systemctl start radiobox-wakeword.service

Environment:
  ALSA_CAPTURE_DEVICE   (default: hw:CARD=Array)
  ALSA_PLAYBACK_DEVICE  (default: plug_tee)
  DONGLE_CARD           (default: Dongle)
  AEC_MEASURE_DIR       (default: /tmp/aec_measure)
USAGE
        ;;
esac

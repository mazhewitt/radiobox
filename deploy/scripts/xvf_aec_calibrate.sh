#!/usr/bin/env bash
# xvf_aec_calibrate.sh — XVF3800 AEC calibration helper for the audio-tee change.
#
# Drives xvf_host to reconfigure the chip's output mux so the USB capture
# endpoint exposes internal AEC signals instead of the normal processed output.
# Run on the Pi as root (xvf_host needs USB control interface access).
#
# Usage:
#   sudo ./xvf_aec_calibrate.sh mux-ref      # L=AEC reference, R=raw mic 0
#   sudo ./xvf_aec_calibrate.sh mux-restore   # restore production mux
#   sudo ./xvf_aec_calibrate.sh show          # print current mux config
#   sudo ./xvf_aec_calibrate.sh gen-tone      # generate test WAVs in /tmp
#   sudo ./xvf_aec_calibrate.sh capture <sec> # arecord from XVF for <sec> seconds
#
# Mux category table (from libcommand_map.so on ua-io16-sqr firmware):
#   0  MUX_SILENCE              8  MUX_USER_CHOSEN_CHANNELS
#   1  MUX_RAW_MICS             9  MUX_ALL_USER_CHANNELS
#   2  MUX_UNPACKED_MICS       10  MUX_FAR_END_NATIVE
#   3  MUX_MICS_W_GAIN         11  MUX_DELAYED_MICS
#   4  MUX_FAR_END             12  MUX_FAR_END_W_GAIN
#   5  MUX_FAR_END_SYSDELAY
#   6  MUX_PROCESSED_MICS
#   7  MUX_AEC_RESIDUALS

set -euo pipefail

XVF_HOST="${XVF_HOST:-/usr/local/bin/xvf_host}"
ALSA_CAPTURE_DEVICE="${ALSA_CAPTURE_DEVICE:-hw:CARD=Array}"
ALSA_PLAYBACK_DEVICE="${ALSA_PLAYBACK_DEVICE:-plug_XVF3800}"

# Production mux defaults (read from the chip after a fresh deploy).
PROD_OP_L_CAT=8   # MUX_USER_CHOSEN_CHANNELS
PROD_OP_L_SRC=0
PROD_OP_R_CAT=7   # MUX_AEC_RESIDUALS
PROD_OP_R_SRC=3

# Calibration mux: L = AEC far-end reference, R = raw mic 0.
CAL_OP_L_CAT=4    # MUX_FAR_END
CAL_OP_L_SRC=0
CAL_OP_R_CAT=1    # MUX_RAW_MICS
CAL_OP_R_SRC=0

cmd="${1:-help}"

case "$cmd" in
  mux-ref)
    echo "Setting calibration mux: L=MUX_FAR_END[4]:0, R=MUX_RAW_MICS[1]:0"
    "$XVF_HOST" AUDIO_MGR_OP_L "$CAL_OP_L_CAT" "$CAL_OP_L_SRC"
    "$XVF_HOST" AUDIO_MGR_OP_R "$CAL_OP_R_CAT" "$CAL_OP_R_SRC"
    echo "Mux set. Capture from $ALSA_CAPTURE_DEVICE to get:"
    echo "  L channel = AEC reference (chip-internal far-end)"
    echo "  R channel = raw mic 0"
    ;;

  mux-restore)
    echo "Restoring production mux: L=MUX_USER_CHOSEN_CHANNELS[8]:0, R=MUX_AEC_RESIDUALS[7]:3"
    "$XVF_HOST" AUDIO_MGR_OP_L "$PROD_OP_L_CAT" "$PROD_OP_L_SRC"
    "$XVF_HOST" AUDIO_MGR_OP_R "$PROD_OP_R_CAT" "$PROD_OP_R_SRC"
    echo "Production mux restored."
    ;;

  show)
    "$XVF_HOST" AUDIO_MGR_OP_L
    "$XVF_HOST" AUDIO_MGR_OP_R
    ;;

  gen-tone)
    echo "Generating test signals in /tmp..."
    # Task 5.2: stereo L=1kHz, R=silence — for mono-downmix verification.
    sox -n -r 48000 -c 1 -b 16 /tmp/cal_1khz_mono.wav synth 2 sine 1000
    sox -n -r 48000 -c 1 -b 16 /tmp/cal_silence.wav synth 2 sine 0
    sox -M /tmp/cal_1khz_mono.wav /tmp/cal_silence.wav /tmp/cal_stereo_L1k_R0.wav
    rm -f /tmp/cal_1khz_mono.wav /tmp/cal_silence.wav
    echo "  /tmp/cal_stereo_L1k_R0.wav  (L=1kHz sine, R=silence, 2s)"

    # Task 5.3: 50 ms 1 kHz burst for cross-correlation.
    sox -n -r 48000 -c 2 -b 16 /tmp/cal_burst_50ms.wav synth 0.05 sine 1000 pad 0.5 1.5
    echo "  /tmp/cal_burst_50ms.wav     (stereo 50ms 1kHz burst at 0.5s, 2s total)"
    echo "Done."
    ;;

  capture)
    duration="${2:-5}"
    outfile="/tmp/cal_capture_$(date +%s).wav"
    echo "Capturing $duration seconds from $ALSA_CAPTURE_DEVICE → $outfile"
    arecord -D "$ALSA_CAPTURE_DEVICE" -f S16_LE -r 16000 -c 2 -d "$duration" "$outfile"
    echo "Captured: $outfile"
    echo "  L = whatever the current mux L channel is"
    echo "  R = whatever the current mux R channel is"
    ;;

  help|*)
    echo "Usage: $0 {mux-ref|mux-restore|show|gen-tone|capture <seconds>}"
    echo ""
    echo "  mux-ref      Set mux to expose AEC reference (L) + raw mic (R)"
    echo "  mux-restore  Restore production mux"
    echo "  show         Print current mux configuration"
    echo "  gen-tone     Generate test WAVs in /tmp"
    echo "  capture N    Record N seconds from XVF capture endpoint"
    ;;
esac

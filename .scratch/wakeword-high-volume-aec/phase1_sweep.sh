#!/usr/bin/env bash
# phase1_sweep.sh — Phase 1 AEC measurement matrix on the Pi.
#
# Runs four tests in sequence, all unattended:
#   1. Click alignment        — far-end click train, residual offset → SYS_DELAY/XVF_DELAY
#   2. ERLE sweep             — pink noise at 4 volumes, prod + raw mux → ERLE per volume
#   3. SNR test               — pink noise (far-end) + Chat 50 chirp (near-end) at vol 9 → chirp SNR
#   4. Wake-detection test    — pink noise (far-end) + Chat 50 wake WAV (near-end) at vol 9 → did wake fire?
#
# Run on the Pi as root (xvf_host + ALSA access).
# Outputs go to $OUT_DIR/ (default /tmp/phase1_sweep/); copy back to laptop for analysis.

set -euo pipefail

OUT_DIR="${PHASE1_DIR:-/tmp/phase1_sweep}"
CAPTURE_DEV="${CAPTURE_DEV:-hw:CARD=Array}"
FAR_END_DEV="${FAR_END_DEV:-plug_tee}"
NEAR_END_DEV="${NEAR_END_DEV:-plug_C50_play}"
XVF_HOST="${XVF_HOST:-/usr/local/bin/xvf_host}"
RESOLVER_URL="${RESOLVER_URL:-http://127.0.0.1:3000}"
WAKE_WAV="${WAKE_WAV:-/tmp/wake-play-radio4.wav}"

mkdir -p "$OUT_DIR"

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

set_volume() {
    local pct="$1"
    curl -s -X POST -H "Content-Type: application/json" \
        -d "{\"absolute_percent\": ${pct}}" \
        "${RESOLVER_URL}/volume/host" >/dev/null
}

prod_mux() {
    "$XVF_HOST" AUDIO_MGR_OP_L 8 0 >/dev/null  # MUX_USER_CHOSEN_CHANNELS
    "$XVF_HOST" AUDIO_MGR_OP_R 7 3 >/dev/null  # MUX_AEC_RESIDUALS
}

raw_mux() {
    "$XVF_HOST" AUDIO_MGR_OP_L 1 0 >/dev/null  # MUX_RAW_MICS
    "$XVF_HOST" AUDIO_MGR_OP_R 4 0 >/dev/null  # MUX_FAR_END
}

record() {
    local outfile="$1" duration="$2"
    arecord -D "$CAPTURE_DEV" -f S16_LE -r 16000 -c 2 -d "$duration" "$outfile" 2>/dev/null
}

cleanup() {
    pkill -f "aplay.*${FAR_END_DEV}" 2>/dev/null || true
    pkill -f "aplay.*${NEAR_END_DEV}" 2>/dev/null || true
    prod_mux
    set_volume 50
    # Restart wakeword container — we stopped it at start so we could
    # grab the XVF3800 exclusively for raw-mux mode switching.
    systemctl start radiobox-wakeword.service 2>/dev/null || true
    echo "Cleanup complete: mux=production, volume=50%, wakeword restarted."
}
trap cleanup EXIT

# Stop the wakeword container so we have exclusive access to the XVF3800
# capture device AND can switch its mux without disturbing live capture.
# Restarted by the cleanup trap on exit.
echo "Stopping radiobox-wakeword.service for the duration of the sweep..."
systemctl stop radiobox-wakeword.service
sleep 1

# ---------------------------------------------------------------------------
# Fixtures (generate fresh each run; deterministic)
# ---------------------------------------------------------------------------

PINK="$OUT_DIR/pink_20s.wav"
CLICKS="$OUT_DIR/click_train.wav"
CHIRP="$OUT_DIR/chirp_burst.wav"

echo "=== Generating fixtures ==="
sox -n -r 48000 -c 2 -b 16 "$PINK" synth 20 pinknoise pinknoise vol -6 dB
# 10 clicks, 200 ms apart, each ~1 ms wide. Use a 1 ms square pulse padded with silence.
{
    sox -n -r 48000 -c 2 -b 16 "$OUT_DIR/_click.wav" synth 0.001 square 1000 vol -3 dB pad 0 0.199
} >/dev/null
sox "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" \
    "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" "$OUT_DIR/_click.wav" \
    "$CLICKS"
rm -f "$OUT_DIR/_click.wav"
# Chirp burst (near-end): 200 ms 2.5 kHz tone, 800 ms silence, looped to ~10 s.
{
    sox -n -r 48000 -c 2 -b 16 "$OUT_DIR/_chirp.wav" synth 0.2 sine 2500 vol -6 dB pad 0 0.8
} >/dev/null
sox "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" \
    "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" "$OUT_DIR/_chirp.wav" \
    "$CHIRP"
rm -f "$OUT_DIR/_chirp.wav"
echo "  pink_20s.wav, click_train.wav (10 clicks @ 200 ms), chirp_burst.wav (10 bursts)"

# ---------------------------------------------------------------------------
# Test 1: click alignment (volume 7 / 70%)
# ---------------------------------------------------------------------------

echo ""
echo "=== Test 1: click alignment (volume 70%) ==="
prod_mux
set_volume 70
sleep 0.3
aplay -D "$FAR_END_DEV" "$CLICKS" &>/dev/null &
APLAY_PID=$!
sleep 0.2  # let first click leave the speaker
record "$OUT_DIR/clicks_vol70_prod.wav" 3
wait "$APLAY_PID" 2>/dev/null || true
echo "  → $OUT_DIR/clicks_vol70_prod.wav (look at R channel for click offsets)"

# ---------------------------------------------------------------------------
# Test 2: ERLE sweep (vol 30/50/70/90, pink noise far-end, no near-end)
# ---------------------------------------------------------------------------

echo ""
echo "=== Test 2: ERLE sweep ==="
for VOL in 30 50 70 90; do
    echo ""
    echo "  --- volume ${VOL}% ---"
    set_volume "$VOL"
    sleep 0.3

    prod_mux
    aplay -D "$FAR_END_DEV" "$PINK" &>/dev/null &
    APLAY_PID=$!
    sleep 0.5  # let AEC adapt
    record "$OUT_DIR/erle_vol${VOL}_prod.wav" 8
    raw_mux
    sleep 0.2
    record "$OUT_DIR/erle_vol${VOL}_raw.wav" 8
    prod_mux
    kill "$APLAY_PID" 2>/dev/null || true
    wait "$APLAY_PID" 2>/dev/null || true
    sleep 0.3
    echo "    → erle_vol${VOL}_prod.wav, erle_vol${VOL}_raw.wav"
done

# ---------------------------------------------------------------------------
# Test 3: SNR (vol 90, pink far-end + chirp near-end from Chat 50)
# ---------------------------------------------------------------------------

echo ""
echo "=== Test 3: SNR — pink far-end + Chat 50 chirp near-end (volume 90%) ==="
set_volume 90
sleep 0.3
prod_mux
aplay -D "$FAR_END_DEV" "$PINK" &>/dev/null &
FAR_PID=$!
sleep 0.3
aplay -D "$NEAR_END_DEV" "$CHIRP" &>/dev/null &
NEAR_PID=$!
sleep 0.5
record "$OUT_DIR/snr_vol90_prod.wav" 8
kill "$FAR_PID" "$NEAR_PID" 2>/dev/null || true
wait "$FAR_PID" "$NEAR_PID" 2>/dev/null || true
echo "  → snr_vol90_prod.wav (R channel = residual + chirp leakage from C50)"

# ---------------------------------------------------------------------------
# Test 4: wake detection (vol 90, pink far-end + wake WAV near-end from Chat 50)
# ---------------------------------------------------------------------------

if [ -f "$WAKE_WAV" ]; then
    echo ""
    echo "=== Test 4: wake detection — pink far-end + Chat 50 wake WAV (volume 90%) ==="
    # Tests 1-3 used raw-mux mode and exclusive chip access; restore
    # production mux and restart the wakeword container before this test.
    prod_mux
    echo "  Starting radiobox-wakeword.service..."
    systemctl start radiobox-wakeword.service
    sleep 8  # let the wakeword loop reach steady state + AEC adapt

    set_volume 90
    sleep 0.3

    # Mark journal so we can grep the right window.
    logger -t phase1_sweep "WAKE_TEST_BEGIN vol=90"

    aplay -D "$FAR_END_DEV" "$PINK" &>/dev/null &
    FAR_PID=$!
    sleep 1.0  # let speaker reach steady-state pink
    aplay -D "$NEAR_END_DEV" "$WAKE_WAV"  # foreground — finishes when WAV ends
    sleep 3.0  # let wakeword + dispatch settle

    logger -t phase1_sweep "WAKE_TEST_END vol=90"

    kill "$FAR_PID" 2>/dev/null || true
    wait "$FAR_PID" 2>/dev/null || true

    echo "  Wake test journal:"
    journalctl -u radiobox-wakeword.service --since '20 seconds ago' \
        | grep -E 'wake detected|dispatch|aec.residual' | tail -10
else
    echo ""
    echo "=== Test 4: SKIPPED (wake WAV not at $WAKE_WAV) ==="
fi

echo ""
echo "=== Sweep complete ==="
ls -la "$OUT_DIR"/*.wav
echo ""
echo "Copy back: scp -r mazhewitt@radiobox-pi:$OUT_DIR ~/"
echo "Analyse:   python3 deploy/scripts/aec_analyse.py $OUT_DIR --label erle"

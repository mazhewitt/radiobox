#!/usr/bin/env bash
# Bake canned phrase WAVs from sounds/canned/manifest.toml using the same
# Piper image stage that ships at runtime (tts/Containerfile). Output WAVs
# land in sounds/canned/<phrase_id>.wav and are committed alongside the
# manifest, so reviewers can audition them as binary diffs.
#
# Re-running with the same manifest produces byte-identical output (Piper
# synthesis is deterministic given fixed model + text + sampling flags).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CANNED_DIR="$REPO_ROOT/sounds/canned"
MANIFEST="$CANNED_DIR/manifest.toml"
IMAGE_TAG="${RADIOBOX_BAKE_IMAGE:-radiobox-canned-bake:latest}"
PIPER_MODEL="/piper/en_GB-northern_english_male-medium.onnx"

command -v podman >/dev/null 2>&1 || {
  echo "error: podman is required for make canned" >&2
  exit 2
}
[[ -f "$MANIFEST" ]] || {
  echo "error: manifest missing at $MANIFEST" >&2
  exit 2
}

echo "[bake-canned] building $IMAGE_TAG (cache reuse where possible)"
podman build -t "$IMAGE_TAG" -f "$REPO_ROOT/tts/Containerfile" "$REPO_ROOT/tts"

PHRASES_TSV="$(mktemp -t radiobox-bake-canned.XXXXXX)"
trap 'rm -f "$PHRASES_TSV"' EXIT

# `[cues]` holds non-speech assets (e.g. the pre-capture boop tone) that
# are produced by dedicated generators under scripts/gen-*.py. Piper-rendering
# them from text would overwrite the committed tone WAVs with TTS output.
python3 - "$MANIFEST" > "$PHRASES_TSV" <<'PY'
import sys, tomllib
SKIP_SECTIONS = {"cues"}
with open(sys.argv[1], "rb") as f:
    data = tomllib.load(f)
for section, entries in data.items():
    if not isinstance(entries, dict):
        continue
    if section in SKIP_SECTIONS:
        print(f"[bake-canned] skipping non-Piper section [{section}]", file=sys.stderr)
        continue
    for phrase_id, phrase_text in entries.items():
        print(f"{phrase_id}\t{phrase_text}")
PY

count=0
while IFS=$'\t' read -r id text; do
    [[ -z "$id" ]] && continue
    out="$CANNED_DIR/$id.wav"
    tmp="$CANNED_DIR/.tmp.$id.wav"
    echo "[bake-canned] $id -> $(basename "$out")"
    # Piper reads phrase text from stdin and writes WAV to /tmp inside the
    # container; we cat the file back out so the host gets the bytes without
    # needing a bind-mount (avoids macOS/Linux uid-mapping headaches).
    printf '%s\n' "$text" \
      | podman run --rm -i --entrypoint sh "$IMAGE_TAG" -c \
          "piper --model $PIPER_MODEL --output_file /tmp/canned.wav \
           --noise_scale 0 --noise_w 0 --length_scale 1.0 \
           >/dev/null && cat /tmp/canned.wav" \
      > "$tmp"

    python3 - "$tmp" <<'PY'
import struct, sys
path = sys.argv[1]
with open(path, "rb") as f:
    header = f.read(44)
if len(header) < 44 or header[:4] != b"RIFF" or header[8:12] != b"WAVE":
    sys.exit(f"{path}: not a RIFF/WAVE file")
fmt_tag, channels, sr, byte_rate, block_align, bits = struct.unpack_from("<HHIIHH", header, 20)
if fmt_tag != 1:
    sys.exit(f"{path}: not PCM (fmt_tag={fmt_tag})")
if bits != 16:
    sys.exit(f"{path}: not 16-bit (bits={bits})")
PY

    mv "$tmp" "$out"
    count=$((count + 1))
done < "$PHRASES_TSV"

echo "[bake-canned] done; baked $count phrase(s) into $CANNED_DIR"

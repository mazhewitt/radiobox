# router_race — utility-domains-spike § 4

Standalone Rust binary that races a Moonshine Base + regex-grammar branch against
the existing Ollama Gemma chat-completion path on the same WAV. Records both
timings and which branch reached a valid `tool_call` first. Throwaway — removed
at archive time if the spike's recommendation is "abandon".

See `openspec/changes/utility-domains-spike/proposal.md` and `design.md` for the
larger context.

## Reproducibility — Mac Studio install (task 3.1)

Run from the dev laptop via SSH; the spike measures the deployed shape ("STT
next to Ollama"), not the laptop's faster-but-not-shipped path.

```sh
# On Mac Studio (per `reference_mac_studio` memory: MazdasMacStudio / 192.168.1.117).
ssh mazda@MazdasMacStudio.local

# Stage assets under the gitignored cache dir.
mkdir -p ~/.cache/radiobox/moonshine-base
cd ~/.cache/radiobox/moonshine-base

# Install the upstream useful_moonshine_onnx package.
# (uv recommended; pip3 also works.)
uv venv .venv
source .venv/bin/activate
uv pip install useful-moonshine-onnx onnxruntime

# The package downloads weights on first run; pin them under this dir by
# pre-fetching once:
python3 - <<'PY'
from useful_moonshine_onnx import transcribe
# Warm + pre-fetch by transcribing a tiny clip.
print(transcribe("../../../projects/Radiobox/sounds/play-radio-4.wav", model="moonshine/base"))
PY
```

The race binary shells out to `python3 -m useful_moonshine_onnx <wav>` by default;
override via `--moonshine-cli` and `--moonshine-args` if your invocation shape
differs (for instance, a wrapper script or a different module name).

## Run a single WAV

```sh
cd crates/radiobox-voice/spike/router_race
cargo run --release -- --wav ../../../../sounds/play-radio-4.wav --verbose
```

## Run the whole corpus (audio + utility) — task 4.6

```sh
cd crates/radiobox-voice/spike/router_race

# Audio corpus.
cargo run --release -- \
    --manifest ../../../../sounds/manifest.toml \
    --output ../../results/race-audio-mac-studio-$(date +%Y%m%dT%H%M%SZ).json \
    --verbose

# Utility corpus (only after sounds/manifest-utility.toml WAVs are recorded).
cargo run --release -- \
    --manifest ../../../../sounds/manifest-utility.toml \
    --output ../../results/race-utility-mac-studio-$(date +%Y%m%dT%H%M%SZ).json \
    --verbose
```

## Output

JSON document with one row per fixture:

```jsonc
{
    "fixture": "play-radio-4.wav",
    "expected_tool": "play_live_radio",
    "domain": "audio",
    "moonshine_transcript": "Play Radio 4",
    "moonshine_grammar_match": { "tool_name": "play_live_radio", "args": {...}, "matched_pattern": "live_station" },
    "moonshine_ms": 412,
    "moonshine_correct": true,
    "gemma_tool": "play_live_radio",
    "gemma_args": {...},
    "gemma_ms": 1843,
    "gemma_correct": true,
    "winner": "moonshine"
}
```

Top-level summary computes `closed_set_router_savings_ms` (median Gemma-minus-
Moonshine time on fixtures where Moonshine was correct) and
`audio_long_tail_overhead_ms` (median Moonshine wall-clock on fixtures where
the grammar missed and Gemma was the right answer anyway).

## Cleanup posture (per tasks.md § 6)

- This entire directory (`crates/radiobox-voice/spike/router_race/`) is removed
  at archive time if the spike's recommendation is "abandon". The workspace
  member entry in the root `Cargo.toml` is removed alongside it.
- Moonshine model weights live under `~/.cache/radiobox/moonshine-base/` —
  gitignored and never copied into any container build context.
- This binary does NOT modify `crates/radiobox-voice/src/lib.rs` `intent()`
  or any other production path. `cargo run -p router-race` is the only entry
  point.

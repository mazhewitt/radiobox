# "hey Jarvis stop" Bug Analysis

## Symptom
Saying "hey Jarvis stop" while radio/podcast is playing does not stop playback. The orchestrator returns `HTTP 500` with `tool:null` — the LLM never resolves "stop" to a `playback_control` tool call.

## Root Cause (Two Issues)

### Issue 1: Audio Bleed (Fixed ✓)
**File**: `satellite/src/wakeword.py` (line ~228)

The wakeword's 4000ms capture window included **pre-roll** audio (BBC radio playing through speakers) mixed with the user's voice. The LLM received noisy audio and couldn't transcribe "stop".

**Fix**: Excluded pre-roll from the dispatch payload. Capture starts fresh after wake-word detection, not before it.

```python
# Before (broken):
captured: list[np.ndarray] = list(pre_roll)  # includes BBC bleed
for _ in range(capture_frames):
    ...

# After (fixed):
captured: list[np.ndarray] = []  # starts fresh after detection
for _ in range(capture_frames):
    ...
```

**Status**: Deployed to UTM (image `localhost/radiobox-wakeword:v1.0.0-20260430`)

### Issue 2: System Prompt Missing `playback_control` Guidance (Fixed ✓)
**File**: `crates/radiobox-voice/src/lib.rs` (line 22)

The system prompt sent to the LLM (Gemma 4 E4B) never mentioned `playback_control`. The LLM only saw it in the tool schema but had no guidance about when to use it. This caused inconsistent behavior — sometimes "stop" mapped correctly, sometimes it didn't.

**Fix**: Added explicit guidance to the system prompt:

```
- Use `playback_control` for any utterance that is purely a playback command:
  'stop', 'pause', 'resume', 'louder', 'quieter', 'turn it up', 'turn it down',
  'next', 'previous', 'skip'. Set `action` to the matching enum value.
```

**Status**: Built into orchestrator image `localhost/radiobox-orchestrator:v1.0.0-20260430`. The quadlet at `/etc/containers/systemd/radiobox-orchestrator.container` has been updated to use this image.

## Verification

| Layer | Test | Result |
|-------|------|--------|
| Voice text test | `cargo test -p radiobox-voice -- text_playback_control_stop` | ✓ Passes (Ollama resolves "stop" → `PlaybackAction::Stop`) |
| MCP contract test | `cargo test -p radiobox-orchestrator --test mcp_resolver_contract` | ✓ Passes (orchestrator relays stop → `POST /stop` to resolver) |
| UTM fixture test | `make test-utm` | ✓ Passes (6/6 fixtures including podcast play/stop) |
| Live voice test | User says "hey Jarvis stop" with radio playing | ⚠️ Needs re-test with new orchestrator image |

## Files Changed

| File | Change |
|------|--------|
| `satellite/src/wakeword.py` | Exclude pre-roll from dispatch (audio bleed fix) |
| `crates/radiobox-voice/src/lib.rs` | Add `playback_control` guidance to system prompt |
| `crates/radiobox-voice/tests/live_ollama.rs` | Added `text_playback_control_stop` test |
| `crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs` | Added stop relay test |
| `/etc/containers/systemd/radiobox-orchestrator.container` (UTM) | Updated image tag to `v1.0.0-20260430` |

## Next Step
Test "hey Jarvis stop" with radio playing on UTM. Both fixes are deployed:
- Wakeword: `localhost/radiobox-wakeword:v1.0.0-20260430` (no pre-roll bleed)
- Orchestrator: `localhost/radiobox-orchestrator:v1.0.0-20260430` (system prompt fix)
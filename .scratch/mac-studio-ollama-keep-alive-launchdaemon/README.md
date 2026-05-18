# Mac Studio Ollama needs OLLAMA_KEEP_ALIVE=24h in its LaunchDaemon env

Status: needs-triage
Reported: 2026-05-18
Reporter: mazda (deferred from `tighten-voice-turn-latency-budget` scope as a "cleaner long-term" option B)

## What

The orchestrator's `radiobox_voice::ollama::chat` now sends per-request
`keep_alive: "24h"` on the body and Ollama's native `/api/chat`
endpoint honours it, so model residency is fine for ALL traffic from
the Pi orchestrator. **However**, other Ollama clients (e.g. anything
on the Mac Studio host that doesn't set the body field, a future
diagnostic curl, a swapped-in client library) would still get the
server's 5-minute default residency.

Setting `OLLAMA_KEEP_ALIVE=24h` on the Ollama process environment makes
24-hour residency the **host-wide default**, eliminating the per-client
discipline requirement.

Out of scope for `tighten-voice-turn-latency-budget` because it
couples to Mac Studio host config rather than orchestrator code; the
per-request body field is sufficient for the kitchen-Pi use case.

## Fix sketch

The Mac Studio Ollama is currently launched as a **GUI app**, not a
LaunchDaemon — see memory
`project_followup_ollama_macstudio_autostart` which tracks a separate
gap (Ollama doesn't auto-start after reboot). The clean solution to
**both** issues is the same LaunchDaemon:

1. Author `/Library/LaunchDaemons/com.aduki.radiobox.ollama.plist`
   mirroring `macstudio_asr_server`'s LaunchDaemon shape.
2. Set `EnvironmentVariables` with `OLLAMA_KEEP_ALIVE=24h` (and
   `OLLAMA_HOST=0.0.0.0:11434` if not already bound externally).
3. `launchctl load -w` it; uninstall the GUI Ollama autostart.

Then `make bootstrap-macstudio` should also ensure this LaunchDaemon
is in place — mirror what we did for the ASR server.

## Impact

- Closes the "model can evict if some new client doesn't body-pass
  `keep_alive`" failure mode.
- Closes `project_followup_ollama_macstudio_autostart` (Ollama
  auto-starts after Mac Studio reboot).

## Cross-references

- Memory: `project_ollama_openai_compat_keep_alive` (superseded;
  historical context).
- Memory: `project_ollama_hybrid_think` (new policy — body
  `keep_alive` is the current source of truth on the orchestrator
  side).
- Memory: `project_followup_ollama_macstudio_autostart` (the same
  LaunchDaemon would close this too).

# Ollama keep_alive: the 3-min /api/generate ping loop is a fragile workaround

Status: resolved
Resolved: 2026-05-18 — fixed by `openspec/changes/tighten-voice-turn-latency-budget/` (slice 2). `radiobox_voice::ollama::chat` now targets the native `/api/chat` endpoint, which honours the body `keep_alive` field. `refresh_keep_alive` deleted; the 3-min ping-loop spawn in `server.rs:355-370` replaced with a single fire-and-forget `ollama::warmup` at startup. Native-endpoint switch also unlocked the per-call-site `think: bool` toggle (hybrid reasoning policy — see memory `project_ollama_hybrid_think`).
Reported: 2026-05-18
Reporter: mazda (surfaced while triaging /listen audio-path-removal validation)

## What

`radiobox_voice::ollama::chat` (the intent tool-call path) targets Ollama's
OpenAI-compat endpoint `/v1/chat/completions` because that's the only one
that accepts `input_audio` content parts — which, post
`remove-voice-intent-audio-path`, we no longer use. The OpenAI-compat
handler **silently ignores** the body's `keep_alive` field and applies
Ollama's server-side default (5 minutes). See memory
[`project_ollama_openai_compat_keep_alive`](../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_ollama_openai_compat_keep_alive.md).

To stop the model from evicting between voice turns, the orchestrator runs
a background task that pings `/api/generate` (which DOES honor
`keep_alive: "24h"`) with `prompt: ""` every **180 seconds** — see
[crates/radiobox-orchestrator/src/server.rs:355-370](../../crates/radiobox-orchestrator/src/server.rs#L355-L370).
Interval tightened from 4 min → 3 min on 2026-05-15 after a 28 s cold-reload
was observed mid-voice-test.

## Why it's not very good

- **Fragile timing window.** The 3-min interval is two minutes inside the
  5-min server default — any clock skew, GC pause, network hiccup, or
  paused tokio scheduler narrows the safety margin. The 28 s cold reload
  that prompted the 4→3 min tightening shows the margin matters.
- **Background HTTP traffic in steady state.** 20 ping requests per hour
  per host, even when no one is talking to Jarvis.
- **Couples model residency to orchestrator uptime.** A `radiobox-orchestrator`
  restart resets the residency window — the operator could trip a
  cold-reload by deploying mid-session even though Ollama itself was
  running fine.
- **Doesn't survive Ollama restarts.** If Ollama restarts (e.g. Mac Studio
  reboot), the model is unloaded and the first user turn pays the cold cost
  until the next 3-min tick re-primes — even worse if the tick happens to
  fire just before the turn.
- **Now that voice intent is text-only post `remove-voice-intent-audio-path`,
  we no longer NEED `/v1/chat/completions`.** The native `/api/chat`
  endpoint honors body `keep_alive` and supports tool-call response shape
  (see `chat_text` / `pick_skill` which already use it). The historical
  reason for `/v1/chat/completions` was `input_audio`. That reason is
  gone.

## Worth exploring (do not commit to one in this issue — triage first)

1. **Switch `ollama::chat` to native `/api/chat`.** Lowest-risk: the
   endpoint already exists, already accepts `keep_alive` in the body, and
   we already use it for `chat_text` and `pick_skill`. Need to verify
   tool-call response shape (`tool_calls` field) and that `reasoning_effort`
   / `tool_choice` semantics carry over. If yes, the 3-min ping loop is
   redundant.
2. **Use Ollama's `OLLAMA_KEEP_ALIVE` server env var.** Setting
   `OLLAMA_KEEP_ALIVE=24h` (or `-1` for forever) at Ollama daemon start
   removes the need for any per-request value. Requires changes on the
   Mac Studio Ollama LaunchDaemon side (and to UTM's dev startup). The
   downside: every model on Mac Studio gets the long residency, not just
   `gemma4:e4b-nvfp4`.
3. **Demand-only refresh.** Remove the periodic ping; instead, time the
   inter-turn gap and call `refresh_keep_alive` lazily before any turn
   that's been quiet for >4 min. Avoids steady-state traffic but adds a
   timing-sensitive branch on the hot path.
4. **Patch upstream Ollama** to honor body `keep_alive` on the OpenAI-compat
   handler. Long-tail; only worth raising if (1) and (2) both don't pan
   out.

## Affected surface

- [crates/radiobox-voice/src/ollama.rs](../../crates/radiobox-voice/src/ollama.rs) — `chat`, `refresh_keep_alive`, `chat_text`, `pick_skill`, `warmup`.
- [crates/radiobox-orchestrator/src/server.rs:355-370](../../crates/radiobox-orchestrator/src/server.rs#L355-L370) — the 3-min ping loop.
- [deploy/ansible/roles/macstudio_ollama_server/](../../deploy/ansible/roles/macstudio_ollama_server/) — if option (2) goes this way, the LaunchDaemon plist becomes the seat for `OLLAMA_KEEP_ALIVE`.

## Out of scope

- Mac Studio Ollama LaunchDaemon-autostart (parallel gap, separate issue —
  see memory [`project_followup_ollama_macstudio_autostart`](../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_ollama_macstudio_autostart.md)).
- Replacing Ollama with a different runtime.

## Related

- `openspec/changes/remove-voice-intent-audio-path/` — removed `input_audio`,
  which was the original reason `/v1/chat/completions` was the chosen
  endpoint for the intent path. That decision can now be revisited.
- Memory `project_ollama_openai_compat_keep_alive` (the workaround note).
- Memory `project_followup_ollama_macstudio_autostart` (sibling concern).

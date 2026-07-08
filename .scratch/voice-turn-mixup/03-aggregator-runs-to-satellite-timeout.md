# Bug: aggregator LLM call can run to the satellite's 30 s timeout → silent failure

Status: ready-for-agent
Priority: high
Reported: 2026-07-08
Reporter: mazda (prod incident, turn `2aae3544-6089-4327-bd6f-1ef1101ba352`)

## Symptom

"Set volume 7" (follow-up) fell through to the aggregator (see issue 01).
The aggregator-scope call to `gemma4:e4b-nvfp4` ran for **29.5 s and
failed**. The satellite's HTTP read timeout on `/listen` is 30.0 s, so it
gave up at almost exactly the same moment. Result: no volume change, no
spoken error, nothing — the command was silently swallowed. From the
kitchen this is indistinguishable from the box being deaf.

## Evidence (Loki, 2026-07-08 05:12:50–05:13:20 UTC)

```
orch      span voice.intent scope=aggregator model=gemma4:e4b-nvfp4
            dur_ms=29535 ok=false
orch      span orch.recv dur_ms=30028 ok=false
wakeword  WARNING dispatch to http://127.0.0.1:8080/listen failed:
            Read timed out. (read timeout=30.0)
satellite span wake.dispatch dur_ms=30031
```

Corroboration that Ollama itself was occupied the whole time: the 2-minute
warmup due at 05:13:01 only logged "Ollama warmup complete" at
05:13:20.299 — 77 ms after the aggregator span closed. The Mac Studio
Ollama was serialised behind one runaway generation. (Scoped intent calls
in the same session took 0.9–1.3 s, so this is the known
gemma-nvfp4/session-state runaway, not steady-state latency — see memory:
ollama-kv-cache-session-nondeterminism.)

## Root cause

The orchestrator puts no deadline of its own on the aggregator intent
call (scoped calls evidently finish fast; the aggregator's bigger prompt +
nvfp4 misbehaviour can generate for tens of seconds). The only effective
timeout in the chain is the *satellite's* 30 s read timeout, which fires
after the user-audible window has long passed and produces no feedback at
all — the orchestrator's eventual error response goes to a closed socket.

## Recommended fix

- Wrap the aggregator (and scoped) intent LLM calls in an
  orchestrator-side deadline well inside the satellite's 30 s — of the
  order of 8–12 s (p95 for healthy calls is ~1.5 s, so this only fires on
  runaways).
- On deadline: abort the Ollama request, speak a canned/Piper apology
  ("sorry, that took too long — try again") through the existing
  confirmation seam, and close the turn cleanly (follow-up window
  behaviour decided explicitly).
- Keep the invariant satellite_read_timeout > orchestrator_deadline +
  TTS-dispatch headroom; consider asserting/deriving it from config rather
  than two magic numbers (30.0 in `satellite/src/wakeword.py`, new value
  in orchestrator config).
- Optional hardening, separate task: `keep_alive`/reset mitigation for the
  runaway-generation mode itself (memory notes `keep_alive:0` flush as the
  known workaround family).

## Test surface (TDD)

- Failing test first: orchestrator test with a stub Ollama that stalls
  (never responds / responds after the deadline) → assert `/listen`
  returns within the deadline budget and a spoken error is dispatched
  (stub Piper/satellite records the call), rather than hanging 30 s.
- Keep green: fast stub Ollama → normal routing unaffected.
- Span assertion: `voice.intent` gets `ok:false` with a
  `timeout`/`deadline` attr so Loki can distinguish deadline-fires from
  other LLM failures.
- `make test-local`, then `make test-all`.

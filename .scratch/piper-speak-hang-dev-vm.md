# Bug: Piper `/speak` hangs on the dev VM (while `/health` is 200)

Status: SUPERSEDED (2026-08-01) by `.scratch/vm-piper-speak-hang/` — the same
failure, re-observed 2026-07-26/27 and now characterised as intermittent
(~1-in-3 on back-to-back long text) rather than a permanent wedge. The
"likely cleared by full-stack redeploy" note below was wrong: it was not
cleared, it was just not reproduced by a single smoke. Triage and diagnosis
plan live in the newer issue; keep this file for the 2026-07-12 evidence.
Reported: 2026-07-08
Reporter: mazda (observed while live-verifying timer-improvements issue 01)

## Symptom

On `radiobox-vm`, the Piper container answers `GET /health` 200 (deploy
health check reports "Piper: healthy") but `POST /speak` hangs indefinitely —
the orchestrator's TTS call times out at `tts_timeout_secs` (10 s) with
`{"kind":"tts_unreachable","message":"TTS service unreachable at
http://127.0.0.1:8091"}`.

Reproduced directly from inside the orchestrator container's netns:

```
# /health — instant 200
curl http://127.0.0.1:8091/health            → HTTP 200

# /speak — hangs, no bytes
curl -X POST http://127.0.0.1:8091/speak \
  -d '{"text":"test"}'                        → HTTP 000 after 8–12 s
```

Persists across `sudo systemctl restart radiobox-piper` (re-tested at 12 s
timeout, still HTTP 000) — so it is NOT a post-deploy warmup transient.

## Impact

Every Piper-rendered utterance on the dev VM is dead: weather/maths/waste
prose, `query_timer`, unusual-duration timer acks, error phrases
("I didn't catch that"), and follow-up clarification prompts. Canned-WAV acks
(dispatched satellite-side via `/play-canned`, bypassing Piper) are
unaffected — which is why timer-improvements issue 01's canned path verified
fine while its Piper-fallback path could not.

Very likely also the reason `make test-all`'s `follow-up-clarify-e2e.sh`
"class 3" leg fails (spoken prompts / ASR round-trips depend on Piper output).

## Hypothesis

Classic "synthesis succeeds, playback blocks" shape: `/health` doesn't touch
the audio sink but `/speak` synthesizes AND plays through PipeWire, so a
wedged PipeWire graph / missing sink hangs `/speak` while `/health` stays
green. Echoes the Pi's two-PipeWire-daemon XVF spin-loop
(memory: `pi-pipewire-xvf-reenumeration-spinloop`) — check for a duplicate /
stuck PipeWire on the VM and whether Piper's pw-play transport has a live
sink.

## Not caused by

The timer-improvements issue 01 change (deployed 2026-07-08) touches no TTS /
Piper / PipeWire wiring; `RADIOBOX_TTS_URL` is unchanged. This fault is
independent and pre-dates that deploy's code.

## Next step

Run `diagnose` against the VM Piper + PipeWire: inspect `radiobox-piper` logs
during a `/speak`, check `pw-cli`/`wpctl status` in the piper (and pipewire)
container for a live playback sink, and whether more than one PipeWire daemon
is contending for it.

## Comments

**2026-07-12 — likely cleared by redeploy; re-verify before diagnosing.**
After `make deploy-vm` (fresh containers) the full `make test-all` passed
INCLUDING the follow-up clarify real-Gemma e2e class-3 leg — the exact
Piper-spoken path this issue blocked ("class 3 played
station_id=bbc_radio_fourfm"). So the wedge either clears on container
restart (consistent with the wedged-PipeWire-graph hypothesis — restart of
`radiobox-piper` alone did NOT fix it on 07-08, but the full-stack redeploy
also restarts the pipewire container) or the fault is intermittent. Next
person: `curl -X POST http://127.0.0.1:8091/speak -d '{"text":"test"}'`
from the VM before burning diagnosis time. If it recurs, the restart-scope
observation (piper-alone insufficient, pipewire+piper sufficient) narrows
the wedge to the PipeWire container side.

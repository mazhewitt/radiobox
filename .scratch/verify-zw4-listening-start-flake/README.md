# ZW4 verify probe (orchestrator POST /listening/start) flakes during `make test-utm`

Status: needs-triage
Reported: 2026-05-19
Reporter: mazda + Claude (surfaced during `spotify-reliability-followups` group 5.1 `make test-all`)

## Symptom

`deploy/satellite/verify.sh` probe ZW4 (`orchestrator_listening_start_ready`) failed once during a fresh `make test-utm` run with:

```
Traceback (most recent call last):
  File "<string>", line 6, in <module>
    assert isinstance(payload.get("state"), str)
           ~~~~~~~~~~^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError
FAIL Probe ZW4: orchestrator POST /listening/start is unavailable or returned the wrong payload
```

Re-running the same probe in isolation against the same UTM minutes later returned the expected envelope:

```
$ ssh mazdahewitt@192.168.64.5 'curl -fsS --max-time 5 -X POST http://127.0.0.1:8080/listening/start'
{"ok":true,"tool":"listening_start","result":{"listen_token":5,"paused":false,"state":"idle","title":null},"error":null}
```

## Root-cause hypothesis (untested)

`post_listening_start` in `crates/radiobox-orchestrator/src/http.rs` returns three different envelope shapes depending on orchestrator state:

1. **Chime active** (line ~1154): `{paused: false, chime_ducked: true}` — no `state` field
2. **Spotify-owned playback** (line ~1197): `{paused, source: "spotify", listen_token}` — no `state` field
3. **Default (BBC / idle)** (line ~1211): `{paused, state, title, listen_token}` — has `state` field

ZW4 only asserts the default shape. During a full verify.sh run, an earlier probe (Piper /speak smoke at Z7 fires audio; the wakeword-fixture probe rotates services) may leave the chime briefly active or the provider in an unexpected state, so `/listening/start` returns shape 1 or 2 and the probe trips.

This is an asymmetry: the orchestrator's response is semantically correct (it's truthfully reporting what happened), but the verify probe is too strict about shape.

## Triage notes

- Not a regression from `spotify-reliability-followups` — that change touches the Spotify play path, the bootstrap binary, and the aggregator-init stub client. It does NOT touch `/listening/start`, the chime path, `current_provider` initialisation, or any of the three envelope branches.
- This probe likely flaked already and we just hadn't hit it; the chime/playback timing during verify.sh is sensitive to whatever ran in the immediately-prior probes.
- Two reasonable fixes:
  - **(a)** Loosen the probe: accept any of the three envelope shapes by asserting `isinstance(payload.get("paused"), bool)` only, dropping the `state` assertion (or making it conditional on `chime_ducked`/`source` not being present). Smallest change.
  - **(b)** Pre-condition the probe: before the ZW4 curl, explicitly settle the orchestrator to a clean state (POST `/listening/cancel` with no token, sleep ~500 ms, then probe). More robust but more verify.sh code.
- Option (a) is the cheaper landing — the probe's intent is "the endpoint is reachable and returns a sensible response", not "this exact field shape is mandatory".

## Acceptance

- `make test-utm` runs ZW4 ten times in a row without failure on a freshly-deployed UTM with no chime/Spotify state pollution.
- Probe still catches the actual failure modes it's designed to: orchestrator unreachable, malformed JSON, missing `paused` field.

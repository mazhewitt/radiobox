# Lima from-scratch verify: Probe ZW4 (/listening/start) fails on the null-audio guest

Status: resolved (re-triaged 2026-07-21) — already fixed by commit e8c7a41 (2026-07-07): verify.sh `orchestrator_listening_start_ready` now accepts state/zone/chime_ducked/spotify envelopes (the suggested fix 1, broadened), and the commit identified the real root cause (null-audio host's effective zone is living_room → zone branch, not Spotify). Closeable — archive this directory.

## Symptom

`make test-from-scratch-deployment` (disposable Lima VM, null audio) fails its
verify stage on exactly one probe:

```
FAIL Probe ZW4: orchestrator POST /listening/start is unavailable or returned the wrong payload
Traceback ... assert isinstance(payload.get("state"), str)  AssertionError
```

The bootstrap play itself is fully green (`ok≈199 failed=0`); only the verify
probe is red, so `make` exits non-zero (`Error 2`) after teardown. Reproduced
deterministically across two runs.

## Diagnosis

`curl -fsS -X POST /listening/start` returns **HTTP 200 with valid JSON** (so
`json.load` succeeds) but `state` is **not a string** → the assertion at
`deploy/satellite/verify.sh:902` fails.

`POST /listening/start` (`crates/radiobox-orchestrator/src/http/listening.rs`)
has two response shapes:
- **BBC branch** (provider == Bbc, listening.rs:129): `{paused, state, title, listen_token}` — `state` is always a `String` (`resolve::pause` → "paused"/"stopped").
- **Spotify branch** (provider == Spotify, listening.rs:112): `{paused, source, listen_token}` — **no `state` field**.

A 200 with a non-string `state` therefore means the **Spotify branch** was taken
⇒ `current_provider == Spotify` at probe time in the Lima guest. Both the
`state`-less Spotify branch and the `/spotify/event` endpoint that flips
`current_provider = Provider::Spotify` were introduced in `6d0dc2a`
(`feat(pipewire-airplay-zones): wire orchestrator /spotify/event`, task 4.13),
which predates the degraded-stop work — so this is pre-existing.

Open sub-question: *why* is the provider Spotify on a fresh null-audio guest
where librespot is disabled? `verify.sh` does not POST `/spotify/event`, so
something else flips it (or the BBC branch is being skipped for another reason).
Worth confirming on the live Lima guest before the probe runs.

## Not a regression of stop-speaker-when-spotify-degraded

- That change's diff touches `forcestop.rs`, `config.rs`, `server.rs`, the
  `playback_control` skill, and deploy units — none of `/listening/start`,
  `current_provider`, or `resolve::pause`.
- The **bootstrap installed the new force-stop units cleanly from scratch**
  (`failed=0`) in both runs — the structural-deploy validation passed.
- `make verify-pi` on the real Pi *with the change deployed* is fully green and
  **Probe ZW4 PASSES** ("returns the pause envelope"), so the failure is
  specific to the null-audio Lima from-scratch environment.

## Suggested fixes (pick one)

1. Make ZW4 accept the Spotify-branch shape: assert `state` is a str **only when**
   the payload lacks `"source": "spotify"`; otherwise assert `paused` is a bool.
2. Give the Spotify branch of `/listening/start` a `state` field (e.g.
   `"state": "paused"`) for response-shape symmetry, and keep the probe as-is.
3. Gate ZW4 behind `wait_for_resolver_vpn_ready` and assert provider==Bbc
   pre-conditions (mirrors ZW6, which waits and passes).

Lowest-risk is (1) or (2); (2) also makes the API contract consistent.

## Repro

```
make test-from-scratch-deployment   # red on ZW4; bootstrap green
make verify-pi                       # green incl. ZW4 (real device, librespot enabled)
```

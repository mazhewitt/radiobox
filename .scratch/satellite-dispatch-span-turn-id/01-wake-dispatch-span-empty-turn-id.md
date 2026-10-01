# Satellite `wake.dispatch` spans carry `turn_id: ""` and report `ok: true` when the POST failed

Status: ready-for-agent
Reported: 2026-10-01
Reporter: Claude (side finding of `.scratch/turn-audit-orchestrator-join-gap/01` refinement)
Severity: low. Observability only; no user-facing behaviour changes.

## Symptom

On the Pi, every `wake.dispatch` span over the last 2 days (35/35) has
`"turn_id": ""`. On 2026-09-06 the same spans said `"ok": true` right after
`dispatch to http://127.0.0.1:8080/listen returned HTTP 500: … ASR unavailable`.
So the one satellite span that times the `/listen` round trip can't be joined
to its turn, and it hides dispatch failures.

## Cause (read from code, 2026-10-01)

1. **Empty turn_id.** `satellite/src/span.py` keeps the turn id in a
   `ContextVar` (`_TURN_ID`, default `""`). `dispatch_async`
   (`satellite/src/dispatch.py:175`) runs the POST on a fresh
   `threading.Thread`, and a new thread does not inherit the caller's
   contextvars context. `dispatch()` *receives* `turn_id` as a parameter and
   puts it in the `X-Radiobox-Turn` header (`:79`), but `trace_span("wake.dispatch", …)`
   (`:82`) reads the empty ContextVar.
2. **`ok: true` on failure.** `span()` sets `ok=False` only when the block
   raises. `dispatch()` catches `RequestException` and `return None`s, and on
   `status_code >= 400` it logs and `return None`s, all inside the `with`. So
   both failure modes emit `ok: true`.

## Fix

- Wrap the dispatch body in `with_turn_id(turn_id)` (`span.py:38`), or pass
  the id explicitly. Either way the span gets the same id the header carries.
  Check the other spans emitted on the dispatch thread
  (`_dispatch_and_arm`, follow-up arming) for the same gap and fix them in
  the same way.
- Make the span record failure: mark it not-ok on a `RequestException`
  and on HTTP ≥ 400, and add `status` as an attr. Do it without changing
  `dispatch()`'s return contract (it still returns `None`). If `span()` has
  no way to mark not-ok without raising, add one (e.g. the yielded attrs
  dict gets a sanctioned `ok` override) instead of raising and re-catching.

## Tests (red first, `satellite/tests/`)

- `dispatch_async(…, turn_id="T")` against a stub orchestrator → the emitted
  `wake.dispatch` span has `turn_id == "T"`. It must exercise the real thread
  hop: a test calling `dispatch()` on the main thread inside `with_turn_id`
  passes today and can't see this defect.
- Stub returns 500 → span `ok is False`, `attrs.status == 500`; stub refuses
  the connection → span `ok is False`; 200 → `ok is True`.

## Acceptance

- Tests green; `make test-local` green. Pi check after the next routine
  deploy: `journalctl -u radiobox-wakeword | grep wake.dispatch` shows
  non-empty turn_ids that match the `wake.capture` span of the same turn.

## Note

`tools/turn_audit` does not read `wake.dispatch` today. Once this lands, it
could put satellite-side dispatch failures in their own bucket (e.g. the
09-06 "ASR unavailable" turns). That's a follow-up, not in scope here.

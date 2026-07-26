# Housekeeping: a synthetic ranker liveness probe, so a dead ranker can't hide again

Status: ready-for-agent — well-scoped build task with an obvious test surface and
no open design decisions beyond one cadence choice (below). Split out of
[[01-verify-ranker-live-in-prod]] on 2026-07-27 when that gate passed: the
*instance* is closed, the *class* isn't.
Reported: 2026-07-27
Reporter: claude (from the search-improvements architecture review)

## What

The LLM ranker was **100% dead in prod for at least a month** (2026-06-15 →
2026-07-12) and nothing noticed. Every ambiguous query blind-played the merged
candidate at index 0, and the only symptom was occasional wrong shows — which
reads as "search is a bit rubbish", not "a component is down".

That outage is fixed and the path is now verified live (2026-07-27, see
[[01-verify-ranker-live-in-prod]]). But **verification was a human speaking a
carefully-chosen sentence to the box** — twice, because the first attempt used a
query that short-circuited past the ranker. That is not a health check.

The existing fallback-rate Grafana alert doesn't close the gap either. It fires
when, over 24 h, fallback/invalid paths ≥ 3 **and** `llm_ranked` + `llm_none` ==
0 — so it cannot distinguish a healthy ranker from **no on-demand traffic at
all**, which is the state prod was in for the fortnight before the gate was
settled. A quiet alert is not evidence of health.

## Approach

Add a synthetic ranker liveness check to the health surface
(`crates/radiobox-orchestrator/src/http/status.rs`, already wired at
`http/mod.rs:37`):

- Run a **fixed two-candidate list** through the real `rank_candidates` path
  (`radiobox-voice/src/ranker.rs:105-160`) — the same function the live path
  uses, not a reimplementation.
- Assert a valid in-range index comes back. Report `ok` / `degraded` with the
  last error, mirroring how the Spotify token health is surfaced
  (`spotify/token.rs:115-122` `is_degraded` / `health_snapshot`).
- **No playback, no audio, no resolver call.** This is the whole point — it can
  run unattended, at any hour, without disturbing the household.

Pick a probe query whose right answer is unambiguous but which still lands in the
`LlmNeeded` band, so the probe exercises the LLM leg rather than short-circuiting.
Note the trap documented in [[01-verify-ranker-live-in-prod]]: an exactly-named
programme scores 1.0 and never reaches the ranker.

## The one open decision: cadence

Do **not** call the LLM on every `/health` poll — health is polled frequently and
this would hammer Ollama on the Mac Studio.

Two workable shapes, pick one:

1. **Deep-health variant** — a separate route or `?deep=1` query param, called by
   the verify playbook and on demand. Simplest; zero background cost; but only
   tells you when someone asks.
2. **Slow background probe** — run every N minutes in a background task, cache
   the result, and have `/health` report the last outcome and its timestamp.
   Catches a regression without anyone looking, which is the actual failure mode
   here. `keep_alive: "24h"` (`radiobox-voice/src/types.rs:43`) keeps the model
   warm anyway, so a low frequency costs essentially nothing.

Leaning (2), because the whole point is that nobody was looking for a month.
(1) is a reasonable first cut if (2) looks fiddly.

## Why this pattern, not just this bug

The 2026-07 bug-storm assessment concluded that the recurring failure class is
**alive-but-dead health-probe gaps** — components that pass a liveness check while
being functionally dead — rather than test-suite weakness. This is one more
instance of exactly that, and the fix generalises: a health surface should
exercise the thing, not just observe that the process is running.

Adjacent candidates for the same treatment, if this shape works out: the scoped
intent-extraction call and the picker, both of which can degrade silently in ways
their process-liveness says nothing about.

## Test surface

- Unit: probe returns healthy on a stubbed Ollama that answers correctly;
  degraded on transport error, on malformed JSON, and on an out-of-range index.
- The probe must not fire on every `/health` poll — assert the chosen cadence
  (call count over N polls).
- `make test-local` must not require a live Ollama; the probe has to be stubbed
  or feature-gated in tests.
- Verify the probe query actually reaches the LLM leg (i.e. it is not an exact
  title that short-circuits) — this is the mistake the gate made twice.

## Where it lives

- `crates/radiobox-orchestrator/src/http/status.rs` — health handler
- `crates/radiobox-orchestrator/src/http/mod.rs:37` — `/health` route
- `crates/radiobox-voice/src/ranker.rs:105-160` — `rank_candidates_once`
- `crates/radiobox-orchestrator/src/spotify/token.rs:115-122` — `is_degraded` /
  `health_snapshot`, the existing degraded-reporting shape to mirror
- `deploy/ansible/verify.yml` — where a deep-health call would be invoked post-deploy
- `deploy/nas/loki-grafana/grafana/provisioning/alerting/rank-fallback.yml` — the
  existing alert this complements (it should probably also alert on a degraded
  probe, which is a much faster signal than 24 h of fallback counting)

## Related

- [[01-verify-ranker-live-in-prod]] — the instance this generalises; has the
  short-circuit trap documented
- [[05-resolution-verdict-and-confirm]] — decision D1 ("trust the ranker") is
  contingent on the ranker being alive; this is what keeps that true over time

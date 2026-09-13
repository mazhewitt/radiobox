# Housekeeping: a synthetic ranker liveness probe, so a dead ranker can't hide again

Status: done — implemented as `openspec/changes/ranker-liveness-probe/`
(2026-07-28), archived 2026-09-13 → `openspec/changes/archive/2026-09-13-ranker-liveness-probe/`; the four deliberate follow-ups live in `.scratch/inference-liveness-probes/`. Cadence decision resolved as shape (2), the slow background probe;
see that change's D1 for the reason (`/health` drives Quadlet
`HealthOnFailure=kill` on a 10s budget, so an LLM call cannot sit on it even
behind `?deep=1`). Split out of [[01-verify-ranker-live-in-prod]] on 2026-07-27
when that gate passed: the *instance* is closed, the *class* isn't.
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

## Comments

### 2026-07-28 — implemented as `ranker-liveness-probe`, group 1 landed

A background probe runs a fixed two-candidate list through the real
`rank_candidates` every 15 min (first run delayed 60 s to stay out of the
startup stampede), and `/health` reports a cached three-state block. 14 tests,
none needing a live Ollama. Offline suite green; `cargo test -p
radiobox-orchestrator` 1,328 passed.

**The cadence question answered itself once the deploy config was read.**
`/health` drives Quadlet `HealthOnFailure=kill` on a `--max-time 10` budget, and
`status.rs` already documents that the four dependency probes are `tokio::join!`ed
precisely so their timeouts cannot sum past it and false-kill a live
orchestrator. So an LLM call cannot sit on that path even behind `?deep=1`, and
shape (2) — background probe, cached read — was the only safe option rather than
merely the preferred one.

**The rule the issue file did not state, and the more important one:** a degraded
ranker MUST NOT flip `/health`'s status. `SpotifyHealth` already carries the
precedent — "a revoked token is not a liveness failure … or a dead token becomes
a restart storm". Identical logic here: a dead Ollama is not an orchestrator
liveness failure (it degrades to the deterministic path and keeps working), so
letting it fail the healthcheck would convert an Ollama outage into an
orchestrator restart storm — strictly worse than the bug being fixed. Pinned by
a test and mutation-verified: making the block return 503 fails exactly that
test and no other.

**Three-state, not a boolean.** The brief specified `passed: bool` +
`last_probe_at`; the implementer pushed back that "never run" would then read as
`passed: false` and be misread as degraded by an operator or a future alert
rule. `unknown | ok | degraded` instead, so unknown is neither healthy nor a
failure. The timestamp is the last *attempt*, not the last success.

**What the probe asserts is deliberately narrow:** a valid in-range index, not
the *correct* index — otherwise ordinary model non-determinism becomes a
liveness alarm. `null` (`NoMatch`) counts as degraded, which is only defensible
because the probe query is unambiguous; the two decisions are coupled and are
recorded together as D3.

**The critic caught the crux being documented in the wrong place.** The change
was promoted precisely because `log-aggregation`'s shipped alert requirement
overclaims — its ≥3-outcome floor cannot fire in a quiet window, which is the
exact state prod was in — but that reasoning lived only in the proposal, and
proposals get archived. Now a MODIFIED delta on that requirement says the floor
is traffic-dependent by design, that silence from it is not evidence the ranker
is alive, and that neither detector replaces the other: the alert catches
failures on *real* queries a fixed synthetic one wouldn't reproduce, the probe
catches death during silence.

**The probe's own wiring is now pinned too.** The critic noticed the
`tokio::spawn(run_ranker_probe(..))` line could be deleted with the whole suite
staying green — the alive-but-dead class applied recursively to the thing built
to catch it. Rather than record the gap, `run_server` turned out to be testable
in-process (the only real obstacle was that it binds internally and never
reports its address). Deleting the spawn now fails a boot-wiring test by name.
`warm_inference_services` has the identical blind spot and the pattern is now
available to close it — recorded as task 2.4.

Also fixed: the two cadence env vars were dead knobs — absent from
`orchestrator.env.j2`, which Ansible re-renders every deploy, so a hand-edit
would be silently clobbered. Now rendered with defaults matching the code.

Deferred (group 2): alerting on a degraded probe from the Grafana stack, reading
the block in `health-check.sh` and `verify.yml`, and the same treatment for the
scoped intent-extraction call and the picker.

**Pre-existing, unrelated:** `cargo clippy --all-targets -- -D warnings` fails on
three lints in crates untouched here (`skill_prompts.rs`, the `router_race`
spike, `asr-client/build.rs`) — toolchain drift. Deliberately not fixed, to keep
unrelated edits out of a tree prod deploys ship from.

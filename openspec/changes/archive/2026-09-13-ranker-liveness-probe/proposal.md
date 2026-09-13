# A synthetic ranker liveness probe, so a dead ranker can't hide again

## Why

The LLM ranker was **100% dead in prod for at least a month** (2026-06-15 → 2026-07-12)
and nothing noticed. Every ambiguous on-demand query blind-played the merged candidate at
index 0, and the only symptom was occasional wrong shows — which reads as "search is a bit
rubbish", not "a component is down". The outage is fixed and the path was verified live on
2026-07-27, but that verification was *a human speaking a carefully-chosen sentence to the
box*, twice, because the first attempt short-circuited past the ranker. That is not a
health check.

The shipped `log-aggregation` requirement "Persistent on-demand ranker failure raises a
provisioned alert" cannot close the gap, and says so itself: its own
**"Low traffic does not false-positive"** scenario requires ≥3 LLM-branch outcomes in a
rolling 24-hour window before the rule may fire. That is the correct behaviour for that
rule — and it is exactly the state prod was in for the fortnight before the gate was
settled. A quiet alert is not evidence of health.

Promoted from `.scratch/search-improvements/10-ranker-liveness-probe.md`. Promotion —
rather than a direct fix — is forced by the fact that the specs currently assert
ranker-death detection is covered, by an alert that provably cannot cover the quiet case.
Adding a second, traffic-independent detector without a requirement would leave that claim
standing and unqualified.

The 2026-07 bug-storm assessment concluded that the recurring failure class is
**alive-but-dead health-probe gaps** — components that pass a liveness check while being
functionally dead. This is one more instance, and the fix generalises: a health surface
should exercise the thing, not merely observe that the process is running.

## What Changes

- **A background synthetic probe** in the orchestrator runs a fixed two-candidate list
  through the REAL `radiobox_voice::ranker::rank_candidates` every 15 minutes (default,
  env-overridable), after a startup delay. Not a reimplementation: exercising the same code
  path the live turn uses — including the `think: false` fix the outage was about — is the
  whole value of the probe. No playback, no audio, no resolver call, so it can run
  unattended at any hour without disturbing the household.
- **A `ranker` block on the orchestrator's `GET /health`** reporting the last probe's
  outcome, its reason when degraded, and **the timestamp of the last probe**. A probe that
  has never run is distinguishable from one that ran and passed — "unknown" is not
  "healthy", and "the probe says ok" is meaningless if you cannot tell it last ran three
  days ago.
- **The block is informational only and MUST NOT flip `/health`'s overall status.** This is
  the load-bearing constraint of the change, and mirrors the existing `spotify` block's
  rule.

## Decisions

**D1 — Background probe, not a `?deep=1` / deep-health route.** The issue offered both and
leaned to the background shape because "nobody was looking for a month". The stronger
reason is mechanical: `deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2`
wires `HealthCmd=curl … --max-time 10` to `HealthOnFailure=kill`, so `/health` drives
container kill-and-restart on a 10-second budget. `http/status.rs` already runs its four
dependency probes with `tokio::join!` rather than serially precisely so their timeouts
cannot sum past that budget and false-kill a live orchestrator. An LLM call is
multi-second and unbounded in practice; it has no business on that path, even behind a
query parameter that a future caller might wire into a monitor. The probe therefore runs
on its own schedule and `/health` reports only the cached result.

**D2 — A degraded ranker is not a liveness failure.** A dead Ollama does not stop the
orchestrator working: on-demand resolution degrades to the deterministic fallback path.
If a degraded probe failed `/health`, an Ollama outage would become an orchestrator
restart storm — strictly worse than the silent-wrong-programme bug being fixed. Same
reasoning as the `spotify` block, whose doc-comment records it for a revoked token.

**D3 — Healthy means "a valid in-range index came back", not "the right index".**
`rank_candidates` already validates the range. Demanding a specific pick would make
ordinary model non-determinism read as a liveness failure. The probe query is nonetheless
chosen to be unambiguous against the fixed candidate list, so an explicit `null` is real
evidence of a sick ranker and is classified degraded.

**D4 — The short-circuit trap does not apply here.** The issue warns the probe query must
not be an exact title that short-circuits past the ranker. That trap belongs to the
*spoken* end-to-end verification, where the deterministic confidence band decides whether
the ranker is reached at all. This probe calls `rank_candidates` directly and bypasses the
band entirely, so the query does not need to be contorted to avoid it.

**D5 — First probe is delayed, not fired at t=0.** A cold start is already paying for ASR
warmup and the resolver's browser launch. The probe is a trend signal, not a boot gate.

**D6 — The probe fires regardless of `RADIOBOX_ON_DEMAND_RANKING`.** Deliberate, not an
oversight. The probe answers "does the ranker *work*?", not "is the ranker *wired into the
live path*?" — those are different questions and conflating them would make the probe
report `unknown` on exactly the host where someone is about to turn ranking on and needs
to know whether it functions. Consequence to be aware of: on a host with on-demand ranking
off, `ranker: ok` is a true statement about a component the resolution path never calls.
Prod sets `radiobox_on_demand_ranking: on` in both `pi.yml` and `laptop_vms.yml`, so this
is moot today — but the *code* default is `off`, so it is reachable, and the health block's
meaning is "the ranker responds correctly when asked", nothing more.

**D7 — The cadence knobs are rendered by Ansible, not left to hand-editing.**
`orchestrator.env.j2` is the orchestrator container's only env source
(`EnvironmentFile=/etc/radiobox/orchestrator.env`) and Ansible re-renders it on every
`update.yml`, so a var absent from the template is not actually overridable — a hand-edit
is silently clobbered on the next deploy. Both knobs are therefore rendered with defaults
matching the compiled-in ones (900 / 60), and a unit test pins those two numbers so the
template and the code cannot drift apart unnoticed.

## Capabilities

### Modified Capabilities
- `content-resolution`: the capability that owns the ranker gains a continuous liveness
  requirement alongside its existing per-turn `rank_path` observability — the ranker's
  health becomes observable without waiting for user traffic to produce it.
- `log-aggregation`: the existing ranker-failure alert requirement is amended to state
  what it does *not* cover — its 3-outcome floor is traffic-dependent by design — and to
  point at the liveness probe as the traffic-independent complement. Without this, someone
  reading `log-aggregation` alone (which is the whole point of per-capability specs) would
  keep believing that alert is the entire ranker-death coverage story. Proposals get
  archived; the spec is the durable, greppable truth.

## Impact

- **Phase**: housekeeping / observability. **Targets**: dev VM for `make test-all`;
  Pi + Mac Studio Ollama in prod.
- Code: `crates/radiobox-orchestrator/src/ranker_probe.rs` (new),
  `crates/radiobox-orchestrator/src/server.rs` (`RankerHealth`, state field, task spawn),
  `crates/radiobox-orchestrator/src/http/status.rs` (cached read).
- Deploy: `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2` gains the two
  cadence variables. This is an existing-unit `.env.j2` tweak that `update.yml` re-applies
  on every deploy, so per the repo's testing rules it does NOT require
  `make test-from-scratch-deployment` — no Quadlet unit is added, removed or renamed.
- Additive on the wire: consumers of `/health` that do not know the `ranker` block are
  unaffected, and `deploy/satellite/health-check.sh` continues to classify on the fields it
  already reads.
- Cost: one small `/api/chat` call every 15 minutes. `keep_alive: "24h"` keeps the model
  resident anyway, so this is negligible and never triggers a model load on its own.
- Out of scope, deliberately: alerting on a degraded probe from the Grafana stack (a
  follow-up to `log-aggregation`, and a much faster signal than 24 h of fallback counting);
  wiring the block into `deploy/satellite/health-check.sh` and `deploy/ansible/verify.yml`;
  and the same treatment for the scoped intent-extraction call and the picker.

## Archive ordering (recorded 2026-07-28)

This change shares a MODIFIED requirement with `resolution-verdict-and-confirm`, which is
written **on top of** this change's version of it. **Archive this change BEFORE
`resolution-verdict-and-confirm`.**

The overlap is asymmetric, which is why a fixed order works rather than a re-check: that
change's delta already contains this one's text, so archiving it last is correct with no
manual merge. Archiving it *earlier* would let this change silently re-assert the older,
weaker requirement text — and it would pass `openspec validate --strict` while doing so,
because the validator checks structure, not intent. The full table of the three currently
overlapping changes is in `openspec/changes/resolution-verdict-and-confirm/proposal.md`.

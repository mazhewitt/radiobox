# Stage 0 gate: the LLM ranker has never been observed working in prod

Status: **done — gate PASSED 2026-07-27 04:41 UTC.** First `rank_path="llm_ranked"`
ever observed in prod. Decision D1 in [[05-resolution-verdict-and-confirm]] is now
backed by an observation rather than an assumption, and the hosted-ranker
contingency is **stood down** (kept below for the record).

The durable concern — *"will I find out when it dies again?"* — is NOT closed by
this and has moved to [[10-ranker-liveness-probe]].

## Result (2026-07-27)

Spoken to the prod box: *"Hey jarvis, play from our correspondent on the bbc"*.
Heard the "Searching" interstitial (so it took the merged path, not the catalog
short-circuit), then *From Our Own Correspondent* played. Loki line:

```
2026-07-27T04:41:29.844075Z INFO radiobox_orchestrator::on_demand:
on-demand ranked: candidate selected rank_path="llm_ranked"
chosen_programme_id=b006qjlq chosen_title=From Our Own Correspondent
chosen_index=0 below_min_plausible=false
llm_reason=Some("The title directly matches the user's request.")
ollama_err=None query=for my own correspondent
```

Reading it:

- `rank_path="llm_ranked"` + `ollama_err=None` + a parsed `llm_reason` — a clean
  Ollama round-trip. The `think:false` fix works in prod. **Gate passed.**
- `query=for my own correspondent` — ASR misheard it, and misheard it *the same
  way* as the 2026-06 turn in the programme README's evidence table (which
  blind-played index 0 and got lucky). Scored `min(2/4, 2/4)` = **0.5**, even
  deeper into the `LlmNeeded` band than the 0.75 the test was designed for.
- `chosen_index=0` — honest caveat: **this turn proves the ranker runs, not that
  it picks better**, since index 0 is what the old fallback would have returned
  anyway. The pick-quality half is covered by the `#[ignore]`d `prod_case_*` tests
  in `eval_corpus.rs` (Today over Farming Today; "miles david" correctly refused).

Original instructions retained below — they cost two attempts to get right. Blocks confident planning of
[[03-never-blind-play]] and [[05-resolution-verdict-and-confirm]], both of which
assume a working ranker.
Reported: 2026-07-12 (as `on-demand-search-accuracy/01-ranker-dead-thinking-timeout`)
Reporter: mazda (from the asked-vs-served log investigation)

## Why this is a gate, not a bug

The ranker had a **100% failure rate in prod** for at least a month: every
`on-demand ranked` line that reached the LLM branch showed
`ollama_err=Some("POST …/v1/chat/completions")` and
`rank_path="fallback_deterministic"`, so every ambiguous query blind-played the
resolver's merged candidate index 0. That is the mechanism behind most of the
wrong serves in the programme README's evidence table.

The fix shipped (see below) and deployed to the Pi. But **`rank_path="llm_ranked"`
has still never appeared in prod logs** — there simply haven't been enough
on-demand requests since. So the working ranker is currently an *assumption*.

That matters because the rest of the programme is scoped around it. If the ranker
is silently dead again (a model bump, an Ollama regression — see the 0.30.9 MLX
tool-call and KV-cache determinism notes), then `fallback_deterministic` is the
*normal* path rather than the degraded one, and [[03-never-blind-play]] stops
being an edge-case fix and becomes the main event.

## How to settle it

Say one query to the box, then read Loki. **The query has to be chosen with
care** — see the trap below.

> **"Hey jarvis, play from our correspondent on the bbc"**

Scoring: `{from, our, correspondent}` vs *From Our Own Correspondent*'s
`{from, our, own, correspondent}` → 3 shared, `min(3/3, 3/4)` = **0.75**. That is
inside the 0.4–0.9 `LlmNeeded` band, so it forces a ranker call. The "on the bbc"
is load-bearing: it fires the BBC keyword claim so the turn can't route elsewhere.

Backup if extraction "corrects" the title (the verbatim-copy prompt rule should
prevent this, but it is the one way the test fizzles):
**"play the world at lunchtime on the bbc"** → *The World at One*,
`min(2/3, 2/3)` = 0.67.

Then check Loki for the `on-demand ranked` line:

| `rank_path` | Meaning |
|---|---|
| `llm_ranked` / `llm_none` | **Ranker is alive.** Gate passed; D1 is safe. |
| `fallback_deterministic` + `ollama_err=Some(...)` | **Still dead.** The hosted-ranker contingency below becomes live. |
| `deterministic_clear` | Query short-circuited — the test did not run. Use the backup. |

### The trap: don't use "play the today programme"

An earlier version of this issue recommended it. It cannot work, and this is
exactly what silently wasted the 2026-07-13 smoke test ("play the food
programme" → `deterministic_clear`, score 1.0, never reached the LLM leg).

`programme`, `the`, `show`, `podcast`, `radio`, `bbc` and `series` are all stop
words (`resolver/src/resolver/candidatePick.ts:9`). So "the today programme"
reduces to the single token `{today}`, the catalog title "Today" reduces to
`{today}`, and `scoreTitle` returns `min(1/1, 1/1)` = **1.0**. `SINGLE_TOKEN_CAP`
does not rescue it — that cap only applies against *multi-token* titles
(`candidatePick.ts:53`). 1.0 ≥ `HIGH_CONFIDENCE` → catalog short-circuit →
`deterministic_clear`, ranker never consulted.

**Any exactly-named programme has this problem.** The test query must be an
inexact, half-remembered title.

The fallback-rate Grafana alert (shipped, live on aduki-nas) is the standing
safety net: it fires when, over 24 h, fallback/invalid paths ≥ 3 while
`llm_ranked` + `llm_none` == 0. A quiet alert is *not* evidence of health while
on-demand traffic is this thin.

## Follow-on: make this permanently answerable

Speaking to the box answers *"is the ranker alive right now"*. It does not answer
*"will I find out when it dies"* — and it died silently for a month. The
fallback-rate alert can't close that gap either: it cannot distinguish a healthy
ranker from **no on-demand traffic at all**, which is the state prod has been in
since 2026-07-13.

The durable fix is a synthetic ranker liveness probe on the health surface
(`crates/radiobox-orchestrator/src/http/status.rs`, already wired at
`http/mod.rs:37`): run a fixed two-candidate list through the real
`rank_candidates` path and assert a valid index comes back. No playback, no
audio, no waiting on a human — and it is a clean `ready-for-agent` build task,
unlike the one-shot observation.

This is the same "alive-but-dead health-probe gap" pattern the 2026-07 bug-storm
assessment identified as a recurring class, not a one-off.

Design detail to decide when it's picked up: don't call the LLM on every
`/health` poll. Either gate it behind a deep-health variant or run it on a slow
background cadence and report the last result. `keep_alive: "24h"` keeps the
model warm regardless, so a low frequency costs nothing.

Worth splitting into its own issue if it isn't done alongside the gate.

## Contingency if the gate fails: a hosted ranker

Recorded 2026-07-26 — mazda is open to sending hard queries to a hosted model
(Gemini 3.6 Flash). **Held as a contingency, not a plan**: if the gate shows the
ranker working, the all-local posture is worth keeping.

If it shows the ranker dead or flaky, a hosted ranker is the strongest available
answer — better than the alternative of adding a score floor to compensate for a
model you can't trust (which would undercut decision D1 in
[[05-resolution-verdict-and-confirm]]).

Why the ranker is the *best* cloud candidate in the whole system, and close to
the only one:

- it fires only on ambiguous turns, not every turn (unlike intent extraction,
  picker, aggregator — those are per-turn and latency-critical, keep them local)
- it is already latency-tolerant: an 8 s budget with a "Searching" interstitial
  at 1.5 s
- short candidate list in, index out; clean refusal contract already specified
- little leaves the house — a programme name and some candidate titles

It would also retire a large class of operational pain. A striking share of this
project's recorded landmines are local-quantised-model quirks: thinking-mode
overruns, ```json fencing, the Ollama 0.30.9 MLX regression, KV-cache session
nondeterminism, `think:false` extraction hallucination, temp-0 classifications
flipping when the ASR model changed.

**Two caveats to decide consciously, not by accident:**

1. **First external dependency.** Verified 2026-07-26: nothing under `crates/`,
   `resolver/src/` or `satellite/` talks to any cloud API today. Adding one
   changes the privacy posture of a household voice device — every ambiguous
   "play X" would leave the house — and adds an internet dependency to a system
   that currently works on the LAN. Note the fallback trigger changes character
   too: from "Ollama is down" to "the internet is down".
2. **Not a config swap.** `VoiceConfig` is Ollama-shaped
   (`ollama_base_url`, `model`, `keep_alive`) and the ranker POSTs Ollama-native
   `/api/chat` with `think:false` (`ranker.rs:105-160`). A hosted model needs a
   second client path or an OpenAI-compatible shim, not an env var.

Separately, [[06-resolve-by-description]] Tier 3 is the *other* genuine fit for a
hosted model — world-knowledge queries ("the album with the pyramid on the
cover"). That one is additive rather than contingent.

## What shipped (2026-07-12, commit `e49c93e`)

Root cause: `gemma4:e4b-nvfp4` emitted ~1,900 chars of thinking-mode `reasoning`
before answering the ranker prompt — ~10 s warm against `RANK_TIMEOUT_SECS = 8`,
so both attempts (`RANK_MAX_ATTEMPTS = 2`) timed out on every single call.

Fix: `rank_candidates_once` switched from the OpenAI-compat
`/v1/chat/completions` to Ollama-native **`/api/chat` with `think: false`**,
`stream: false`, `format: "json"`, `options.temperature: 0`; parse moved to
`message.content`; markdown-fence stripping kept (nvfp4 ```json-fences its output
regardless of format hints).

Deliberately *not* done: raising the timeout. ~10 s of thinking is a bad voice-UX
tax on every ambiguous turn, and the thinking budget isn't bounded — it can exceed
any timeout picked.

Test evidence at the time:

- `ranker.rs` stub tests migrated to the `/api/chat` shape, plus a new
  `request_disables_thinking_and_streaming` wire-shape test (9/9 green).
- `level4_http_e2e.rs` `spawn_ranking_ollama_stub` migrated (10/10 green).
- Live hallucination guard: three prod wrong-serve cases added as `#[ignore]`
  tests in `eval_corpus.rs` (`prod_case_*`). Against the real `gemma4:e4b-nvfp4`
  on the Mac Studio all 6 live tests pass in ~4 s total — "the today programme"
  → Today, "miles david" → NoMatch, "the charge of his death" → Light Brigade
  episode. No `think:false` hallucination on this call shape.
- `make test-local` + `make test-all` green.

The `think:false` landmine is worth remembering: it *did* cause hallucination on
the scoped BBC **extraction** call (fixed there with a verbatim-copy prompt rule).
The ranker is a safer shape — pick-an-index-from-a-short-list — but any future
prompt change here should be re-validated against the corpus.

## Where it lives

- `crates/radiobox-voice/src/ranker.rs:20` — `RANK_TIMEOUT_SECS = 8`
- `crates/radiobox-voice/src/ranker.rs:105-160` — `rank_candidates_once`
- `crates/radiobox-voice/src/ranker.rs:68` — `extract_json_object` fence stripping
- `crates/radiobox-orchestrator/src/on_demand.rs:142-188` — LLM branch + `classify_llm_outcome`
- Alert: `deploy/nas/loki-grafana/grafana/provisioning/alerting/rank-fallback.yml`

## Related

- [[03-never-blind-play]] — what `fallback_deterministic` should do instead of
  playing index 0 blind
- [[05-resolution-verdict-and-confirm]] — a working ranker shrinks how often the
  confirm dialogue fires

## Comments

- 2026-07-18 (housekeeping sweep): prod ranker path STILL unexercised. The fix
  shipped in the 2026-07-14 21:15 Pi deploy, but Loki shows zero on-demand
  requests since — the last `on-demand ranked` line is 2026-07-13 18:10
  (`deterministic_clear`, which never reaches the LLM leg). Nothing to do but
  wait, or ask the household to try one ambiguous query.
- 2026-07-26 (search-improvements consolidation): re-scoped from "the ranker is
  dead" (fixed) to "the ranker is unverified" (open), and promoted to the
  programme's stage-0 gate because three downstream slices assume it works.

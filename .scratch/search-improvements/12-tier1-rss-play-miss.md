# Tier 1 RSS play intermittently misses on a large feed, and the turn dies with 422

Status: ready-for-human — decision part 1 implemented 2026-08-02 (see Comments);
the root cause is still unknown by construction and now needs one recurrence in
prod or on the VM to read `miss_reason` off. Part 2 (retry) was already shipped.
Reported: 2026-07-28
Reporter: claude (surfaced by a `make test-all` failure during
[[archive/05-resolution-verdict-and-confirm]] group 5's gate)

## What

`make test-all` failed at the Desert Island Discs play step. The resolver's
`/play/chosen` returned **422** after:

```
resolver.tier1  outcome=miss   dur_ms=709
resolver.tier2  outcome=skip   skip_reason=tier1_path
resolver.tier3  outcome=skip   skip_reason=tier1_path
```

The orchestrator surfaced that as a 502 and logged
`outcome: "resolve_failed"`, so the turn produced nothing.

An immediate re-run (`make test-vm`, **identical deployed images, no code change
between**) passed every leg including that one. So it is intermittent, not
deterministic.

## Why this is not test noise

The two skips are the important part. Once a candidate is `source: "tier1"`, the
cascade commits to the RSS path — tier 2 and tier 3 are skipped with
`skip_reason: "tier1_path"`. So a transient RSS failure is **not** retried and
**not** fallen back from: the whole turn fails. On the box that is "I asked for a
programme and got nothing", intermittently, for content that is definitely
available.

That is the same shape as the flake in [[archive/09-mergedsearch-test-flake]], which
looked like test noise and turned out to be a real defect (live network I/O in a
unit test). Worth triaging on that precedent rather than assuming flakiness.

## Leading hypothesis, and the cheap way to test it

The feed is large: `https://podcasts.files.bbci.co.uk/b006qnmr.rss` returns
**6,646,418 bytes** (checked 2026-07-28, HTTP 200 from the laptop). The resolver
fetches it through gluetun. A 6.6 MB body over a VPN hop is exactly the shape
that intermittently exceeds a fetch timeout and surfaces as "no usable item" —
i.e. `outcome: miss` rather than a distinguishable timeout.

Two things to check before designing anything:

1. **Does the miss distinguish a timeout from a parse failure or a 404?** If
   `resolveTier1Rss` collapses all three into one `miss`, that is the first fix
   regardless of the cause — the log currently cannot tell you which happened,
   which is why this issue has a hypothesis instead of an answer.
2. **What is the actual timeout on that fetch, and how does it compare with the
   observed 709 ms?** 709 ms is suspiciously *fast* for a 6.6 MB download, which
   argues against a plain timeout and toward an early abort, a partial read, or a
   parse failure on a truncated body. Measure before believing the hypothesis.

## Decision (mazda, 2026-08-01)

Two parts, in order:

1. **Make `miss` distinguish its causes first** (timeout vs parse failure vs
   404 vs empty-after-parse). This is the fix regardless of root cause — the
   issue currently carries a hypothesis instead of an answer precisely because
   the log cannot tell them apart. 709 ms is far too fast for a 6.6 MB
   download, so measure before believing the timeout theory.
2. **Retry once on a transient failure, and keep the no-fallback rule.**
   `source: "tier1"` continues to mean "played by parsing RSS", so no
   content-resolution spec delta and no change to the cascade's deliberate
   commit semantics.

Falling through to the brand→episode `/programmes` path was NOT chosen: it
would turn a hard failure into a slower success, but it re-opens what the tier
cascade guarantees, and that is a deliberate design decision rather than a bug
fix. Keep it as the escalation if (1) shows the failure is not transient — a
parse failure on a truncated body would repeat, and the retry would buy only
latency.

## Possible directions, deliberately not decided (superseded by the decision above)

- Retry once on a transient RSS failure before failing the turn.
- Fall through to the brand→episode `/programmes` path (which now exists — see
  [[archive/07-sounds-exclusives-catalog]]) instead of dying, since `b006qnmr` is a brand
  PID and that path does not need the feed at all.
- Stream/limit the RSS parse so feed size stops mattering.

The second is attractive because the capability already shipped and would turn a
hard failure into a slower success, but it changes what `source: "tier1"`
guarantees — see the note in `content-resolution` about tier1 meaning "played by
parsing RSS". Decide that deliberately, not incidentally.

## Where it lives

- `resolver/src/tiers/tier1Rss.ts` — the RSS fetch/parse (the path in this list
  was wrong: there is no `src/resolver/tiers/`)
- `resolver/src/resolver/cascade.ts` — the deliberate no-fallback rule, and
  where the `resolver.tier1` span's outcome is set
- `resolver/src/playRoute.ts` — `/play/chosen`, which returns the 422
- `crates/radiobox-orchestrator/src/skills/bbc.rs` — maps it to a 502

## Related

- [[archive/09-mergedsearch-test-flake]] — the precedent: an apparent flake that was a
  real defect
- [[archive/07-sounds-exclusives-catalog]] — shipped the brand→episode path that could
  serve as a fallback
- [[archive/05-resolution-verdict-and-confirm]] — surfaced this; its group-5 gate is
  where the failure appeared

## Comments

**2026-08-02 (scratch-loop iteration 4):** Decision part 1 implemented. Part 2
(*"retry once on a transient failure"*) turned out to be **already shipped** —
`fetchFeed` in `resolver/src/tiers/tier1Rss.ts` had a bounded retry with tests,
predating the triage. But it wrapped only `fetch()`. The body read
(`await response.text()`) sat outside it, unguarded and unretried, which is
exactly the shape this issue's own reasoning points at: *"709 ms is
suspiciously fast for a 6.6 MB download, which argues against a plain timeout
and toward an early abort, a partial read"*. A body-stream error after headers
arrived would therefore fail the turn on the first blip. That gap is now closed
— the retried attempt covers fetch **and** body read.

What landed:

- `Tier1MissReason` — a bounded 7-value union (`fetch_failed`, `not_found`,
  `http_error`, `body_read_failed`, `parse_failed`, `empty_feed`,
  `no_enclosure`) attached to every error `resolvePodcast` throws, via a new
  optional `reason` field on `ResolverError`.
- `resolver.tier1` now carries `attrs.miss_reason` on a miss (`"unknown"` when
  the thrown error isn't a `ResolverError`). **That is the whole diagnostic
  payload this issue was blocked on** — the next recurrence says which of the
  seven it was instead of a bare `outcome=miss`.
- `fetchFeed` → `fetchFeedText`: a bounded 2-attempt loop returning the body
  text. Every thrown error keeps its previous `kind`/`status`/message
  byte-identically, so the cascade's `tier_exhausted` 422 and the empty-feed
  contract are unchanged.

Deliberate behaviour change, small: the old code could issue **three** fetches
(initial throw → retry returns 5xx → retry again). The loop caps every path at
two, which is what "one bounded retry" always claimed. Nothing asserted or
relied on the third.

**No `timeout` cause code**, against the decision's own "timeout vs parse
failure vs 404" framing. This path sets no deadline of its own, so a timeout
reaches us as an ordinary transport error indistinguishable from a refused
connection; inventing a `timeout` label would have been a guess. What
substitutes: the span's `dur_ms` plus which side of the headers failed
(`fetch_failed` = nothing arrived, `body_read_failed` = headers did). If a
`timeout` code is ever wanted, add an explicit `AbortController` deadline that
produces it — `probeBrandRssFeeds` in `mergedSearch.ts` already does exactly
that (`RSS_PROBE_TIMEOUT_MS`) and is the local precedent.

**Outstanding, for mazda:** `openspec/specs/latency-observability/spec.md`
enumerates every other bounded cause-code attribute with its full value set
(`resolver.mpv.respawn`'s `attrs.reason`, `voice.asr`'s `attrs.error_kind`).
`attrs.miss_reason` is now the only one that exists in code but not in the
spec. Not a contradiction — nothing forbids extra attrs on a miss span, and the
bounded-scalars rule is satisfied — but it breaks that file's convention. Left
undone because the scratch-loop rails route spec edits through an OpenSpec
change dir rather than direct edits. Worth folding into the next change that
touches that spec.

Two review findings caught and fixed before landing, both proved by execution
rather than argued:

1. `miss_reason` was first set in the cascade's **outer** `catch`, after
   `withSpan` had already emitted the span from its own `finally` — so it never
   reached a real logger. The unit test passed anyway, because the test span
   sink stored `attrs` **by reference** and saw the later mutation. Proved with
   a throwaway probe that serialised at emit time (red), fixed by classifying
   inside the `withSpan` callback (green). The sinks in
   `tests/unit/resolverModule.test.ts` now deep-copy at emit time, so this
   class of false pass is closed for **every** span assertion in that file, not
   just this one.
2. The test named *"tags malformed XML with reason parse_failed"* asserted
   `no_enclosure`: `fast-xml-parser` is lenient enough that the truncated
   fixture parses fine. Deleting the entire `parse_failed` branch left the
   suite green. Replaced with a fixture the installed parser genuinely throws
   on (unterminated attribute value, verified against the real parser), and
   kept the truncated case under an honest name — a truncated body reaching
   the parser really is `no_enclosure`, and that distinction matters here.
   Mutation-tested: deleting the branch now goes red.

Implementer: qwen-implementer (3 rounds; one whole-file-rewrite failure on the
second test file, reverted and applied by the supervisor). Critic: found both
of the above — the second one independently, by mutating the source and
observing the suite stay green.

Tests: `resolver` offline suite 587 passed / 0 failed, `npm run typecheck`
clean, `make test-local` exit 0. **Not** run: `make test-all` / `make test-vm`.
Worth running before deploy — this change alters fetch/retry behaviour on the
VPN hop that produced the original incident.

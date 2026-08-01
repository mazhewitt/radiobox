# Tier 1 RSS play intermittently misses on a large feed, and the turn dies with 422

Status: ready-for-agent (triaged 2026-08-01 — decision recorded below)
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

- `resolver/src/resolver/tiers/tier1Rss.ts` — the RSS fetch/parse and the
  deliberate no-fallback rule
- `resolver/src/playRoute.ts` — `/play/chosen`, which returns the 422
- `crates/radiobox-orchestrator/src/skills/bbc.rs` — maps it to a 502

## Related

- [[archive/09-mergedsearch-test-flake]] — the precedent: an apparent flake that was a
  real defect
- [[archive/07-sounds-exclusives-catalog]] — shipped the brand→episode path that could
  serve as a fallback
- [[archive/05-resolution-verdict-and-confirm]] — surfaced this; its group-5 gate is
  where the failure appeared

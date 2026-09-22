# Issue: transient BBC MediaSelector `selectionunavailable` added 11 s to /play

Status: ready-for-human (escalated 2026-09-22, scratch-loop: two attempts failed) — was: ready-for-agent (decided 2026-09-22, Maz: **last-known-good stream URL cache per live station**) — was: ready-for-human (re-triaged 2026-09-13) — the frequency data it was blocked on now exists (see Comments); mitigation choice (parallel mediaset fallback vs last-known-good stream cache vs progress filler) is the decision.
Priority: high
Reported: 2026-07-08
Reporter: mazda (prod incident, turn `a3578406-ffc7-471c-be50-b6cb0862fb10`)

## Symptom

"Play radio 4" took ~13 s wake-to-audio. The ack ("will do") came at +3 s,
then silence until Radio 4 started at +15 s. The gap sits almost entirely
in the resolver's `/play`: `orch.resolve dur_ms=11173`.

## Evidence (Loki, 2026-07-08 05:12:36–05:12:48 UTC)

```
resolver  POST /play (req-8ws) incoming 05:12:36.918
resolver  WARN MediaSelector returned non-success mediaset=pc
          vpid=bbc_radio_fourfm bbc_result=selectionunavailable
          request_url=https://open.live.bbc.co.uk/mediaselector/6/select/
            version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:bbc_radio_fourfm/
            format/json/cors/1 duration_ms=838
resolver  req-8ws completed 200 responseTime=11172ms
orch      span orch.resolve endpoint=/play dur_ms=11173 ok=true
```

The resolver recovered on its own (final 200), so this is latency, not an
outage — but 11 s of dead air after the ack is what pushed the user to
re-wake the box, which is what triggered the ghost turn (issue 02).

## Open questions (triage)

- What did the resolver spend the remaining ~10 s on after the 838 ms
  MediaSelector miss — retries with backoff, a different mediaset, or the
  browser (T3) tier? The Loki lines don't show the fallback steps; the
  resolver's own logs/code (`resolver/`) need a look to see whether the
  fallback ladder is sequential-with-generous-timeouts.
- Is `selectionunavailable` for `bbc_radio_fourfm` on `mediaset=pc`
  common? Worth a quick LogQL count over the archive before optimising:
  `{unit="radiobox-resolver.service"} |= "selectionunavailable"`.
- Live radio stream URLs are stable — should the resolver cache the last
  known-good stream URL per station and race the fresh MediaSelector
  lookup against it (serve cached, refresh in background)?

## Directions if promoted

- Tighten/parallelise the mediaset fallback (try `pc` +
  alternative mediasets concurrently, first success wins).
- Last-known-good stream URL cache per live station with background
  refresh, so a transient MediaSelector wobble costs ~0 s.
- Progress feedback: if resolve exceeds ~5 s, speak a "still working on
  it" filler so the user doesn't re-wake the box (directly mitigates the
  ghost-turn cascade in issue 02).

## Comments

**2026-09-13 (Claude, triage sweep):** Loki, last 30 days on the Pi: **19** `MediaSelector returned non-success …
selectionunavailable` warns, **all** for `bbc_radio_fourfm` on `mediaset=pc`,
on 15 distinct days. 12 of the 19 fall in a tight **04:30–06:00 UTC** band
(daily-ish: 08-17, 08-18, 08-19, 08-24, 08-26, 09-01 … 09-12), the rest are
mid-afternoon. So it is not rare and not random: Radio 4 FM's `pc` mediaset is
unavailable around the early-morning schedule boundary almost every day. What
is NOT yet known is whether these still cost ~10 s per play — the resolver's
live-radio fallback changed on 2026-08-08 (`bbc-vpn-uk-exit-blocked/03`), so
the next step is to join a few of these turn_ids to their `orch.resolve`
`dur_ms`. If they do, the last-known-good stream-URL cache is the cheapest of
the three directions and directly targets this pattern.

- 2026-09-22 (Maz, via Claude, batch triage): **decision — build the last-known-good stream-URL cache.** In `resolver/src/tiers/tier2MediaSelector.ts` (or the live-radio resolve path that calls it), keep the last successful stream URL per station in memory; on a MediaSelector non-success (`selectionunavailable` or any error/timeout) serve the cached URL at once and refresh the cache on the next success. A cold cache falls through to the existing ladder unchanged. Emit a span attr/log marker (e.g. `live.stream_source=cached|fresh`) so the hit rate is countable in Loki. Tests: unit tests on the cache (miss → cached URL, cold miss → existing behaviour, success refreshes), `make test-contracts` (no contract change expected), `make test-local`. Not required first: the `orch.resolve` duration join — the 04:30–06:00 UTC daily pattern is enough to justify the cheapest fix. Parallel mediasets and the progress filler stay out of scope.

- 2026-09-22 (Claude, scratch-loop escalation): **escalated to ready-for-human after two failed loop attempts.** Both dispatches of the implementer (opus-implementer) returned null — no output at all (no diff, no test run, no message), so nothing was landed and there is nothing to review. The working tree was reverted to clean after each attempt. This is a dispatch/harness failure rather than a finding about the fix itself; the last-known-good stream-URL cache decision above still stands and needs either a human implementer or a re-run once the implementer path is known to produce output.

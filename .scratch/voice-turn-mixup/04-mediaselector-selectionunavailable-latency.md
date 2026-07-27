# Issue: transient BBC MediaSelector `selectionunavailable` added 11 s to /play

Status: needs-info (re-triaged 2026-07-21) — blocked on prod Loki frequency count (how common is selectionunavailable?) and on accounting for the ~10 s after the 838 ms MediaSelector miss; mitigation choice (parallel mediaset fallback vs stream-URL cache vs progress filler) deferred until that data exists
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

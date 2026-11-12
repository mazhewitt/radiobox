# Issue: live radio takes ~6 s from stream open to first audio (was: transient BBC MediaSelector `selectionunavailable` added 11 s to /play)

Status: needs-info (measurement blocked 2026-11-12 — see Comments) — was: ready-for-agent — EVIDENCE PULL ONLY (refined 2026-11-11, Maz: retitled to the real bottleneck, mpv open → first audio; the loop pulls the `resolver.mpv.first_playing` distribution, writes the table, and relabels ready-for-human with a recommendation; see "## Refined 2026-11-11" at the bottom. No code change in this unit) — was: needs-info (re-triaged 2026-09-23 — the premise is wrong: `selectionunavailable` already falls back to the deterministic URL immediately and has done since 2026-05-03, so the ~10 s went somewhere else; see Comments) — was: ready-for-human (escalated 2026-09-22, scratch-loop: two attempts failed) — was: ready-for-agent (decided 2026-09-22, Maz: **last-known-good stream URL cache per live station**) — was: ready-for-human (re-triaged 2026-09-13) — the frequency data it was blocked on now exists (see Comments); mitigation choice (parallel mediaset fallback vs last-known-good stream cache vs progress filler) is the decision.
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

**2026-11-12 (scratch-loop measurement):** Two blockers, both stated in the issue as stop conditions. (1) The NAS `radiobox-logs` share is not mounted. /Volumes has no such entry and /Volumes/radiobox-logs/spans does not exist. The only SMB mounts are //shoebox@192.168.1.9/shoebox (~/mnt/shoebox) and ImportantFiles (~/mnt/importantfiles-ro), neither of which holds the span archive. Mounting it needs credentials and a user action. (2) DuckDB is missing: no `duckdb` CLI on PATH, and `import duckdb` raises ModuleNotFoundError in python3. The issue forbids falling back to Loki, and I did not approximate. Unblock by mounting `radiobox-logs` read-only at /Volumes/radiobox-logs (so RADIOBOX_SPANS=/Volumes/radiobox-logs/spans) and installing DuckDB (e.g. `brew install duckdb`). Nothing was written to the repo, so the issue file was not changed and no .sql recipe was committed, per the "write nothing into the repo" instruction.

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

- 2026-09-22 (Claude, scratch-loop escalation, second run — supersedes the "implementer returned null" note above; this run did produce diffs, and both were rejected by the critic): **escalated to ready-for-human after two failed loop attempts.** The working tree was reverted to clean after each attempt; nothing landed.
  - **Attempt 1** — critic finding (major), confirmed: *cached stream URL can be a signed, time-limited token; the cache had no TTL/eviction, contradicting the "stable URL" assumption the decision was built on* (`resolver/src/tiers/tier2MediaSelector.ts:188-217`). The implementation cached `fresh.stream_url` (the raw href picked by `pickLiveStreamUrl` from MediaSelector's response) in an in-memory `Map` with no expiry and served it verbatim on any later MediaSelector failure, however long ago it was captured (the resolver is long-running; the cache was only cleared by a test-only `resetLiveStreamCache()`). But the resolver's own code documents that these hrefs are signed and time-limited: `tier2MediaSelector.ts:53` ("returns signed time-limited HLS/DASH URLs (Akamai `__gda__` or Cloudfront Expires/Signature)"), and `mpvEvents.ts:183-190` shows a real captured example — `pc_hd_abr_v2_uk_hls_master.m3u8?__gda__=1785698703_…`, an epoch-timestamped token. The open question in this file that seeded the decision assumed "Live radio stream URLs are stable" without evidence, and the 2026-09-22 decision carried that assumption forward unquestioned. No TTL for `__gda__`/Cloudfront Expires has been measured anywhere in the repo (grep for gda/signed/expir finds only the mpvEvents.ts anecdote), and none of the new tests (`resolver/tests/tiers/tier2MediaSelector.test.ts:130-208`) exercised a `stream_url` with a query-string token — all fixtures used bare `.m3u8` paths, so an expired-token regression would not be caught. Meanwhile the pre-existing deterministic fallback (`deterministicLiveDashUrl`, `tier2MediaSelector.ts:127-130`) always builds a fresh, unsigned canonical URL from a fixed base. So the change could regress the exact incident it targets: instead of always falling back to a fresh unsigned URL on MediaSelector wobble, a warm cache would preferentially serve a possibly-stale signed URL that may 403 in mpv — silent dead air, worse than the pre-change 11 s-slow-but-eventually-successful path — with no span attribute or log to distinguish "served cached and it worked" from "served cached and mpv rejected it". **Required before this can land:** either (a) measure the actual `__gda__`/Cloudfront Expires TTL from a real captured URL and bound the cache with a matching max-age, falling through to `deterministicLiveDashUrl` when the cached entry is older than that TTL; or (b) if signed expiry turns out not to apply to the live master manifest specifically (as opposed to segment URLs), add a one-line comment recording that finding plus a test with a query-string URL proving the assumption, so the next reader isn't left resolving the contradiction between `tier2MediaSelector.ts:53` and the caching decision from scratch.
  - **Attempt 2** — the code and tests were reported done, but the critic confirmed a (major) finding on scratch-file bookkeeping: the loop's own rule requires the iteration to flip Status back to ready-for-agent/done and strike the prior escalation comment as superseded once a real diff with passing tests exists; the file on disk still read `Status: ready-for-human (escalated …)` with the harness-failure comment unstruck, so the tracker would have shown the fix as unimplemented/escalated even though code and tests landed in the working copy. The diff was not accepted and the tree was reverted. (It is also unclear from the run record whether attempt 2 addressed the attempt-1 TTL finding; a human should treat the TTL question above as still open.)
  - **Next step for a human:** answer the signed-URL TTL question (a or b above) first; then the cache can be re-dispatched with that constraint written into the decision.

- 2026-09-23 (Claude, triage): **premise contradicted by the code — back to needs-info; do not
  re-dispatch the cache.** `resolveLiveRadio` (`resolver/src/tiers/tier2MediaSelector.ts`)
  catches `selectionunavailable` and returns `deterministicLiveDashUrl(stationId)` with no
  further network call, and that catch has existed since `8c535c41` (2026-05-03) — i.e. it was
  live for the 2026-07-08 incident. The incident's MediaSelector call took **838 ms**
  (`duration_ms=838`), so the other ~10.3 s of the 11 173 ms `/play` was spent *after* the
  fallback URL was chosen (playback start / mpv open / zone routing / a wait on first audio) —
  a last-known-good cache would have replaced only the 838 ms. **Evidence owed before any fix:**
  the resolver-side breakdown of one slow `/play` (span timings between the MediaSelector warn and
  `request completed`), plus the `orch.resolve dur_ms` join for the 19 September-window warns to
  learn whether the ~10 s still happens at all. The signed-URL TTL question from the escalation
  is moot unless that evidence points back at MediaSelector.


- 2026-10-14 (Claude, recurrence — supplies the owed resolver breakdown): turn
  `65b09cec-5960-4c92-b167-b7e317fc206f`, "play radio 4" at 07:52 CEST, `orch.resolve dur_ms=6448`.
  Resolver spans for that `/play` (req-spp):

  | stage | dur_ms | notes |
  |---|---|---|
  | `resolver.tier1` | 0 | skip, `live_radio` |
  | `resolver.tier2` | 425 | **win** — MediaSelector `selectionunavailable` (419 ms) → deterministic URL; `feed=uk degraded=false feed_basis=probe_gb` |
  | `resolver.tier3` | 0 | skip, `live_radio_no_tier3` |
  | `resolver.mpv.first_playing` | **5812** | 58 polls, timeout 10 000 |

  So the 2026-09-23 re-triage holds: the MediaSelector miss costs ~0.4 s and the fallback is
  instant; **~90 % of the slow `/play` is mpv open → first audio** (gluetun/Nord tunnel, the Pi's
  marginal WiFi — see memory `pi-wifi-marginal-winerack` — and the DASH manifest/segment fetch).
  The refusal still happens a lot: on the Pi journal, 2026-09-14 → 10-14, 38 `selectionunavailable`
  warns on 17 of 31 days, almost all `bbc_radio_fourfm` on `mediaset=pc` (one each for
  `bbc_radio_three` and `bbc_radio_one`), clustered around 07:00–08:30 and 17:00–19:00 CEST.
  **Suggested reframe on next triage:** the issue is "mpv first-audio takes ~6 s on live
  radio", not MediaSelector. Next evidence: `resolver.mpv.first_playing` `dur_ms` distribution
  from the span archive, split by `selectionunavailable` vs a normal MediaSelector win (does the
  deterministic DASH URL start slower than the MediaSelector HLS URL?).

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent (evidence pull, no code)

### Decision (Maz)

Retitled: the problem is mpv open → first audio (~90 % of the slow `/play` in the 2026-10-14
sample), not MediaSelector. Queue the evidence pull below as a loop task. Its output is a table
plus a recommendation; the mitigation itself is a later decision.

### Task

**Source:** the NAS span archive (NDJSON, DuckDB-queryable), mounted as
`RADIOBOX_SPANS=/Volumes/radiobox-logs/spans` (or wherever the share is mounted on the host the
loop runs on). Recipe and examples: `deploy/nas/loki-grafana/README.md` §"Span archive",
`deploy/nas/loki-grafana/span-export/*.sql`. Read-only. If the share isn't mounted or reachable,
stop and say so (don't fall back to Loki, which only answers from the Pi, per memory
`loki-unreachable-from-laptop-query-via-pi`).

**Window:** the last ~60 days, Pi spans only. Note the archive gap: the exporter hung 2026-09-13 →
10-01 and was backfilled, so check row counts per day and say if any days are thin.

**Join:** `resolver.mpv.first_playing` (emitted in `resolver/src/firstPlaying.ts:54`; attrs
`timeout_ms`, `poll_count`, span `dur_ms`, outcome) carries no station. Join it to the same `/play`
request's `resolver.tier2` span (station, `bbc_result` / `selectionunavailable`, `feed`,
`degraded`, `feed_basis`) and, if available, to `orch.resolve` by turn_id. Work out the join key from the
data (request id / turn_id / timestamp adjacency); state which one you used and how many rows
didn't join. Keep **live radio only** (tier2 win on `live_radio`); on-demand/podcast plays are a
different path.

**Table to write into this issue's Comments:**

1. `first_playing` `dur_ms`: n, p50, p90, p99, max; count of timeouts or non-`playing` outcomes.
2. Split by station (Radio 4 FM vs the rest).
3. Split by MediaSelector result: refused → deterministic URL, vs MediaSelector's own URL. Does
   one start slower? (Note the format each path yields, DASH vs HLS, if the span says.)
4. Split by hour of day (CEST): do slow starts cluster at 07:00–08:30 / 17:00–19:00 with the
   refusals?
5. If `degraded:true` or the VPN readiness spans show anything, a line on that too.

**Then:** relabel this issue `ready-for-human` with a one-paragraph recommendation from:
(a) prefer the faster-starting URL type; (b) mpv start-up tuning (start nearer the live edge with a
smaller initial buffer; name the candidate options, don't change them); (c) a spoken "tuning in…"
filler past ~3 s; (d) do nothing, the slow tail is WiFi/tunnel (cross-check memory
`pi-wifi-marginal-winerack`). Keep any SQL used in `deploy/nas/loki-grafana/span-export/` as a
named `.sql` recipe so the numbers can be re-run after a fix.

### Done when

The table and recommendation are in this file, the `.sql` recipe is committed, and the status is
`ready-for-human`.

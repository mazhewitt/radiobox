## 1. Resolver catalog-match probe endpoint

Ships independently of the orchestrator work — an unconsumed additive endpoint, so it can
land and deploy first and the orchestrator probe never meets a resolver that lacks it.

- [x] 1.1 Failing test first: unit tests for a `catalogMatch(query)` function over an
      injected catalog — exact title hit returns `{pid, title, score}`; non-programme query
      ("billie eilish") returns `null`; duplicate titles resolve to the freshest
      `last_publish_date`; score is always in `[0, 1]`
- [x] 1.2 Implement `catalogMatch` reusing the canonical `scoreTitle` and the existing
      freshness tie-break (share the merged path's token pass rather than forking a second
      scorer — the programme's whole point is one scorer, `2026-07-12-unify-candidate-scoring`)
- [x] 1.3 Route test first, then `GET /catalog/match?q=` wired to it: 200 + body on a hit,
      200 + `null` on a miss, 400 on missing/blank `q`
- [x] 1.4 Assert the probe does no I/O: no outbound fetch, no browser page acquired
- [x] 1.5 `make test-local` green

**Known gap carried forward (systemic, not introduced here):** no resolver test boots the
real `src/index.ts` app — every route test hand-builds a bare Fastify instance and
registers the route function directly, because `index.ts` calls `start()` (and therefore
`app.listen`) at module scope. So deleting the `registerCatalogMatchRoute(app)` wiring line
would break production without failing a test. Fixing it means extracting a `buildApp()`
seam from `index.ts`, which is a refactor of its own and out of scope for this change.

## 2. Explicit provider clues (orchestrator)

- [ ] 2.1 Failing tests first: "play the archers on the bbc" claims BBC with subject
      "the archers"; "play taylor swift on spotify" claims Spotify with subject
      "taylor swift"; "play radio 4 on the bbc" still resolves as the live station
- [ ] 2.2 Add the clue patterns to `skills/bbc.rs` and `skills/spotify/intent.rs`, ordered
      after the station patterns
- [ ] 2.3 Regression: `picker_advertised: false` for Spotify stays false
- [x] 2.4 Closed generic-BBC vocabulary, fully anchored, claiming before the probe:
      "the radio" → live `bbc_radio_fourfm`; "the news" → brand `p002vsmz` (BBC News, the
      World Service bulletin). Four phrase shapes mirroring `STATION_PATTERNS`
      (`play the X`, `put/stick/turn the X on`, `i want to listen to the X`, bare `the X`)
- [x] 2.5 Anchoring regression: "play the news quiz" / "play the news agents" do NOT claim
      the generic vocabulary (they are titles, not the vocabulary — an unanchored pattern
      would hijack every "The News …" programme)
- [x] 2.6 Widen the resolver's raw-PID passthrough from `^b[0-9a-z]{7}$` to
      `^[bmp][0-9a-z]{7}$` (`resolver/src/mergedSearch.ts:43`) with a unit test — today it
      rejects `p002vsmz`, so the claim cannot hand a p-prefixed brand PID to the play path
      at all. The Sounds-only index will emit p- and m-prefixed PIDs too

**Open risk surfaced by the 2.6 critic pass, needs a decision before group 3 routes music
to Spotify.** The raw-PID passthrough infers "this is a PID" from the *string shape*, so
any single 8-character word matches it. That was already true for `b` ("birthday"), and
widening to `[bmp]` roughly triples the exposed vocabulary — "midnight", "portrait",
"platform", "musician" all match `^[bmp][0-9a-z]{7}$`. Such a query short-circuits the
catalog scan entirely and resolves as a brand PID, so "play midnight" (a plausible song
request) never reaches the title scorer or, later, Spotify. Options: require at least one
digit (real PIDs almost always carry one; a digit-free English word then can't collide),
or carry the PID in an explicit field rather than inferring it from the name — the latter
is a cross-service contract change and needs its own delta. Not blocking today, because
bare-play does not yet route to Spotify (D6).

## 3. Index probe before the picker (orchestrator)

- [ ] 3.1 Failing tests first, with a stubbed probe client: strong match → BBC + PID;
      named subject, no match → Spotify; generic "play some music" → picker, unchanged;
      probe timeout / non-200 / connection error → picker, unchanged
- [ ] 3.2 Probe client with a tight timeout, called after the claim phase and before the
      picker, gated to utterances shaped like a play command
- [ ] 3.3 Define and test the "names a specific subject" gate that keeps generic music
      requests off the elimination path. **Open design work, deliberately deferred to this
      group and flagged on the record:** promotion settled the two poles ("play more or
      less" → BBC, "play billie eilish" → Spotify, "play some music" → picker) but not the
      middle ground a household actually says — "play some jazz", "play the radio", "play a
      podcast", "play something". Settle those with the user (or from the activations
      sample) before implementing; do not invent the boundary from the two poles alone
- [ ] 3.4 Record the probe outcome (score, decision, path) in the activations buffer so the
      threshold can be re-tuned from real data rather than argument

## 4. Gates and landing

- [ ] 4.1 Routing corpus additions (`.scratch/picker-classifier-corpus-growth/` harness):
      "play billie eilish" → spotify; "play more or less" → bbc/PID; both clue phrasings;
      probe-timeout case → picker unchanged
- [ ] 4.2 `make test-local` green
- [ ] 4.3 `make test-all` green [vm]
- [ ] 4.4 Update `.scratch/search-improvements/02-provider-routing-index-probe.md` and the
      programme README to point at this change

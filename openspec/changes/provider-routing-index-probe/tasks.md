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
      "the radio" → live `bbc_radio_fourfm`; "the news" → the Global News Podcast
      `p02nq0gn` (the BBC News brand p002vsmz is not playable — see 2.7). Four phrase shapes mirroring `STATION_PATTERNS`
      (`play the X`, `put/stick/turn the X on`, `i want to listen to the X`, bare `the X`)
- [x] 2.5 Anchoring regression: "play the news quiz" / "play the news agents" do NOT claim
      the generic vocabulary (they are titles, not the vocabulary — an unanchored pattern
      would hijack every "The News …" programme)
- [x] 2.6 Widen the resolver's raw-PID passthrough from `^b[0-9a-z]{7}$` to
      `^[bmp][0-9a-z]{7}$` (`resolver/src/mergedSearch.ts:43`) with a unit test — today it
      rejects `p002vsmz`, so the claim cannot hand a p-prefixed brand PID to the play path
      at all. The Sounds-only index will emit p- and m-prefixed PIDs too

- [x] 2.7 Retarget "the news" after VM verification. The obvious target — the BBC News
      brand `p002vsmz` the user pointed at — is **not playable**: a brand PID has no media
      of its own (`/sounds/play/p002vsmz` → 404) and tier3 cannot extract a VPID, so the
      turn failed outright on the dev VM (`resolve_failed … tried: tier3`). The brand's
      only child is the Global News Podcast `p02nq0gn`, which is in the directory with a
      live feed and resolves on tier1 — confirmed against the deployed resolver
      (`/catalog/match?q=Global News Podcast` → score 1.0). Decided with the user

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

Rewritten 2026-07-27 to D4/D6. The "names a specific subject" gate is **dissolved**: D4
settled the taxonomy (one 0.9 threshold decides) and D6 gates the Spotify elimination
default on `.scratch/search-improvements/07-sounds-exclusives-catalog`. So this group ships
the narrow half only — a confident catalog match routes to BBC, and **every other outcome
keeps today's behaviour exactly**. Nothing here routes anything to Spotify. That makes the
group a pure improvement *in routing terms*: the win is dropping the ~600 ms picker LLM off
confident bare-play turns.

**Latency, stated honestly rather than claimed away.** "Byte-identical" is about the
routing decision, not the clock. A play-shaped utterance that no skill claims now pays the
probe before the picker: normally a few ms (an in-memory scan over LAN), but up to the
300 ms client timeout if the resolver is slow, wedged or too old to serve the route. That
cost lands on exactly the turns that miss — including Spotify-bound ones like "play some
jazz". It is bounded by construction and now visible in the trace via the
`orch.catalog_probe` span rather than hidden in the gap before `voice.intent`. Racing the
probe against picker preparation would remove even that, and is deliberately not done here
— it is a bigger change and belongs on its own record.

- [x] 3.1 Probe client as a self-contained unit: `GET /catalog/match?q=` against the
      resolver with a tight timeout, returning `Option<CatalogMatch { pid, title, score }>`.
      Failing tests first, wiremock-driven: 200 + body → parsed match; 200 + `null` → no
      match; 400/404/500 → `None`; timeout → `None`; connection refused → `None`;
      unparseable body → `None`. **Every failure mode collapses to `None`** — the caller
      cannot distinguish "resolver said no" from "resolver is down", because both must
      degrade to today's picker path (a new orchestrator against an old resolver gets a 404
      here)
- [x] 3.2 Call the probe at the claim→picker seam in `skills/mod.rs::route` (between
      phase 1 and phase 2), gated to utterances shaped like a play command. Score ≥ 0.9 →
      dispatch `BbcSkill` with the match; anything else (including `None`) → fall through to
      the picker, byte-identical to today. **Dispatch carries the matched _title_, not the
      PID**: `ResolvedPlayable::Audio` is the name as the user said it and is what the
      spoken confirmation is formatted from, so a PID there makes the assistant say
      "Playing b006qshy". The title re-scores 1.0 through the same scorer and freshness
      tie-break `catalogMatch` already applied, so it resolves to the same entry
- [x] 3.3 New `RoutePath` variant for the probe-routed path — `claimed` and
      `picker_routed` both misdescribe it. **Cross-language:** `route_path` is parsed by
      `tools/turn_audit/src/report.py` and its tests, and is spec'd under `turn-audit` and
      `activations-buffer`; check whether either needs a delta before adding the variant
- [ ] 3.4 Record the probe outcome (score, decision, path) in the activations buffer so the
      0.9 threshold can be re-tuned from real data rather than argument

## 4. Gates and landing

- [ ] 4.1 Routing corpus additions (`.scratch/picker-classifier-corpus-growth/` harness):
      "play billie eilish" → spotify; "play more or less" → bbc/PID; both clue phrasings;
      probe-timeout case → picker unchanged
- [ ] 4.2 `make test-local` green
- [ ] 4.3 `make test-all` green [vm]
- [ ] 4.4 Update `.scratch/search-improvements/02-provider-routing-index-probe.md` and the
      programme README to point at this change

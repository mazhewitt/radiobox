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

**Rewritten 2026-08-02 (mazda's call), because the premise was wrong.** These three
tasks specified adding explicit provider-clue patterns. Routing by clue **already
works**, by a different mechanism than the tasks proposed — so implementing them
would have added a second, redundant mechanism, and closing them as obsolete would
have buried two real findings. They are now characterisation tests over the existing
behaviour. Verified by execution, not by reading: each assertion below was run, and
the two non-trivial ones were mutation-tested (break the regex → red; restore → green).

- [x] 2.1 Pin the routing that already works, and its mutual exclusivity.
      `matches_bbc_keyword` (`\bbbc\b`) claims "play the archers on the bbc";
      `SPOTIFY_CLAIM_RE` (`\b(spotify|album|track|artist|playlist|podcast)\b`) claims
      "play taylor swift on spotify"; **neither fires on the other's phrasing**, so
      registration order never breaks a tie. That last property is the one worth
      pinning — adding a word to either alternation could silently create an overlap.
      Test: `explicit_provider_clue_claims_the_named_provider_and_only_that_one`
- [x] 2.2 ~~Add the clue patterns~~ **Not done, deliberately** — there is nothing to
      add. Instead, pin the half that genuinely does NOT work: the subject keeps the
      clue (`extract_play_subject("play the archers on the bbc")` →
      `Some("the archers on the bbc")`, where 2.1 originally asked for
      `"the archers"`). `PLAY_COMMAND_PATTERNS`' `^play (?P<subj>.+)$` is greedy to
      end-of-utterance. Not user-visible — the skill still claims — but the subject is
      what the index probe is asked, so the most explicit "this is BBC" phrasing is the
      one most likely to miss the ≥0.9 short-circuit and pay for the picker LLM this
      change exists to remove. Pinned as a known gap by
      `explicit_provider_clue_is_left_in_the_play_subject_today`, written to fail when
      fixed. Tracked in `.scratch/search-improvements/14-play-subject-keeps-the-provider-clue.md`;
      not fixed here because it changes a routing input and wants its own decision.
      Also pinned: 2.1's third assertion is **false as written** — "play radio 4 on the
      bbc" does NOT resolve as the live station, because `STATION_PATTERNS` is anchored
      `^…$` by design (D7/2.5) and the trailing clue takes it out of the closed
      vocabulary; it falls through to the scoped LLM. Relaxing the anchor to "fix" this
      would re-open the hijack 2.5 closed, so the anchoring is pinned instead.
      Test: `station_phrasing_with_a_trailing_provider_clue_is_not_a_regex_station_match`
- [x] 2.3 Regression: `picker_advertised: false` for Spotify stays false — **already
      covered**, no new test needed. `registry_picker_advertised_set_matches_pre_change`
      (`skills/assembly_snapshot_tests.rs:189`) asserts exact set equality over the
      picker-advertised ids, and "spotify" is absent from the expected set, so the
      assertion fails the moment Spotify becomes advertised.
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

      **REVERSED 2026-08-02, and the reasoning above has two errors worth keeping.**
      (a) "A brand PID is not playable" was true when written and was made false by
      **D12** later in this same programme — `resolver/src/resolver/brandEpisode.ts`
      resolves a brand through the Programmes JSON API at play time. Nothing revisited
      2.7 when that landed. (b) "The brand's only child is the Global News Podcast" is
      simply wrong: `p002vsmz`'s children are the hourly five-minute World Service
      bulletins, and `p02nq0gn` is a different series. Verified live 2026-08-02:
      `/programmes/p002vsmz/episodes/last.json` → `w1730nkr332cmpz` →
      `/playlist.json` → vpid `p0p128cm`. `NEWS_PROGRAMME_PID` is now `p002vsmz`;
      the trade (slower tier3 path, much shorter and more news-like content) was put to
      mazda and accepted. The route needs no new code — the raw-PID passthrough
      widened by 2.6 emits `/sounds/brand/<pid>`, which is exactly what reaches
      `resolveBrandEpisodeVpid`. So 2.6 turns out to have been the enabling step for
      the target 2.7 rejected.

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
- [x] 3.4 Record the probe outcome (score, decision, path) in the activations buffer so the
      0.9 threshold can be re-tuned from real data rather than argument
      **Closed 2026-09-13 as satisfied by the `orch.catalog_probe` span, not a buffer field.**
      The span already carries `attrs.outcome` (`routed` / `below_threshold` / `miss_or_error`)
      and `attrs.score` on every probe, and it lives in Loki for ~90 days — the activations
      buffer is a capped ring on the Pi, so a field there would hold *less* data than the span
      does. The re-tuning question is answerable today; 30-day Pi distribution at close:
      6 `routed` (all 1.0), 24 `below_threshold` (scores 0.16–0.60, modal 0.33 and 0.60),
      5 `miss_or_error`. Nothing sits between 0.60 and 1.0, so 0.9 is not cutting anything
      close today. The skill-routing delta was reworded to name the span as the data source.

## 4. Gates and landing

- [x] 4.1 Routing corpus additions (`.scratch/picker-classifier-corpus-growth/` harness):
      "play billie eilish" → spotify; "play more or less" → bbc/PID; both clue phrasings;
      probe-timeout case → picker unchanged
      **Closed 2026-09-13, pinned as router tests rather than corpus rows.** `sounds/manifest.toml`
      is WAV-backed (every entry needs a recording) and its matrix test is `#[ignore]` behind
      a live Ollama, so it is the wrong surface for routing invariants. Each case is a
      wiremock-driven test in `skills/router_tests.rs` / `resolve/catalog_probe.rs`:
      "play more or less" → `confident_match_dispatches_bbc_and_skips_picker_entirely`;
      below-threshold and miss → `match_below_threshold_falls_through_to_picker`,
      `probe_miss_falls_through_to_picker` (picker unchanged); probe timeout → the
      `catalog_probe` timeout→`None` unit test composed with the miss test; both clue
      phrasings → `explicit_provider_clue_claims_the_named_provider_and_only_that_one`.
      "play billie eilish" → **spotify is not a valid expectation** — D6 defers the
      elimination default, so the correct assertion today is "falls through to the picker",
      which the miss test covers; the delta's scenario was corrected to say so.
- [x] 4.2 `make test-local` green (2026-09-13: `make test-local` exit 0 — 1404 Rust tests + resolver/satellite/deploy-lib suites + all tripwires green; VM leg `make test-vm` exit 0 after one re-run — first run failed in `episode-topic-e2e` leg (c) on a timing collision now filed as `.scratch/list-turn-outlives-listen-watchdog/01`, and a leftover fixture-mode `wakeword.env` filed as `.scratch/vm-test-suite-gaps/02`; neither relates to this change)
- [x] 4.3 `make test-all` green [vm] (same run as 4.2)
- [x] 4.4 Update `.scratch/search-improvements/02-provider-routing-index-probe.md` and the
      programme README to point at this change (2026-09-13: the issue file now lives at
      `.scratch/search-improvements/archive/02-…`; its Status line and the README's §1 and §4
      point at this archived change)

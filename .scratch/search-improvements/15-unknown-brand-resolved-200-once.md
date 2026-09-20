# `/resolve` returned 200 for a deliberately nonexistent brand, once, and took 9.3s doing it

Status: done (implemented 2026-09-20; the VM integration test that flaked is the live proof on the next `make test-vm`) — decided 2026-09-20: gate as proposed. When `tier1_count` is 0 and every merged row arrived via tier-3 brand promotion, require a title-similarity floor between the query and the promoted brand title before serving; below it return 404 `unknown_entity`. Real brand queries with any RSS hit are untouched. Reproduction: `resolver/tests/integration/podcast.integration.test.ts` ("returns 404 with unknown_entity for nonexistent brand"); add a unit test over the merge with a fixture of the four promoted rows from the 2026-09-13 log. Keep the brand probes as they are (latency is a separate concern).
Reported: 2026-08-02
Reporter: claude (a `make test-all` failure during the news-retarget deploy)

## What

`resolver/tests/integration/podcast.integration.test.ts` — *"returns 404 with
unknown_entity for nonexistent brand"* — failed:

```
POST /resolve {kind: "audio", name: "nonexistent-brand-12345-xyzzy"}
AssertionError: expected 200 to be 404
  duration: 9270ms
```

The name is deliberate nonsense. A 200 means the resolver found *something*
playable for a string that matches nothing.

## Why it is not obviously test noise

Two signals, and the second is the interesting one:

1. **It did not reproduce.** Called directly against the VM resolver moments
   later, the same body returned the expected
   `404 {"kind":"unknown_entity","message":"No matching programme found for
   query: nonexistent-brand-12345-xyzzy"}`. A `make test-vm` re-run passed the
   whole file.
2. **It took 9.3 seconds.** The passing re-run completed the *entire* 9-test
   integration file in 9.72 s; the failing run's single test took 9.27 s of a
   21.46 s file. So the failing path was dramatically slower than the passing
   one — that is the shape of a fallback that normally never runs. A fast 404
   is "nothing matched"; a slow 200 is "something eventually answered".

The obvious candidate is the **tier3 browser** path: `mergedSearch` finds no
catalog or index candidate, and something downstream still reaches the browser
extractor, which finds a page for a junk query. That is a hypothesis, not a
finding — nobody has looked at the spans for the failing turn.

## Why this is recorded rather than waved away

`archive/09-mergedsearch-test-flake` in this very programme was an apparent
flake that turned out to be a real defect (live network I/O in a unit test),
and the README states the rule outright: *"Precedent from `09` says treat an
apparent flake as real until measured."* `12-tier1-rss-play-miss` is a second
instance of the same rule paying off.

A resolver that occasionally returns a playable stream for a nonsense query is
the "confidently wrong" failure mode the whole verdict layer exists to prevent,
so a one-in-N 200 here matters more than the flake rate suggests.

## What would settle it

1. Re-run the integration file in a loop (say 20×) against the VM resolver and
   count 200s. If it never recurs, look at (2) anyway.
2. The spans are the answer, not the status code: for a failing turn, read
   `resolver.tier1` / `tier2` / `tier3` and see which tier won and with what
   `vpid_source`. If `tier3` won with `vpid_source: browser`, the hypothesis
   above is confirmed and the fix is a guard on what the browser path is
   allowed to accept.
3. Check whether the resolver had just restarted. This ran shortly after a
   `deploy-vm`, so a cold or partially-warm catalog/programmes index is a
   plausible contributing condition — and if so it is a **startup-window**
   defect, which is worse than a flake because every deploy opens one.

## Where it lives

- `resolver/tests/integration/podcast.integration.test.ts:184-195` — the test
- `resolver/src/mergedSearch.ts` — candidate assembly
- `resolver/src/resolver/cascade.ts:130-180` — the tier3 branch and its browser
  fallback

## Related

- [[archive/09-mergedsearch-test-flake]] — the precedent: apparent flake, real defect
- [[12-tier1-rss-play-miss]] — same rule applied, same programme
- [[README]] — the "treat a flake as real until measured" convention

## Comments

- 2026-09-12 (Claude, `bbc-episode-navigation` final `make test-vm`): recurred once
  more — `POST /resolve {kind: audio, name: nonexistent-brand-12345-xyzzy}`
  returned 200 during the VM leg; an immediate manual re-run of the same
  request on the VM returned the expected 404 `unknown_entity`. Same
  intermittent shape as the original report; not caused by that change (its
  cascade edit touches only the `audio_candidate` Tier 1 branch).

## Comments

**2026-09-13 21:53 (third occurrence, during the `test-vm` leg after landing
b00c32e6):** resolver container log captured for the request
(`podman logs radiobox-resolver`, 19:54:21Z; the VM's systemd journal has no
resolver lines — it is a Quadlet container, use `podman logs`):

```
"merged audio search": rank_path_pre="merged" tier1_count=0 tier3_count=21
  programmes_index_count=0 tier3_brands_probed=10 tier3_brands_promoted=4
  merged_count=21 short_circuited_tier3=false chosen_programme_id=null
  query="nonexistent-brand-12345-xyzzy"
resolver.tier1 outcome=win; tier2/tier3 skip_reason=tier1_path
POST /resolve statusCode=200 responseTime=14087 ms
```

So the 200 is the merged path serving a tier-3-promoted brand as a "tier 1
win" for a query that matched nothing by title; the 9-14 s is the ten brand
probes. It reproduces whenever Sounds search returns hits for the nonsense
string, which is why it is intermittent across runs but never "on demand"
against a cold search. The first `test-vm` of the same evening (same images'
code) passed the test. Unrelated to the orchestrator change that was landing.


- 2026-09-20 (Maz, via Claude): **decision — gate as proposed**, narrow form only
  (no change to when the brand probes run). Agent scope: in the merge step that
  sets `rank_path_pre="merged"`, if `tier1_count == 0` and all merged rows carry
  the tier-3-promotion provenance, compute a title similarity (normalised
  token overlap / Dice or similar, already-available helpers preferred) between
  `query` and each promoted title; drop rows below the floor; if none remain,
  return the existing `unknown_entity` 404. Log the gate decision on the
  "merged audio search" line (`relevance_gate=dropped:N kept:M`). Unit test with
  a fixture of the four promoted rows + the nonsense query → 404; a positive
  fixture (query ≈ promoted title) → still served. The integration test stops
  flaking. Then regenerate contracts if any response shape changes (`make test-contracts`).

- 2026-09-20 (scratch-loop, opus-implementer + critic): **done — with a recorded
  scope change.** The decision's precondition ("all merged rows carry tier-3
  promotion") does not hold on its own evidence (2026-09-13 log: 21 merged, 4
  promoted). The real mechanism: `pickBestCandidate` starts at -1 and returns
  the top candidate even at score 0, so any fuzzy Sounds hit for a nonsense
  query was auto-played; the promoted brand was simply first. Shipped instead:
  in `resolveAudioBySearch` (legacy `POST /resolve`/`/play {kind:audio,name}`
  only) refuse with the identical `unknown_entity` 404 when the chosen
  candidate's emitted score is ≤ 0 (no shared non-stop token); no tunable; brand
  probes untouched. `/resolve/candidates` deliberately NOT gated — the spec's
  "deterministic score SHALL NOT on its own refuse a non-empty set" binds the
  orchestrator's ranking of that list (critic agreed the reading is sound;
  suggested tightening the spec wording — not done here). The refusal now emits
  the tier1(miss)/tier2(skip)/tier3(skip) triad with `miss_reason`/`skip_reason`
  `no_relevant_candidate` (or `no_candidates` for the pre-existing empty case,
  which previously emitted no spans at all — critic blocker fixed). Observability:
  "merged audio search" line gains `relevance_gate=dropped:N kept:M` (descriptive
  on the candidates path). Tests: `resolverModule.test.ts` (3 new + 2 extended
  with span assertions; RED→GREEN, mutation RED), `searchAudioLog.test.ts` (3).
  `contracts/` unchanged. Phonetic-only candidates with zero token overlap are
  refused on this path (spec: never auto-play a sound-alike); one WITH overlap is
  not caught — pre-existing, noted in the code comment.

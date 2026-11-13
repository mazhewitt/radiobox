# A garbage audio name resolves to a real podcast on one shared token ("brand")

Status: ready-for-human (deployed to the Pi 2026-11-13 20:00 CET; machine check of cold Tier 3 resume passed on the Pi, see Comments; one spoken "resume the BBC" by Maz closes it) — was: code landed 2026-11-13 (both units); Pi deploy + human check outstanding: "resume the BBC" after a cold Tier 3 session — was: ready-for-agent (unit 1 landed 2026-11-13; remaining: unit 2, the resolver coverage floor, plus the Pi check) — was: ready-for-agent (re-queued 2026-11-13, Maz — **"resume the BBC" must keep working: the resume fallback sends the programme label first (new unit 1, orchestrator), then the coverage floor lands (unit 2, resolver)**; two serial units, read "## Re-queued 2026-11-13" before the Refined section) — was: ready-for-human (escalated 2026-11-12, scratch-loop: two attempts failed) — was: ready-for-agent (refined 2026-11-11, Maz — **option A: query-coverage floor on the legacy auto-play path**; priority lowered to low, see "## Refined 2026-11-11" at the bottom) — was: needs-triage
Priority: low (re-rated 2026-11-11: no longer reds the gate, and prod voice doesn't use this path; see Refined) — was: medium
Reported: 2026-10-10
Reporter: Claude, during the whatsmeow hotfix VM gate

## Symptom

`make test-vm` → `resolver/tests/integration/podcast.integration.test.ts`
"returns 404 with unknown_entity for nonexistent brand" now gets **200**:

```
POST /resolve {"kind":"audio","name":"nonexistent-brand-12345-xyzzy"}
→ 200 tier1 "Fame Under Fire: Russell Brand on Trial — Russell Brand Trial: All You Need To Know"
```

The resolver image is unchanged (`debian-trixie-a913150`, the same bytes as the
Pi), so the trigger is live data: a new BBC podcast whose title contains
"Brand". The input shares one token with it ("brand"), and the other three
tokens (`nonexistent`, `12345`, `xyzzy`) match nothing, yet tier1 accepts the match.

## Prior art

`archive/15-unknown-brand-resolved-200-once.md` covered the same test, fixed
2026-09-20 with a title-similarity floor. That floor only applies when
`tier1_count == 0` and every row came from tier-3 brand promotion. Today's
hit is **tier1** (an RSS candidate), so it goes around that gate. The fix
probably extends the same floor to tier1 catalog/RSS matches rather than adding
a new mechanism.

## Likely cause

The tier1 / catalog fuzzy match scores token overlap without requiring that
most of the *query's* tokens are covered (or without a minimum score relative
to query length). A 1-of-4 token hit should be a miss.

## Fix sketch (TDD)

- Unit test on the matcher with an offline catalog fixture containing
  "Fame Under Fire: Russell Brand on Trial": `nonexistent-brand-12345-xyzzy` → no
  match. Real short names ("The Archers", "More or Less") still match.
- Then tighten the acceptance rule (query-coverage threshold), and check the
  `search-improvements` corpus doesn't regress.

## Files

- `resolver/` tier1 catalog / RSS matcher (locate the scorer first)
- `resolver/tests/integration/podcast.integration.test.ts:184`

## Re-queued 2026-11-13 (Maz's decision; the unit detail is Claude's sharper spec)

### Decision (Maz, 2026-11-13)

"I need resume the bbc, we need to make that work." The coverage floor must not cost
"resume the BBC". So the escalation's first option is taken: the resume fallback is fixed
**first**, as its own orchestrator unit, and the floor lands after it. Recording the regression as
an accepted trade is rejected.

This corrects "Facts checked 2026-11-11" below: the claim that the resume fallback "re-resolves by
the recorded canonical title, so a coverage floor can't hurt it" is **wrong**. It sends the play
envelope title (see Comments, attempt 1, last finding). Where this section differs from the
Refined section, this section wins.

### Unit 1 — resume fallback sends the programme label (orchestrator; lands first)

- In `crates/radiobox-orchestrator/src/playback_ops/resume.rs`, the on-demand arm with no episode
  identity (the `_ =>` arm commented "Legacy / Tier 3", about line 225) calls
  `resolve::play(.., ContentType::Audio, &last.station_or_title)`. Change it to send
  `programme_label`, which that function already computes from `LastBbc::programme_label()`
  (`server.rs:384`: the recorded `programme_title`, else the left half of a
  "<programme> — <episode>" title, else the title unchanged).
- **Failing tests first**, in `playback_ops/resume_tests.rs`. Assert on the body of the resolver
  `/play` request, and load every resolver response with `resolve::contracts::contract(...)`
  (never a hand-typed body):
  - a cold memory with no `programme_id`/`episode_pid`, no `programme_title`, and
    `station_or_title` = "In Our Time — The Battle of Hastings and the Norman Conquest" sends
    the name "In Our Time";
  - a cold memory with `programme_title` = "In Our Time" and a bare episode title in
    `station_or_title` sends "In Our Time";
  - a bare title with no `programme_title` is sent unchanged. This is the known residual: a
    pre-upgrade memory that holds only an episode title. Say so in the test's comment.
  - The spoken confirmation is unchanged (it already uses the programme label).
- Mutation check: putting `&last.station_or_title` back turns the first two tests red.
- Live radio and the episode-identity arm (`play_chosen`) are not touched.

### Unit 2 — the coverage floor (resolver; only after unit 1 is on main)

The Refined section's scope stands, with these corrections from the two failed attempts:

- **Check first** that unit 1 is on main (`resume.rs` sends the programme label). If it is not,
  return blocked.
- **Boundary tests, exactly as the decision wrote them:**
  - query "archers omnibus" against the title "The Archers" (query coverage exactly 0.5) **must
    resolve**. The earlier attempt used the title "The Archers Omnibus" (coverage 1.0), which
    tests nothing at the boundary;
  - a three-token query that shares one token with the title (0.33) **must 404**;
  - the mutations `MIN_QUERY_COVERAGE = 1.0`, `= 0.3`, and `<` → `<=` at the comparison must each
    turn a test red. Drop the misleading score column from the test table.
- **Resume shape:** add rows showing "In Our Time" against the title "In Our Time" resolves, and
  that "In Our Time — The Battle of Hastings and the Norman Conquest" against "In Our Time" is
  refused. The second row documents why unit 1 had to land first.
- **One predicate, one place.** Put `MIN_QUERY_COVERAGE` next to `queryCoverage` in
  `candidatePick.ts`. The `relevance_gate` log line in `searchAudio.ts` must count kept/dropped
  with the same predicate as the gate, so it cannot log `kept:1` for a request the resolver then
  404s. Add a `searchAudioLog.test.ts` case (one shared token, coverage below 0.5, counted as
  dropped). Fix or delete `relevanceScore`'s stale docstring.
- **The VM integration case is gate-only.** The restored probe in
  `resolver/tests/integration/podcast.integration.test.ts` runs only with
  `RADIOBOX_LIVE_INTEGRATION=1` against the deployed VM image, in the final `make test-all`. It
  cannot be mutation-tested inside the unit, and attempt 2 failed on that alone. Add the case,
  but **do not list it in the tests handed to the mutation stage**; name it in the summary as
  "gate-only, proven by the final test-all". The offline vitest tests are the mutation surface.

### Done when

- `make test-local` is green after each unit; `make test-all` on the Studio is green, including
  the restored VM probe.
- **A Pi check is now needed** (this replaces "No Pi check needed" below): after the Pi deploy,
  play an on-demand programme that has no feed (a Tier 3 item), say "stop", leave it until the
  session is cold, then "resume the BBC" plays the programme again.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decision (Maz)

**Option A: a small fix.** Replace the "at least one shared word" floor with a query-coverage floor.
Priority is now low (the facts below), but the fix is cheap, offline, and makes the CI VM gate
trustworthy on the path it actually exercises.

### Facts checked 2026-11-11

- **The gate is not red any more:** `03f15b85` (2026-10-10) changed the VM probe name to
  `zqxvj-48213-xyzzy` (`resolver/tests/integration/podcast.integration.test.ts:184`). The matcher
  itself was not changed.
- **The floor is in `resolver/src/resolver/cascade.ts:119-139`:** `relevanceScore(name, chosen) <= 0`
  → 404 `unknown_entity`. One shared non-stop token passes. The canonical scorer is `scoreTitle` in
  `resolver/src/resolver/candidatePick.ts:90` (symmetric min of query and title coverage, with a
  `SINGLE_TOKEN_CAP`); `normalizeTokens` drops stop words.
- **The issue's "tier1 RSS" framing is not quite right.** The floor gates the **legacy auto-play**
  path (`/resolve` and `/play` with `{kind:"audio", name}`) for every candidate source. The
  candidate-list path (`/resolve/candidates`) is deliberately not gated.
- **Who uses the legacy path:** with `radiobox_on_demand_ranking: "on"` (`group_vars/all.yml:320`,
  so the Pi) the orchestrator's voice and MCP plays go through `on_demand::execute` (candidates +
  ranker). The legacy path runs when ranking is off (`ci_vms.yml:19` → the CI VMs, so the VM
  integration tests) and in the resume fallback (`playback_ops/resume.rs:227`, which re-resolves
  by the recorded canonical title, so a coverage floor can't hurt it).

### Scope (one unit, resolver only)

1. **Unit tests first** (vitest, offline, next to the existing `candidatePick`/cascade tests):
   - `nonexistent-brand-12345-xyzzy` against a fixture candidate "Fame Under Fire: Russell Brand on
     Trial" → 404 `unknown_entity`, with the tier1 miss reason `no_relevant_candidate`.
   - Real names still resolve: "the archers", "more or less", "today", "in our time", a
     single-token query against a longer title, and a query with one extra word ("archers omnibus"
     → The Archers).
2. **Floor:** a candidate auto-plays only when the share of the **query's** normalised tokens found
   in its title is **≥ 0.5** (name the constant; say in a comment why this differs from
   `scoreTitle`'s symmetric score: long titles mustn't punish short real queries). Keep the
   empty-candidate and phonetic-only refusals as they are. Do **not** touch the candidates path or
   the score carried on each candidate (the orchestrator's thresholds read it).
3. **Corpus check:** run every legacy-path name in the existing resolver tests and fixtures, and the
   `search-improvements` corpus if one is loadable offline, through the new floor; **no** real
   name may flip to 404. If one does, stop and report it.
4. **Restore the regression probe:** add a second VM integration case using a name with one real
   dictionary word (e.g. `nonexistent-brand-12345-xyzzy`) that must 404, keeping the no-word probe
   too. Its comment says the floor, not the probe name, is what keeps it green.
5. Mutation-check: reverting the floor to `<= 0` must red the step-1 unit test.

### Done when

`make test-local` green with the new tests; `make test-all` (VM leg, ranking off) green including
the restored probe. No Pi check needed (the Pi's voice path does not use this floor).


## Comments

### 2026-11-13 Pi deploy and check (Claude, in Maz's deploy window)

- `make update-pi` from a clean tree at `de2ecd03`, exit 0, 19:33-20:00 CET; image freshness OK.
- Floor live on the Pi resolver (`POST /resolve`, no playback):
  - `nonexistent-brand-12345-xyzzy` -> 404 `unknown_entity`;
  - `In Our Time` -> 200 tier1; `archers omnibus` -> 200 (The Archers Omnibus);
  - `In Our Time — The Battle of Hastings and the Norman Conquest` -> 404. This is the title shape
    the old resume fallback sent, so unit 1 was needed.
- End-to-end on the Pi through the orchestrator's `/mcp/tools` (audible, about 20 s in total):
  `play_audio` "Pick of the Pops" (tier3) -> playing; `playback_control stop` -> resolver idle;
  `playback_control resume` -> legacy `POST /play` with query **"Pick of the Pops"** (the programme
  label, not the envelope title "Pick of the Pops — 1992"), `relevance_gate dropped:4 kept:17`,
  200, playing the same episode; then stopped, resolver idle.
- A cold Tier 3 resume starts the episode from the beginning. That is the existing behaviour of
  this arm (no episode identity is recorded for tier3), not a change.
- `make verify-pi` afterwards: exit 0, failed=0.
- Still owed: one spoken "resume the BBC" by Maz.


### 2026-11-13 scratch-loop (opus-implementer + adversarial-critic): unit 1 landed

Unit 1 of item 17: the cold BBC resume fallback with no episode identity (the "Legacy / Tier 3" arm in resume.rs) now sends `&programme_label` to resolver /play instead of `&last.station_or_title`. Three tests added to resume_tests.rs through a shared helper, `cold_tier3_resume_sends`. Its /play mock uses `body_partial_json({kind:"audio", name})` with `.expect(1)`; every response comes from `contract("play/tier1")` and `contract("state/idle")`; /play/chosen and /seek are `.expect(0)`. Each test also asserts the spoken outcome, `BbcOnDemand { title }`.
- Tests: playback_ops::resume::tests::cold_tier3_resume_sends_programme_half_of_composed_title (sends "In Our Time"), ::cold_tier3_resume_sends_recorded_programme_title, ::cold_tier3_resume_sends_bare_title_unchanged (known residual: pre-upgrade memory holding only an episode title).
- Red first: tests 1 and 2 failed against the old `&last.station_or_title`; test 3 passed. Mutation check: 3 mutations inside the diff, all red.
- Gate: make test-local exit 0 (it ran before cargo-fmt churn on 17 unrelated files was reverted; the diff is only resume.rs and resume_tests.rs).
- Deferred: unit 2 (resolver coverage floor) and the Pi check (Tier 3 programme, stop, go cold, "resume the BBC").

### 2026-11-12 scratch-loop escalation (two attempts failed; changes reverted)

Attempt 1 failed critic review:
- Inert tests: the live podcast.integration.test.ts case ("returns 404 when only one real word of a longer garbage name fuzzy-matches") was not run (gated on RADIOBOX_LIVE_INTEGRATION=1 and RESOLVER_URL; VM unavailable), so its sensitivity is unverified. Rewrite so it observes its defect.
- Major: the "archers omnibus" -> The Archers test from the decision targets the wrong title. The decision's case is query {archers, omnibus} vs title {archers}, coverage exactly 1/2, the only test of the floor boundary. The implementation used 'The Archers Omnibus' (coverage 1.0); every it.each row had coverage 1.0 except Russell Brand (0.25). Surviving mutations: MIN_QUERY_COVERAGE = 1.0, `<` to `<=` at cascade.ts:144, MIN_QUERY_COVERAGE = 0.3. Fix: add the case as written (must resolve at 0.5), a negative row just under the floor (3-token query sharing 1 token, 0.33, must 404), and drop the misleading score column.
- Major: the relevance_gate log line in searchAudio.ts no longer describes the gate. It still computes kept from relevanceScore > 0, so for the Russell Brand case it logs dropped:0 kept:1 while the resolver 404s. Fix: compute kept with queryCoverage(name, c.title) >= MIN_QUERY_COVERAGE, move MIN_QUERY_COVERAGE next to queryCoverage in candidatePick.ts, delete or fix relevanceScore's stale docstring, and add a searchAudioLog.test.ts case (one shared token, coverage < 0.5, counts as dropped).
- Major: the decision's claim that the floor cannot hurt resume is wrong. resume.rs:227 sends last.station_or_title (the play envelope title, often '<programme> — <episode>' or the bare episode title; see server.rs:354-390, http/playback/mod.rs:568-590), run on the Pi for every Tier 3 item and older memories. E.g. 'In Our Time — The Battle of Hastings and the Norman Conquest' vs 'In Our Time' has coverage 0.33, so the new floor 404s where the old >=1 shared token floor resolved, surfacing as ResolverSeekFailed on "resume the BBC". Fix: send programme_label (already computed at resume.rs:180) as a separate small orchestrator unit with a resume_tests case, landed first; or correct "Facts checked" and record the regression as an accepted trade.

Attempt 2: finished, but again the live podcast.integration.test.ts case was not run (same gate, env unset), so its sensitivity under mutation is unverified. Rewrite so it observes its defect.

### 2026-11-13 unit 2 landed (scratch-loop, opus-implementer + adversarial-critic)

Precondition met: unit 1 is on main (c1f8409a; resume.rs:228 sends programme_label). Unit 2: candidatePick.ts holds MIN_QUERY_COVERAGE = 0.5 next to queryCoverage. searchAudio.ts exports passesRelevanceFloor (score > 0 AND coverage >= floor); the relevance_gate log line and the gate both use it. relevanceScore's stale docstring is fixed.
- Critic fix: cascade.ts now picks among floor-passing candidates only (`pickBestCandidate(name, candidates.filter(passesRelevanceFloor))`); no_relevant_candidate when the filter empties a non-empty list, no_candidates when empty. Log and gate count the same candidates; if the overall top scorer passes, it is still chosen.
- Tests: queryCoverage.test.ts; resolverModule.test.ts (resolves at coverage >= floor incl. archers omnibus 0.5 boundary; refuses below floor with unknown_entity incl. Russell Brand 0.25; serves best floor-passing candidate when top symmetric scorer fails); searchAudioLog.test.ts (dropped/kept counts match the gate).
- Mutations (6, all red): floor 1.0, floor 0.3, `>=` to `>`, floor reverted to score>0, choosing over all candidates, boundary variants.
- Gate: make test-local exit 0. Restored VM probe in podcast.integration.test.ts ('nonexistent-brand-12345-xyzzy' must 404) is gate-only, proven by test-all.
- Still owed: Pi check ("resume the BBC" after a cold Tier 3 session) after deploy; not deployed.

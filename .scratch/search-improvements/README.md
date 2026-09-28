# Search improvements — one programme, staged

Umbrella for making "play &lt;thing&gt;" find the right thing, across both providers,
and **ask instead of guessing** when it isn't sure.

Consolidated 2026-07-26 from three separate directories (`on-demand-search-accuracy`,
`on-demand-catalog-index`, `spotify-query-extraction-misfires`); cleaned up
2026-07-29 after the BBC half shipped. See [Forwarding map](#forwarding-map).

**Directory rule:** this directory holds only **un-promoted** work. Anything done,
or promoted to an OpenSpec change, lives in [`archive/`](archive/README.md) with an
index saying where it went. So the file list below *is* the outstanding work.

## State of play, 2026-07-29

The BBC half of the programme is **built, deployed to the Pi, and human-verified**.
The Spotify half has not started. Two new bugs were found by the shipping itself.

| Stage | What | Status |
|---|---|---|
| 0 | Verify the LLM ranker is live in prod | ✅ **passed 2026-07-27** — first `rank_path="llm_ranked"` ever seen in prod |
| 1 | Provider routing via a catalog probe | ✅ built and verified on the VM; **change not archived** — see below |
| 4a | BBC `/programmes` A–Z index (5,264 entries) | ✅ **shipped to prod 2026-07-28**, human-verified, change archived |
| 2 | The verdict layer + the first `PickFrom` callers | ✅ **shipped to prod 2026-07-28**, human-verified; 0 open tasks, **not yet archived** |
| — | Ranker liveness probe | ✅ implemented; 4 open tasks, all recorded as deliberate follow-ups |
| 3 | Spotify learns to express uncertainty | ⛔ not started — `04-spotify-side.md` §A |
| 4 | Resolve by description | ⛔ not started — `04-spotify-side.md` §B |

## What is actually left

### 1. ~~One decision from mazda, blocking the archive chain~~ — settled 2026-08-02

`openspec/changes/provider-routing-index-probe/` had **8 open tasks**. **2.1–2.3 are
now closed** (mazda: "rewrite as regression tests"). The premise really was wrong —
both clue phrasings already claim, verified by execution — but rewriting rather than
closing turned up **two findings that closing would have buried**:

- the subject keeps the provider clue (`"the archers on the bbc"`), which costs the
  probe short-circuit on the most explicitly-BBC phrasing there is →
  `14-play-subject-keeps-the-provider-clue.md`
- 2.1's third assertion was **false as written**: "play radio 4 on the bbc" does not
  resolve as the live station, because the anchoring D7 introduced deliberately
  excludes it.

~~Still open in that change: **3.4** (record the probe outcome in the activations
buffer) and **group 4** (routing-corpus additions, `test-local`, `test-all`,
issue-file update) — real, loop-able work.~~ **Closed and archived 2026-09-13** →
`openspec/changes/archive/2026-09-13-provider-routing-index-probe/`. 3.4 is satisfied
by the `orch.catalog_probe` span (outcome + score, in Loki); 4.1's cases are wiremock
router tests, not corpus rows (the manifest is WAV-backed); the skill-routing delta was
rewritten to describe what shipped (keyword clues, `p002vsmz` for "the news", the
Spotify elimination default explicitly **deferred**). `ranker-liveness-probe` archived
the same day; its four follow-ups are `.scratch/inference-liveness-probes/`.

**Archive order was load-bearing — resolved 2026-09-11.**
`resolution-verdict-and-confirm` was archived **first**, out of the intended order
(`provider-routing-index-probe` → `ranker-liveness-probe` →
`resolution-verdict-and-confirm`), as
`openspec/changes/archive/2026-09-11-resolution-verdict-and-confirm/`. The hazard
this note warned about — the two remaining changes re-asserting requirement text
that predates the phonetic-marking requirement — was real and was repaired at the
same time: `ranker-liveness-probe/specs/log-aggregation/spec.md` and
`provider-routing-index-probe/specs/podcasts/spec.md` were both rebased onto the
newly-synced main spec text (in both cases main was already a strict superset of
the delta, so nothing of either change's own contribution was lost). Both changes
validate clean against current main, and archiving them in any order is now safe.

Two things made the hazard visible rather than silent, and both are worth keeping
in mind for the next multi-change stack: OpenSpec's archive refuses to drop a
scenario a MODIFIED block omits, and it applies that check against *current* main,
so a stale delta fails loudly at archive time. It does **not** guard prose inside a
requirement — that half was caught only by diffing.

### 2. Two bugs found by shipping stages 2 and 4a

- **`11-bbc-intent-live-radio-misfire.md`** — *"play the world at one"* plays BBC
  World Service. **`needs-info` as of 2026-08-02**, downgraded from
  `ready-for-agent`: the recorded "anchor the station vocabulary" decision cannot be
  implemented, because **both** station vocabularies are already anchored closed sets
  (`STATION_PATTERNS` is `^…$` over a closed alternation; `resolveStationId` is an
  exact key lookup). The scoped LLM chose the kind *and* rewrote the title into a
  station name in one step, so the fix has to be layer 1 or layer 3. Needs a
  re-decision.
- **`12-tier1-rss-play-miss.md`** — intermittent `resolver.tier1 outcome=miss` →
  422, with tier2/tier3 skipping on `tier1_path` so nothing falls back and the
  whole turn dies. Decision part 1 shipped 2026-08-02: a miss now names its cause
  (`miss_reason`). Waiting on one prod recurrence to read it off.
- **`14-play-subject-keeps-the-provider-clue.md`** — `ready-for-human` (2026-09-13),
  found 2026-08-02 by the 2.1 rewrite. Latency-only, pinned by a test; needs the
  strip-provider-clue decision.
- **`15-unknown-brand-resolved-200-once.md`** — `ready-for-human`; third
  occurrence 2026-09-13 captured the resolver log: not a flake — Sounds search
  returns ~21 hits for the nonsense query, four get brand-promoted into tier 1
  and one is served 200. Decide the relevance gate (recommendation in the file).

### 3. The Spotify side

- `13-spotify-response-model.md` — **done 2026-08-02** (Gate 2 landed: `artists`/`album`
  kept through deserialisation, Release Radar characterisation test). Moved to
  `archive/` 2026-09-13.
- **`16-spotify-soundalike-artist-names.md`**: code landed 2026-09-24, deployed 09-27, OpenSpec change archived 2026-09-28 (play a sound-alike artist and name it; artist-only); the real-response check still awaits the first sound-alike query in the Pi logs. Was `needs-triage` (2026-09-23).
  "love cat" played something else instead of Luvcat, and "wren" instead of Ren: the artist path
  only accepts an exact match on `artists.first()`. Proposal: a Double Metaphone
  sound-alike match plus logging what was picked. It's a narrow slice of §A that
  doesn't wait on Gate 1. Blocked on one decision: does D2 (confirm sound-alikes)
  apply to music?
- **`04-spotify-side.md`** — still `ready-for-human`, and now gated on **Gate 1
  alone**: the activations pull. A's thresholds, B's tier-1 scope and C's whole
  premise all need that sample; none is answerable from the code.

### 4. Outstanding human checks on already-landed code

- ~~`brand-episode-play-resolution` task **5.11** — play one recovered brand end to
  end on the Pi.~~ **Done 2026-09-13**: The Allusionist (`p0g9wbvb`, no broadcasts →
  children.json path) played on the dev VM via `/play/chosen`; Pi Loki shows 11
  `vpid_source=programmes_json` wins in 90 days each reaching `mpv.first_playing`.
- ~~`brand-episode-play-resolution` task **4.3** — the same check on the dev VM.~~ Same
  evidence. Change archived → `archive/2026-09-13-brand-episode-play-resolution/`.

## The diagnosis (why this was never a rewrite)

Three user-visible symptoms, three different layers — not one broken component.
**Verdict: no rewrite.** The BBC ladder (catalog → merged T1+T3 → deterministic
score → LLM tie-break) is sound and well-tested. Two structural facts explained
nearly all of the pain:

1. **Confidence existed in one place and was destroyed at every boundary.** The
   claim phase is binary (`skills/mod.rs` — *"Registration order is the policy —
   there is no confidence-ranking step"*). The classifier picker computed a real
   `f32`, compared it to a threshold, and discarded it. BBC ranking had real bands
   but the LLM's pick auto-played with **no score floor**. Spotify has no score at
   all — `SearchOutcome` is `Pick | Empty`, and it plays index 0.
2. **The "did you mean X?" dialogue was already built and had zero callers.**
   `ClarificationKind::{WhichProgramme, PickFrom}`, candidate-carrying
   `Clarification`, a closed-prompt decider that validates `answer:<id>` against
   the offered set, and `RunAnswer` re-entry — all present, all unused. **The road
   was paved and empty.** Stage 2 turned it on.

The remaining asymmetry is the whole of `04-spotify-side.md`:

|  | BBC | Spotify |
|---|---|---|
| Match score | 0.0–1.0 symmetric | none |
| Thresholds | 0.9 / 0.4 / 0.3 | none |
| Candidates kept | full scored list | `limit=5` fetched, **4 discarded** |
| Tie-break | LLM ranker | none |
| Refuse path | yes | only on zero results |
| Verdict layer | ✅ shipped 2026-07-28 | ⛔ structurally impossible until §A |

### The root cause under stages 3 and 4

`RawTrack` deserialises only `uri`, `name`, `popularity` — while Spotify's track
objects carry a full `album` object and an `artists` array. **The Spotify response
model is lossy**, and that single decision is upstream of: no match confidence (no
artist name to compare) → stage 3; no containment queries (no album on the track)
→ stage 4; no popularity tie-break (fetched, never read). Fixing the
deserialisation once unlocks both. Cheapest high-leverage change in the programme.

## Fast paths were preserved

Nothing shipped touches the regex claims, the ~1 s catalog short-circuit (that's
`DeterministicClear` at ≥0.9 — above the ambiguous band by construction), or the
~50 µs classifier picker. The routing probe *removes* the ~600 ms picker LLM from
bare-play turns, so those got **faster**. The only turns that got slower are ones
that were previously wrong: a ~2 s spoken confirm replaces a stop, a rephrase and a
retry. **The dialogue is paid for out of the wrong-answer budget.**

## Decisions settled 2026-07-26

Recorded here so the reasoning doesn't get lost; each is argued in full in the
`archive/` file named in the last column.

| # | Decision | Where |
|---|---|---|
| D1 | **Trust the ranker.** Its pick always plays; confirmation fires only on the two no-opinion paths (Ollama-down fallback, phonetic hits). ✅ **Contingency discharged — stage-0 gate passed 2026-07-27.** | `archive/05` |
| D2 | **Silence refuses.** No answer in the window = nothing plays. A sound-alike never plays without a human saying yes. | `archive/05` |
| D3 | **Dissolved by D1** — both remaining triggers are categorical, so there is no band width left to tune. | `archive/05` |
| — | **Probe uses one 0.9 threshold**, no middle band; below it falls through to Spotify. Keeps stage 1 independent. | `archive/02` |
| — | **03 and 05 ship together**, so the interim refusal is never user-visible. | `archive/03` |
| — | **Popularity breaks ties within a band only** — never lifts a candidate into a higher one. | `04-spotify-side.md` §A |
| — | **Don't hardcode "latest".** Re-framed to general descriptive resolution — "latest" is one relation among several, not a feature. | `04-spotify-side.md` §B |
| — | **MusicBrainz for release dates**, where Spotify's edition-level catalog gets albums wrong. | `04-spotify-side.md` §B |
| — | **Hosted model: stood down for the ranker** (gate passed — the all-local posture holds). Still additive for §B's Tier 3. Would be this repo's first external dependency. | `04-spotify-side.md` §B |

Deliberately left open, all data-gated rather than undecided: Spotify's strictness
thresholds and whether near-ties are even common (both want the activations
sample), and the reissue-dedup policy (wants a real discography payload).

## Decisions settled 2026-07-27

| # | Decision | Where |
|---|---|---|
| D4 | **Provider taxonomy.** Stations and programmes are BBC-only; music is Spotify-only; podcasts are on both and need a confident match. This dissolves the "specific subject" gate — one 0.9 threshold decides. | `archive/02` |
| D5 | **`project_spotify_disambiguation` is superseded on the bare-play path.** Its rationale was the absence of a cheap BBC/Spotify discriminator; the catalog probe is one. It still holds everywhere else. | `archive/02` |
| D6 | **Ship the ≥0.9 fast path only; gate the Spotify elimination default on the programmes index.** Measured: the evidence table below sends 8 of 11 utterances to Spotify against the old catalog, four of them unambiguously BBC. | `archive/02` |
| D7 | **Closed generic-BBC vocabulary, fully anchored:** "the radio" → live `bbc_radio_fourfm`, "the news" → the Global News Podcast `p02nq0gn`. Anchoring is load-bearing — `The News Quiz` starts with the same words. | `archive/02` |
| D8 | **The data source is the BBC `/programmes` A–Z JSON index**, not a Playwright crawl — 15,257 currently-playable titles, 523 paginated requests, contains PM/Today/TWTW. | `archive/07` |
| D9 | ~~**"the news" plays the Global News Podcast `p02nq0gn`**, not the BBC News brand `p002vsmz`. A brand PID has no playable media of its own.~~ **REVERSED 2026-08-02 (D14).** | `archive/02` |
| D14 | **"the news" plays the BBC News brand `p002vsmz`** — the rolling five-minute World Service bulletin, resolved to today's episode at play time. D9's blocker was "a brand PID is not playable"; **D12 removed exactly that blocker** and nothing revisited D9. Verified live 2026-08-02: `p002vsmz` → `w1730nkr332cmpz` → vpid `p0p128cm`. Accepted trade: ~6-minute bulletin on the tier3 brand path (2–3 JSON hops) instead of a ~30-minute programme on the tier1 RSS path. Requested by mazda. | `bbc.rs:98`, task 2.7 |
| D10 | **A brand PID is not a playable address.** `/sounds/brand/<pid>` resolved 1 time in 10 across every content type tried; `/sounds/play/<vpid>` via search works. The discriminator is URL shape, not content type. **Superseded in practice by D12.** | `archive/07` |
| D11 | **The index keeps radio brands+series only (~6–7k), typed, titles un-inverted.** Bare episodes dropped: they would compete with their own parent brand inside the ≥0.9 band, and a confident wrong match *plays* the wrong thing. | `archive/07` |
| D12 | **D10's missing capability exists and is one request: `GET /programmes/<brand>/episodes/last.json`.** Verified live. Brands resolve to a playable child **at play time**, not at build time — episodes churn daily and a baked-in child would be stale within a day. | `archive/07` |
| D13 | **Landing the index ≠ enabling the elimination default.** The player slice is itself seasonal (The News Quiz, The World at One are absent today), so "no match" still isn't proof. D6's flip stays a separate decision and likely wants a second guard. | `archive/07` |

## Evidence — Pi prod logs, 2026-06-12 → 2026-07-12 (Loki, `on-demand ranked`)

The empirical spine of the programme. Preserved from the original
`on-demand-search-accuracy` investigation.

| Asked (post-ASR) | Served | Verdict | Path |
|---|---|---|---|
| more or less (×2) | More or Less | ✓ | catalog_short_circuit |
| miles david | Loose Ends (episode blurb contains "Miles From Kinshasa") | ✗ | fallback → index 0 |
| nioni. | refused | ✓ correct refusal | low_confidence |
| pm (×2) | PM | ✓ (index 0 happened to be right) | fallback → index 0 |
| the charge of his death | Poetry Extra — The Charge of the Light Brigade | ~ plausibly right | fallback → index 0 |
| the today programme | Farming Today | ✗ (wanted Today) | fallback → index 0 |
| for my own correspondent | From Our Own Correspondent | ✓ (lucky index 0) | fallback → index 0 |
| the world this weekend | The World This Weekend | ✓ | fallback → index 0 |
| the fit programme | FIT ज़िंदगी | ✗ (ASR mishear of "food programme"; user retried) | catalog_short_circuit, score 1.0 |
| the bbc food programme | The Food Programme | ✓ (the retry) | catalog_short_circuit |
| the food chain | The Food Chain | ✓ | catalog_short_circuit |

Note how many correct serves were *luck* — index 0 happening to be right. That is
the band the verdict layer exists to convert into a question.

**Caveat found while shipping:** the phonetic flag only sets when the token-best
and phonetic-best are *different* entries. Combined with ASR normalisation,
**none of the mishearings in this table would fire the phonetic trigger.** The
confirm layer as shipped is narrower than this table implies.

## Already shipped (context, not work)

- `2026-07-07-catalog-from-podcast-directory` — the 1,009-title BBC podcast
  directory replacing the 4-show curated catalog. The index the probe queries.
- `2026-07-12-unify-candidate-scoring` — one resolver-owned symmetric Unicode-aware
  scorer; single-token and script-stripping loopholes closed.
- `2026-07-12-add-rank-fallback-alerting` — the Grafana alert on aduki-nas that
  makes a dead ranker visible. **Note:** it was blind from `658614f4` until
  2026-07-28, matching `fallback_deterministic`, a label the orchestrator had
  stopped emitting. Redeployed against the live label via
  `deploy/nas/deploy-loki-grafana.sh`; the `--fire-drill` end-to-end check has
  never been run.
- `2026-06-25-continued-conversation-no-rewake` — the follow-up window primitive
  stage 2 builds on.
- `2026-07-28-sounds-programmes-index` — stage 4a.
- Ranker `think:false` fix (`e49c93e`).

## Forwarding map

| Old path | Now |
|---|---|
| `on-demand-search-accuracy/README.md` | this file (evidence table preserved above) |
| `on-demand-search-accuracy/01-ranker-dead-thinking-timeout.md` | `archive/01-verify-ranker-live-in-prod.md` (done) |
| `on-demand-search-accuracy/02-fallback-rate-alerting.md` | shipped → `archive/2026-07-12-add-rank-fallback-alerting` |
| `on-demand-search-accuracy/03-unify-scoring-close-loopholes.md` | shipped → `archive/2026-07-12-unify-candidate-scoring` |
| `on-demand-search-accuracy/04-confirm-the-guess.md` | `archive/05-resolution-verdict-and-confirm.md` (shipped) |
| `on-demand-search-accuracy/05-mergedsearch-test-timeout-flake.md` | `archive/09-mergedsearch-test-flake.md` (done) |
| `on-demand-catalog-index/01-podcasts-json-catalog.md` | shipped → `archive/2026-07-07-catalog-from-podcast-directory` |
| `on-demand-catalog-index/02-provider-routing-index-probe.md` | `archive/02-provider-routing-index-probe.md` (promoted) |
| `on-demand-catalog-index/03-sounds-exclusives-catalog.md` | `archive/07-sounds-exclusives-catalog.md` (done) |
| `spotify-query-extraction-misfires/README.md` | `04-spotify-side.md` §C |
| `search-improvements/04-spotify-match-confidence.md` | `04-spotify-side.md` §A |
| `search-improvements/06-resolve-by-description.md` | `04-spotify-side.md` §B |
| `search-improvements/08-spotify-query-extraction-misfires.md` | `04-spotify-side.md` §C |

Archived OpenSpec changes still cite the old paths as provenance. Those are
historical records and were deliberately left unedited — this table is the
forwarding address.

Three **live** files also still cite pre-2026-07-29 paths, left alone on purpose:
`crates/radiobox-voice/src/ranker.rs:258` and
`deploy/nas/loki-grafana/README.md:167` (both point at `01-…`), and the Grafana
alert annotation in
`deploy/nas/loki-grafana/grafana/provisioning/alerting/rank-fallback.yml:63`. The
last one is **deployed on the NAS**, so editing it for a comment would put the
repo and the running rule out of sync until the next
`deploy/nas/deploy-loki-grafana.sh` run. Fix it whenever that file next changes
for a real reason.

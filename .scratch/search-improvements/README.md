# Search improvements — one programme, staged

Umbrella for making "play &lt;thing&gt;" find the right thing, across both providers,
and **ask instead of guessing** when it isn't sure.

Consolidated 2026-07-26 from three separate directories (`on-demand-search-accuracy`,
`on-demand-catalog-index`, `spotify-query-extraction-misfires`) after an
architecture review of the whole search surface. See [Forwarding map](#forwarding-map)
for where each old file went.

## The diagnosis

Three user-visible symptoms, three different layers — not one broken component:

| Symptom | Layer | Slice |
|---|---|---|
| "Play &lt;album&gt;" finds a random BBC programme | **routing** — bare `play X` can't reach Spotify | [[02-provider-routing-index-probe]] |
| Confidently plays the wrong thing when it's close | **missing verdict layer** | [[03-never-blind-play]], [[05-resolution-verdict-and-confirm]] |
| Can't ask for a thing you *describe* rather than name | **capability gap** | [[06-resolve-by-description]] |

**Verdict: no rewrite.** The BBC ladder (catalog → merged T1+T3 → deterministic
score → LLM tie-break) is sound and well-tested. Two structural facts explain
nearly all of the pain:

1. **Confidence exists in one place and is destroyed at every boundary.** The
   claim phase is binary (`skills/mod.rs:207-208` — *"Registration order is the
   policy — there is no confidence-ranking step"*). The classifier picker computes
   a real `f32`, compares it to a threshold, and discards it — it isn't even
   persisted to the activations buffer. BBC ranking has real bands
   (`high_confidence 0.9 / min_plausible 0.4 / margin 0.3`, `ranking.rs:38-66`)
   but the LLM's pick auto-plays with **no score floor** (`on_demand.rs:159-172`).
   Spotify has no score at all: `SearchOutcome` is `Pick | Empty`
   (`spotify/types.rs:209-215`), and it plays index 0 of whatever came back.

2. **The "did you mean X?" dialogue is already built and has zero callers.**
   `ClarificationKind::{WhichProgramme, PickFrom}` are documented as closed and
   candidate-backed (`radiobox-voice/src/skill.rs:96-105`); `Clarification`
   carries `candidates` (`skill.rs:141-158`); the decider builds a closed prompt,
   parses `answer:<id>`, and validates it against the offered set
   (`follow_up.rs:191-202`, `:350-351`); `RunAnswer` re-enters the originating
   skill (`http/listen/follow_up.rs:145-192`). A grep for production constructors
   of any closed kind returns nothing — the only clarifications ever built are the
   *open* `RepeatThat` ones. **The road is paved and empty.**

The deeper defect is asymmetry — BBC's design is the good one, and Spotify never
got it:

|  | BBC | Spotify |
|---|---|---|
| Match score | 0.0–1.0 symmetric (`candidatePick.ts:45-54`) | none |
| Thresholds | 0.9 / 0.4 / 0.3 | none |
| Candidates kept | full scored list | `limit=5` fetched, **4 discarded** |
| Tie-break | LLM ranker | none |
| Refuse path | yes | only on zero results |

So the work is **extension, not replacement**: teach both providers to emit one
shared verdict, then turn on the dialogue that already exists.

```
                     ┌─ Confident(pick) ─────────▶ play  (today's fast path)
  search skill ──▶  ─┼─ Ambiguous{pick, alts} ───▶ PickFrom clarification ──▶ answer ──▶ play
                     └─ Nothing ─────────────────▶ refuse
```

## Fast paths are preserved

Nothing here touches the regex claims, the ~1 s catalog short-circuit (that's
`DeterministicClear` at ≥0.9 — above the ambiguous band by construction), or the
~50 µs classifier picker. The routing probe *removes* the ~600 ms picker LLM from
bare-play turns, so those get **faster**.

The only turns that get slower are ones that are currently wrong: a ~2 s spoken
confirm replaces a stop, a rephrase and a retry. **The dialogue is paid for out of
the wrong-answer budget, not the right-answer budget.**

## Staging

Ordered by dependency, not just value.

**Stage 0 — gate. ✅ PASSED 2026-07-27.** [[01-verify-ranker-live-in-prod]]
*(done)* — first `rank_path="llm_ranked"` ever seen in prod, `ollama_err=None`,
clean round-trip. **Decision D1 is now backed by an observation**, stage 2 is
building on verified ground, and the hosted-ranker contingency is stood down.
The durable half — *will we know when it dies again?* — moved to
[[10-ranker-liveness-probe]] *(ready-for-agent)*.

**Stage 1 — routing. ✅ BUILT AND VERIFIED ON THE VM 2026-07-27** (the ≥0.9 half).
[[02-provider-routing-index-probe]] — promoted to
`openspec/changes/provider-routing-index-probe/` and landed across five loop
iterations: resolver `GET /catalog/match`, the closed generic-BBC vocabulary,
b/m/p PID passthrough, the probe client, and the routing phase between claim and
picker. A confident match now skips the ~600 ms picker LLM. The Spotify
elimination default is **not** shipped — see stage 4a. Both vocabulary phrases
are verified playing against a VM running this code, and `make test-all` is
green including all three follow-up-clarify classes.

**Stage 4a — the gate nobody expected. ✅ SHIPPED TO PROD 2026-07-28.**
[[07-sounds-exclusives-catalog]] is **done**: promoted to
`openspec/changes/sounds-programmes-index/` (archived
`2026-07-28-sounds-programmes-index`) and landed across four loop iterations —
the pure builder, the crawler + refresher, the snapshot deploy plumbing, and the
merged-path lookup leg. The index carries **5,264 entries** on the Pi against a
1,004-entry `podcasts.json`. `make test-all` green, deployed with `make
update-pi` (198 ok / 0 failed, 11/11 containers healthy), and the human check
passed: an index-only title (`The Autism Curve`) played end to end from voice.
**D6's flip is still a separate decision** — see D13, and note the new
[[11-bbc-intent-live-radio-misfire]] found during that check. The original
framing, kept because the reasoning still explains why this got promoted: `podcasts.json` doesn't contain Today, PM, The World at
One, The World This Weekend or The News Quiz, so "no BBC match" is not yet
evidence of "not on the BBC" — 8 of 11 utterances from the prod evidence table
below would go to Spotify, four of them wrongly. Data source found and measured:
the BBC `/programmes` A–Z JSON index, 15,257 currently-playable titles.
**Triaged 2026-07-27 → `ready-for-agent`**: slice decided (radio brands+series,
~6–7k, bare episodes dropped — D11), cadence decided (reuse `CatalogRefresher`'s
24 h ladder; the 523-request crawl never on the startup path), and two blockers
recorded. The index must **not** join `catalogCache`, whose membership *is* the
claim that an RSS feed exists. And D10's brand-playability problem is now
**solved rather than merely named** — `GET /programmes/<brand>/episodes/last.json`
returns a playable episode PID in one request (D12), so play-time brand
resolution is task zero of this slice. Note it **shrinks** the D6 hole rather than
closing it: The News Quiz and The World at One are seasonally absent from the
player slice too, so flipping on the Spotify elimination default stays a separate
decision that likely wants a second guard (D13).

**Stage 2 — the conversation. PROMOTED 2026-07-28** to
`openspec/changes/resolution-verdict-and-confirm/`, one change as required, with **group 1
(the `phonetic` flag plumbing) implemented and green** — inert by design, so it is safe
ahead of the rest. Groups 2–5 remain. The task slicing keeps groups 1–3 behaviour-
preserving, so 03's interim refusal never ships and the Ollama-outage-reads-as-silence
window never opens; group 3 buys the trigger-rate measurement before anything user-facing
depends on it. Original framing below.

[[03-never-blind-play]] +
[[05-resolution-verdict-and-confirm]] *(ready-for-agent, ship as ONE change)* —
the shared verdict type plus the first production `PickFrom` callers. All three
design decisions are now settled, so this is specified. Merged because 03's two
paths are 05's only triggers; splitting them would open a window where an Ollama
outage takes on-demand search dark for no benefit. Good candidate for promotion
to an OpenSpec change.

**Stage 3 — Spotify catches up.** [[04-spotify-match-confidence]]
*(ready-for-human)* — Spotify currently *cannot* express uncertainty, so stage 2
covers BBC only. This is the prerequisite for the dialogue reaching music, and it
unlocks the nicest interaction in the programme: when both providers are unsure,
"did you mean the programme, or the album?" One open question remains and is
deliberately data-gated — pick the thresholds from the activations sample.

**Stage 4 — resolve by description.** [[06-resolve-by-description]]
*(needs-triage)* — re-framed 2026-07-26 from "latest album" to the general
capability that contains it: resolving a thing the user *describes* rather than
*names* ("the Doors album with Riders on the Storm on it", "Charli XCX's latest",
"my Release Radar"). Three tiers, simplest first — relational (deterministic),
metadata graph (MusicBrainz), world knowledge (hosted model). Orthogonal to
everything above; can go any time. **Shares a root cause with stage 3** — see
below.

**Adjacent, off the critical path.** [[07-sounds-exclusives-catalog]]
*(**done 2026-07-28**, shipped to prod and archived — see stage 4a)*,
[[08-spotify-query-extraction-misfires]] *(needs-info)*,
[[11-bbc-intent-live-radio-misfire]] *(needs-triage — "play the world at one"
plays BBC World Service; scoped intent extraction picks `kind: live_radio`, so
the merged path is never consulted. A **kind** error, which means 03/05's
verdict layer structurally cannot catch it, and a general case: any programme
title containing a station word is exposed)*,
[[09-mergedsearch-test-flake]] *(done 2026-07-27 — the flake was real network
I/O in the unit test, not worker contention; that file is now network-free by
default, so stage 1–2 test additions inherit the guarantee)*,
[[10-ranker-liveness-probe]] *(ready-for-agent — keeps D1 true over time)*.

## Agent-loop order

The scoped `scratch-loop` (`/loop /scratch-loop search-improvements`) works this
programme in **this order**, which overrides the loop's default smallest-first
rule — the sequencing below encodes couplings the individual issue files don't:

1. ~~**[[09-mergedsearch-test-flake]]**~~ — ✅ **done 2026-07-27**, green twice.
   The baseline is clean; start at item 2.
2. **[[02-provider-routing-index-probe]]** — promoted 2026-07-27 to
   `openspec/changes/provider-routing-index-probe/`, and **the probe is now
   built and wired**: resolver endpoint, generic-BBC vocabulary, PID widening,
   probe client and its routing phase have all landed. The elimination-default
   decision that was blocking it is settled (D4–D8) and gated on stage 4a below.
   Remaining: 3.4 (activations recording), group 4's gates, and 2.1–2.3 which
   need rewriting or closing — their premise is wrong, both clue phrasings
   already claim today.
3. ~~**[[07-sounds-exclusives-catalog]]**~~ — ✅ **done 2026-07-28**, shipped to
   prod and archived as `2026-07-28-sounds-programmes-index`. Two deferrals it
   deliberately recorded rather than dropped, both belonging to *other* issues:
   index candidates are not RSS-probed (task 4.6), and **`catalogMatch()` still
   reads `catalogCache` only** (task 4.7) — which is why the probe scored 0.667
   and fell through on the very first real prod query. That one is 02's to
   decide, because widening it changes what a probe hit *means*.
4. **[[10-ranker-liveness-probe]]** — independent of 02; keeps D1 true over time.
   **Next up.**
5. **[[03-never-blind-play]] + [[05-resolution-verdict-and-confirm]]** — last,
   and as ONE change via OpenSpec promotion. Never split them: 03's two paths are
   05's only triggers, and shipping 03 alone opens a window where an Ollama
   outage takes on-demand search dark for no benefit. Not a qwen task — multi-file
   and design-laden; dispatch Sonnet or implement in the main loop.

Out of scope for the loop: 04 *(ready-for-human, data-gated thresholds)*, 06
*(needs-triage)*, 08 *(needs-info — blocked on real prod data)*.

## Decisions settled 2026-07-26

Recorded here so the reasoning doesn't get lost; each is argued in full in its
own issue.

| # | Decision | Where |
|---|---|---|
| D1 | **Trust the ranker.** Its pick always plays; confirmation fires only on the two no-opinion paths (Ollama-down fallback, phonetic hits). ✅ **Contingency discharged — stage-0 gate passed 2026-07-27.** | [[05-resolution-verdict-and-confirm]] |
| D2 | **Silence refuses.** No answer in the window = nothing plays. A sound-alike never plays without a human saying yes. | [[05-resolution-verdict-and-confirm]] |
| D3 | **Dissolved by D1** — both remaining triggers are categorical, so there is no band width left to tune. | [[05-resolution-verdict-and-confirm]] |
| — | **Probe uses one 0.9 threshold**, no middle band; below it falls through to Spotify. Keeps stage 1 independent. | [[02-provider-routing-index-probe]] |
| — | **03 and 05 ship together**, so the interim refusal is never user-visible. | [[03-never-blind-play]] |
| — | **Popularity breaks ties within a band only** — never lifts a candidate into a higher one. | [[04-spotify-match-confidence]] |
| — | **Don't hardcode "latest".** Re-framed to general descriptive resolution — "latest" is one relation among several, not a feature. Supersedes the earlier albums-only scoping. | [[06-resolve-by-description]] |
| — | **MusicBrainz for release dates**, where Spotify's edition-level catalog gets albums wrong. | [[06-resolve-by-description]] |
| — | **Hosted model: stood down for the ranker** (gate passed — the all-local posture holds). Still additive for stage-4 Tier 3 world-knowledge queries. Would be this repo's first external dependency. | [[06-resolve-by-description]] |

Deliberately left open, all data-gated rather than undecided: Spotify's strictness
thresholds and whether near-ties are even common (both want the activations
sample), and the reissue-dedup policy (wants a real discography payload).

## Decisions settled 2026-07-27

| # | Decision | Where |
|---|---|---|
| D4 | **Provider taxonomy.** Stations and programmes are BBC-only; music is Spotify-only; podcasts are on both and need a confident match. This dissolves the "specific subject" gate — one 0.9 threshold decides. | [[02-provider-routing-index-probe]] |
| D5 | **`project_spotify_disambiguation` is superseded on the bare-play path.** Its rationale was the absence of a cheap BBC/Spotify discriminator; the catalog probe is one. It still holds everywhere else — Spotify stays out of the picker's advertised set. | [[02-provider-routing-index-probe]] |
| D6 | **Ship the ≥0.9 fast path only; gate the Spotify default on [[07-sounds-exclusives-catalog]].** Measured: the prod evidence table sends 8 of 11 utterances to Spotify against today's catalog, four of them unambiguously BBC. Today/PM/TWTW/The News Quiz aren't in `podcasts.json`. | [[02-provider-routing-index-probe]] |
| D7 | **Closed generic-BBC vocabulary, fully anchored:** "the radio" → live `bbc_radio_fourfm`, "the news" → the Global News Podcast `p02nq0gn`. Anchoring is load-bearing — `The News Quiz` starts with the same words. | [[02-provider-routing-index-probe]] |
| D8 | **07's data source is the BBC `/programmes` A–Z JSON index**, not a Playwright crawl — 15,257 currently-playable titles, 523 paginated requests, contains PM/Today/TWTW. | [[07-sounds-exclusives-catalog]] |
| D9 | **"the news" plays the Global News Podcast `p02nq0gn`**, not the BBC News brand `p002vsmz`. A brand PID has no playable media of its own (`/sounds/play/<brand>` 404s, tier3 can't extract a VPID); the series underneath it has an RSS feed and resolves on tier1. Chosen by the user over `Six O'Clock News`. | [[02-provider-routing-index-probe]] |
| D10 | **A brand PID is not a playable address — the constraint that shaped [[07-sounds-exclusives-catalog]].** `/sounds/brand/<pid>` resolved 1 time in 10 across every content type tried (news strands, documentaries, archive comedy, weekly, daily); `/sounds/play/<vpid>` via search works. Geofence and rolling-vs-discrete were both tested and killed — the discriminator is URL shape, not content type. **Superseded in practice by D12**, which supplies the missing brand→episode step. | [[07-sounds-exclusives-catalog]] |
| D11 | **07 keeps radio brands+series only (~6–7k), typed, titles un-inverted.** Bare episodes are dropped: they would compete with their own parent brand inside the ≥0.9 band, and a confident wrong match *plays* the wrong thing. Keeping brands is not optional — PM, Today and TWTW *are* brands, so D10 becomes a prerequisite rather than a reason to drop them. | [[07-sounds-exclusives-catalog]] |
| D12 | **D10's missing capability exists and is one request: `GET /programmes/<brand>/episodes/last.json`.** Verified live on `b006qskw` — returns episode `m002zhnx`, `media_type: audio`, with `available_until`. So brands resolve to a playable child **at play time**, not at build time: episodes churn daily and a baked-in child would be stale within a day. This also retires D9's workaround. | [[07-sounds-exclusives-catalog]] |
| D13 | **Landing 07 ≠ enabling the elimination default.** The player slice is itself seasonal (The News Quiz, The World at One are absent today), so "no match" still isn't proof. D6's flip stays a separate decision and likely wants a second guard. | [[07-sounds-exclusives-catalog]] |

### The root cause under two stages

Stages 3 and 4 look unrelated but aren't. `RawTrack` deserialises only
`uri`, `name`, `popularity` (`search.rs:28-35`) — while Spotify's track objects
carry a full `album` object and an `artists` array. **The Spotify response model
is lossy**, and that single decision is upstream of:

- no match confidence (no artist name to compare) → stage 3
- no containment queries (no album on the track) → stage 4
- no popularity tie-break (fetched, never read)

Fixing the deserialisation once unlocks both. It is the cheapest high-leverage
change in the programme.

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
the band [[05-resolution-verdict-and-confirm]] exists to convert into a question.

## Already shipped (context, not work)

- `2026-07-07-catalog-from-podcast-directory` — the 1,009-title BBC podcast
  directory replacing the 4-show curated catalog. The index [[02-provider-routing-index-probe]] probes.
- `2026-07-12-unify-candidate-scoring` — one resolver-owned symmetric Unicode-aware
  scorer; single-token and script-stripping loopholes closed.
- `2026-07-12-add-rank-fallback-alerting` — the Grafana alert on aduki-nas that
  makes a dead ranker visible. Why [[01-verify-ranker-live-in-prod]] is a watch,
  not a rebuild.
- `2026-06-25-continued-conversation-no-rewake` — the follow-up window primitive
  [[05-resolution-verdict-and-confirm]] builds on.
- Ranker `think:false` fix (`e49c93e`) — see [[01-verify-ranker-live-in-prod]].

## Forwarding map

| Old path | Now |
|---|---|
| `on-demand-search-accuracy/README.md` | this file (evidence table preserved above) |
| `on-demand-search-accuracy/01-ranker-dead-thinking-timeout.md` | [[01-verify-ranker-live-in-prod]] (fix shipped; only the prod-verification thread stays open) |
| `on-demand-search-accuracy/02-fallback-rate-alerting.md` | shipped → `archive/2026-07-12-add-rank-fallback-alerting` |
| `on-demand-search-accuracy/03-unify-scoring-close-loopholes.md` | shipped → `archive/2026-07-12-unify-candidate-scoring` |
| `on-demand-search-accuracy/04-confirm-the-guess.md` | [[05-resolution-verdict-and-confirm]] (widened to both providers) |
| `on-demand-search-accuracy/05-mergedsearch-test-timeout-flake.md` | [[09-mergedsearch-test-flake]] |
| `on-demand-catalog-index/01-podcasts-json-catalog.md` | shipped → `archive/2026-07-07-catalog-from-podcast-directory` |
| `on-demand-catalog-index/02-provider-routing-index-probe.md` | [[02-provider-routing-index-probe]] |
| `on-demand-catalog-index/03-sounds-exclusives-catalog.md` | [[07-sounds-exclusives-catalog]] |
| `spotify-query-extraction-misfires/README.md` | [[08-spotify-query-extraction-misfires]] |

Archived OpenSpec changes still cite the old paths as provenance. Those are
historical records and were deliberately left unedited — this table is the
forwarding address.

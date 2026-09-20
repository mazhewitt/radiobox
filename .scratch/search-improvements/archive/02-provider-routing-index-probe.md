# Stage 1: provider clues + index probe so "play billie eilish" routes to Spotify

Status: done — promoted 2026-07-27 → `openspec/changes/provider-routing-index-probe/`, archived 2026-09-13 → `openspec/changes/archive/2026-09-13-provider-routing-index-probe/` (≥0.9 fast path shipped and in prod; Spotify elimination default deliberately deferred, see the archived change's skill-routing delta).
**The probe is built and wired end to end** — resolver endpoint (group 1), the
closed generic-BBC vocabulary and PID widening (2.4–2.6), and the probe client
plus its routing phase (3.1–3.3) have all landed. Remaining: 3.4 (record the
probe score in the activations buffer), group 4's gates, and 2.1–2.3 which need
rewriting or closing rather than implementing (see below). Hard dependency (the
podcast-directory catalog) shipped as
`archive/2026-07-07-catalog-from-podcast-directory`. The loudest of the three
symptoms.

**Decided 2026-07-26: single 0.9 threshold, no middle band.** A strong catalog
match wins for BBC; anything below falls through to Spotify. This slice therefore
has **no dialogue and no dependency on stage 3** — it ships entirely on its own.
The endpoint still returns the score (see design notes), so a middle band can be
added later without touching the resolver.
Reported: 2026-07-03
Reporter: mazda (originally slice 2 of `on-demand-catalog-index`)

## What

A bare `play <thing>` with no provider keyword currently routes to the **BBC**,
whatever the thing is. Verified against the code on 2026-07-03 and re-confirmed
2026-07-26:

- BBC's claim regexes need a station phrase or the literal word "bbc"
  (`crates/radiobox-orchestrator/src/skills/bbc.rs:121-136`)
- Spotify's claim regex needs a literal keyword:
  `\b(spotify|album|track|artist|playlist|podcast)\b`
  (`skills/spotify/intent.rs:77-80`)
- Neither fires on "play billie eilish", so it falls to the picker LLM — and
  Spotify is `picker_advertised: false` (`skills/spotify/mod.rs:97`), so BBC is
  the only play-capable skill the picker can see. Result: picker LLM (~600 ms) →
  BBC scoped LLM → 5–15 s T3 browser search of BBC Sounds → wrong result or failure.

**Note the `picker_advertised: false` is deliberate, not a bug** — its documented
rationale is that advertising Spotify would route "play some music" there. So the
fix is *not* to advertise it; it's to make the routing decision deterministic
before the picker ever runs.

Two changes make bare-name routing deterministic and fast:

1. **Explicit provider clues.** Claim-phase regexes for
   `play <X> on (the )?bbc` and `play <X> on spotify`. The Spotify scoped prompt
   already strips an "on spotify" suffix during extraction — the phrase just never
   reaches it today because no claim fires.
2. **Index probe before the picker.** For a bare `play <X>` that no regex claims:
   call a new resolver catalog-match endpoint (~50 ms against the 1,009-title
   directory). Strong match → BBC skill with the matched PID (T1 RSS play). No
   match → Spotify (the right default for artist/album names). Spotify search miss
   → fall back to BBC T3 search or the clarification window, so obscure
   Sounds-only titles aren't stranded.

## UX effect

- "hey jarvis, play billie eilish" works, first try, no LLM in the loop.
- "play more or less" goes from 10–20 s of silence to sub-second.
- The picker LLM drops out of the play path almost entirely (stays for genuinely
  ambiguous / other-skill turns) — so this slice makes bare-play turns **faster**,
  not slower.

## Design notes

- The probe is one local HTTP call from orchestrator to resolver — cheaper and
  faster than the picker LLM call it replaces. Put it after the claim phase,
  before the picker, gated to utterances shaped like a play command.
- Resolver endpoint sketch: `GET /catalog/match?q=<text>` →
  `{pid, title, score} | null`. **Return the score** even though the decision is
  a single 0.9 threshold today — it costs nothing and lets a middle band be added
  later without touching the resolver.
- **Known limitation, worth naming:** this routes music *by elimination* — no BBC
  match, therefore assume Spotify. That is a default, not an identification, and
  it is only safe because Spotify will play something for almost any string. A
  music-side index would make it a positive match on both sides, which is
  strictly better. See the note below.
- Decide tie-break wording once: if a phrase matches both a BBC show and a
  plausible Spotify query, BBC-match-above-threshold wins (a titled programme
  match is higher-precision than a generic music search).
- Timeouts: probe failure or resolver-down must not strand the turn — fall through
  to today's picker path.
- Should the probe also search the Sounds-exclusives index? Yes, once
  [[07-sounds-exclusives-catalog]] exists; don't block on it.

## Follow-on: a music-side index (not required for this slice)

The BBC side became fast *and* accurate at the moment it gained a local index to
probe — that is what `podcasts.json` did. Spotify has no equivalent, which is why
this slice decides music by elimination.

MusicBrainz could be that index (see [[06-resolve-by-description]] Tier 2 for the
data model and rate-limit practicalities). With one, the probe becomes a genuine
two-sided match: "does this look like a BBC programme title, or like an artist /
album name?" — and when *both* score plausibly, that is exactly the
"did you mean the programme, or the album?" question
[[05-resolution-verdict-and-confirm]] exists to ask, and the cleanest possible
answer to the original BBC-vs-Spotify complaint.

Deliberately out of scope here: this slice ships with the 0.9 threshold and the
elimination default. Don't block it on an index that doesn't exist yet.

## Test surface

- Routing corpus additions (see `.scratch/archive/picker-classifier-corpus-growth/` for
  the harness): "play billie eilish" → spotify; "play more or less" → bbc/PID;
  "play the archers on the bbc" → bbc via clue; "play taylor swift on spotify" →
  spotify via clue; probe-timeout case → falls through to picker unchanged.
- Orchestrator unit tests around the new claim regexes (station phrases must still
  win over the generic play-clue pattern).
- Regression: `picker_advertised: false` for Spotify stays false — this slice must
  not smuggle Spotify into the picker's visible set.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/bbc.rs:75-155` — BBC claims
- `crates/radiobox-orchestrator/src/skills/spotify/intent.rs:77-80` — Spotify claim regex
- `crates/radiobox-orchestrator/src/skills/spotify/mod.rs:97` — `picker_advertised`
- `crates/radiobox-orchestrator/src/skills/registry.rs` — claim ordering
- picker: `crates/radiobox-orchestrator/src/skills/picker.rs:169-186`
- resolver: new `/catalog/match` route next to existing search routes

## Comments

**2026-07-27 — promoted to an OpenSpec change; task group 1 landed.**

Promotion (rather than a direct fix) was forced by a spec conflict the issue
didn't record: `skill-routing`'s "Spotify claims regex-exhaustively" requirement
documents that utterances outside the keyword set fall through to the picker, and
its "play some music" scenario is explicit. Routing bare play commands by index
probe changes that, so it needs a delta. The change carries deltas for
`skill-routing` and `content-resolution-service`; `openspec validate --strict`
passes.

Landed this iteration — **task group 1 only, the resolver half**:
`GET /catalog/match?q=<text>` → `{pid, title, score} | null`, answered from the
in-memory directory with no network I/O and no browser. `catalogMatch()` and
`tier1Search()` now share one `bestTokenMatch()` token pass, so there is still a
single scorer (`2026-07-12-unify-candidate-scoring` holds). The endpoint is
deliberately unconsumed for now: it can deploy ahead of the orchestrator work, so
the probe never meets a resolver that lacks it, and an old resolver answers a
future probe with a clean 404 the orchestrator falls through on.

Critic pass caught two blockers, both fixed before landing: the spec delta failed
`openspec validate --strict` (a hard-wrapped requirement paragraph hid `SHALL`
from the parser — OpenSpec wants requirement prose on one physical line), and
`?q=a&q=b` parsed to an array and 500'd on `.trim()` where the spec wants a clean
400. Also aligned the 400 body to the resolver's `{error:{kind,message}}`
envelope and trued up a stale `podcast` keyword in the restated requirement.

**2026-07-27 (later) — the decision was taken with the user, and the slice is
built.** D4–D8 in the programme README record it. The taxonomy (stations and
programmes are BBC-only, music is Spotify-only, podcasts are on both and need a
confident match) **dissolved** the "specific subject" gate: one 0.9 threshold
decides. Measurement then gated the other half — replaying the README's own prod
evidence table through the real 1,004-entry directory sends 8 of 11 utterances to
Spotify, four of them unambiguously BBC, because Today, PM, The World at One,
The World This Weekend and The News Quiz simply are not in `podcasts.json`. So
the elimination default is gated on [[07-sounds-exclusives-catalog]] and only the
≥0.9 fast path shipped.

Landed since promotion:

- **2.4–2.6** — the closed generic-BBC vocabulary ("the radio" → live Radio 4,
  "the news" → brand `p002vsmz`, fully anchored so "the news quiz" is untouched),
  a `BbcSkill::dispatch` fix (it called `dispatch_live_station` unconditionally,
  so an Audio playable would have panicked), and the resolver's raw-PID
  passthrough widened to `[bmp]` with non-catalog PIDs contributed as tier3
  brand candidates — without that, "play the news" failed the turn outright,
  because `source: 'tier1'` asserts an RSS feed that Sounds-only brands lack and
  the tier1 cascade has no fallback.
- **3.1–3.3** — the probe client (every failure collapses to `None`, 300 ms
  timeout), the routing phase between claim and picker, the `index_probed`
  route_path, and an `orch.catalog_probe` span with `routed` /
  `below_threshold` / `miss_or_error` outcomes.

**2026-07-27 (evening) — verified on the dev VM, and one target had to change.**

Driving the recorded fixtures through a VM running this code (not the previously
deployed build — `make test-all` does NOT deploy, so an earlier "green" run had
never exercised any of it):

| Utterance | Result |
|---|---|
| "play the radio" | `play_live_radio` → `bbc_radio_fourfm`, playing ✓ |
| "play the news" | **failed** → `resolve_failed … tried: tier3` |
| `/catalog/match?q=Global News Podcast` | `{"pid":"p02nq0gn","score":1}` ✓ |

The news failure was real and would have shipped: **`p002vsmz` is a brand, and a
brand PID has no playable media of its own** — `/sounds/play/p002vsmz` is 404 and
tier3 cannot extract a VPID from it. Retargeted to the Global News Podcast
`p02nq0gn` (the only child that brand surfaces), which is in the directory with a
live feed, so it resolves on tier1. Re-verified: playing, source `tier1`, real
episode. The user chose it over `Six O'Clock News` (`b006qjxt`), which also
verified playable.

Two bugs found by the fixtures rather than by tests, both fixed:

- `play_confirmation_text` formats the `Audio` payload verbatim, so "play the
  news" would have said **"Playing p002vsmz"** aloud. Added `audio_label`,
  mirroring the existing `station_label`.
- The `follow-up-clarify` e2e used "play the radio" as its *vague* request — the
  exact phrase this change makes deterministic. Replaced with a recorded "put a
  station on", chosen empirically (see the e2e's comment for the three phrasings
  tested and why "can you put a station on" fails).

`make test-all` green against the deployed VM, all three clarify classes passing.

**Still open:**

- **3.4** — the probe score is not yet recorded in the activations buffer, so the
  0.9 threshold is not actually re-tunable from production data yet, which is the
  stated rationale for the new route_path. Next task.
- **2.1–2.3 need rewriting or closing, not implementing.** The premise is wrong:
  "play X on spotify" already claims (it contains `spotify`, and
  `spotify_search_fallback_tests.rs` covers it end to end), and "play X on the
  bbc" already claims via `\bbbc\b`. So the clue patterns are not a routing fix.
  At most they are a latency optimisation — extracting the subject deterministically
  instead of paying the BBC scoped LLM.
- **The PID-shape false positive**, recorded in the change's tasks.md: PID
  detection infers from string shape, so any 8-character word matches
  (`midnight`, `portrait`, `platform`). Needs a decision — require a digit, or
  carry the PID in an explicit field — before bare-play ever routes to Spotify.

## Related

- Change: `openspec/changes/provider-routing-index-probe/`
- Catalog it probes: `archive/2026-07-07-catalog-from-podcast-directory` (shipped)
- [[05-resolution-verdict-and-confirm]] — where the 0.7–0.9 band should route
- [[07-sounds-exclusives-catalog]] — a second index the probe should eventually search
- [[08-spotify-query-extraction-misfires]] — extraction quality on the Spotify side

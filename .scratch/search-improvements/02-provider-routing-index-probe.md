# Stage 1: provider clues + index probe so "play billie eilish" routes to Spotify

Status: ready-for-agent — hard dependency (the podcast-directory catalog) shipped
as `archive/2026-07-07-catalog-from-podcast-directory`, so this is unblocked. The
loudest of the three symptoms.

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

- Routing corpus additions (see `.scratch/picker-classifier-corpus-growth/` for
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

## Related

- Catalog it probes: `archive/2026-07-07-catalog-from-podcast-directory` (shipped)
- [[05-resolution-verdict-and-confirm]] — where the 0.7–0.9 band should route
- [[07-sounds-exclusives-catalog]] — a second index the probe should eventually search
- [[08-spotify-query-extraction-misfires]] — extraction quality on the Spotify side

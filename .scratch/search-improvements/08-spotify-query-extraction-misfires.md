# Adjacent: Spotify scoped-LLM query extraction may misfire on awkward phrasings

Status: needs-info (re-triaged 2026-06-14 — genuinely blocked on real-usage data,
not stale). **Settled by the same activations sample as
[[04-spotify-match-confidence]] — pull once, resolve both.**
Reported: 2026-05-15
Reporter: mazda (parked as 13.1 at the close of `openspec/changes/add-spotify-playback`)

## What

`SpotifySkill::dispatch` has two paths to a clean search query:

1. **Fast-path regex** (`SPOTIFY_CLAIM_RE`) — covers "play X on spotify" in <1 ms,
   hits ~all canonical utterances.
2. **Scoped LLM fallback** — `gemma4:e4b-nvfp4` chat with the scoped system prompt
   and tools `[play_spotify]`. Runs for anything the regex misses (filler words,
   "could you put on X on Spotify please", etc.).

The scoped prompt was tuned blind during the S4 ship. We don't yet know what the
LLM picks for the long tail of paraphrases that hit the fallback. There's no
telemetry shouting at us, but there's also no positive evidence the extracted
queries are clean.

## Triage (2026-06-14)

Code refs confirmed present and accurate. Nothing to fix in code yet — this is a
watch-and-iterate data item with no observed regression. **Next step (Pi-gated):**
pull ~100+ Spotify LLM-fallback activations off the active host, tabulate
(transcript, extracted_query), and only then decide whether to widen the regex or
tighten the scoped prompt.

## Signal to look for

The activations buffer records `intent.args` on every Spotify turn. For Spotify
dispatches that went through the LLM fallback (i.e. `route_path=claimed`,
`intent.skill=spotify`, but the fast-path regex would not have matched the
transcript), compare the LLM-extracted `query` against the raw transcript:

- Query contains stop words like "could", "please", "would you" → prompt didn't
  strip filler.
- Query swallows the verb ("play X") → prompt didn't strip the imperative.
- Query is shorter than the user's intent ("blur" when they said "blur the band")
  → fine, that's the point.
- Search succeeded but on the wrong entity → **not this issue** — that's
  [[04-spotify-match-confidence]], which is downstream of extraction.

## Why this isn't urgent on its own

The fast-path regex catches the canonical "play X on spotify" shape. The LLM
fallback only runs when ASR transcribed something the regex doesn't match — a
small fraction of turns. There's no observed regression in the wild.

What changed in 2026-07: [[04-spotify-match-confidence]] needs the *same*
activations sample to pick its thresholds, and [[06-resolve-by-description]]
touches the same extraction surface. So the sample is now worth pulling for
reasons beyond this issue.

## Pre-flight checklist if you pick this up

- [ ] Pull a week (or 100+ turns) of Spotify activations off the active host.
- [ ] Filter to LLM-fallback turns (Spotify-claimed + not regex-matchable).
- [ ] Tabulate (transcript, extracted_query) pairs; flag anomalies.
- [ ] Also tabulate (extracted_query, served_result) — that half feeds
      [[04-spotify-match-confidence]].
- [ ] If a clear pattern emerges: either widen the fast-path regex (preferred —
      bypasses the LLM entirely) or add a few-shot anchor to the scoped prompt.
- [ ] Land a fixture in `level4_e2e.rs` for any phrasing that misfired.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/spotify/intent.rs:22-53` — scoped system prompt
- `crates/radiobox-orchestrator/src/skills/spotify/intent.rs:77-111` — claim regex + `extract_structured_query`
- `crates/radiobox-orchestrator/src/activations.rs` — `intent.args` is where the extracted query lands

## Related

- [[04-spotify-match-confidence]] — downstream of this; shares the evidence sample
- [[06-resolve-by-description]] — same extraction surface; needs the schema to
  express relations and scope ("contains X", "newest", "mine"), not just names

# Catalog slice 2: provider clues + index probe so "play billie eilish" routes to Spotify

Status: ready-for-agent
Reported: 2026-07-03
Reporter: mazda (slice 2 of 3; depends on [[01-podcasts-json-catalog]])

## What

A bare `play <thing>` with no provider keyword currently routes to the **BBC**,
whatever the thing is. Verified against the code on 2026-07-03:

- BBC's claim regexes need a station phrase or the literal word "bbc"
  (`crates/radiobox-orchestrator/src/skills/bbc.rs:121-136`)
- Spotify's claim regex needs a literal keyword: `\b(spotify|album|track|artist|
  playlist|podcast)\b` (`spotify.rs:121-124`)
- Neither fires on "play billie eilish", so it falls to the picker LLM — and
  Spotify is `picker_advertised: false` (`spotify.rs:149-150`), so BBC is the
  only skill the picker can see. Result: picker LLM (1.5–4 s) → BBC scoped LLM →
  8–15 s T3 browser search of BBC Sounds → wrong result or failure.

Two changes make bare-name routing deterministic and fast:

1. **Explicit provider clues.** Claim-phase regexes for
   `play <X> on (the )?bbc` and `play <X> on spotify`. The Spotify scoped prompt
   already strips an "on spotify" suffix during extraction (`spotify.rs:66-97`) —
   the phrase just never reaches it today because no claim fires.
2. **Index probe before the picker.** For a bare `play <X>` that no regex claims:
   call a new resolver catalog-match endpoint (~50 ms against the 1,009-title
   directory from slice 1). Strong match → BBC skill with the matched PID
   (T1 RSS play). No match → Spotify (the right default for artist/album names).
   Spotify search miss → fall back to BBC T3 search or the clarification window,
   so obscure Sounds-only titles aren't stranded.

## UX effect

- "hey jarvis, play billie eilish" works, first try, no LLM in the loop.
- "play more or less" goes from 10–20 s of silence to sub-second.
- The picker LLM drops out of the play path almost entirely (stays for
  genuinely ambiguous/other-skill turns).

## Design notes

- The probe is one local HTTP call from orchestrator to resolver — cheaper and
  faster than the picker LLM call it replaces. Put it after the claim phase,
  before the picker, gated to utterances shaped like a play command.
- Resolver endpoint sketch: `GET /catalog/match?q=<text>` →
  `{pid, title, score} | null`. Return the score so the orchestrator can route
  the 0.7–0.9 band into confirm-the-guess instead of auto-play.
- Decide tie-break wording once: if a phrase matches both a BBC show and a
  plausible Spotify query, BBC-match-above-threshold wins (a titled programme
  match is higher-precision than a generic music search).
- Timeouts: probe failure or resolver-down must not strand the turn — fall
  through to today's picker path.

## Test surface

- Routing corpus additions (see [[picker-classifier-corpus-growth]] for the
  harness): "play billie eilish" → spotify; "play more or less" → bbc/PID;
  "play the archers on the bbc" → bbc via clue; "play taylor swift on spotify"
  → spotify via clue; probe-timeout case → falls through to picker unchanged.
- Orchestrator unit tests around the new claim regexes (station phrases must
  still win over the generic play-clue pattern).

## Where it lives

- `crates/radiobox-orchestrator/src/skills/bbc.rs:75-155` — BBC claims
- `crates/radiobox-orchestrator/src/skills/spotify.rs:99-155` — Spotify claim + manifest
- `crates/radiobox-orchestrator/src/skills/registry.rs` — claim ordering
- picker: `crates/radiobox-orchestrator/src/picker.rs:169-186`
- resolver: new `/catalog/match` route next to existing search routes

## Related

- [[01-podcasts-json-catalog]] — the index this probes (hard dependency)
- [[spotify-query-extraction-misfires]] — extraction quality on the Spotify side

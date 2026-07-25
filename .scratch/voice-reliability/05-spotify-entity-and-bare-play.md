# Spotify skill: unknown_entity on resolvable track; validation error on bare "play spotify"

Status: ready-for-agent (F6 only — F10 done, implemented 2026-07-25)

## Comments

- 2026-07-25 (scratch-loop, sonnet implementer + critic pass): **F10 done**
  as OpenSpec change `openspec/changes/spotify-bare-play-resume/`. Bare
  "play spotify" (empty StructuredQuery) now: warm resume via
  `SpotifyClient::resume()` → cold replay of `ServerState::last_spotify`
  through a new shared `lookup_device_and_play` helper (same reclaim-on-
  device-miss + drift-recovery-on-transfer-500 machinery as the entity-ful
  path, per the spotify-speaker-reclaim spec — critic blocker fixed with
  red→green reclaim/drift tests) → only when neither is available, the
  prompt-for-target speaks as a ClarificationKind::RepeatThat SUCCESS
  outcome, not `outcome=validation` + tts.error. 7 wiremock tests incl.
  empty-body warm-resume matcher. Accepted limitations recorded in the
  proposal: last_spotify staleness (position-0 replay, never expires),
  clarify branch depends on follow-up capture (issue 02), and
  `resume_spotify` (playback_ops) still lacks reclaim — pre-existing gap,
  documented not fixed. make test-local green ×3.
- **F6 remains open** (unknown_entity on resolvable track): needs the Loki
  diagnosis step (compare turns 9ab74a74 vs cdbef4f0 intent args) before
  the search-ladder fix — next loop iteration.

## Problem

Two spotify-skill failures on 2026-07-24, both ending in a spoken error:

- F6 `9ab74a74` 17:59:38 — `play music fashion film on spotify.` (scoped
  gemma intent, skill=spotify, claimed route) → `orch.recv
  outcome=unknown_entity ok=false` + `orch.tts.error`. The same track was
  found and played 19 minutes later from `playing music fashion film by
  charli xcx.` via the aggregator path (`cdbef4f0`, 18:18:11) — so the
  entity WAS resolvable; the first attempt's extraction/search failed.
  Diagnose which: compare the two turns' intent output (tool args) in Loki
  (`|= "9ab74a74"` vs `|= "cdbef4f0"`) — likely the scoped call searched
  title-only ("music fashion film") where the working turn had artist too,
  and search gives up instead of falling back to a broader query.
- F10 `46b8ec0c` 20:42:41 — `play spotify.` → claimed by spotify skill →
  `orch.recv outcome=validation ok=false` + spoken error. Bare "play
  spotify" is a reasonable ask; the skill should resume the last/active
  Spotify session (librespot), or if none exists, ask what to play — not
  reject with a validation error.

## Direction

1. F10 first (small, self-contained): map entity-less play to
   resume-session; no session → clarification prompt, not error TTS.
2. F6: reproduce the failing search with the logged entity, then fix the
   fallback ladder (e.g. title-only search retry without quotes/with artist
   from context, or pass the raw utterance to search when structured
   extraction yields a low-hit query).

Note the librespot session-drift scratch
(`.scratch/librespot-connect-session-drift/`) — F10's resume path may
interact with it; check its Status before building on session state.

## Acceptance (TDD)

- Failing test: entity-less spotify play with an active session resumes; no
  session → clarification, not `validation` error.
- Failing test: F6's extracted query resolves (mock search at the resolver
  boundary with the real response shapes).
- `make test-local` then `make test-all`.

# Proposal: bare "play spotify" resumes the last session instead of erroring

## Why

F10 (`.scratch/voice-reliability/05-spotify-entity-and-bare-play.md`):

- F10 `46b8ec0c` 2026-07-24 20:42:41 — the user said "play spotify." with
  no track/album/artist/playlist/genre/etc. The spotify skill claimed it
  (regex-claimed on the literal word `spotify`), the scoped LLM correctly
  emitted `play_spotify` with no structured fields and an empty `query`,
  and `resolve_and_play`'s `q.is_empty()` branch unconditionally treated
  this as a validation failure: `orch.recv outcome=validation ok=false`
  plus a spoken `orch.tts.error` ("What would you like to play on
  Spotify?" — spoken as an ERROR, not a clarification).

Bare "play spotify" is a reasonable, common ask ("just play something"),
and today it is indistinguishable — in both the spoken UX and the turn
audit's outcome bucketing — from a genuine failure. The voice-reliability
programme's cross-cutting rule
(`.scratch/voice-reliability/README.md`): **every stage must be able to
say "unsure", and unsure degrades to clarification/echo-back — never to a
state-changing action, and never a state-changing action either without
disclosure.** Resuming an already-known session on an explicit "play
spotify" IS the user's stated intent (not a guess), so it is the correct
action to take; only the genuinely-unsure case (nothing to resume) should
degrade to a clarification, and that clarification must not be logged/
spoken as an error.

## Decision

Split bare `play_spotify` (empty `StructuredQuery` — no structured field
AND no freeform `query`) into two outcomes instead of one blanket
validation failure:

1. **A resumable session exists** → resume it and speak a short
   confirmation ("Resuming Spotify."), flipping `current_provider =
   Spotify` exactly like a normal play. "Resumable" is checked with the
   SAME two-step resume sequence provider-named "resume Spotify"
   (`playback_ops::resume_provider` / `resume_spotify`) already uses —
   deliberately reusing existing `SpotifyClient` calls rather than
   building new session-state machinery (see
   `.scratch/librespot-connect-session-drift/`, which the drift
   auto-recovery work already rides on the same calls):
   - Warm resume — `PUT /v1/me/player/play` with no body. This IS the
     live Spotify Web API player-state check: it succeeds against
     whatever context/track the account currently has active on ANY
     device, and 404s (`NoActiveSession` / `DeviceNotFound`) when there is
     nothing to resume. This 404 is deliberately ambiguous between "no
     session anywhere" and "the kitchen device is hijacked" — it is NOT
     disambiguated at this step; both cases fall through to cold replay,
     where a hijack is caught for real (next bullet).
   - On a 404, fall back to a cold replay of this orchestrator's own
     per-provider memory (`ServerState::last_spotify`, written on every
     successful play) via the SAME device-lookup → reclaim-on-miss →
     transfer+play → drift-recovery-on-5xx sequence the entity-ful play
     path uses (`lookup_device_and_play`, extracted from `resolve_and_play`
     in critic review — see "Reclaim + drift recovery on the cold-replay
     leg" below). Only when there is no local memory at all does this
     become "nothing to resume" (outcome 2); once there IS a remembered
     context, every failure trying to reach it is a genuine, disclosed
     error (outcome 3), never a silent downgrade to "unsure".
2. **No resumable session** (the warm check 404s AND there is no local
   per-provider memory) → speak the existing prompt-for-target text
   ("What would you like to play on Spotify?"), but as a **successful
   turn that opens a clarify follow-up window** (`ClarificationKind::
   RepeatThat`, mirroring `skills/bbc.rs`'s `bbc_clarify_outcome`), NOT a
   `SkillFailureKind::Validation` failure. This is the direct fix for
   F10: the turn audit's `orch.recv` outcome for this case is `success`
   with `route_path`/normal fields, not `validation`, and no
   `orch.tts.error` span fires.
3. **The Spotify API itself errors** while checking/resuming (5xx,
   transport error, etc.), OR the cold-replay leg's device lookup misses
   and reclaim fails, OR its transfer keeps 5xxing after drift recovery →
   unchanged: mapped via the existing `map_spotify_error_ctx` / spoken
   offline-error text (same as the entity-ful path for the equivalent
   error class).

### Reclaim + drift recovery on the cold-replay leg (critic blocker fix)

`spotify-speaker-reclaim`'s requirement — "When a user-initiated
`play_spotify` cannot find the `Radiobox` device ... the orchestrator
SHALL trigger a reclaim, wait, and retry the play exactly once" — is
scoped to "a user-initiated `play_spotify`", not narrowed to entity-ful
plays. The first cut of this change missed that: `try_resume_bare_play`'s
cold-replay leg called `SpotifyClient::replay_context` directly, so a
hijacked or drifted kitchen device made bare "play spotify" fail (or, worse,
silently fall through to a clarify) where an entity-ful play of the exact
same content would have recovered via reclaim/drift-restart-and-retry.

Fixed by extracting the entity-ful path's device-lookup →
reclaim-on-miss → transfer+play → drift-recovery-on-transfer-5xx sequence
(previously inlined in `resolve_and_play`'s steps 2–3) into a shared
`lookup_device_and_play(ctx, spotify, search, label)` helper, and having
the cold-replay leg call it with a `SearchResult` built from
`last_spotify`. Both entry points now get byte-identical hijack/drift
recovery. Covered by two new wiremock tests
(`bare_play_cold_replay_device_miss_triggers_reclaim_and_retried_play_succeeds`,
`bare_play_cold_replay_transfer_500_recovers_via_drift_and_retries`),
verified red against the pre-fix shape (only these two fail; the other
five bare-play tests stay green, isolating the gap) before the extraction.

### Why reuse `resume_spotify`'s calls rather than build a new check

The task's parenthetical hint (inspect `SpotifyClient` for a player-state
call) and the librespot drift-recovery memory both point the same
direction: `resume()` (`PUT /v1/me/player/play`) already IS Spotify's own
"is there something to resume" signal, and `replay_context`'s device
lookup + transfer+play machinery (now wrapped in `lookup_device_and_play`
alongside reclaim/drift recovery) is exactly what the entity-ful path
uses. Building a separate `/me/player` GET-based resumability probe
would duplicate this for no behavioural gain and add a second definition
of "resumable" to keep in sync.

### Known duplication: `try_resume_bare_play` vs `resume_spotify` (critic should-fix)

`try_resume_bare_play`'s warm-resume → cold-replay → optional-seek shape
duplicates `playback_ops::resume::resume_spotify`'s (the "resume Spotify"
voice/MCP command). This is **accepted duplication, not extracted**,
because the two call sites need genuinely different error/outcome types:
`try_resume_bare_play` returns `SkillFailure` with spoken-text mapping via
`map_spotify_error_ctx` (a voice-skill concern), while `resume_spotify`
returns `PlaybackOpsError` for both a voice adapter AND the MCP JSON API.
Unifying them would mean either leaking `SkillFailure`/spoken-text concerns
into `playback_ops` (wrong layer — it's meant to be voice/MCP-agnostic) or
building a third intermediate error type — a larger refactor than this
change's scope. The device-lookup/reclaim/drift-recovery half WAS
extracted (`lookup_device_and_play`, above) since that part carries no
error-type conflict and is the half the critic review's blocker actually
required.

One consequence worth flagging: `resume_spotify`'s own cold-replay
(`replay_context`, used by the "resume Spotify" voice command and MCP
`resume_provider`) still does NOT get reclaim/drift-recovery treatment —
that gap pre-dates this change and is not fixed here (a "resume Spotify"
during a hijack/drift condition still gets the plain
`SpotifyDeviceNotFound`/`SpotifyRestartFailed` mapping). Flagged as a
pre-existing gap for a future change, not introduced or worsened by F10.

### Known limitation: cold-replay staleness (critic should-fix)

`ServerState::last_spotify` is process-lifetime, in-memory, and never
expires: it is set on every successful play and never cleared. A bare
"play spotify" that cold-replays it can therefore replay content from
hours or days earlier (e.g. after an idle overnight, or after the account
played something else entirely via the Spotify app on another device in
the meantime) — and always from position 0 (cold replay restarts the
context; see the existing "warm resume keeps position, cold replay
doesn't" note in `resolve_and_play`'s D1 comment). This is accepted as a
reasonable trade-off for a "just play something" utterance — replaying
*something* the household chose before is a better default than a
clarification prompt on every bare play — but is a real staleness
window, not fixed here. Revisit if the nightly turn audit shows users
reacting badly to a stale cold-replay pick.

### Known dependency: the clarify branch relies on follow-up capture

Outcome 2 (no resumable session → clarify) opens a follow-up window and
depends on the user's next utterance being captured as the reply. Issue 02
(`.scratch/voice-reliability/02-*`) records follow-up/short-command capture
as fragile (VAD can bail on short replies). This is an accepted, tracked
dependency, not a new risk introduced here — the same fragility already
applies to every other skill's clarify path (e.g. `bbc_clarify_outcome`).

### What this explicitly does NOT change

- F6 (unknown_entity on a resolvable track — the search-fallback ladder)
  is a separate, later iteration; not touched here.
- The entity-ful play path (`resolve_and_play` once `q` is non-empty) is
  byte-for-byte unchanged.
- No new session-state machinery, no new librespot/drift recovery code —
  this rides the existing calls per the direction note in the issue.

## What Changes

- `crates/radiobox-orchestrator/src/skills/spotify.rs`:
  - `resolve_and_play`'s `q.is_empty()` branch no longer unconditionally
    returns a `Validation` failure. It calls a new `try_resume_bare_play`
    helper and branches on the three outcomes above.
  - New `lookup_device_and_play(ctx, spotify, search, label) ->
    Result<(), SkillFailure>` — extracted from `resolve_and_play`'s prior
    inline steps 2–3 (device lookup → reclaim-on-miss → transfer+play →
    drift-recovery-on-5xx). `resolve_and_play`'s entity-ful path now calls
    it too (behaviour unchanged there — pure extraction).
  - New `try_resume_bare_play(ctx, spotify) -> Result<Option<String>,
    SkillFailure>` — warm resume, then local-memory cold replay via
    `lookup_device_and_play` (reclaim/drift-recovery included), then
    `Ok(None)` when nothing is resumable at all.
  - New `spotify_bare_play_clarify_outcome(via, heard_text) ->
    SkillOutcome` — opens a `ClarificationKind::RepeatThat` follow-up
    (mirrors `bbc_clarify_outcome` in `skills/bbc.rs`), threading
    `heard_text` into `Clarification::original_query`, `result`, and
    `activation_args` (critic should-fix — parity with `bbc_clarify_outcome`
    for the nightly turn audit).
  - New constant `SPOTIFY_RESUME_CONFIRMATION = "Resuming Spotify."`.
- `crates/radiobox-orchestrator/src/skills/spotify_bare_play_tests.rs`
  (new): wiremock coverage — warm-resume success (asserting an empty PUT
  body — critic should-fix), no-live-session + local-memory cold replay,
  no-session-at-all clarify (not validation), a real-entity regression, a
  5xx-during-check error-mapping test, and two reclaim/drift-recovery
  tests for the cold-replay leg (device-lookup-miss → reclaim → retry;
  transfer-500 → drift restart → retry), mirroring
  `spotify_drift_tests.rs`'s wiring shape.
- `openspec/specs/spotify-playback/spec.md`: the "Voice-initiated Spotify
  track, album, artist, and playlist playback" requirement is extended
  (MODIFIED) to describe the bare-play resume/clarify behaviour, with new
  scenarios.

## Capabilities

### Modified Capabilities

- `spotify-playback`: extend the "Voice-initiated Spotify track, album,
  artist, and playlist playback" requirement so a bare "play spotify"
  (no extractable target) resumes a resumable session, or opens a spoken
  clarification (not a validation error) when there is nothing to
  resume.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/skills/spotify.rs`.
  **Tests**: new
  `crates/radiobox-orchestrator/src/skills/spotify_bare_play_tests.rs`,
  registered in `crates/radiobox-orchestrator/src/skills/mod.rs`. No
  cross-service HTTP contract changes.
- **Observability**: the `orch.recv` outcome for a no-session bare play
  changes from `validation` to a successful clarify turn — this is the
  intended fix; the nightly turn audit (issue 06) will stop counting bare
  "play spotify" as a skill-error turn.
- **Accepted, documented trade-offs** (see the "Known ..." subsections
  above under Decision): `try_resume_bare_play` duplicates
  `resume_spotify`'s warm/cold/seek shape rather than sharing a helper
  (different error types across the voice-skill vs MCP-JSON layers);
  `resume_spotify`'s own cold replay still lacks reclaim/drift recovery
  (pre-existing gap, not introduced here); cold-replay staleness
  (`last_spotify` never expires, always replays from position 0); and the
  clarify branch's dependence on follow-up capture, which issue 02 already
  tracks as fragile.
- **No deploy/infra changes** — pure in-process Rust logic.

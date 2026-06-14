# Spotify spec self-contradicts: stale "show context URI" requirement

Status: resolved (2026-06-05) → archived `openspec/changes/archive/2026-06-07-reconcile-spotify-show-dispatch-spec/`
Reported: 2026-06-04
Reporter: mazda
Related: openspec/changes/archive/2026-06-01-add-spotify-podcast-latest/, openspec/changes/archive/2026-06-04-add-spotify-episode-selector/

## What

`openspec/specs/spotify-playback/spec.md` now carries **two requirements that
directly contradict each other** about how a resolved Spotify show is played.

**Stale (line ~365):** `### Requirement: Spotify show playback dispatches via show context URI for Connect-side resume`

> When the search resolves to a Spotify show, the orchestrator SHALL play it by
> issuing `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`…
> The orchestrator SHALL NOT fetch the show's episode list to construct a
> `spotify:episode:<id>` URI… SHALL NOT call the `/v1/shows/{id}/episodes`
> endpoint…

**Current behaviour (now spec'd in two places):**
- `### Requirement: Voice-initiated Spotify track, album, artist, and playlist playback` (para "For show (podcast) plays…") — added by `add-spotify-podcast-latest`: show → fetch `GET /v1/shows/{id}/episodes`, play the **latest episode** via `{"uris": […]}`, fall back to show context only on lookup failure.
- `### Requirement: Spotify episode selector by position and relative date` — added by `add-spotify-episode-selector`: selects a specific episode off the same `/episodes` page.

So the stale requirement says "SHALL NOT fetch episodes / SHALL play context_uri" while the live code (and two newer requirements) does exactly the opposite. The code is correct; the spec is wrong.

## Why it happened

`add-spotify-podcast-latest` folded the new show→latest-episode behaviour
*into* the "Voice-initiated…" requirement instead of MODIFYing/REMOVING the
older "show context URI" requirement. Its archive therefore left the old
requirement untouched and now-false. `add-spotify-episode-selector` (archived
2026-06-04) added the selector requirement on top, making the contradiction
more glaring but not introducing it.

## Proposed fix

Open a small OpenSpec change that **REMOVES** (or MODIFIES into a historical
note) the `Spotify show playback dispatches via show context URI for
Connect-side resume` requirement, since:

- Its four scenarios (`Show context URI plays without an episode lookup`,
  `First listen … most recent episode`, `Resume picks up …`,
  `Episode auto-advance after completion`) describe Connect-side resume that
  the orchestrator deliberately **no longer uses** for the default play — it
  fetches the latest episode itself. Resume-via-context is now only the
  *lookup-failure fallback*, which the Voice-initiated requirement already
  covers.
- Leaving it makes `openspec` an unreliable description of the system and will
  mislead the next change author.

Spec-only change. No code change expected — this is reconciling docs to the
already-shipped, already-tested behaviour. Verify with
`openspec validate --strict` and a read-through that no other requirement
references the removed scenarios.

## Acceptance

- [x] `spotify-playback` no longer contains contradictory show-dispatch requirements.
- [x] The lookup-failure → show-context fallback remains documented (in the Voice-initiated and/or episode-selector requirement).
- [x] `openspec validate --strict` clean.

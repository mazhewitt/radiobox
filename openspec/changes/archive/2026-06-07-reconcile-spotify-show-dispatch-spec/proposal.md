# Change: reconcile-spotify-show-dispatch-spec

> Created: 2026-06-05
> Status: draft

## Why

`openspec/specs/spotify-playback/spec.md` carries two requirements that directly
contradict each other about how a resolved Spotify show is played:

- **Stale** — `Spotify show playback dispatches via show context URI for
  Connect-side resume` says the orchestrator SHALL play a show via
  `{"context_uri": "spotify:show:<id>"}` and SHALL NOT fetch the episode list.
- **Live** — the `Voice-initiated Spotify track, album, artist, and playlist
  playback` requirement (added by `add-spotify-podcast-latest`) and the
  `Spotify episode selector by position and relative date` requirement (added by
  `add-spotify-episode-selector`) both say the orchestrator fetches
  `GET /v1/shows/{id}/episodes` and plays a specific episode via `{"uris": […]}`,
  with show-context dispatch kept only as the lookup-failure fallback.

The shipped, tested code does the latter. The stale requirement is simply wrong
and makes `openspec` an unreliable description of the system — it will mislead
the next change author. `add-spotify-podcast-latest` folded the new behaviour
into the "Voice-initiated…" requirement instead of removing the older
"show context URI" requirement, so the contradiction was left behind.

This is a docs-only reconciliation. No code changes.

## What Changes

- **REMOVE** the `Spotify show playback dispatches via show context URI for
  Connect-side resume` requirement (and its four Connect-side-resume scenarios)
  from `spotify-playback`. The default show play is the latest-episode fetch, not
  Connect-side resume; the only surviving show-context behaviour is the
  lookup-failure fallback, which the "Voice-initiated…" and episode-selector
  requirements already document.
- No behavioural change. The removed requirement describes behaviour the
  orchestrator deliberately no longer uses.

## Capabilities

### Modified Capabilities
- `spotify-playback`: removes the now-false "show context URI for Connect-side
  resume" requirement; the latest-episode default and the lookup-failure
  show-context fallback remain specified by the existing "Voice-initiated…" and
  "Spotify episode selector…" requirements.

## Impact

- Affected specs: `spotify-playback`
- Affected code: none (spec reconciliation to already-shipped, already-tested
  behaviour)
- Verification: `openspec validate --strict reconcile-spotify-show-dispatch-spec`
  plus a read-through confirming no other requirement references the removed
  scenarios.

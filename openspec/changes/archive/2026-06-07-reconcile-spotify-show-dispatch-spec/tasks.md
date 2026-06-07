# Tasks: reconcile-spotify-show-dispatch-spec

Spec-only change. No code, no deploy.

## 1. Remove the stale requirement

- [x] 1.1 Delete the `Spotify show playback dispatches via show context URI for Connect-side resume` requirement and its four scenarios from `openspec/specs/spotify-playback/spec.md`.
- [x] 1.2 Confirm no other requirement or scenario in the spec references the removed scenario names (`Show context URI plays without an episode lookup`, `First listen … most recent episode`, `Resume picks up …`, `Episode auto-advance after completion`).

## 2. Verify

- [x] 2.1 `openspec validate --strict reconcile-spotify-show-dispatch-spec` is clean.
- [x] 2.2 Read-through: the latest-episode default and the lookup-failure → show-context fallback remain documented by the "Voice-initiated…" and "Spotify episode selector…" requirements.

## Why

On 2026-12-24 Spotify refused librespot the audio keys for at least 28 minutes.
Every track was skipped in silence while the device, the session and `/health`
looked fine, and nobody in the kitchen was told. librespot sends no player event
for a refused track, so only its journal shows it. A restart did not cure it.

## What Changes

- The host driftwatch counts refused tracks in the librespot journal. Three in a
  row, with none loading in between, is reported to the orchestrator as
  `keys_refused` on the existing `POST /spotify/event`; again every 10 minutes
  while it lasts. It never restarts librespot for this.
- The orchestrator says "Sorry, Spotify is refusing to play anything right now."
  after any open listen window.
- Not changed: playback is not stopped, so music returns by itself if Spotify
  starts serving keys again.

## Impact

- Specs: `spotify-connect-drift-recovery` (one added requirement).
- Code: driftwatch script and env template; orchestrator `spotify/refusal.rs`,
  `http/listening.rs`, and the warm-up decision in `server.rs`.
- Rollout: either side can be deployed first. An older orchestrator ignores the
  event; an older driftwatch never sends it.

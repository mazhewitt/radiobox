# Decide whether Spotify transfer should pass `play: true` or rely on the subsequent /play call

Status: ready-for-agent
Reported: 2026-05-15
Reporter: mazda (parked as 13.3 at the close of `openspec/changes/add-spotify-playback`)

## What

`SpotifyClient::play_context` currently does two HTTPS round trips when the Radiobox device isn't active:

1. `PUT /v1/me/player` with body `{ "device_ids": ["..."] }` — transfers playback to the Radiobox Connect device.
2. `PUT /v1/me/player/play` with body `{ "context_uri": "..." }` — actually starts the requested album/playlist.

The Spotify Web API accepts an optional `play: true` flag in step 1 that says "transfer AND start whatever was playing on the previous device." It does NOT accept a `context_uri` on the transfer call — that's only on `/play`. So `play: true` alone restarts the *previous* context, not the new one.

Three possible shapes:

- **A. Current.** Two calls: transfer (no `play`), then `/play` with the new `context_uri`. ~150ms extra round trip.
- **B. Skip transfer when device is active.** `lookup_device_by_name` already returns `is_active`; if `true`, skip the transfer and go straight to `/play`. Cheap optimisation; might already be in the code, worth verifying.
- **C. Transfer with `play: true`.** Tested at implementation time — does not help because we'd still need a follow-up call to play the *new* `context_uri`. Spotify's docs are ambiguous about whether `/play` after `transfer(play=true)` requires a brief pause; the safe shape is to stay with A.

The S4 design document explicitly flagged "open question: spike at implementation time" but it never got spiked carefully. Worth ~30 minutes to confirm whether B is already done and whether A can collapse to a single call in any common case.

## What to check

- [ ] Read `SpotifyClient::play_context` and confirm whether the active-device fast path (B) is implemented.
- [ ] If not, add it: skip the transfer when `is_active == true`.
- [ ] Confirm via Spotify API docs that there is no single-call shape that does "transfer + start new context" atomically. If there is, switch to it.
- [ ] If A remains the right shape, document it in `crates/radiobox-orchestrator/src/spotify/mod.rs` so the next reader doesn't re-spike the same question.

## Why this isn't urgent

The current path works end-to-end (verified on UTM 2026-05-15). Worst case is one extra ~150ms round trip on every play; in the kitchen that's invisible.

## Where it lives

- `crates/radiobox-orchestrator/src/spotify/mod.rs` — `SpotifyClient::play_context`, `lookup_device_by_name`.
- Spotify Web API docs: <https://developer.spotify.com/documentation/web-api/reference/transfer-a-users-playback>.

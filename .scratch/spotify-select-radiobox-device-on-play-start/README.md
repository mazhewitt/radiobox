# Explicitly select the Radiobox device via Spotify Web API when Pi playback starts

Status: resolved-in spotify-reliability-followups (2026-05-19 — `is_active` skip dropped from `play_context`; always-transfer verified live on the kitchen Pi against a phone-focused Connect device. Forced-focus regression test added: `play_context_routes_to_radiobox_when_phone_is_focused`.)
Reported: 2026-05-17
Reporter: mazda (during Spotify AEC / volume validation after the
2026-05-17 re-auth)

## Ask

When the orchestrator starts Spotify playback on the Pi (via
`play_spotify`, search-and-play, "play X on spotify", etc.), it should
explicitly select the "Radiobox" device through the Spotify Web API
before issuing the play call — not rely on the device list saying
"already active". Without that, playback occasionally lands on
whatever device Spotify Connect last had focused (user's phone,
laptop, etc.) instead of the kitchen Pi.

## What the code does today

`SpotifyClient::play_context_or_uris`
(`crates/radiobox-orchestrator/src/spotify/mod.rs:734-810`) already
*conditionally* transfers:

- `lookup_device_by_name("Radiobox")` → `/v1/me/player/devices`
- If `device.is_active == false`: `PUT /v1/me/player` with
  `{device_ids: [id], play: false}`, then
  `PUT /v1/me/player/play?device_id=…` with the context.
- If `device.is_active == true`: **skip transfer**, just play.

The active-device skip is documented (mod.rs:738-750) as an
optimisation — Spotify has no documented shape that atomically
transfers AND starts a new context, and `transfer(play: true)`
restarts whatever was playing on the previous device. So the current
shape is principled but it trusts `is_active` to mean "the kitchen Pi
is the target". If Spotify's device list reports the Radiobox device
as active *while another device is actually playing* (stale Connect
state, recently-paused phone, etc.), we play to nothing or the wrong
sink.

Other code paths to audit:
- `crates/radiobox-orchestrator/src/skills/spotify.rs` — the skill
  entry point. Does it always go through `play_context_or_uris`, or
  does it ever issue a player call without the device lookup?
- "Resume" / "next" / "pause" / `set_volume` paths — these take
  `device_id` from the same lookup, but they don't transfer. If the
  user says "play X on spotify" *immediately* after resuming on
  another device, the active-device skip can bite there too.

## Symptom (what we want to never see again)

- "Hey jarvis, play the killers on spotify" returns the canned ack
  but playback comes out of the user's phone (or nothing) instead of
  the kitchen A10 MkII W via librespot.
- Worse: orchestrator log shows HTTP 204 on `/v1/me/player/play` (it
  thinks it succeeded) because Spotify accepted the play call against
  the "active" device, which wasn't ours.

This hasn't been reproduced with a screencap yet — it's a hardening
ask based on knowing how Spotify Connect drifts in a multi-device
household.

## Triage notes / open questions

- **Drop the `is_active` skip and always transfer?** Cost is one
  extra Web API round-trip per play, plus the documented restart
  side-effect (any current playback on a different device gets
  pulled to Radiobox — which is arguably the *right* behaviour for
  a kitchen voice command, but worth user sign-off).
- **Transfer then poll until `device.is_active && device.id == ours`
  before sending play?** Removes the restart side-effect because we
  use `play: false` on transfer, but adds latency. Need a budget
  before we eat into the canned-ack short-circuit win.
- **Pre-warm at wake?** Issue the transfer when the wakeword fires
  (in parallel with ASR), not just when we know the user said
  "spotify". Means more "innocent" transfers but the device is
  always primed.
- **Are there Spotify Connect signals (websocket / SDK callbacks)
  that would tell us when a non-Radiobox device steals focus, so we
  can re-acquire pre-emptively?** Less elegant than the synchronous
  transfer on play, but possibly cheaper at the limit.
- Relates to [[project_kitchen_spotify_account]] (single-slot
  account; reduces device-list cardinality but doesn't eliminate the
  user-phone-also-signed-in case).

## Fix sketch (not yet decided)

Most conservative landing: drop the `is_active` skip in
`play_context_or_uris` and always issue the
`PUT /v1/me/player` transfer with `play: false` against the Radiobox
device before the play call. One extra round-trip in the hot path.
Update the `play_context_skips_transfer_when_active` test to assert
the *new* always-transfer shape, and verify against the existing
wiremock suite.

If latency cost turns out to matter, fall back to transfer-then-poll
with a tight (≤500 ms) budget.

## Acceptance

- After a "hey jarvis, play X on spotify" turn, the orchestrator log
  shows a `PUT /v1/me/player` transfer to the Radiobox device id
  preceding every `PUT /v1/me/player/play`, regardless of the
  Web API's reported `is_active`.
- Forcing focus to the user's phone (open Spotify on the phone, hit
  pause but leave it as the "active" device) and then issuing
  "play X on spotify" reliably plays through the kitchen A10, not
  the phone.
- No regression in canned-ack latency budget (see
  [[project_followup_canned_confirm_shortcircuit]]).

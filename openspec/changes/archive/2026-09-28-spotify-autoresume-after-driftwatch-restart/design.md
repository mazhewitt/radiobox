## Context

The driftwatch (host script) restarts `radiobox-librespot` on a drift signature. The orchestrator learns nothing about it today: the driftwatch writes no completion stamp, and a SIGKILLed librespot never fires its `stopped` `--onevent`. The orchestrator also cannot tell a user pause from its own wake-window pause, so `/spotify/event` ignores `paused`/`stopped`.

## Decisions

### Signal
The driftwatch POSTs `{"event":"restarted","cause":"driftwatch"}` to `http://127.0.0.1:8080/spotify/event` after `systemctl restart radiobox-librespot` succeeds (`--max-time 5`, fire-and-forget; a lost POST means no resume). The handler returns 200 at once and runs the resume in a background task, so the 5 s client timeout never covers the device wait. The restart has already completed when the POST is sent, so device presence alone is enough evidence (the zombie re-registration race that the reclaim stamp guards against cannot happen).

### Own-pause correlation
`SpotifyClient::pause()` stamps the time whenever it is called and again when it returns. This covers the listen-window duck, voice pause/stop, and the defensive MCP pause. A `paused`/`stopped` event within `OWN_PAUSE_CORRELATION` (5 s) of that stamp is the orchestrator's own. librespot's event after a Web API pause typically lands within 1–2 s. 5 s gives 2.5x headroom. Because the music is already paused at that point, an app pause inside the window would change nothing, so misclassifying one costs nothing. Any other `paused`/`stopped` event is a user pause.

### Guard
Every `paused`/`stopped` event stamps `left_playing_at`. A `playing` event clears it and the user-pause flag. On `restarted` the orchestrator resumes only if all of these hold:
- `current_provider` is Spotify;
- the playback intent is `Playing` or `ListenDucked` (not `Idle`, and not `UserStopped` after a voice pause or stop);
- there has been no user pause since the last `playing` (a voice pause/stop whose Web API call failed also sets the user-pause flag, because the intent only records a successful stop);
- `left_playing_at` is unset (the SIGKILL case: no event at all), or at most `LEFT_PLAYING_GRACE` (2 min) before the signal.

There is no quiet-hours rule and no `GET /me/player` check.

### Concurrency with a voice turn
If a listen window is open when `restarted` arrives, the resume is **deferred**, not skipped: it polls until the window closes (at most `LISTEN_WINDOW_DEFER_MAX`, 60 s) and then applies the guard to the post-turn state. A "stop" or a BBC play in that turn makes the guard skip the resume. A turn that ended with the implicit resume, which fails against the missing device, leaves `Playing` and gets the transfer. Skipping would have lost the 2026-09-20 case, where the turn's implicit unpause failed with `device not found`. If the window is still open after 60 s, the result is `skipped_guard`. After the device wait, immediately before the transfer, the listen-window deferral runs again (a fresh 60 s budget; a wake during the wait is likely, because the music has just stopped) and then the guard is re-run on the state the turn left, so a user action during the wait also wins. A voice pause/stop whose Spotify call fails (404 against the drifted device) records a user pause in `PlayerActivity`, so a turn's failed "stop" still skips the resume; it does not change the intent, whose transitions `audio-duck-on-wake` defines on success only.

### Resume
The orchestrator polls `GET /v1/me/player/devices` for `Radiobox` using the reclaim poll interval and timeout (`RADIOBOX_RECLAIM_POLL_INTERVAL_MS`, `RADIOBOX_RECLAIM_TIMEOUT_MS`, default 20 s). It then sends `PUT /v1/me/player {device_ids:[id], play:true}`, treating a 403 "Restriction violated" as benign like the existing transfer. On success, the provider stays Spotify and the intent stays `Playing`.

### Give-up
If the device never relists or the transfer fails, `Conversation::note_playback_lost` clears the playback intent to `Idle` and `current_provider` back to its boot value `Bbc` (stopped: the next wake does not send a Spotify pause, which could hit whatever the household has since started on another device, and end-of-listen does not resume), with one WARN carrying `spotify.autoresume=device_timeout|transfer_failed`. This fixes the stale "still playing" state the SIGKILL leaves behind. `/listening/start` is unchanged: it pauses by provider, so the provider is what must be cleared.

The give-up is a compare-and-set, taken under the provider lock then the conversation lock: it clears only while `current_provider` is still Spotify AND the intent still equals the value the last passing guard observed. Otherwise a user action during the wait (a BBC play, a voice stop, a wake that ducked to `ListenDucked`) is newer than the stale state; it is left alone and the WARN says so, with the same marker. The comparison is by value, so a user action that restores exactly the same (Spotify, `Playing`) state is indistinguishable and is cleared; that needs a voice Spotify play to succeed while `Radiobox` is still unlisted, which is unlikely, and clearing it costs at most one missed wake pause. `transfer_failed` is a fourth marker value beyond the three recorded in the decision, because a failed transfer is not a device timeout.

## Risks

- If librespot emits `stopped`/`paused` on its own session loss (before the driftwatch fires), that event is classified as a user pause and the resume is skipped. The 08-04 journal shows no such event; task 3.3 checks the next natural drift.

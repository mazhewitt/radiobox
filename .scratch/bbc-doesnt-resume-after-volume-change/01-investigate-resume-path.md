# BBC Radio 1 doesn't resume after any volume change (volume_up / volume_down / volume_set)

Status: needs-info
Reported: 2026-05-22
Reporter: mazda (surfaced during /opsx:apply add-absolute-volume-set on UTM)

## What happened

On UTM, BBC Radio 1 playing → "Jarvis, louder" (or "set volume 7") →
volume change happens (?), but BBC playback stays paused. The user
must say "resume" or "play" to bring it back.

User confirmed: the bug reproduces for `volume_up` and `volume_down`
too — so it predates `add-absolute-volume-set` and is not caused by
that change.

## Expected behaviour

`/listening/start` calls `resolve::pause` for BBC (full mpv pause).
At end-of-listen, `listen_window.complete` → `end_listen_inner` →
`attempt_implicit_unpause` → `resolve::unpause` → mpv resumes. This
is meant to be transparent to the user.

For Spotify, the path is `state.spotify_client.resume()`.

## Read of the code

- `crates/radiobox-orchestrator/src/skills/playback_control/volume.rs`
  → `dispatch_volume` (and the new `dispatch_volume_set`) DO NOT touch
  `listen_window` state. Intent stays `ListenDucked`.
- `crates/radiobox-orchestrator/src/listen_window.rs::end_listen_inner`
  at lines 255-270 → on `ListenDucked`, calls `attempt_implicit_unpause`.
  Should resume.
- `crates/radiobox-orchestrator/src/http/listening.rs::attempt_implicit_unpause`
  at lines 137-155 → calls `resolve::unpause` for BBC, `spotify_client.resume`
  for Spotify.
- `crates/radiobox-orchestrator/src/http/listen.rs:335` → on success,
  calls `listen_window.complete`.

The flow looks correct on paper. Something between "code says it should
resume" and "user observes it doesn't" needs diagnosis.

## What to investigate

1. **Get orchestrator logs on a reproducing turn**. Look for:
   - `attempt_implicit_unpause` log lines — does it fire?
   - `resolve::unpause` — does the resolver receive POST `/unpause`?
   - Is the response 200 / does the state transition?
   - `playback-intent state` after dispatch — is intent still
     `ListenDucked` when complete runs?
2. **Get resolver logs**. Look for:
   - Did `/unpause` arrive? What did mpv state machine do?
   - Any error from `unpausePlayback`?
3. **Is the satellite involved?** Check satellite logs for any
   /listening/cancel that might race the /listen completion.
4. **Race between volume_set's resolver POST and unpause?** The
   resolver serialises `playbackSerial` for mutating ops. Could two
   back-to-back POSTs (`/volume/host` then `/unpause`) somehow
   confuse the playback state machine? Unlikely but worth checking
   the resolver span output.

## Hypotheses to test

- **H1: attempt_implicit_unpause is being called but the resolver's
  unpause is failing silently.** Most likely if the resolver log shows
  /unpause receiving but mpv state stuck.
- **H2: listen_window state is not ListenDucked at end-of-listen.**
  Could happen if some skill (the new `now_playing` for example) is
  calling `note_user_stopped` or `note_provider_playing` as a side
  effect. Check skill code paths for unexpected listen_window writes.
- **H3: Token mismatch on complete.** end_listen_inner CAS-claims the
  current window token. If the satellite POSTs a stale token, the
  end_listen is a no-op (line 247-249). Check the listen_token plumbing.
- **H4: The unpause IS happening but BBC silently fails to resume**
  because the host ALSA master is at 0 (after volume_set 0) or muted.
  Less likely for volume_up/down case, but worth checking ALSA state
  before vs after.

## Don'ts

- Don't bundle this fix into `add-absolute-volume-set`. The bug is
  pre-existing and the change is complete and correct.
- Don't add a `note_provider_playing` call to `dispatch_volume` /
  `dispatch_volume_set` as a workaround — that would flip the intent
  to `Playing` and SKIP the implicit resume entirely (see
  `end_listen_inner` semantics: ListenDucked → resume, Playing → no-op).
  That's the OPPOSITE of what we want.

## Related

- `crates/radiobox-orchestrator/src/listen_window.rs` — state machine
  and end-of-listen semantics.
- `crates/radiobox-orchestrator/src/http/listen.rs` — entry point.
- `crates/radiobox-orchestrator/src/http/listening.rs` — /listening/start
  + attempt_implicit_unpause.
- OpenSpec change: `openspec/changes/add-absolute-volume-set/`
  (surfaced this during UTM verification; not blocking that change).

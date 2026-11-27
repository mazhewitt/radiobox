# "Stop everything" leaves Spotify playing when the orchestrator thinks the provider is BBC

Status: done (both units built 2026-11-26 and deployed to the Pi 2026-11-27; the open question was decided 2026-11-27, Maz: keep — see the last comment) — was: ready-for-human (both units built 2026-11-26, on main, not deployed; one decision open for Maz) — was: ready-for-agent (unit 1 done 2026-11-26, on main, not deployed; unit 2 open) — was: ready-for-agent (decided 2026-11-24, Maz — see "Decided 2026-11-24"; two units, orchestrator-only, offline-verifiable; do one per iteration) — was: needs-triage
Reported: 2026-11-24
Reporter: mazda (via the 2026-11-23 Spotify session)
Related: `01-old-turn-ending-closes-the-newer-window.md` (how the state arose), spec `openspec/specs/voice-timers` ("Panic verb silences chime, cancels timer, and stops radio in one command")

## What happened (Pi, 2026-11-23 18:54:47 UTC, turn `2a933b39`)

Spotify and a BBC programme were playing together (see 01). "Stop everything" cancelled
timers and called the resolver's `/stop`, which ended the BBC stream. Spotify carried
on until 18:58:53. No librespot `paused` event follows the command, and the next wake
(18:55:39, "volume up", `provider=Bbc`) did not pause it for the capture either.

## Cause

`dispatch_stop_everything` (`skills/stop_everything.rs`) does three things: cancel all
timers, `resolve::stop`, `note_user_stopped`. It never touches Spotify. Plain "stop"
branches on the current provider, so it would have missed Spotify here too. The spec
says "stops radio playback"; it predates Spotify.

The same two-sources state is reachable without bug 01: start Spotify on `Radiobox`
from the phone while a BBC stream plays.

## For triage

- Should the panic verb also pause Spotify, whatever the provider? If so use
  `pause_played_device` (aimed at the device the last play started on), not the bare
  pause, which would stop a session that has moved to someone's phone.
- Should the wake-word pause cover Spotify whenever librespot last reported `playing`,
  not only when Spotify is the current provider?

## Decided 2026-11-24 (Maz)

1. **The panic verb pauses Spotify whatever the provider.** "Stop everything" means
   everything.
2. **The wake pause covers Spotify whenever librespot last reported `playing`**, not
   only when Spotify is the current provider.
3. **After the turn, the box resumes exactly what the capture paused.** If the wake
   paused both a BBC stream and Spotify, both resume. The box does not choose a winner
   nobody asked for; "stop everything" is the way out, and after unit 1 it covers both.
4. Both pauses use `pause_played_device` (aimed at the device the last play started
   on), not the bare pause, so a session that has moved to someone's phone is left
   alone.

### Unit 1: "stop everything" also pauses Spotify

- `dispatch_stop_everything` (`skills/stop_everything.rs`) additionally pauses Spotify
  on the Radiobox device when librespot last reported `playing`. Like the resolver
  stop, a failure is logged and not spoken.
- With nothing playing on Spotify no Web API call is made (the verb must stay fast and
  must not wake an idle session).
- The durable "user stopped" intent already set there covers Spotify too: no
  auto-resume on the next listen window.
- Test, failing first: provider is BBC, librespot has reported `playing`; "stop
  everything" issues the resolver stop and one Spotify pause aimed at the played
  device. A second case: librespot idle, no Spotify request at all. The MCP
  `stop_everything` surface gets the same two cases if it shares the dispatch.
- Spec: `openspec/specs/voice-timers`, "Panic verb silences chime, cancels timer, and
  stops radio in one command" says "stops radio playback" and predates Spotify. Extend
  it, re-read its linked tests (they turn `suspect`), and link the new test.

### Unit 2: the wake pause and the resume cover both sources

- `/listening/start` (`http/listening.rs`) today pauses through the resolver or through
  Spotify according to the current provider. Change: pause Spotify whenever librespot
  last reported `playing`, and also pause the BBC stream through the resolver when BBC
  is the provider. The window remembers which of the two it paused.
- End-of-listen resumes what that window paused, and only that: both, one, or neither.
  The existing rules stay (a `ListenDucked` window resumes; a user stop does not; the
  living-room zone is not paused).
- The Spotify pause is a Web API round trip. It must not delay the capture more than it
  does today for a Spotify provider; issue the two pauses concurrently.
- Test, failing first, in `tests/audio_duck_on_wake_listen_window.rs`: BBC is the
  provider and librespot has reported `playing`; a wake pauses both, and the window's
  end resumes both. Keep the existing single-source tests green unchanged.
- Spec: `openspec/specs/audio-duck-on-wake` (provider-aware pause and resume). Add the
  two-source scenario; re-read any linked scenario whose text changes.

How the state arises without bug `01`: Spotify is started on `Radiobox` from the phone
while a BBC stream plays. Use that as the test's setup story.

## Comments

- 2026-11-26 (claude): unit 1 built.
  - `dispatch_stop_everything` pauses Spotify with `pause_played_device` when
    `PlayerActivity::is_playing()` (new, `spotify/autoresume.rs`: a `playing` event has
    arrived and no `paused`/`stopped` since). It runs after the resolver stop and before
    the confirmation. A failure is logged, not spoken.
  - Spec `voice-timers`: the panic-verb requirement now names Spotify; two scenarios
    added ("Panic verb pauses Spotify playing on the Radiobox whatever the provider",
    "Panic verb with Spotify idle makes no Spotify request").
  - Tests: `skills/stop_everything_spotify_tests.rs`, both mutation-checked (pause
    removed; bare pause in place of the device-aimed one; the gate forced on; the user
    stop removed).
  - There is no MCP `stop_everything` tool, so there was no second surface to cover.
  - Limits worth knowing:
    - After an orchestrator restart nothing is paused until librespot sends a fresh
      `playing` event, because the state starts empty.
    - When Spotify was started from the phone and no play has gone through the
      orchestrator since boot, no device is remembered and `pause_played_device` falls
      back to the bare pause, as it already does for the wake pause. Librespot has just
      reported `playing`, so the active session is the Radiobox in that case.

- 2026-11-26 (claude): unit 2 built.
  - The listen window records which sources its wake pause was issued to
    (`PausedSources { bbc, spotify }` in `conversation.rs`, written by
    `note_wake_pauses(token, …)` only while that token is current). End-of-listen
    resumes exactly those, concurrently. A superseding wake inherits what the earlier
    wake paused. With nothing recorded (living-room zone, or a window that ended first)
    the old provider-based resume runs.
  - `/listening/start` with BBC as the provider also pauses Spotify, with
    `pause_played_device`, when librespot last reported `playing` **and the window owes
    a resume**. The two pauses run concurrently. The response is the BBC shape plus
    `spotify_paused`. With Spotify as the provider nothing changed.
  - The "owes a resume" condition is claude's, forced by an existing test: after the
    auto-resume gives up on a dead session, librespot never sends `stopped`, so "last
    reported playing" stays true. Without the condition a wake would pause a Spotify
    that nothing resumes.
  - Spec `audio-duck-on-wake`: requirement text extended; scenarios "Wake while BBC and
    Spotify both play pauses and resumes both", "Wake while only BBC plays makes no
    Spotify request", "A user stop during a two-source window resumes neither".
  - Tests: `tests/audio_duck_on_wake_two_sources.rs`, four tests, each
    mutation-checked.
  - Unchanged and worth knowing: if the Spotify session moved to a phone during the
    window, the resume is the bare play, as the existing Spotify resume is, so it lands
    on the phone.

  **Open for Maz.** The setup story in this issue ("Spotify is started on `Radiobox`
  from the phone while a BBC stream plays") does not reach the state unit 2 handles.
  Librespot's `playing` event makes Spotify the provider, so a wake pauses Spotify
  only and the BBC stream keeps playing under the capture, as it does today. Unit 2
  covers the other order, which is the 11-23 incident: Spotify playing, then a BBC play
  takes the provider. Closing the gap means the wake also pausing the resolver when a
  BBC stream is playing while Spotify is the provider (the resolver's `/state` knows),
  and resuming it after. Not built: it changes the Spotify-provider wake, which the
  decision of 11-24 did not cover.

- 2026-11-27 (Maz): **decided, keep it as it is.** With Spotify as the provider and a
  BBC stream also playing, a wake pauses Spotify only and the BBC stream keeps playing
  under the capture. No code change. Written into spec `audio-duck-on-wake` (the
  `current_provider == Spotify` bullet).

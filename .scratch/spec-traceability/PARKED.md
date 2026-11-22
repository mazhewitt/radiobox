# Parked: minor out-trades Claude could not decide

Minor spec-vs-code differences where neither side could be shown to be the
intended one. Per Maz (2026-11-22) these are parked: nothing changes and Maz is
not asked. Each stays unlinked in the ledger, so it shows up again if someone
later writes a test for it or edits the scenario.

Anything here can be settled in one line by whoever knows the intent. Rules for
what counts as minor and as unsure: `01-out-trade-adjudication.md`.

## live-radio

- `live-radio/restart-the-programme-after-recent-tune-in-succeeds` (pilot,
  2026-11-22). The spec says the restart confirmation is spoken in parallel
  with the stream restart, with no perceptible gap. The code speaks it after
  the restart completes (`crates/radiobox-orchestrator/src/skills/playback_control/restart.rs:60`);
  only "back to live" and relative seeks use `tokio::join!` to speak in
  parallel. The rewind-shim design
  (`openspec/changes/archive/2026-05-20-live-radio-rewind-via-manifest-shim/design.md:157`)
  wanted parallel speech for restart too; no decision drops it. Lean: accept
  the code, since the phrase needs the programme title from the schedule
  lookup first. The wording clause of the same scenario was corrected
  (commit `46402ad4`).

## playback (run 1, 2026-11-22)

- **Volume scale: voice and MCP use different mappings** (8 scenarios, one
  question). Voice "volume N" sends `level * 10` and steps ±10
  (`crates/radiobox-orchestrator/src/skills/playback_control/volume.rs:30`,
  `:117`), which is what the spec says. The MCP path sends `28 + 8 * (N - 1)`
  and steps ±8 (`http/playback/mod.rs:74`, `:342`) since `d410b231`, which
  recalibrated only that path for the Apple USB-C dongle. The dongle was
  removed in `2026-06-11-pipewire-airplay-zones`. Neither mapping has a
  decision behind it for the current hardware; it needs a listen on the
  kitchen rig. This is the same question as
  `.scratch/volume-set-perceptual-feel/01-check-linear-mapping.md`, where a
  comment now records the divergence. Whichever mapping wins, the two paths
  disagreeing is a defect. Scenarios:
  `volume-up-while-current-provider-is-spotify-delegates-to-resolver-host-mixer`,
  `volume-up-while-current-provider-is-bbc-delegates-to-resolver-host-mixer`,
  `volume-down-while-current-provider-is-bbc-delegates-to-resolver-host-mixer`,
  `two-rapid-louder-commands-step-host-master-twice`,
  `set-volume-7-while-playing-bbc-lands-at-host-master-70`,
  `set-volume-5-while-playing-spotify-lands-at-host-master-50`,
  `set-volume-0-lands-at-host-master-0-effective-mute`,
  `voice-utterance-set-volume-7-routes-via-regex-fast-path`.
  The adjudicator called four of these spec-wrong; the refuter showed the
  dongle premise had gone, so none was corrected.
- `playback/now-playing-reads-resolver-state-when-current-provider-is-bbc`.
  The spec (and `mcp-tool-surface`) name the timing fields `position_s` and
  `duration_s`; the MCP `now_playing` response has `media_time` and `duration`
  (`crates/radiobox-orchestrator/src/http/status.rs:106`). The change that
  introduced the names left the rename as an open question. No in-tree
  consumer reads `media_time`. Lean: the spec is right; rename on the MCP
  surface.
- `playback/spotify-connect-device-disappears-during-pause`. The spec's
  `error.kind` is `spotify_no_device`; the shipped diagnostic is
  `spotify_device_not_found`. Neither name has a decision behind it. Lean: the
  shipped name.
- `playback/seek-relative-with-delta-s-0-returns-the-missing-amount-refusal`.
  The spec wants "rewind how much?" / "forward how much?" by verb; the code
  always says "by how much?" because no path carries the verb
  (`skills/playback_control/seek.rs:52`). Lean: the spec's own fallback
  ("by how much?") is the whole behaviour.

## speech-understanding (run 1, 2026-11-22)

- `speech-understanding/fast-path-emits-asr-regex-match-no-intent` and
  `speech-understanding/fallback-path-emits-asr-regex-match-intent`. Both
  expect a `voice.regex_match` span. Nothing emits it: it disappeared in the
  skills-router rewire (`f1fbf6cc`) with no decision recorded, and later
  deltas only copied the text forward. `orch.recv` now carries `route_path`
  and `via`. Lean: drop the span from the spec (also named in
  `latency-observability`) and point at `orch.recv`. Check nothing in the
  dashboards or the turn audit reads `voice.regex_match` before deciding.

## skill-routing (run 1, 2026-11-22)

- `skill-routing/bounded-near-miss-snap-is-conservative`. Not a real
  out-trade: the scenario is conditional ("WHEN a fuzzy near-miss snap is
  enabled ... MAY"), and no snap was shipped, by a recorded decision
  (`2026-06-07-voice-reliability-cold-start`, task 3.3). It describes a
  feature that does not exist. Either keep it as a guard-rail for a future
  snap or delete it.

## spotify-playback (run 2, 2026-11-22)

- `spotify-playback/orchestrator-boot-validates-the-refresh-token`. The spec
  says the client refreshes the token at boot, logs INFO on success and enters
  degraded with a WARN on a 4xx. The code does no network I/O at boot
  (`crates/radiobox-orchestrator/src/spotify/mod.rs:108`); the refresh happens
  on the first API call and the degraded WARN comes then. Design D3 and the
  2026-05-19 follow-up assumed a boot refresh; the implementation chose lazy
  refresh for a synchronous constructor, and the 2026-07 revocation work
  acknowledged that without changing it. Lean: lazy is intended; rewrite the
  scenario. A boot refresh would make a revoked token visible on `/health`
  straight after a restart, which is the argument the other way.

## Run 3 (2026-11-22)

- `provider-named-resume/live-radio-announces-station-only`. The spec says the
  live resume confirmation is "Resuming Radio 4"; the code says "Resuming BBC
  Radio 4", using the same station label as "Playing BBC Radio 4", and a test
  written with the spec asserts the BBC form. The open change
  `live-resume-where-paused` restates the "Radio 4" wording. Lean: the code;
  the spec's "Radio 4" reads as shorthand. If so, fix the wording in that
  change's delta before it is archived.
- `whatsapp-control/bridge-retries-on-5xx-with-exponential-backoff`. The
  scenario contradicts itself: delays of 1 s, 2 s, 5 s and 10 s need five
  attempts, but it also says "max 4 attempts total". The code makes 4 attempts
  with sleeps of 1 s, 2 s and 5 s (`deploy/whatsapp/patches/radiobox_inbound.go:81`),
  as task 2.6 and its test record. Design D7 relies on an ~18 s window to ride
  out an orchestrator restart, which the code's 8 s does not give. Lean: the
  18 s window was the intent, but it is close.
- `whatsapp-control/any-sender-in-the-allowlisted-group-is-authorised`. The
  spec says the activations row records `sender_jid`. WhatsApp turns write no
  activations record at all; the sender is only logged
  (`crates/radiobox-orchestrator/src/whatsapp_inbound.rs:184`). Design D3
  commits only to logging and no task built the record. Lean: logs are enough;
  drop the clause.
- `voice-timers/chime-fires-while-no-audio-is-playing`. Not an out-trade. The
  orchestrator always sends the duck request, but the resolver does nothing
  when nothing is playing (`resolver/src/volume.ts:87`), so the chime plays
  without ducking anything, as the scenario says. The matching
  `audio-duck-on-wake` scenario, which claimed the orchestrator skips the
  request, was corrected. This one needs a test, not a decision.
- `speaker-warmup/rapid-follow-up-turn-skips-warm-up`, and its requirement
  "Warm-up is skipped inside the amplifier re-arm window". The spec describes
  a configurable idle-time window, tracked from when kitchen playback last
  produced signal, inside which the warm-up is skipped. No such window exists
  in `satellite/` or `deploy/`. The satellite's wake-path warm-up starts on
  every wake (`satellite/src/wake_turn.py:80`), and the orchestrator's nudge
  before unprompted speech is skipped on the A10's reported state (already
  playing), not on elapsed time (`crates/radiobox-orchestrator/src/a10_gate.rs:112`).
  The adjudicator proposed rewriting the scenario; the prose pass could not
  confirm the replacement text against the code, so the requirement was left
  as it was. Either the window is still wanted (a small feature) or the
  requirement should describe the state-based skip that shipped.

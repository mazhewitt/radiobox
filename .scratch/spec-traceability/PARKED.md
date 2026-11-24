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
  Lanes run 3 (2026-11-23) added a ninth, in `spotify-playback`:
  `spotify-mobile-app-slider-drift-is-accepted` (an MCP `volume_up` steps 8,
  the spec says 10).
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

## Run 4 (2026-11-22): keep-alive and infrastructure

Fourteen minor out-trades. Each line gives the two readings and the adjudicator's
lean; the full question and evidence are in the chunk's `verdicts.json` under
`runs/run4-keepalive-and-infra-a/<capability>/`.

- `browser-control/search-by-query-string` (chunk-01). /search lost its wait-for-results step in b1b8247d ('phase 3 done') with no recorded reason, and the spec still says 'waits for results to load'. Was the removal deliberate (spec-wrong: drop the AND line) or accidental (defect: restore a role-based wait before the snapshot)? I lean defect, because the original implementation matched the spec and the same commit kept the spec line.
- `browser-control/service-is-healthy-but-vpn-is-disconnected` (chunk-01). Not an out-trade: with the tunnel down, gluetun's FIREWALL=on blocks the resolver's egress, so vpn.ts:62 returns detected_country null as specified. A non-null country appears only when an exit is up (e.g. a non-UK or BBC-flagged exit), which the scenario does not describe. Confirm 'not an out-trade' (no action), or reword the scenario so it says null comes from the failed probe (spec clarification)? I lean not an out-trade.
- `browser-control/status-when-no-page-is-loaded` (chunk-01). /status has never mapped a blank page to {url:null,title:null}; it has returned about:blank / '' since the scenario was written (b88dbc81), and nothing reads these fields. Fix the code to map about:blank to null (defect) or change the spec to url 'about:blank', title '' (spec-wrong)? I lean spec-wrong, since nobody has needed the null in seven months.
- `browser-control/browser-binary-metadata-is-reported` (chunk-03). Is browser.binary {path, version} on /status still wanted? Reading A (spec-wrong): vm-health-status-split (04-19) deliberately dropped it as unconsumed, and the 04-26/04-28 deltas copied a stale requirement while believing it still shipped. That would trigger a spec rewrite saying /status carries session/page/playback only. Reading B (defect): the 04-26 design explicitly planned to keep surfacing it on /status. That would trigger a minor defect to expose getBrowserStatus().binary on /status. I lean A.
- `content-resolution-service/post-pause-and-post-stop-drive-the-running-mpv` (chunk-01). Should POST /stop's response say state 'idle' (what the resolver has always returned, consistent with the following GET /state) or 'stopped' (what this scenario and the orchestrator's dry-run stub say)? No recorded decision either way; I lean 'idle' (spec-wrong: change the scenario's /stop body to idle) since it matches GET /state and nothing reads the value; 'stopped' would be a defect requiring stopPlayback to report 'stopped' before settling to idle.
- `content-resolution-service/unexpected-mpv-exit-transitions-state-to-error` (chunk-02). Should /state expose the typed error reason? Reading A, spec-wrong: the shipped {state: 'error', error: {code: n, message: 'mpv exited unexpectedly with code n'}} is the intended wire shape (written with a test in a2aeaecd, reason kept for logs only), so rewrite the scenario (and its sibling 'mpv that never starts playing is killed') to that shape. Reading B, defect: transitionTo drops errorInfo.reason (playback.ts:155), so /state should carry reason: 'playback_exited' as specified. I lean A, because no consumer reads it. A triggers a spec edit to both scenarios; B triggers a small resolver fix plus a /state error contract case.
- `latency-observability/regex-match-span-emitted-after-a-successful-asr-call` (chunk-01). voice.regex_match vanished in f1fbf6cc with no recorded decision. (a) Defect: re-emit it from SkillRouter (matched = a skill claimed, tool = skill id or 'none'); evidence: later deltas still list it. (b) Spec-wrong: drop the voice.regex_match stage and this scenario from latency-observability (together with the parked speech-understanding pair) and point at orch.recv route_path/via; evidence: the global pre-parser is gone and route_path carries the distinction. I lean (b). (a) triggers a ready-for-agent ticket; (b) triggers a spec rewrite of the stage list and this scenario. Which one?
- `latency-observability/resolve-span-emitted-on-every-resolver-call` (chunk-01). orch.resolve has only ever wrapped /play and /stop (tier1 design.md:105 says exactly that), but the scenario says every resolver call and the requirement names /resolve too. (a) Defect: add orch.resolve spans with attrs.endpoint to the /resolve/candidates and /resolve/chosen calls, which are on the on-demand latency path; evidence: tier1 task 2.4 and the requirement prose. (b) Spec-wrong: scope the scenario and stage to the /play and /stop calls, with /catalog/match covered by orch.catalog_probe; evidence: the tier1 design table, unchanged code since 50abb68b, and catalog_probe's separate stage. I lean (b). (a) triggers a ready-for-agent ticket to add spans; (b) triggers a spec edit of this scenario and the orch.resolve stage line. Which one?
- `network-isolation/root-netns-egress-is-direct-lan-after-provisioning` (chunk-01). Should deploy still stop/disable nordlynxd? Reading A (defect): the 2026-05-04 Ansible port promised to preserve provision-guest.sh's disable_nord_services and dropped it. Reading B (spec-wrong): it was a one-time slice-2 migration, like the legacy guards retired under flag 9 on 2026-09-29, and no current host runs NordVPN locally. I lean B. A means porting the teardown into a role; B means dropping the nordlynxd clauses from this requirement and the idempotency scenarios.
- `network-isolation/both-port-maps-are-declared-in-the-quadlet-source` (chunk-01). Was the Gluetun PublishPort=127.0.0.1:9222 deliberately replaced by the root socat relay (radiobox-bbc-cdp-relay)? Reading B (spec-wrong): the relay has shipped since slice 4 and the 2026-06-05 self-healing spec names it as a required unit. Reading A (defect): DESIGN.md:225 and the requirement prose still say the port-map is canonical, and no decision records the switch. I lean B. B means rewriting this scenario, the CDP-bridge requirement prose and DESIGN.md to describe the relay; A means adding the PublishPort and retiring radiobox-bbc-cdp-relay.
- `pi-deployment/producers-have-no-direct-dev-snd` (chunk-01). Under pipewire_enabled, resolver and wakeword still get AddDevice=/dev/snd (wakeword deliberately, for dev-VM hw:0,0 capture; resolver with no recorded reason) while the spec says none of the four producers do. Lean: split. Narrow the scenario to exempt a wakeword that captures a local ALSA device (spec-wrong), and treat the resolver's /dev/snd as a leftover to drop together with probe S8 (defect). Answer 'spec' to make all four drop /dev/snd under PipeWire (dev-VM capture moves to the PipeWire source), 'code' to rewrite the scenario to the current shape, or 'split' for the lean.
- `pi-deployment/verify-pi-full-proves-recovery-end-to-end` (chunk-01). verify-pi-full never asserts a voice.intent span for the ZW6 fixture turn (only resolver playing/tier2 plus a generic radiobox.span/v1 count on the Pi); the clause dates from 2026-05 and was carried forward unchanged in 8e70a51f. Lean: spec-wrong, i.e. reword to 'the fixture round trip dispatches to /listen and the resolver reaches playing'. Answer 'spec' to add a voice.intent span grep keyed to the fixture turn in ZW6 (defect), or 'code' to reword the scenario (spec-wrong).
- `pi-deployment/volume-removal-forces-re-pair` (chunk-01). Not an out-trade: after `podman volume rm` the paired-check probe hits a missing whatsmeow_device table, takes the fail-safe 'permit' path, and the bridge starts and prints a QR (main.go:1821); the 0-device decline only applies to a logged-out store that still exists. Lean: scenario holds, reclassify as covered. Answer 'agree' to drop the out-trade, or 'prod check' to verify on the dev VM that an empty volume takes the fail-safe branch.
- `pi-deployment/missing-jid-host-var-is-detected-at-deploy-time` (chunk-01). A missing radiobox_shopping_list_group_jid renders an empty JID silently (default('') in orchestrator.env.j2, orchestrator only warns), while the scenario wants deploy to fail in env_rendering; both landed in 16e444c0 and tasks 9.5/9.6 record only the runtime warn. Lean: defect (add an assert in env_rendering, giving ci_vms a JID), since a silent empty JID breaks shopping-list adds in a way you only notice when they fail. Answer 'spec' to add the assert, or 'code' to rewrite the scenario to 'renders empty, orchestrator logs a warning, add_to_shopping_list returns a validation error'.

## Run 5 (2026-11-22): the last infrastructure capabilities

Five minor out-trades; the full question and evidence are in the chunk's
`verdicts.json` under `runs/run5-infra-b/<capability>/`.

- `activations-buffer/writer-failure-does-not-break-listen` (chunk-01). Should the activations write-failure warn name the file? Reading A, defect: the scenario's 'names the file' is the intended diagnostic, and the fix adds a path field to the warn at activations.rs:127. Reading B, spec-wrong: the requirement and task 1.5 only ask for a warn log, and turn_id identifies the stem, so the scenario should say the warn carries the turn id and the io error. Both date from 0752a838 with no recorded decision. I lean A, because naming the path is a one-line fix and helps diagnose a full or read-only dir. A triggers a small code fix; B triggers a spec rewording.
- `mcp-tool-surface/now-playing-returns-canonical-state-from-resolver-state-when-provider-is-bbc` (chunk-02). Should GET /mcp/tools/now_playing return position and duration as `position_s`/`duration_s`, passing the resolver body through as the spec and resolver-owns-playback task 9.3 say, or as `media_time`/`duration` merged into the orchestrator's NowPlayingState, which the code has done since a2aeaecd and the change's proposal ('maps the body into the existing MCP envelope') supports? I lean the code. Code → rewrite the scenario to list media_time/duration/tier/tool; spec → rename the NowPlayingState fields (or forward the resolver body), a small breaking change for MCP consumers.
- `orchestrator-packaging/image-does-not-contain-a-rust-toolchain-or-node-chromium` (chunk-01). Image is >80MB because the runtime stage installs mpv + openssh-client (added for VmMpv in dea67ed8; VmMpv removed in a2aeaecd, nothing in the orchestrator spawns mpv/ssh today) plus curl (deliberate, f80eb700): are mpv/openssh-client vestigial (defect: drop them so the image shrinks toward the spec target) or kept on purpose (spec-wrong: drop the 80MB clause and list curl/mpv as allowed runtime deps)? Lean defect; answer triggers either a Containerfile cleanup or a spec edit.
- `orchestrator-packaging/upgrade-path-is-image-build-image-load-restart` (chunk-01). /health reports only orchestrator.version (constant CARGO_PKG_VERSION) and started_at, never a commit SHA/build timestamp (task 11.3 was ticked without it): is the build identifier still wanted (defect: bake the source rev into the binary and surface it in /health) or is started_at + the SHA-bearing image tag enough (spec-wrong: replace the clause with 'reports a started_at later than the restart')? Lean spec-wrong; answer triggers either a small orchestrator feature or a one-line spec edit.
- `test-harness/no-ci-workflow-is-changed-for-this-command` (chunk-01). Not an out-trade: ci.yml predates the harness change (a4ba414b), its only later edit (89854ada) is an unrelated protobuf install, and CI needs no Lima/UTM/VPN/BBC/Ollama. So should this be reclassified as holding (lean), or reworded as a standing invariant such as 'CI does not run make test-all or need VM/VPN/BBC/Ollama' (which would trigger a spec edit)?

## Lanes run 1 (2026-11-23)

Found when an honest test for the scenario was red on unchanged code.

- `wake-word-loop/persistently-unrecoverable-fault-backs-off-instead-of-thrashing`.
  The spec says that with the capture device absent the wakeword unit backs
  off after a bounded burst and settles in `failed`. It does not crash: it
  blocks in the reopen loop, `/health` turns 503 after 30 s, two failed probes
  restart it, and one cycle takes about 50 s, so `StartLimitBurst=10` in 300 s
  is never reached (`radiobox-wakeword.container.j2:11`, `:78`, `:89`;
  `satellite/src/health.py:24`). It restarts about once a minute for ever.
  Lean: accept the code. A unit that settles in `failed` needs a person to
  restart it, and the weekly XVF re-enumeration recovers on its own today.
- `live-radio/auto-swap-failure-falls-back-to-existing-watchdog-error-path`.
  The spec says a failed retry of the shim-to-master swap ends in the
  `playback_stalled_repeatedly` error. That reason is used only when the
  spawn call itself throws (`resolver/src/liveShimReopen.ts:250`). A master
  that fails after spawning ends in `error` with reason
  `playback_failed_to_start` or `playback_exited`
  (`resolver/src/spawnPlayback.ts:389`, `:235`). The state is `error` either
  way; only the reason differs.


## Lanes run 2 (2026-11-23)

Found when an honest test for the scenario was red on unchanged code.

- `content-resolution-service/mpv-that-never-starts-playing-is-killed`.
  The spec says `GET /state` then reports
  `{ "state": "error", "reason": "playback_failed_to_start", "message": "..." }`.
  The kill at 15 s and the `error` state are right, but `/state` carries no
  reason: `transitionTo` (`resolver/src/playback.ts:155`) takes
  `{ reason, message }` and stores only `error: { code: -1, message }`, and
  the message is "mpv did not start playback within 15s". (The repeated-stall
  give-up is only recognisable because its message text contains
  `playback_stalled_repeatedly`.) Nothing reads the reason today: the
  orchestrator does not look for it. Either the spec's shape is wrong, or the
  dropped `reason` is a slip; adding it to `/state` is a resolver contract
  change. Lean: fix the spec's shape unless something needs the typed reason.


## Lanes run 3 (2026-11-23)

Found when an honest test for the scenario was red on unchanged code.

- `resolver-packaging/operator-can-override-the-audio-out-knob`.
  The spec says flipping `RADIOBOX_AUDIO_OUT` between `alsa` and `null` makes
  mpv use the requested output on the next `POST /play`, and the requirement
  says the value is passed to mpv as `--ao=<value>`. `alsa` does that
  (`resolver/src/mpvArgs.ts:113`). For `null` the resolver spawns no mpv at
  all (`resolver/src/spawnPlayback.ts:314-330`: "vz/CI guests validate the
  voice pipeline without an audio device or sink") and reports `playing`
  itself. `POST /play` then answers 200 with state `error`, because the
  first-playing gate waits for a playback-time advance that never comes
  (`resolver/src/firstPlaying.ts:74-78`). So `null` mode is not usable as
  either side describes it. No host is configured with `null` today: the dev
  VM and the Pi are both `pipewire`. Lean: decide when a guest without audio
  is next needed; the cheap fix then is to let the first-playing gate pass in
  null mode and correct the spec to "no player process".
  Lanes run 6 hit the same thing from
  `content-resolution-service/dev-vm-uses-ao-null-when-configured`: that
  scenario already says "spawns no mpv process and moves straight to
  `playing`", and `GET /state` does report `playing`, but the `POST /play`
  response itself carries state `error` after the 10 s first-playing wait.

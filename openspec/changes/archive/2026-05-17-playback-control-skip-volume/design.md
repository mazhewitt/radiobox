## Context

The `playback_control` skill already recognises and parses `next`, `skip`, `louder`/`turn it up`/`volume up`, `quieter`/`turn it down`/`volume down` — [crates/radiobox-orchestrator/src/skills/playback_control.rs:42-50](../../../crates/radiobox-orchestrator/src/skills/playback_control.rs#L42-L50). The MCP wire schema [`PlaybackControlRequestAction`](../../../crates/radiobox-common/src/tool_schemas.rs#L22-L31) already enumerates `Pause | Resume | Stop | VolumeUp | VolumeDown | Next | Previous`. The voice parser ([`crates/radiobox-voice/src/tools.rs`](../../../crates/radiobox-voice/src/tools.rs)) and eval table ([`crates/radiobox-voice/src/eval.rs`](../../../crates/radiobox-voice/src/eval.rs#L373-L374)) cover all variants.

Today the dispatch path short-circuits the four new actions:

```rust
PlaybackAction::VolumeUp | VolumeDown | Next | Previous => {
    return Ok(SkillOutcome { result: json!({ "status": "unsupported", ... }), ... });
}
```

— [crates/radiobox-orchestrator/src/skills/playback_control.rs:139-158](../../../crates/radiobox-orchestrator/src/skills/playback_control.rs#L139-L158). The inline comment ("S3: ...resolver hooks for volume_up / volume_down / next / previous are a follow-up slice") explicitly flags this change as the wire-up.

For `pause`/`resume`/`stop`, the orchestrator already branches on `current_provider` ([`crates/radiobox-orchestrator/src/skills/playback_control.rs:166-180`](../../../crates/radiobox-orchestrator/src/skills/playback_control.rs#L166-L180)): BBC → resolver HTTP, Spotify → Spotify Web API. This change extends the same branching shape.

This is Phase 3 capability work. No infrastructure changes; deployment is the same `make deploy-pi` / `make deploy-utm` flow.

## Goals / Non-Goals

**Goals:**

- Voice "next" / "skip" / "previous" / "go back" → if Spotify is the current provider, skip the track; if BBC, return a graceful spoken refusal ("there's nothing to skip on the radio").
- Voice "restart the track" / "rewind to the beginning" / "start over" / "play again" → seek the active item to a sensible "start" position on whichever provider owns playback:
  - Spotify → seek the current track to position 0.
  - BBC on-demand (podcast/episode) → seek mpv to position 0.
  - BBC live radio → seek back to the start of the currently-airing programme using the BBC schedule (the HLS stream's sliding window typically holds the last few hours, so this is usually possible).
  - When the requested seek is unavailable (e.g. live rewind past the HLS buffer, or nothing playing) → graceful spoken refusal.
- Voice "louder" / "turn it up" / "quieter" / "turn it down" → step the loudness in ±10% increments on the active provider.
- Reuse the existing provider-branching pattern; do not introduce a parallel routing surface.
- Keep regex-claimed phrasing minimal — add `previous`, `previous track`, `go back` (the three already-supported `next` phrasings are sufficient).
- TTS confirmation: silent for volume (the audible change IS the confirmation); silent for skip success (the new track is the confirmation); spoken for BBC skip refusal.

**Non-Goals:**

- Absolute volume ("set volume to 40%"). Family hasn't asked; ship up/down only.
- Per-app volume control (mpv vs canned-ack vs Piper). Volume changes the active provider's perceived loudness, not a per-sink mixer.
- Skip on BBC live or BBC on-demand. BBC has no skip semantic. Refusal envelope only.
- Cross-provider queue. Out per [`.scratch/spotify-deferred-followups/README.md`](../../../.scratch/spotify-deferred-followups/README.md).
- Single-track playback (the third S4 deferred item) — search-side concern, separate change.

## Decisions

### D1: Volume routing is provider-aware, mirroring pause/resume

> **SUPERSEDED by D9 (2026-05-17).** Provider-aware volume shipped and reached UTM e2e validation, but family-mental-model testing on the Pi showed the provider split breaks the "kitchen volume is one knob" expectation. The text below is retained for historical context. See §D9 for the replacement decision and the lab data behind it.

**Decision:** Volume routes by `current_provider`:

- `Provider::Spotify` → `PUT /v1/me/player/volume?volume_percent=N` on the named Connect device. Read current → clamp `current ± 10` to `[0, 100]` → write.
- `Provider::Bbc` → host ALSA mixer on the Pi via a new resolver endpoint `POST /volume/host` taking `{ "delta_percent": ±10 }`. The resolver adjusts the host `Master` (or configured) mixer via `amixer`. mpv's per-instance volume property is left untouched (it's the ducking knob, not the user-loudness knob).

**Alternatives considered:**

- **Always host-side ALSA.** Pro: one path, no Spotify call. Con: the Spotify mobile app displays its own per-device volume; adjusting host ALSA leaves the Spotify app's slider stale, and users tap the slider expecting it to match. Worse: librespot Connect typically obeys the Connect-device volume curve, so host ALSA + librespot interacts unpredictably.
- **Always Spotify volume.** Doesn't apply to BBC playback. Rejected.
- **Mpv property volume for BBC.** Only affects mpv stream — canned acks (aplay) and Piper TTS would diverge. Rejected.

Provider-aware is the parity choice with pause/resume — same `current_provider` switch, same shape. Cost: one new resolver endpoint.

**Step size:** ±10% per voice command. Bounded `[0, 100]`. Hard-coded constant; not user-configurable in this slice.

### D2: BBC skip returns a graceful refusal envelope, not an error HTTP

**Decision:** When `current_provider == Bbc` and action is `Next` or `Previous`, the orchestrator skips both the resolver call and the Spotify call, and returns an MCP envelope:

```json
{
  "ok": true,
  "tool": "playback_control",
  "result": {
    "action": "next",
    "status": "not_supported_for_provider",
    "provider": "bbc"
  },
  "error": null,
  "confirmation": { "text": "there's nothing to skip on the radio", "spoken": true }
}
```

`ok: true` because the orchestrator successfully *handled* the request — the refusal is the correct response, not a failure. A spoken phrase fires so the user knows the system heard them. Tone is conversational, not apologetic.

**Alternatives considered:**

- `ok: false` with `error.kind: "not_supported"`. Reads as a system failure in logs and the activations buffer. Rejected — the system didn't fail; the medium doesn't support the action.
- Silent (no TTS). User can't distinguish "heard but can't" from "didn't hear". Rejected.

### D3: Skip success is silent; skip failure speaks the error

**Decision:** Spotify skip success → no TTS. The next track starting *is* the confirmation. Spotify skip failure (network error, no active session, Connect device gone) → spoken error envelope reusing the existing pause/resume failure phrasing pattern.

**Why:** The S4 latency win (canned-confirm short-circuit, per `project_followup_canned_confirm_shortcircuit`) showed that overlapping a TTS confirmation with new playback audibly garbles the experience. Skip success is precisely that case — TTS would land while the new track is already playing.

### D4: Volume success is silent; volume at clamp emits a quiet ack

**Decision:** Volume success → no TTS. Volume command issued while already at `0` or `100` and the requested delta would push past the bound → silent (no audible change == no confirmation either) **or** a soft "already at the limit" TTS (open question Q1).

Default for this slice: silent at clamp too. The audible loudness change is the contract; absence of change is its own signal. Adding TTS only at clamp creates an irregular surface ("why did it speak this one time?").

### D5: Resolver `POST /volume/host` is new

**Decision:** Add `POST /volume/host` to the resolver. Body: `{ "delta_percent": ±10 }`. Implementation: shell out to `amixer -D <device> sset Master <delta>%[+|-]` on the host. Resolver runs in a Podman container with `--privileged` (or specific device passthrough) to access ALSA control.

**Why resolver and not orchestrator:** The resolver already owns mpv volume (ducking/restore) and runs on the same host as the audio sink. The orchestrator stays provider-neutral and routes by `current_provider`. Symmetry with the existing `/duck` → `/restore` axis on the resolver.

**Alternative:** Orchestrator shells out directly. Rejected — would split audio control across two services and require orchestrator to know about ALSA device names.

**Open question:** Does the resolver container already have `amixer` and ALSA control-group access? Verify during implementation (Task T2.1). If not, the resolver image gets `alsa-utils` added and the Quadlet adds device passthrough.

### D6: No new MCP tool — extend `playback_control`

**Decision:** Keep volume and skip on the existing `playback_control` tool via the existing `action` enum. The MCP schema already has `VolumeUp | VolumeDown | Next | Previous`; nothing new on the wire.

**Alternative considered:** Separate `set_volume` MCP tool (mentioned in the proposal as an option). Rejected on second look because: same tool, same `current_provider` branch, no separate schema gives us anything; the proposal's hedge resolves to "extend".

The proposal's promise of a `set_volume` tool with `{ direction, absolute }` is retracted in favour of D6. Specs reflect this.

### D7: Add `previous` regex claims; keep `next`/`skip` as-is

**Decision:** Add regex `^(?:previous|previous track|go back)$` mapping to `PlaybackAction::Previous`. The existing `^(?:next|skip)$` is sufficient for next; not adding `next track`/`skip track` until family usage demands them (per `feedback_picker_corpus_actual_family_phrasings`).

### D8: `restart` is a single action that routes by provider and content kind

**Decision:** Introduce a new `PlaybackAction::Restart` variant (and matching `PlaybackControlRequestAction::Restart` on the MCP wire). Regex claim: `^(?:restart(?: (?:the )?(?:track|episode|programme))?|rewind to the (?:beginning|start)|start over|play (?:it )?again)$` — covers bare `restart`, `restart [the] {track|episode|programme}`, `rewind to the beginning/start`, `start over`, `play [it] again`. Routing:

- `current_provider == Spotify` → `PUT /v1/me/player/seek?position_ms=0&device_id=<resolved_id>`. Same active context, position 0.
- `current_provider == Bbc` AND resolver `getState().kind == on_demand` (episode/podcast, finite duration) → resolver `POST /seek` with body `{ "position_s": 0 }`. The resolver issues mpv IPC `seek 0 absolute`. This new resolver endpoint goes through `playbackSerial` for the same reason `/pause` does.
- `current_provider == Bbc` AND resolver state is `live_radio` → schedule-aware rewind:
  1. Orchestrator calls a BBC schedule lookup (Tier 2) for the active station to find the currently-airing programme's `start_time` (UTC).
  2. Orchestrator computes `delta_s = floor(now_utc - programme_start_time)` (seconds since the programme started).
  3. Orchestrator POSTs `{ "position_s": delta_s, "mode": "relative_back_from_live" }` to the resolver's `/seek` endpoint. The resolver issues mpv `seek -<delta_s> relative` on the live HLS stream, which moves the player backwards within the HLS sliding window.
  4. If the resolver's mpv reports that the seek target is outside the buffered window (mpv prints `Failed to seek` or the resulting position is unchanged), the resolver returns `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <N> } }` and the orchestrator surfaces a spoken "can't rewind that far on live radio".
  5. If the schedule lookup itself fails (Tier 2 unavailable or no current programme), the orchestrator returns a graceful refusal: "couldn't find the start of this programme".
- Resolver state `idle`/`stopped` (nothing playing) → graceful refusal, spoken "nothing's playing to restart".

**Why one action, not two:** "Restart" is the user's mental model. Whether it's seek-0 on mpv or seek-0 on Spotify is an implementation detail. Forcing the user to disambiguate ("restart this radio thing" vs "restart this song") is the wrong shape.

**Why a new resolver endpoint and not extending `/seek` we don't have:** The resolver has no general seek surface today. We could add a general `POST /seek` taking `{ position_s, mode: "absolute"|"relative" }`. For this slice the body is fixed to absolute-0 — but the endpoint name and shape SHOULD be general (`/seek` with `{ position_s }`) so future "skip forward 30s" requests don't need a third endpoint. The spec defines `POST /seek` with `position_s: 0` mandated for the restart action; the resolver implementation accepts any non-negative integer.

**Alternatives considered:**

- **Spotify-only restart, BBC refuses.** Rejected — restarting a podcast you're 5 minutes into is a common kitchen request, and BBC live rewind is a well-known BBC Sounds feature the family will expect.
- **Top-of-hour heuristic instead of schedule lookup for live rewind.** Cheaper (no Tier 2 call) but wrong whenever a programme doesn't start on the hour (most magazine shows: 06:00, 09:00 are correct; "Sounds of the 60s" 06:00–08:00 is fine; mid-hour starts like "PM" at 17:00 — actually all major slots are on the hour, but documentary strands and live events break this). Rejected — the right answer is the schedule.
- **Reuse `previous` to mean "restart from current".** Confusing — `previous` on the Spotify mobile app means "go to previous track" when you're past the first few seconds, and "restart current track" when you're in the first few seconds. Replicating that ambiguity in voice is worse than a clean separate verb.
- **Persist the live-rewind offset and reapply on reconnect.** Stretch — if the resolver respawns mpv mid-rewind (watchdog), the rewind is lost. Accepted as a limitation for this slice; family can re-issue "restart" if it happens.

**Schedule lookup source:** The BBC `/schedules/{station}/{date}.json` endpoint (Tier 2, VPN-gated). Existing live-radio playback already runs on Tier 2 metadata, so the schedule path is reachable from the same code surface. Cache the response for ~30 seconds so repeated "restart" within one programme doesn't re-fetch.

**Buffer-window observation:** BBC HLS live streams typically expose ~2–4 hours of segments. A 60-minute programme started 50 minutes ago is well within buffer; a 60-minute programme started 3h59m ago is at the edge. The resolver-side check (mpv reports actual post-seek position) is the source of truth — do not pre-compute "is this in buffer" on the orchestrator side, just attempt and handle the resolver's error.

### D9: Volume always routes through host ALSA; per-source baselines pinned (supersedes D1)

**Decision:** `volume_up` and `volume_down` route to resolver `POST /volume/host` for **both** providers. The orchestrator does not branch on `current_provider` for volume. Per-source loudness baselines are pinned in deployment config (Ansible host_vars), calibrated so the three audio sources sit within ~2 dB of each other at the same host ALSA Master setting.

**Pinned baselines** (set in [deploy/ansible/inventory/host_vars/radiobox-pi.yml](../../../deploy/ansible/inventory/host_vars/radiobox-pi.yml) — Pi-only override, group_vars/all.yml stays at 75 for UTM/dev):

- `librespot_initial_volume: "100"` — librespot's Connect protocol attenuates downstream of Spotify normalization, so anything less than 100 stacks attenuation on top of the -14 LUFS normalization target and leaves Spotify perceptually quieter than BBC.
- mpv (BBC playback) — no override; uses mpv default volume = 100. mpv's per-instance `volume` property remains reserved for ducking (`/duck` / `/restore`).
- Piper TTS — no override; native synth amplitude.
- Canned acks (wake-word boop, timer alarm) — no override; native WAV amplitude.

The hardware chain (A10 MkII W amp dial position, ReSpeaker XVF3800 numids 5/6 pinned at 60 by `xvf3800_init` role) is tuned once during install and never voice-controlled.

**Rationale:**

1. **Family mental model.** The kitchen has one perceived volume; whatever audio is coming out *of those speakers* should respond to "louder" the same way regardless of source. The provider-aware D1 model violated this — switching from Spotify (at, say, 80% Connect volume) to BBC felt like the volume jumped because the host ALSA Master was unchanged while the source-side attenuator (librespot's internal volume) was bypassed.
2. **No clipping risk at librespot=100.** Spotify's `--enable-volume-normalisation` (already on, basic method, -14 LUFS target) limits PCM peaks to ≤ -1 dBFS for normalized tracks. librespot at 100 is pass-through, not amplification, so the DAC sees a sub-clip signal. Hot-mastered tracks (e.g., The Killers at ~-7 LUFS native) are attenuated by normalization to the same target; nothing reaches the DAC at full scale.
3. **Drift is acceptable.** If a family member nudges the Spotify mobile-app slider down during a session, librespot's Connect-internal volume drops via the Connect protocol — and the orchestrator does NOT fight back (no periodic reset, no override on each command). Recovery is via voice "louder", which raises the host ALSA Master (everything in the room gets louder, including any next-played BBC content) without arguing with the Connect protocol. The cost is one occasional "louder" command after a stray mobile-app interaction; the alternative (orchestrator periodically writing librespot's volume back to 100) makes the device feel like it's overriding the user's mobile app, which is the opposite of the desired behavior.
4. **No read-modify-write race.** Because host ALSA volume is a relative delta to amixer (it shells out with `+10%` / `-10%`, not "set to N"), two concurrent voice "louder" commands produce two distinct +10 steps against the live mixer state — there's no race against a stale baseline read. The D1-era serialization mutex on the Spotify volume path is deleted; the resolver's per-endpoint axum handler serialization is sufficient.

**Lab calibration data (2026-05-17, dBA slow integration, 50 cm meter distance, kitchen ReSpeaker → A10):**

| Source | Reading | vs Radio 4 anchor | Verdict |
|---|---|---|---|
| Radio 4 speech | 70 dB | 0 (anchor) | mpv default — keep |
| Spotify (Killers) chorus @ librespot 100 | 72 dB | +2 | within tolerance — pin librespot 100 |
| User's voice in the kitchen | 71 dB | +1 | confirms anchor — speech should "feel like a person in the room" |
| Piper TTS | 74 dB | +4 | slightly hot but appropriate for system speech — leave |
| Timer alarm | 71 dB | +1 | matches content level — leave |
| Wake ack boop | 80 dB | +10 | bright transient, intentional attention cue — leave |

(Lab readings are 50 cm from speaker; kitchen listening position is ~1 m, ~6 dB lower in absolute SPL, but relative deltas hold.)

**Alternatives considered and rejected:**

- **Keep D1 (provider-aware).** Breaks family mental model. Confirmed in lab — switching providers shifts perceived loudness even when no volume command was issued.
- **Trade digital headroom for analog gain** (lower BBC/Piper baselines via `mpv --volume=30`, lower Piper via sox gain, then crank A10 dial +10 dB to compensate). Considered when an earlier measurement showed Spotify capped at ~58 dB. Once librespot was unpinned from 75 → 100 and re-measured at 72 dB, the gap closed and this option became unnecessary.
- **Software amplification on the Spotify path** (ALSA softvol with gain > 100%). Risk of clipping on hot masters; Spotify's normalization caps peaks at -1 dBFS leaving only 1 dB of safe headroom. Not worth the risk for ≤ 1 dB of usable gain.
- **Orchestrator periodically resets librespot to 100.** Fights the Connect protocol; mobile-app users feel the device is arguing with them. Rejected — accept drift, recover via voice.

**Out-of-scope follow-up:** Re-measure SPL in the actual kitchen (not lab @ 50 cm) once the changes deploy, to confirm no source falls out of the ±10 dB band at the family's normal listening position. Filed as the validation step in tasks §12.

## Risks / Trade-offs

- **[Spotify volume read-then-write race]** Two near-simultaneous "louder" commands could both read the same baseline and only step once. → Mitigation: cap concurrent volume calls per-skill via a tokio mutex; serialise per `current_provider`. Failure mode is benign (one step instead of two), accepted.
- **[Resolver `amixer` access in container]** Container may not have ALSA control access. → Mitigation: verify in Task T2.1 before wiring; if missing, add `alsa-utils` + device passthrough in the resolver Quadlet (`deploy/ansible/roles/radiobox-resolver/`).
- **[Provider switch mid-volume]** User says "play Spotify X" then immediately "louder" before `current_provider` flips. The volume goes to BBC ALSA but Spotify is now playing. → Mitigation: accepted as edge case; family will retry. The opposite direction (Spotify → BBC handover) is also rare because BBC switch requires a separate utterance.
- **[Spotify session not active when skip arrives]** `current_provider == Spotify` but the Connect session went idle. Spotify Web API returns 404/204. → Mitigation: reuse the existing pause-when-idle error envelope ([`crates/radiobox-orchestrator/src/skills/playback_control.rs` dispatch_spotify_playback path](../../../crates/radiobox-orchestrator/src/skills/playback_control.rs)).
- **[Volume divergence from Spotify mobile app]** Even with provider-aware Spotify volume, the device may show a different slider position if librespot's reported volume drifts from the Web API's stored value. → Accepted; the slider eventually re-syncs when the user touches it.
- **[ASR mishearing of "next" as "text" or "best"]** Family-confirmed phrasing already includes `skip` as a hedge. → Monitor activations after deploy; add fast-path regex variants only if real mishearings appear.

## Migration Plan

This is a feature extension, not a migration. No data shape changes. Deploy order:

1. Resolver change (add `/volume/host` endpoint, ensure `amixer` access) → ship resolver image.
2. Orchestrator change (wire skip + volume dispatch paths, add `previous` regex) → ship orchestrator image.
3. Verify on UTM (`make deploy-utm`), then on Pi (`make deploy-pi`).

Rollback: revert the orchestrator image; the resolver `/volume/host` endpoint becomes unused but harmless. No schema migration to undo.

## Open Questions

- **Q1 (D4):** Silent at clamp, or a soft "already at the limit" TTS? **Resolved**: shipped silent. The audible-loudness-change-is-the-confirmation contract extends cleanly to no-change-at-clamp. Revisit if family use surfaces confusion.
- **Q2 (D5):** Does the resolver container have `amixer` + ALSA control today? **Resolved**: no, didn't. Added `alsa-utils` to `resolver/Containerfile`; resolver runs as root in rootful Podman (Quadlet/systemd) so `/dev/snd` + `IPC=host` is sufficient. The non-root-user attempt was reverted after the BBC storage-state mount (root-owned, 0640) became unreadable to UID 1000.
- **Q3 (D1):** Should volume step size be 10% or 15%? **Resolved**: shipped 10%. On UTM, amixer's relative step quantizes to its dB scale (0→9→19% rather than 0→10→20%); the family will perceive it as "one step louder", not a precise percentage. Tune if needed.

## Decisions deferred post-implementation

- **BBC live `restart` requires deeper mpv buffer** (surfaced during e2e task 9.3). The schedule lookup + delta computation + relative seek all work; mpv just refuses the seek because `demuxer-cache-time` defaults to ~30-60s. Filed at [`.scratch/live-restart-mpv-buffer-shallow/`](../../../.scratch/live-restart-mpv-buffer-shallow/README.md). The system gracefully refuses with the correct "can't rewind that far on live radio" spoken phrase, so behavior is safe — just not yet useful for the family.
- **MCP POST → `SpotifyError::NoActiveSession` returns HTTP 502** (dual-consumer divergence): the voice path returns a spoken-refusal envelope; the MCP path returns `AppError::PlaybackFailed` → HTTP 502. The MCP surface is rarely called by anything other than tests; accepting the divergence rather than re-shaping `dispatch_*_mcp` to mirror the voice envelope.

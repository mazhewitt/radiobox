# Verify playback-control-skip-volume on the Pi

Status: ready-for-human
Reported: 2026-05-17
Reporter: mazda (deferred from `playback-control-skip-volume` task 9.8 — user lacked Pi access at archive time)
Risk: Low — UTM e2e covered the same code paths; Pi-specific differences are confined to ALSA device routing (`plug_XVF3800` vs UTM's `default`)

## What

The `playback-control-skip-volume` change archived 2026-05-17 with UTM e2e (task 9.6, 9.7) passing and Spotify-on-UTM tests covered by wiremock. Pi deploy was the explicit task 9.8 and remains undone. This issue tracks the Pi run + sign-off.

## Pre-checks

- `deploy/ansible/inventory/host_vars/radiobox-pi.yml` already sets `resolver_alsa_device: "plug_XVF3800"` (landed in this change). Without this the `amixer` shell-out would target HDMI, not the C50 USB sink.
- The resolver Containerfile runs as root in-container (rootful Podman + AddDevice=/dev/snd is sufficient for amixer; the non-root attempt was reverted because BBC storage-state is root-owned 0640).
- `amixer sset Master <n>%[+|-] unmute` is now the host-volume command — `unmute` is load-bearing because dropping past 0% toggles the channel switch off otherwise (UTM repro fixed in commit ea9e4bb).
- `should_unpause_after: true` on every "modify what's playing" action (skip / restart / volume_up / volume_down on both providers, plus refusal envelopes). Without this, `/listening/start` pauses the provider and nothing resumes (UTM repro on Spotify volume fixed in commit d62f502).

## Steps

1. `make deploy-pi` from a clean tree. Expect the resolver and orchestrator images to rebuild with the latest SHA tags.
2. `make verify-pi` — should report all services healthy + Pi-specific audio-loop verification checks pass (arecord device listed, audio GID present in wakeword container, piper /speak 2xx, no dmix slave errors in piper journal).
3. **Voice e2e against the kitchen mic** (not via `/say` — go through real wake → ASR → dispatch so `/listening/start` actually pauses the provider):
   - "hey jarvis, play radio 4" → audible BBC live audio from C50.
   - "hey jarvis, quieter" → audible volume drop; `sudo amixer -D plug_XVF3800 sget Master` shows `[on]` (NOT `[off]`).
   - "hey jarvis, louder" → audible volume rise.
   - Walk volume down past 0% with repeated "quieter", then "louder" — confirm playback comes back audibly (proves the unmute fix on the Pi C50 mixer).
   - "hey jarvis, skip" → spoken "there's nothing to skip on the radio" AND BBC radio resumes audibly (proves `should_unpause_after: true` on the refusal envelope).
   - "hey jarvis, restart the programme" → either spoken "going back to the start of <programme>" with audible rewind, OR (most likely on the Pi too) spoken "can't rewind that far on live radio" because of [`.scratch/live-restart-mpv-buffer-shallow/`](../live-restart-mpv-buffer-shallow/README.md). Either outcome is acceptable for this verification; if rewind succeeds, even better.
4. **Voice e2e against Spotify on the Pi** (the kitchen account, librespot Connect receiver running):
   - "hey jarvis, play Coldplay on Spotify" → audible Spotify playback from C50.
   - "hey jarvis, louder" → audible volume rise on Spotify Connect. Confirm Spotify mobile app shows the new device volume (proves the read-modify-write went to Spotify, not to host ALSA).
   - "hey jarvis, louder" → cascades up by ~10% (proves the mutex preserves cascade ordering on real hardware).
   - "hey jarvis, next" → next track plays audibly (proves `should_unpause_after: true` on Spotify skip).
   - "hey jarvis, restart the track" → current track restarts from 0 (proves restart_track + resume).

## Pass/fail criteria

- All voice commands speak the expected confirmation (where applicable) and audibly do the right thing.
- After each "louder"/"quieter" past the 0%/100% boundary, playback remains audible (not muted).
- No occurrences of `[off]` in `amixer sget Master` output after any volume command.
- No silent stalls after any voice command — pre-listening pause is always followed by an audible resume.

## If something fails

- Capture `sudo journalctl -u radiobox-orchestrator -n 100`, `sudo journalctl -u radiobox-resolver -n 100`, and `sudo amixer -D plug_XVF3800 sget Master` output, then file a follow-up scratch issue with the symptom and the captured state.
- If the failure is Pi-specific (works on UTM, doesn't on Pi), the most likely suspects in order are: `RADIOBOX_ALSA_DEVICE` env not picked up by the resolver container; `amixer -D plug_XVF3800` lacking permission inside the container; mpv launch args missing the `--audio-device` override that points at C50.

## Related

- Archived change: `openspec/changes/archive/2026-05-17-playback-control-skip-volume/`
- Follow-up: [`.scratch/live-restart-mpv-buffer-shallow/`](../live-restart-mpv-buffer-shallow/README.md)

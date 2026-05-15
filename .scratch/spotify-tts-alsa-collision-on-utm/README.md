# TTS-during-Spotify-playback ALSA collision on UTM (intermittent)

Status: ready-for-agent
Reported: 2026-05-15
Reporter: mazda (parked as 13.6 at the close of `openspec/changes/add-spotify-playback`)

## What

UTM, 2026-05-15: voice "what's playing on spotify" — the orchestrator returned the correct `now_playing` envelope (state=playing, title, artist, source=spotify), but the spoken confirmation failed in piper with:

```
aplay: Device or resource busy
```

librespot was holding the ALSA `default` device exclusively at that moment. The Pi is unaffected because both containers share `plug_C50` via dmix (memory `project_alsa_dmix_ipc_namespace`) — dmix lets multiple clients share one hardware sink. UTM doesn't have an equivalent shared device configured in `laptop_vms.yml`; both piper and librespot point at `default` and whichever opens it first locks the other out.

## Two fix options (per memory `project_followup_followup_collision`)

### A. Configure a dmix-wrapped device for both piper and librespot on UTM

Edit `deploy/ansible/inventory/group_vars/laptop_vms.yml`:

- Define a baked ALSA alias (mirror the Pi's `plug_C50` shape) that wraps a dmix slave over UTM's audio output.
- Set `librespot_alsa_device` and the piper output device to the same alias.
- Verify both containers share `--ipc=host` (already true per the librespot Quadlet; piper too — sanity check).
- This is the architecturally clean fix: dmix mixes the TTS over the music, matching Pi behaviour.

### B. Suppress TTS when `current_provider == Spotify && state == playing`

The simpler product-level fix:

- In the `now_playing` Spotify branch, set the `tts` field to `null` when state is `playing`.
- Rationale: the song itself is the answer to "what's playing"; speaking over the song is poor UX even if the audio mix were perfect.
- Doesn't fix the underlying ALSA collision for any *other* TTS that happens to fire during playback (errors, etc.). But on the kitchen path, TTS-during-playback is rare outside `now_playing`.

### Recommendation

Ship B (one-line guard in `skills/now_playing.rs`) as a robust product behaviour regardless. A is a separate UTM-parity workstream and may not be worth the inventory churn if B drops the collision rate to near zero.

## Why this isn't urgent

- Pi (the production target) is unaffected — dmix works there.
- UTM is the dev mirror. The collision is intermittent and only affects this one voice flow.
- The `now_playing` envelope itself returns correctly; only the spoken confirmation drops.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/now_playing.rs` — Spotify branch, where the TTS field is populated.
- `deploy/ansible/inventory/group_vars/laptop_vms.yml` — UTM-specific ALSA device config.
- Related memory: `project_alsa_dmix_ipc_namespace` (why Pi works), `project_pi_audio_three_sinks` (the three independent ALSA knobs).

## Pre-flight checklist

For option B (recommended first):

- [ ] Find the Spotify branch in `skills/now_playing.rs`.
- [ ] When `state == playing`, set the spoken TTS to None (keep the structured envelope as-is).
- [ ] Add a test that asserts `tts.is_none()` on the playing-Spotify branch and `tts.is_some()` on the idle branch.
- [ ] Verify on UTM end-to-end.

For option A (parity work, do later if needed):

- [ ] Audit current UTM ALSA config in `laptop_vms.yml`.
- [ ] Bake a dmix alias.
- [ ] Repoint piper and librespot at the alias.
- [ ] Verify TTS plays over librespot output without `EBUSY`.

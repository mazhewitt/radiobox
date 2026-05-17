# Wire ReSpeaker XVF3800 when it arrives

Status: done — promoted to `openspec/changes/wire-xvf3800-mic/` and deployed
to the kitchen Pi 2026-05-17. Wake fires through `plug_XVF3800` at high
confidence; piper/canned/mpv/chime all route via the XVF3800's 3.5 mm
jack into the A10 MkII W. C50 still attached as rollback (card 2 in
`/proc/asound/cards`); a follow-up change will decommission it.

The `02-48khz-output-for-spotify.md` follow-up stays open separately —
deferred until librespot lands on the Pi.

## Goal

Swap the Pi's audio device from the Jabra Chat 50 (current) to the
ReSpeaker XMOS XVF3800 4-mic array (ordered with case, 2026-05-12).
The XVF3800 is a strict upgrade: 4-mic 360° far-field (5 m vs C50's
~2 m), DNN-based noise suppression, beamforming + DoA, and a tunable
AEC with configurable system delay (`xvf_host AUDIO_MGR_SYS_DELAY`) —
the C50's AEC is fixed-tuned for conference-table use.

## Wiring steps

### 1. ALSA aliases

Add `plug_XVF3800` / `dmix_XVF3800` / `plug_XVF3800_play` /
`plug_XVF3800_chime` aliases to `satellite/etc/asound.conf`, mirroring
the existing `plug_C50` block. The XVF3800 exposes USB Audio Class 2.0
at 16 kHz / 32-bit, 2-channel (processed) by default — sufficient for
the wake loop. Consider the **6-channel firmware variant** (2 processed
+ 4 raw mics) if we ever want OpenWakeWord on the raw mics for better
recall.

### 2. Pi host_vars

In `deploy/ansible/inventory/host_vars/radiobox-pi.yml`, switch the
four device knobs:

```yaml
wake_capture_device: "plug_XVF3800"
wake_ack_device: "plug_XVF3800"            # post-capture canned ack
piper_output_device: "plug_XVF3800"        # Piper TTS
wake_chime_device: "plug_XVF3800_chime"    # timer chime
resolver_playback_device: "plug_XVF3800"   # mpv radio stream
```

The XVF3800 has a 3.5 mm aux output and a JST connector for amplified
speakers. Decide whether to drive its built-in speaker output OR pipe
through to an external amp — either works for AEC reference (the
XVF3800 sees both its own output and any I2S reference). Driving
through its own output is simpler.

### 3. AEC tuning

After install, run `xvf_host` over USB or I2C to tune:

- `AUDIO_MGR_REF_GAIN` — match the reference signal level to the
  playback signal hitting the speaker
- `AUDIO_MGR_SYS_DELAY` — compensate for the host playback latency
  (mpv buffer + ALSA latency, typically 50-200 ms). Adjust until
  music-on radio-bleed disappears from captured WAVs.
- `PP_DTSENSITIVE` — echo-suppression sensitivity. Increase if music
  bleeds through; decrease if the user's voice gets clipped.

Measure with the existing debug technique:

```bash
# pull a recent dispatched WAV from the Pi activations volume
ssh mazhewitt@radiobox-pi 'sudo cp /var/lib/containers/storage/volumes/radiobox-activations/_data/<turn>.wav /tmp/probe.wav && sudo chmod 644 /tmp/probe.wav'
scp mazhewitt@radiobox-pi:/tmp/probe.wav /tmp/
# transcribe locally to see what ASR sees
grpcurl -plaintext \
  -import-path crates/radiobox-asr-server/proto -proto asr.proto \
  -d "{\"audio_wav\":\"$(base64 < /tmp/probe.wav)\"}" \
  127.0.0.1:8645 radiobox.asr.v1.Asr/Transcribe
```

### 4. Re-enable preroll-rescue during playback

`RADIOBOX_WAKE_HARDWARE_AEC=true` is already set on the Pi (kept that
way for the C50). The XVF3800 keeps this true — same gate, better AEC.

### 5. Confirm `wake-word-loop` spec's AEC requirement

The `wake-word-loop` capability has an "AEC reference stream includes
post-duck playback level" requirement. Verify on XVF3800:

- Play radio at full volume
- Say "hey jarvis stop"
- Dispatched WAV should transcribe to "hey jarvis stop" with **no**
  radio content (currently the C50 gets close but isn't perfect at
  high volumes — UTM evidence pre-Pi-validation)
- If clean: close `.scratch/preroll-radio-bleed-needs-aec/`
- If not: tune `AUDIO_MGR_SYS_DELAY` and re-measure

### 6. Test scenario sweep

Re-run unified-barge-in's Group 8.2–8.6 with the XVF3800 in place.
The 5 m far-field claim means we should also test:

- Speak from across the room (~3-4 m). Wake detection should still
  fire reliably (it works on C50 at ~1-2 m today).
- Speak with TV/music in the background. The DNN noise suppression
  should help.

## Related

- `openspec/specs/wake-word-loop/spec.md` — the AEC reference
  requirement that this hardware satisfies
- `.scratch/preroll-radio-bleed-needs-aec/` — closeable once XVF3800
  validates
- `.scratch/wake-loop-four-dispatch-paths-refactor/` — the
  simplification that unlocks once AEC is reliable
- ReSpeaker XVF3800 wiki: https://wiki.seeedstudio.com/respeaker_xvf3800_introduction/
- Host-control tool: https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY

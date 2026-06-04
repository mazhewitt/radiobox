## MODIFIED Requirements

### Requirement: Fan-out to dongle and XVF3800 with mono downmix and per-branch rate conversion

The `radiobox-audio-tee` daemon SHALL deliver every sample frame received from `plug_tee` to both physical outputs simultaneously, as dual-mono after an internal stereo-to-mono downmix. The XVF reference-branch output rate SHALL be selected by the active `xvf_audio_profile` (see the `xvf-audio-profile` capability). Specifically:

- The daemon SHALL downmix incoming stereo loopback samples to a single mono channel using the formula `mono = (L + R) / 2 × 0.7071` (−3 dB headroom to avoid clipping when L and R are correlated). The downmix SHALL occur in the daemon's reader thread before frames are enqueued to either output worker.
- The daemon SHALL write the resulting mono signal to the Apple USB-C dongle (`hw:CARD=Dongle`, 48 kHz S16_LE) as **dual-mono stereo** — the same mono sample on both L and R channels — at the dongle's native rate without resampling.
- The daemon SHALL write the same mono signal to the ReSpeaker XVF3800 (`hw:CARD=Array`, S16_LE) as **dual-mono stereo**, with the L channel serving as the chip's AEC far-end reference (per XVF3800 firmware spec — see "Mono downmix preserves AEC reference correctness"). The XVF branch's rate behaviour SHALL depend on the active profile:
  - In the `tee-16k` profile (16 kHz XVF firmware), the XVF branch SHALL resample from 48 kHz to 16 kHz using an anti-aliased polyphase FIR.
  - In the `tee-48k` profile (48 kHz XVF firmware), the XVF branch SHALL deliver the canonical 48 kHz signal with **no 48k→16k downsample stage**, providing a full-band (24 kHz-bandwidth) AEC reference. (A near-identity 48 kHz→48 kHz drift resampler is retained for D6 clock-drift correction, exactly as the dongle worker does — the XVF remains a separate clock domain from the snd-aloop reader; "without resampling" here means specifically "without the 48k→16k rate conversion", not "without any resampler". See design §D5.) The XVF worker SHALL select this pass-through mode via a `RADIOBOX_AUDIO_TEE_*` environment variable rendered from the profile, without a separate daemon binary.
  - In the `direct-48k` profile the daemon is not part of the playback path at all (`audio_tee_enabled=false`); playback routes directly to the XVF3800 onboard DAC via `plug_XVF3800` and the chip supplies its own internal AEC reference, so this requirement's fan-out does not apply.
- Sample frames written to one output SHALL correspond to the same input frames written to the other, modulo any resampler transform on the XVF branch (none in `tee-48k`) and the calibrated per-output `delay_ms` ring buffers (see "AEC reference timing alignment").

#### Scenario: Same mono content reaches both outputs

- **WHEN** a known 5-second sine sweep is played through `plug_tee` as stereo content (tee daemon active — `tee-16k` or `tee-48k`)
- **THEN** the XVF3800's playback endpoint reports `RUNNING` for the full 5-second window (`cat /proc/asound/Array/pcm0p/sub0/status` shows non-idle state throughout)
- **AND** the dongle's playback endpoint similarly reports `RUNNING` for the full window
- **AND** the audible output through the A10 contains the full sweep at 48 kHz fidelity, as a mono signal (both stereo channels of the dongle carry the downmix result)

#### Scenario: XVF3800 left channel serves as the chip's AEC reference during playback

- **WHEN** the daemon is running and music is playing through `plug_tee`
- **THEN** `xvf_host` reports `AEC_FAR_EXTGAIN` as non-zero
- **AND** the chip's internal AEC subtracts the played mono signal from the mic feed (verifiable by capturing the mic stream during loud playback and confirming the played content is attenuated relative to a no-AEC baseline)
- **AND** the captured AEC reference (read via the chip's `AUDIO_MGR_OP_*` mux) matches the daemon's mono output (cross-correlates with the daemon's mono stream at >0.95 normalized correlation within the calibrated delay window)

#### Scenario: tee-48k delivers a full-band AEC reference

- **WHEN** the `tee-48k` profile is active (48 kHz XVF firmware) and music with strong content above 8 kHz is played through `plug_tee`
- **THEN** the XVF branch writes to `hw:CARD=Array` at a 48000 rate (verifiable via `/proc/asound/Array/stream0` showing a 48000 playback rate) with no 48k→16k resample stage in the XVF worker
- **AND** the chip's AEC reference contains the content above 8 kHz that the 16 kHz downsampled reference would have removed (the daemon's 48 kHz XVF output cross-correlates with the dongle's full-band output at >0.95 across the full audible band)

#### Scenario: Stereo input is downmixed before fan-out

- **WHEN** a stereo source is written to `plug_tee` containing only left-channel content (R=0)
- **THEN** the captured XVF3800 AEC reference channel (via the chip's output mux) contains the left-channel signal attenuated by ~9 dB (the −3 dB downmix headroom from the 1/√2 factor, plus −6 dB from the (L+R)/2 average where R=0 halves L — combined: L/2 × 0.7071 ≈ 0.354·L)
- **AND** both channels of the dongle output carry the same mono signal (verifiable by capturing the dongle's analog output)

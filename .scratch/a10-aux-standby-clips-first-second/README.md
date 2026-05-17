# A10 MkII W AUX auto-standby clips ~1 s off the front of every audio event

Status: needs-triage
Reported: 2026-05-17
Reporter: mazda (observed during `wire-xvf3800-mic` lab-bench validation)

## Symptom

When the kitchen A10 MkII W has been idle for more than ~30 s on its
AUX input, the speaker drops into standby. The next sound coming in via
AUX takes roughly **1 second** before any audible output appears.
During the 2026-05-17 cutover test:
- Sending a ~1 second canned "aye alright" via `aplay -D plug_XVF3800`
  produced only the trailing "t" — everything before that was eaten by
  the wake-from-standby delay.
- An 8-second sine sweep played fine because it outlasted the wake-up.
- "playing radio 4" + radio continuous-stream played fine because by
  the time the TTS finished the A10 was already woken up by the boop
  (which itself was inaudible).

Practical impact: the **post-detect wake "boop" earcon is always
silent** unless the speaker is already awake. The first ~300 ms of every
canned ack / Piper response is similarly clipped after any quiet stretch.

## Why this matters

Radiobox is a conversational interface in a kitchen. Every interaction
starts after a silence. The wake-confirm boop is the user's only
acknowledgement that wake fired before they hear the TTS — losing it
makes the system feel laggy and broken even when it isn't.

## Options (none investigated yet)

1. **A10 firmware/config: find an "always on" or "direct" toggle.**
   Audio Pro speakers sometimes have this in the app or via a service
   menu button combo. Check the manual / Audio Pro Control app first.
2. **Sub-audible keep-alive tone** from the Pi: continuous very-low-volume
   ~30 Hz sine on a separate ALSA stream, always playing. Keeps the A10
   from sleeping. Downside: always-on background signal, may be picked
   up by AEC and degrade mic; would also defeat any future "low-power"
   goals.
3. **Front every audio event with a 1 s silence prefix.** Pads the
   leading edge so the A10 wakes up during the silence and the actual
   audio is heard fully. Downside: adds 1 s latency to every spoken
   confirmation, which is way too much.
4. **Replace the A10** with a powered speaker that doesn't auto-sleep
   on AUX, or one whose standby behaviour is configurable. Reuses the
   3.5 mm out from the XVF3800.
5. **Switch the audio output path entirely:** swap the XVF3800's 3.5 mm
   out for the on-board JST 5 W speaker connector → a small always-on
   amp/speaker pair. Loses the A10's audio quality but solves the
   problem cleanly.

## Suggested first steps

- Check Audio Pro's manual + Control app for an "always on" setting
  (probably labelled "AUX standby" or similar). This is the cheapest
  fix if it exists.
- If it doesn't: pick option 2 or option 4 based on a quick
  experiment. Option 2 is reversible and cheap to try; option 4
  costs hardware.

## Acceptance

The wake "boop" earcon plays audibly after the system has been idle
for at least 5 minutes. Canned acks ("aye alright", "stopped", etc.)
are audible from their first syllable.

## Out of scope

- The XVF3800-side 16 kHz vs 48 kHz fidelity issue
  (see [`xvf3800-48khz-audio-fidelity/`](../xvf3800-48khz-audio-fidelity/README.md)).
- librespot routing / Spotify Connect setup.

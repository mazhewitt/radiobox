# Decommission the Jabra Chat 50

Status: needs-triage
Reported: 2026-05-17
Reporter: mazda (follow-up from `wire-xvf3800-mic` Task 6.4)
Earliest sensible date: 2026-05-31 (~2 weeks post-cutover, to give the
XVF3800 + A10 chain time to expose issues that send us back to C50).

## Why this exists

`wire-xvf3800-mic` deliberately kept the C50 wired in as a rollback:
- ALSA aliases `plug_C50*`, `hw_C50`, `dmix_C50` still defined in
  `satellite/etc/asound.conf` (and the synced `tts/etc/asound.conf` +
  `resolver/etc/asound.conf`).
- The C50 hardware is still plugged into the Pi (card 2 in
  `/proc/asound/cards`) alongside the XVF3800 (card 3).
- `host_vars/radiobox-pi.yml` carries a "to revert, swap these six
  knobs back to `plug_C50*` and re-plug" comment.

Once the XVF3800 has run uneventfully for ~2 weeks, this should all go.

## Scope

1. **ALSA aliases.** Remove the entire `plug_C50` / `hw_C50` /
   `dmix_C50` / `plug_C50_chime` block from `satellite/etc/asound.conf`
   and the two synced copies. Drop the "rollback" header comment
   referencing C50. Keep `pcm.!default` (it's not C50-specific).
2. **host_vars comments.** Strip the "rollback to C50" comments in
   `host_vars/radiobox-pi.yml`. Leave the device-knob values pointing
   at `plug_XVF3800*` (they already are).
3. **env_rendering assert message.** The `wake_chime_device` assert in
   `roles/env_rendering/tasks/main.yml` suggests `plug_C50_chime` as
   the example value. Bump that example to `plug_XVF3800_chime`.
4. **Verification.** `make verify-pi` (after redeploy) should still
   pass cleanly without the C50 aliases. Probes ZW3/ZW5 confirm the
   wakeword container can see configured devices — those should keep
   passing.
5. **Physical decommission.** Unplug the C50 from the Pi USB port and
   put it in a drawer. Box it up if the kitchen install proves stable
   for another month.

## Triage notes

- This is **not** a behavior change — purely cleanup. No spec changes,
  no test changes, no risk to the wake loop. Probably a single small
  OpenSpec change or a tidy commit on `main` depending on appetite.
- Wait until 2026-05-31 minimum before promoting, even if the
  XVF3800 looks bulletproof immediately. Two weeks is the agreed
  rollback window per `wire-xvf3800-mic` task 6.4.
- If anything pushes us back to C50 in that window, this issue gets
  closed wontfix and the cutover work re-evaluates.

## What this does NOT include

- The 48 kHz Spotify firmware flash — separate scratch
  (`wire-xvf3800-when-it-arrives/02-48khz-output-for-spotify.md`).
- The `xvf3800_init` read-modify-only-if-changed refinement — TODO in
  the role's README, separate work.

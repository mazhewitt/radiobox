# wake-search-live-radio-resume e2e: TTS aplay fails "Device or resource busy" while mpv plays

Status: needs-triage
Reported: 2026-05-16
Reporter: mazda (surfaced by `make test-all` during fold-playback-serial-into-seam deploy gate)
Affects: UTM only (verified); production hardware (Pi with ReSpeaker AEC) likely unaffected
Risk: Medium — gates `make test-all`

## Symptom

`deploy/satellite/tests/wake-search-live-radio-resume-e2e.sh` fails at the third dispatch ("Desert Island Discs"):

```
AssertionError: {
  'ok': True,
  'tool': 'play_audio',
  'result': {
    'state': 'playing',
    'source': 'tier3',
    'tts': {
      'attempted': True,
      'success': False,
      'error': {
        'kind': 'synthesis_failed',
        'message': "TTS synthesis failed: aplay playback failed on device 'default' (status exit status: 1): aplay: main:831: audio open error: Device or resource busy"
      }
    }
  }
}
```

The resolver successfully started mpv playback (state=playing, tier3 win on `pc_hd_abr_v2_uk_hls_master.m3u8` for `b006qnmr` Desert Island Discs). The orchestrator then invoked the Piper TTS confirmation, which tried to run `aplay -D default` to speak the chosen-programme phrase — and ALSA refused with `EBUSY`.

## Why this isn't related to fold-playback-serial-into-seam

The TTS path (Piper container → aplay → ALSA) does not touch any resolver mutating function. The new serial queue only affects resolver `playback.ts` public ops (start/stop/pause/unpause/duck/restore). TTS audio output never goes through that queue. Smoke test against the actual changed surface — concurrent `/play` + `/duck` + `/restore` + `/pause` + `/stop` + `/state` against UTM resolver — completes cleanly with no IPC errors and no orphan mpv (verified 2026-05-16 18:53).

## Suspected root cause

ALSA device contention between two podman containers writing to the same ALSA `default` sink:

- `radiobox-resolver` mpv → `default` (currently playing Desert Island Discs HLS)
- `radiobox-piper` aplay → `default` (trying to speak TTS confirmation)

Per `project_alsa_dmix_ipc_namespace.md`, dmix across podman containers requires `--ipc=host` on every container that wants to share the SysV SHM that dmix uses. If either container is missing `--ipc=host`, each one creates its own private dmix instance, and the second to attempt a hw open gets `EBUSY`.

## Files to inspect

- [deploy/ansible/roles/radiobox-piper/templates/radiobox-piper.container.j2](../../deploy/ansible/roles/radiobox-piper/templates/radiobox-piper.container.j2) — Piper Quadlet unit; check for `PodmanArgs=--ipc=host` (or equivalent).
- [deploy/ansible/roles/radiobox-resolver/templates/radiobox-resolver.container.j2](../../deploy/ansible/roles/radiobox-resolver/templates/radiobox-resolver.container.j2) — resolver Quadlet; same check.
- `RADIOBOX_TTS_AUDIO_OUT=alsa` (env_rendering role) and the Piper `aplay -D default` invocation — is `default` an alias for `plug:dmix` on UTM, or pointing at the bare hw device?

## Reproduction

```
UTM_VM_HOST=192.168.64.5 UTM_VM_USER=mazdahewitt make test-all
```

Fails after the wake fixture round-trip (ZW6) and the stop fixture e2e both pass. The "Desert Island Discs" third dispatch is the trigger because it's the first phrase that simultaneously starts a new mpv stream AND emits a TTS confirmation — the prior dispatches in the script either don't speak (stop) or speak before mpv starts.

## Why not a blocker for fold-playback-serial-into-seam

- ZW6 (fixture-mode wakeword round-trip): PASS post-deploy.
- Resolver test suite (`npm test` in `resolver/`): 197/197 PASS, including the new concurrent invariant tests with mutation-test sanity check.
- Manual UTM smoke test of the changed surface (`/play` + 6 concurrent mutations + `/stop` + `/state`): no IPC errors, no orphan mpv, state machine coherent throughout.

This failure is pre-existing infrastructure territory uncovered by an unrelated downstream e2e gate. The parent change should be archivable independent of this issue.

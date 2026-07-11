# Tasks: wake-speaker-warmup

## 1. Validate the warm-up asset against the real detector

- [x] 1.1 Generate candidate warm-up WAVs (`scripts/gen-warmup.py`, sibling of the boop/tick generators): 8 s band-limited 40–80 Hz noise with 100 ms fades, at −42/−36/−30 dBFS variants
- [x] 1.2 After ≥1 h kitchen idle, play each candidate through the normal chain while polling the A10 API at 4 Hz (harness from `.scratch/tts-first-audio-clipping/`); record time-to-`play` flip per level; pick the quietest level that flips within ~1.5 s — **2026-07-11 11:30, ~15 h cold gate (`status=stop`): −42 dBFS (the quietest candidate) opened the gate in ~1.18 s (PLAY_T0 → first `play`), within the ~1.5 s target. Poll evidence: `.scratch/tts-first-audio-clipping/2026-07-11-1130-warmup-42dbfs-cold-poll.txt`. No louder level needed.**
- [x] 1.3 Confirm by ear (user) that the chosen asset is unobtrusive in a quiet kitchen; commit it under `sounds/canned/` in the `[cues]` manifest section — **user confirmed inaudible in the quiet kitchen (played gate-open = worst-case audibility). Committed `sounds/canned/warmup.wav` is byte-identical (md5 1c4653…) to the validated −42 dBFS candidate; manifest `[cues] warmup` already present.**

## 2. Satellite: wake-path warm-up (TDD)

- [x] 2.1 Failing test: wake detection with no audio playing starts a warm-up `pw-play` within 250 ms and does not delay capture open or `/listen` dispatch
- [x] 2.2 Failing test: warm-up is killed when result playback dispatches (canned or piper), and when `/listening/start` reports audio was already playing (`paused:true` / `chime_ducked:true`)
- [x] 2.3 Failing test: warm-up ends at its natural asset length on a no-speech bail (no lingering process)
- [x] 2.4 Implement in `satellite/src/wakeword.py` behind `RADIOBOX_WARMUP_ENABLED`, reusing the cue-playback and cancel-on-result machinery
- [x] 2.5 If any new `src/*.py` module is added, add it to `pyproject.toml` `py-modules` (guard test must pass — container install omits unlisted modules) — no new module (all in `wakeword.py`); guard test `test_packaging_manifest` still green
- [ ] 2.6 Corpus-replay check: command ASR accuracy unchanged with warm-up playing during capture — DEFERRED to the live-verification session (needs the ASR server + audio corpus; runs with 4.3/4.4)

> Group 2 critic-reviewed 2026-07-10: Blocking (piper `/cancel-ack` pre-synth teardown) fixed by relying on the bounded asset length on the Piper path; follow-up-window warm-up added; hot-path crash guard added. See design.md Decision 1 + "Resolved during implementation".

## 3. Orchestrator/piper: non-wake lead-in (TDD)

- [x] 3.1 Failing test: piper `/speak` with `warmup_lead_in=true` plays ~2 s of warm-up signal followed by the rendered speech as one continuous stream
- [x] 3.2 Failing test: orchestrator sets `warmup_lead_in` on WhatsApp-channel (and other non-wake) spoken output when nothing is playing and the recently-played window has elapsed; does not set it when content is playing
- [x] 3.3 Implement the orchestrator recently-played tracking with a configurable skip window (default 0 = always warm when idle-triggered)
- [x] 3.4 Timer chime: prepend the lead-in to chime playback on both `sounddevice` and `aplay` backends (failing test first) — also covered the production `pw-play` backend (chime under PipeWire), else the lead-in would be inert on the Pi

> Group 3 critic-reviewed 2026-07-10. Fixed: Blocking — the on-demand "Searching" interstitial and the lights confirmation dispatch TTS from detached `tokio::spawn` (task-locals don't cross it), so both now capture `warmup_eligible()` before the spawn and re-establish it inside. Should-address — `note_kitchen_signal` also fires on canned success; the 2.5 s lead-in ceiling is now clamped in code (piper + satellite) with real tests replacing a vacuous one; the sounddevice chime backend gained the same mono/16-bit format guard as the file backends; the aplay chime backend now has integration tests. Documented (safe-direction, deferred to 4.5): the `intent==Playing` "is-playing" proxy blind spots. Verify: full orchestrator lib (1014) + tts (11) + satellite (184) suites green.

## 4. Deploy, measure, verify

- [x] 4.1 Wire `RADIOBOX_WARMUP_ENABLED` + skip-window vars through `group_vars`/`.env.j2` (value-only; no new Quadlet units) — added to `wakeword.env.j2` (WARMUP_ENABLED/LEAD_IN_MS/DBFS), `orchestrator.env.j2` (WARMUP_LEAD_IN_ENABLED/SKIP_SECS), `piper.env.j2` (TTS_WARMUP_LEAD_IN_MS/DBFS); all default OFF/safe pending asset validation
- [~] 4.2 `make test-local` ✓ (418 resolver + 102 deploy + Rust/satellite suites green), then `make test-all` — VM half pending (hardware-gated)
- [~] 4.3 Deploy to the Pi; live verification: after ≥45 min kitchen silence, one real wake turn + phone recording analyzed with the wav-skill (`tts_head_latency` with span-derived expected latency) — head clipping gone. **DEPLOYED 2026-07-11 12:24 via `make update-pi` (wakeword/orchestrator/piper rebuilt from working tree; `warmup.wav` in the wakeword image; `RADIOBOX_WARMUP_ENABLED=True`, `WARMUP_LEAD_IN_ENABLED=True`, `WARMUP_SKIP_SECS=90` confirmed live). `make verify-pi` green (43/43) after a one-time VPN-netns settling cascade. Live wake-turn capture still pending a ≥45 min cold-gate window.**
- [ ] 4.4 Live verification: WhatsApp text turn after ≥45 min silence — TTS audible from first phoneme
- [x] 4.5 Read `~/a10-mode-watch.txt` re-arm measurement; set the skip-window default from it (minus margin); update design Open Questions — **direct clean measurement 2026-07-11: gate stays `play` 139 s after signal end, then re-closes (far longer than the README's early ≥11 s guess — that was a muddy reading). Set `warmup_skip_secs: 90` in `pi.yml` (~35 % margin below 139 s). Skip-direction is safe-low.**
- [x] 4.6 Archive `.scratch/tts-first-audio-clipping/` (move to `.scratch/archive/` — evidence worth keeping) and remove the Pi-side probe artifacts/units — **moved to `.scratch/archive/tts-first-audio-clipping/`; Pi-only probe tooling (v3–v9 + mode-watch) preserved under `pi-probe-scripts/` and re-arm evidence pulled in before teardown; all `~/a10-*` and `/tmp/a10*` artifacts removed from the Pi (verified CLEAN). No systemd probe units existed. Live confirmation 4.3/4.4 now needs only a phone recording + wav-skill (digital-vs-analog settled — no Pi probe required).**

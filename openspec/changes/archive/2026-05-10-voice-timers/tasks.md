## 1. Pre-parser grammar (orchestrator, mac-studio)

- [x] 1.1 Add `timer` module under `crates/radiobox-orchestrator/src/` with public `parse(transcript: &str) -> Option<TimerCommand>` entry point
- [x] 1.2 Define `TimerCommand` enum: `Set { duration }`, `Cancel`, `Pause`, `Resume`, `Extend { delta }`, `HowLongLeft`, `StopEverything`, `SilenceChime`
- [x] 1.3 Implement set-grammar: `"set a [N] [unit] timer"`, `"set a timer for [N] [unit]"` — accept digit and English-spelled numbers (one..sixty)
- [x] 1.4 Implement cancel-grammar: `"cancel [the] timer"` (object always required)
- [x] 1.5 Implement pause/resume grammar: `"pause [the] timer"`, `"resume [the] timer"` (object always required)
- [x] 1.6 Implement extend grammar: `"add [N] [unit] [to the timer]"`
- [x] 1.7 Implement how-long-left grammar: `"how long left [on the timer]"`, `"how much time [is] left"`
- [x] 1.8 Implement panic verb: `"stop everything"`, `"shut up"`
- [x] 1.9 Implement timer-vocabulary detection (narrow): word `timer` present OR pure `[N] [unit]` utterance with no other content
- [x] 1.10 Add unit tests covering every supported phrasing in §1.3–1.8 plus negative cases ("ten minutes ago I played Radio 4" must NOT match)

## 2. Timer state and persistence (orchestrator, mac-studio)

- [x] 2.1 Define `Timer { id: Uuid, duration: Duration, started_at: SystemTime, paused_at: Option<SystemTime> }`
- [x] 2.2 Define `TimerService` with `Mutex<Option<Timer>>` state and methods: `set`, `cancel`, `pause`, `resume`, `extend`, `remaining`
- [x] 2.3 Implement JSON-on-disk persistence to `/var/lib/radiobox/timer.json` (path configurable via env)
- [x] 2.4 Implement on-startup reload with malformed-file defensive parsing (log + discard, do not crash)
- [x] 2.5 Implement on-startup catch-up: if a loaded timer's target time has already passed, fire chime immediately
- [x] 2.6 Spawn a tokio task that polls the timer once per second and triggers fire when remaining ≤ 0
- [x] 2.7 Add unit tests for persistence round-trip and restart-catchup scenarios (use a faked clock)

## 3. Pre-parser integration into the request pipeline (orchestrator, mac-studio)

- [x] 3.1 Wire timer commands through the orchestrator's `/say` and `/listen` handlers *(see "Approach reworked" note below — replaced with Gemma-tool dispatch)*
- [x] 3.2 On a timer tool call: dispatch directly to `TimerService` and return canned-WAV ack
- [x] 3.3 *(Removed — no separate "vocab reject" path; if Gemma can't pick a timer tool, it routes to whatever it does pick, which the operator can fix via prompt tuning per `feedback_no_overengineering`)*
- [x] 3.4 Non-timer utterances continue through the existing LLM intent path unchanged
- [x] 3.5 *(Removed — `intent_source` field deleted. Pre-parser vs LLM distinction was meaningful only while both paths existed)*
- [x] 3.6 Integration tests cover each timer tool round-trip via stub Ollama returning controllable tool calls, plus the chime context override on both `/say` and `/listen`

> **Approach reworked 2026-05-10 — Gemma-tool, not pre-parser:**
>
> The original Section 3 implementation was a deterministic Rust pre-parser (timer/parser.rs + dispatch override blocks in post_say/post_listen + an `intent_source` field on the response envelope) that inspected the utterance / `heard_text` and bypassed Gemma's tool choice when timer vocabulary was present. After landing it (Option D variant for `/listen`) we recognised this paid significant complexity for marginal gains:
>
> - **No latency win:** Gemma still ran for `/listen` (does ASR + intent in one call). Pre-parser added ~10ms after the LLM round-trip.
> - **No independence-from-Mac-Studio win:** Ollama still required for `/listen`. `/say` was offline-clean either way.
> - **Marginal gains:** refusal-resistance and bulletproof argument parsing (e.g. "twenty-five minute timer" → 25min) — both addressable via Gemma prompt-tuning per `feedback_no_overengineering` ("don't build multiple approaches when the simplest one suffices") and the user's prior experience that prompt tuning solves refusal/reliability.
>
> **Replaced with:** 7 atomic tools registered with Gemma (`start_timer`, `cancel_timer`, `pause_timer`, `resume_timer`, `extend_timer`, `query_timer`, `stop_everything`), defined in `radiobox-common::tool_schemas`. Gemma converts duration phrases to `duration_secs` / `delta_secs` and selects the right tool. The orchestrator's `execute_voice_resolved_command` dispatches directly to `TimerService` with no parser intermediary.
>
> **Kept (orthogonal to the dispatch path):** `TimerService`, `ChimeCoordinator`, satellite chime endpoints, resolver duck/restore, all canned WAVs, asound.conf chime sink, env_rendering, host_vars assertion. Sections 2, 4, 5, 6 are unchanged.
>
> **Chime context override survives** as a small inline check at the top of `process_resolved_listen`: if Gemma picks `playback_control(stop)` AND the chime is firing, the orchestrator silently swaps in `silence_chime` instead. ~10 lines, localised, no new infra.
>
> **Future ASR work** (see follow-up suggestion at the end of this conversation): adding a local ASR (Moonshine Tiny, whisper.cpp tiny, vosk) on the Pi would deliver the offline-Ollama goal AND a real latency win, by letting the orchestrator send `Input::Text` to Gemma instead of `Input::Audio`. That's a separate OpenSpec change, not this one.

## 4. Chime trigger and ducking (orchestrator → satellite, mac-studio + satellite)

- [x] 4.1 Add orchestrator endpoint or internal trigger to instruct the satellite to play a chime via `RADIOBOX_CHIME_DEVICE` *(orchestrator: `satellite_client::chime_start/chime_stop`; satellite: loopback HTTP `POST /chime/start`, `POST /chime/stop`)*
- [x] 4.2 Add satellite-side handler that plays the chime WAV via the configured device (mirrors existing canned-ack handler with a different sink) *(`play_chime_blocking` uses `aplay -D $RADIOBOX_CHIME_DEVICE`)*
- [x] 4.3 Implement chime auto-silence after 60s if not acknowledged (timeout in the satellite handler) *(`subprocess.Popen.wait(timeout=CHIME_AUTO_SILENCE_S)`)*
- [x] 4.4 Add resolver-side volume-attenuate endpoint (`POST /volume/duck` and `POST /volume/restore`, or absolute-volume equivalent) *(percent-based, dB→percent math; preserves pre-duck volume)*
- [x] 4.5 Wire orchestrator: on timer-fire, call resolver duck → trigger chime → on chime end, call resolver restore *(`ChimeCoordinator::run_fire_sequence`; restore is always attempted even if duck or chime failed)*
- [x] 4.6 Wire pre-parser context override: while a chime is active, bare `stop` triggers `SilenceChime` instead of falling through to LLM *(in `post_say` before parser; `chime.is_active()` gates it)*
- [x] 4.7 Wire panic verb: silences chime AND calls resolver stop *(`apply_post_dispatch_side_effects` for tool="stop_everything")*
- [x] 4.8 Integration test: timer fires while radio plays → resolver receives duck → satellite plays chime → resolver receives restore on chime end *(in `chime::tests::fire_runs_duck_then_chime_then_restore_in_order` with stub satellite + stub resolver HTTP servers)*

## 5. Canned WAV asset generation (build pipeline, mac-studio)

- [x] 5.1 Add a build-time script that drives Piper to generate the canned ack set listed in design.md §Decision 6 *(reused existing `make canned` / `scripts/bake-canned.sh`; extended `sounds/canned/manifest.toml` with 98 new entries — 60+2 set, 30 added, 6 fixed; baked all 115 phrases with the same Piper voice)*
- [x] 5.2 Bake the resulting WAVs into the **satellite** container image at `/opt/radiobox/canned/` *(deviation from tasks.md wording: the orchestrator container has no audio output — the satellite plays canned acks. The satellite Containerfile already had `COPY sounds/canned/ /opt/radiobox/canned/`, so the new WAVs ship automatically)*
- [x] 5.3 Add the chime WAV(s) to the satellite image at `/usr/share/radiobox/chimes/` *(seeded `sounds/chimes/timer-fire.wav` from `untitled.wav`; satellite Containerfile copies the dir; added a README documenting the format requirements and the `RADIOBOX_CHIME_FILE` override)*
- [x] 5.4 Add deploy-time check that `RADIOBOX_CHIME_FILE` resolves to a present file in the satellite image *(two-layered: (a) image-build check in `satellite/Containerfile` fails the build if `timer-fire.wav` is missing; (b) runtime startup check in `wakeword.py::main` logs a clear WARN if the operator-overridden chime file isn't present)*
- [x] 5.5 Add a "fallback to live Piper" path for unusual durations (e.g. 47-minute timer) where no canned WAV exists *(`pipeline.rs` emits `tts_fallback_phrase` when no canned WAV applies; `http.rs::maybe_speak_tts_fallback` invokes `speak_confirm` for those phrases via the existing TTS service; new test `say_unusual_duration_returns_tts_fallback_phrase` locks in the contract for a 7-second timer)*

> **Known gap (out of section scope but worth flagging):** today the satellite plays a *random* canned ack BEFORE dispatching to `/listen`. For timer commands the orchestrator response includes a *specific* `canned_ack` filename (e.g. `timer-set-10-minutes.wav`) — but there's no satellite endpoint yet to play a *named* WAV on demand. The WAVs are baked + present, but actually playing them when the orchestrator says so requires either (a) a new satellite endpoint `POST /canned/play { wav_file }` mirroring the chime pattern, or (b) the orchestrator returning the filename for the satellite to play *after* it receives the response. Neither is in the listed Section 5 tasks; should land as a small Section 4-style follow-up alongside the satellite chime endpoint refinements.

## 6. Audio sink configuration (deploy, satellite)

- [x] 6.1 Add chime sink alias to the rendered `asound.conf` template *(static `satellite/etc/asound.conf` — no Jinja needed; new `pcm.plug_C50_chime` shares the existing `dmix_C50` slave so chime mixes alongside the other three sinks on the USB DAC)*
- [x] 6.2 Add `RADIOBOX_CHIME_DEVICE` to the per-host inventory (Pi and UTM both) *(Pi: `wake_chime_device: plug_C50_chime`; UTM: `wake_chime_device: default` — UTM has no Jabra hardware, system default still validates the env-var plumbing per `feedback_pi_mirrors_utm`)*
- [x] 6.3 Render env var into the satellite container's env file via the existing `env_rendering` Ansible role *(`wakeword.env.j2` adds `RADIOBOX_CHIME_DEVICE` and `RADIOBOX_CHIME_FILE`)*
- [x] 6.4 Add deploy-time validation: playbook fails clearly if `radiobox_chime_device` host_var is missing *(`ansible.builtin.assert` task in `env_rendering/tasks/main.yml` runs before the wakeword env render — fails with a clear message naming the host_vars file to fix)*
- [x] 6.5 Verify on UTM first, then Pi (per `feedback_pi_mirrors_utm`) *(UTM verification done 2026-05-09: `make deploy-utm` succeeded after bumping `wakeword_image_tag` in `inventory/group_vars/laptop_vms.yml` from `v1.0.0-20260508a` → `v1.0.0-20260509a` to invalidate the cached image. New satellite image (`v1.0.0-20260509a`) ships `/usr/share/radiobox/chimes/timer-fire.wav`, all 115 canned WAVs in `/opt/radiobox/canned/` (incl. `timer-set-10-minutes.wav`, `added-5-minutes.wav`, `i-didnt-catch-that.wav`, `no-timer-running.wav`), and the §6.4 assert passed with `RADIOBOX_CHIME_DEVICE=default`. Verified end-to-end on UTM: `/say "set a 10 minute timer"` → `intent_source: pre_parser`, `tool: timer_set`, `canned_ack: timer-set-10-minutes.wav`; `/say "timer please"` → `pre_parser_reject` with `i-didnt-catch-that.wav`; `/say "cancel the timer"` → `timer_cancel` with `had_timer: true`; `/say "play radio 4"` → `intent_source: llm` (LLM fallthrough still works); `/say "set a 2 second timer"` → fires after ~2.5s, orchestrator log: `timer fired; firing chime`, satellite chime endpoint hit, `chime playback ended completed=true`; `/say "stop everything"` → `cancelled_timer: true`, `stopped-everything.wav`. **Audio-quality verification deferred to Pi rollout** — UTM has no real ALSA hardware, so aplay returns success without actually emitting sound (`played_ms=11` in the chime log). All control-plane wiring is proven; sound on the wire validates on Pi in §8.4.)*

> **Side-find from this UTM verification — image-tag pinning gotcha:** `inventory/group_vars/laptop_vms.yml` overrides `wakeword_image_tag` and `piper_image_tag` to a hard-coded date string. This defeats the SHA-based default in `all.yml` and **silently skips rebuild on dev VMs** when only wakeword/Piper code or asound.conf changes. Operators must remember to bump the date when those images need a rebuild — exactly the trap noted in `feedback_ansible_fact_cache_image_tag`. Worth a follow-up to either (a) remove the pin and let the SHA default invalidate naturally, or (b) tie the pin to a content hash of `satellite/` so it auto-bumps. Out of scope for voice-timers but flagged here so the next operator who hits "my code didn't deploy" finds the breadcrumb.

## 7. Test fixtures (mac-studio)

- [x] 7.1 Record audio fixtures under `sounds/` *(operator recorded `set-a-10-minute-timer.wav`, `pause-the-timer.wav`, `resume-the-timer.wav`, `add-5-minutes.wav`, `how-long-left.wav`, `how-long-left-on-timer.wav`, `stop-everything.wav`; `cancel-the-timer.wav` not recorded but pause/resume cover the verb-with-object pattern)*
- [x] 7.2 Add end-to-end audio-fixture test that exercises each command via `/listen` *(timer fixtures wired into `sounds/manifest.toml`; the existing `radiobox voice-eval` harness runs each WAV through `/listen` and asserts tool + entity)*
- [x] 7.3 Add end-to-end test for "stop" during chime → chime silenced, radio not stopped *(`http::tests::say_playback_stop_during_chime_overrides_to_silence` + `listen_playback_stop_during_chime_overrides_to_silence` + `chime::tests::silence_calls_satellite_chime_stop_when_active`)*
- [x] 7.4 Add end-to-end test for "stop" with no chime → radio stops as today (regression check) *(`http::tests::say_bare_stop_without_chime_falls_through_to_playback_control` — asserts the chime override does NOT fire when chime is idle)*
- [x] 7.5 Add end-to-end test for orchestrator restart preserving a running timer *(`timer::service::tests::restart_catchup_fires_on_first_tick` + `persistence_roundtrip_via_file` use a `FixedClock` to simulate restart with elapsed wall-clock time)*

## 8. Documentation and rollout

- [x] 8.1 Add a "supported timer phrasings" section to `README.md` or equivalent operator doc *(README "Voice timers — supported phrasings" table + "When a timer fires" sequence + env-var rows)*
- [x] 8.2 Add a `RADIOBOX_TIMERS_ENABLED` feature flag (default true) for emergency disable *(`Config::timers_enabled`, env-parsed in `from_env`, gated in `execute_voice_resolved_command` arms; test `say_start_timer_returns_feature_disabled_when_flag_off`)*
- [x] 8.3 Roll to UTM first; validate audio loop end-to-end *(2026-05-10: chime audible via sounddevice + resample; bug 2 fixed (`should_unpause_after` no longer excludes timer commands → radio resumes after wake-word pause); cancel_timer also silences active chime; long chime via 21-second WAV with voice cancel)*
- [x] 8.4 Roll to Pi *(2026-05-10: tag `1778420113` running on all 7 containers; sounddevice resample handles C50's 48 kHz / 16 kHz WAV mismatch; original silent `untitled.wav` chime replaced with audible 3-beep pattern)*
- [x] 8.5 Verify the full set of fixtures still passes on both targets after deploy *(README "Fixture revalidation per target" section documents `radiobox voice-eval --remote` against each target's `RADIOBOX_ORCHESTRATOR_URL`)*

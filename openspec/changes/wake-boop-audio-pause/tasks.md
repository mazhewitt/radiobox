# Implementation Tasks

The implementation agent should follow these tasks in order. Each task is self-contained and names the file(s), symbol(s), test invocation, and success assertion. TDD is mandatory per `CLAUDE.md` — write the failing test first, then implement.

**Naming convention recap:**
- Resolver endpoint: `POST /unpause` (NOT `/resume` — that name is taken by the `playback_control/resume` MCP action which re-resolves content)
- Orchestrator → resolver client function: `resolve::unpause()`
- Orchestrator endpoint: `POST /listening/start` (no symmetric `/listening/stop`; unpause is implicit at the tail of `/listen`)
- Earcon runtime path: `/opt/radiobox/assets/boop.wav`

---

## 1. Resolver: `POST /unpause` endpoint

- [ ] **1.1 Write the failing tests** in `resolver/tests/playback.unpause.test.ts` (new file). Use vitest, follow the pattern of existing `resolver/tests/playback.*.test.ts` files. Cover:
  - `POST /unpause` returns HTTP 200 with `{state: "playing", title: ...}` when mpv is paused, and the next `set_property pause` IPC call is sent with `false`
  - `POST /unpause` returns HTTP 200 with `{state: "idle"}` when no mpv process is alive, and NO IPC command is sent
  - `POST /unpause` returns HTTP 200 with `{state: "playing", ...}` when mpv is already playing, and NO redundant IPC command is sent
  - Run: `npx vitest run resolver/tests/playback.unpause.test.ts` — confirm tests fail because `/unpause` does not exist yet.

- [ ] **1.2 Implement `unpausePlayback()`** in `resolver/src/playback.ts`. Mirror `pausePlayback()` (currently at line 540). Send `set_property pause false` via `sendIpcCommand` only when current state is `paused`. Wait the same 200 ms for the property-change event. Return `getState()`. Handle the no-op cases (`!mpvProcess || mpvProcess.exitCode !== null` → return `{state: 'idle'}`; already playing → just return `getState()`). Mirror the `nullAudioPlaybackActive` branch (transition from `paused` → `playing`).

- [ ] **1.3 Add `POST /unpause` route** in `resolver/src/playRoute.ts`. Import `unpausePlayback` alongside the existing `pausePlayback` import (line 2). Register the route in the same place `/pause` is registered. Return the same envelope shape `{state, title?, source?, tier?, position_s?, duration_s?}`.

- [ ] **1.4 Verify** all resolver tests pass: `npx vitest run resolver/`. Specifically the new file from 1.1 should be green.

---

## 2. Orchestrator: `resolve::unpause()` client

- [ ] **2.1 Write the failing unit test** in `crates/radiobox-orchestrator/tests/resolve_unpause.rs` (new file; integration tests in `tests/` can call any `pub` function in the crate). Spawn a tracking resolver (extract or re-use the helper from `mcp_resolver_contract.rs` — duplicate it locally if extraction is heavy) with a `POST /unpause` route that records the request and returns `{state: "playing"}`. Build a `Config` pointing at the spawned resolver. Call `radiobox_orchestrator::resolve::unpause(&cfg).await` directly and assert:
  - The call returns `Ok(value)` where `value["state"] == "playing"`
  - The resolver mock recorded exactly one `POST /unpause`
  - Also add a `dry_run` test: build a Config with `dry_run: true`, call `unpause()`, assert it returns `Ok(...)` *without* hitting the network (verify by pointing the config at an unreachable URL like `http://127.0.0.1:1`).
  - Run: `cargo test -p radiobox-orchestrator --test resolve_unpause` — confirm it fails to compile because `resolve::unpause` does not exist yet.

- [ ] **2.2 Implement `unpause()`** in `crates/radiobox-orchestrator/src/resolve.rs`. Mirror the existing `pause()` function (find via `grep -n 'pub async fn pause' crates/radiobox-orchestrator/src/resolve.rs`). POST to `{resolver_url}/unpause` with no body. Honour `cfg.dry_run` the same way `pause()` does (return a stub envelope if dry-run). Return the same `Result<Value, ResolveError>` shape. Add a `pub use` if needed so it is callable from `http.rs`.

- [ ] **2.3 Verify** the §2.1 test passes: `cargo test -p radiobox-orchestrator --test mcp_resolver_contract`.

---

## 3. Orchestrator: `POST /listening/start` route

- [ ] **3.1 Write the failing test** in `crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs`. Add a test `listening_start_pauses_via_resolver` that:
  - Sets the resolver mock to return `{state: "playing", ...}` on `/pause`
  - POSTs to `{orchestrator}/listening/start` with empty body
  - Asserts response is HTTP 200, body is `{ok: true, paused: true, state: "paused", ...}` (paused: true derived from the resolver having been previously playing — see §3.3 for derivation rule)
  - Asserts the resolver mock recorded a `POST /pause`

  Add a second test `listening_start_returns_paused_false_when_idle`:
  - Sets the resolver mock so `/pause` returns `{state: "idle"}`
  - POSTs to `/listening/start`
  - Asserts response is HTTP 200, body is `{ok: true, paused: false, state: "idle"}`

  Add a third test `listening_start_propagates_resolver_unreachable`:
  - Spawns orchestrator pointing at an unreachable URL (e.g. `http://127.0.0.1:1`)
  - POSTs to `/listening/start`
  - Asserts HTTP 503 with `{ok: false, error: {kind: "resolver_unreachable", ...}}`

  Run all three: `cargo test -p radiobox-orchestrator --test mcp_resolver_contract -- listening_start` — confirm they fail.

- [ ] **3.2 Add the route** in `crates/radiobox-orchestrator/src/http.rs`. Register `.route("/listening/start", post(post_listening_start))` in the router builder near `/listen` (around line 31). Implement `post_listening_start(State<Arc<ServerState>>) -> Response` that:
  - Calls `resolve::pause(state.config.as_ref()).await`
  - On success, derives `paused` from the returned envelope: `paused = (envelope["state"] == "paused")` (true if the resolver just transitioned to paused; false if it returned `idle` because there was nothing to pause)
  - Returns `Json(json!({"ok": true, "paused": paused, ...envelope}))` with status 200
  - On error, maps via `map_resolve_error("listening_start", err)` (use the existing helper) so resolver-unreachable yields HTTP 503 with `{kind: "resolver_unreachable"}` matching existing `playback_control/pause` error mapping

- [ ] **3.3 Verify** §3.1 tests pass: `cargo test -p radiobox-orchestrator --test mcp_resolver_contract -- listening_start`.

---

## 4. Orchestrator: implicit unpause inside `/listen`

- [ ] **4.1 Write the failing tests.** `/listen` needs a real WAV + Ollama to resolve, so the implicit-unpause logic must be testable by a seam that takes an already-`ResolvedCommand` rather than raw audio. Two test files:

  **(a) Decision-helper unit test** — in `crates/radiobox-orchestrator/src/http.rs`, expose `pub(crate) fn should_unpause_after(playable: &ResolvedPlayable) -> bool` per §4.2. Add `#[cfg(test)] mod tests { ... }` covering every variant of `ResolvedPlayable`:
  - `LiveStation`, `Podcast`, `Programme` → `false`
  - `Playback(Stop)`, `Playback(Pause)`, `Playback(Resume)` → `false`
  - `Playback(VolumeUp)`, `Playback(VolumeDown)`, `Playback(Next)`, `Playback(Previous)` → `true`
  - `Search`, `NowPlaying` → `true`

  Run: `cargo test -p radiobox-orchestrator should_unpause_after` — confirm it fails because the helper does not exist.

  **(b) Seam integration test** — extract the post-resolution part of `post_listen` into `pub(crate) async fn process_resolved_listen(state: &Arc<ServerState>, resolved: ResolvedCommand) -> Response` (does `execute_voice_resolved_command` + implicit unpause + response shaping). Add `tests/listen_unpause_wiring.rs` that:
  - Spawns the tracking resolver (with `/unpause` route added in §2.1's helper) and orchestrator
  - Builds a `ResolvedCommand` directly for each scenario (no audio, no Ollama):
    - `Playback(Stop)` → asserts `/stop` recorded, `/unpause` NOT recorded
    - `Playback(Pause)` → asserts `/pause` recorded, `/unpause` NOT recorded
    - `LiveStation("bbc_radio_fourfm")` → asserts `/play` recorded, `/unpause` NOT recorded
    - `Search("space documentaries")` → asserts `/resolve` (search) recorded, `/unpause` IS recorded
    - `NowPlaying` → asserts `/state` recorded, `/unpause` IS recorded
    - `Playback(VolumeUp)` → asserts whatever the volume-up path is, `/unpause` IS recorded
  - Plus a failure scenario: configure the tracking resolver to return 503 on `/unpause`, run the `Search` case, assert `process_resolved_listen` still returns a 200 response.

  Run: `cargo test -p radiobox-orchestrator --test listen_unpause_wiring` — confirm tests fail because the seam and the implicit unpause do not exist yet.

- [ ] **4.2 Implement the seam, the helper, and the implicit unpause** in `crates/radiobox-orchestrator/src/http.rs`.

  First, add the predicate:
  ```rust
  pub(crate) fn should_unpause_after(playable: &ResolvedPlayable) -> bool {
      use radiobox_voice::PlaybackAction;
      !matches!(
          playable,
          ResolvedPlayable::LiveStation(_)
              | ResolvedPlayable::Podcast(_)
              | ResolvedPlayable::Programme(_)
              | ResolvedPlayable::Playback(PlaybackAction::Stop)
              | ResolvedPlayable::Playback(PlaybackAction::Pause)
              | ResolvedPlayable::Playback(PlaybackAction::Resume)
      )
  }
  ```

  Next, extract the seam from `post_listen` (currently at line 334). Move the post-resolution logic — everything from `let tool = resolved_tool_name(&resolved);` (line 402) through the response shaping (line 406) — into:
  ```rust
  pub(crate) async fn process_resolved_listen(
      state: &Arc<ServerState>,
      resolved: ResolvedCommand,
  ) -> Response {
      let tool = resolved_tool_name(&resolved);
      let result = execute_voice_resolved_command(state, &resolved).await;

      if should_unpause_after(&resolved.playable) {
          if let Err(err) = resolve::unpause(state.config.as_ref()).await {
              tracing::warn!(error = %err, "implicit unpause failed; audio may remain paused");
          }
      }

      match result {
          Ok(value) => ok(Some(tool), value).into_response(),
          Err(error) => voice_error_response(state, error.source, error.tts).await,
      }
  }
  ```

  Then `post_listen` becomes (in the relevant tail):

  ```rust
  // ... after resolving `bytes` to `resolved` via radiobox_voice::intent ...
  process_resolved_listen(&state, resolved).await
  ```

  Note: the unpause runs whether `execute_voice_resolved_command` returned `Ok` or `Err` — in the error branch the user's listening intent is over either way, so we still want background audio restored. The seam intentionally runs the unpause *between* execute and response shaping so both arms get the same treatment.

- [ ] **4.3 Verify** §4.1 tests pass: `cargo test -p radiobox-orchestrator`.

---

## 5. Satellite: earcon asset

- [ ] **5.1 Generate `boop.wav`**. Create a ~250 ms mono 16 kHz 16-bit PCM WAV with a clean, single-tone "boop" (sine wave at ~600–800 Hz with short attack/release envelope). Place at `satellite/assets/boop.wav`. Verify with `file satellite/assets/boop.wav` — must report `Microsoft PCM, 16 bit, mono 16000 Hz`. Verify duration with `soxi satellite/assets/boop.wav` (or `python -c "import wave; w=wave.open('satellite/assets/boop.wav'); print(w.getnframes()/w.getframerate())"`) — must be 0.20–0.30 s.

- [ ] **5.2 Update `satellite/Containerfile`** to copy the asset into the image at the runtime path. Add (in the COPY-asset section of the file):
  ```dockerfile
  RUN mkdir -p /opt/radiobox/assets
  COPY assets/boop.wav /opt/radiobox/assets/boop.wav
  ```

- [ ] **5.3 Expose `EARCON_PATH` constant** in `satellite/src/wakeword.py`. Add near the other module-level constants (around line 30):
  ```python
  EARCON_PATH = Path(os.environ.get("RADIOBOX_WAKE_EARCON_PATH", "/opt/radiobox/assets/boop.wav"))
  ```
  Allowing env override is what lets unit tests point at a fixture earcon.

---

## 6. Satellite: blocking earcon helper

- [ ] **6.1 Write the failing unit test** in `satellite/tests/test_wakeword_earcon.py` (new file; create `satellite/tests/__init__.py` if absent). Use pytest. Cover:
  - `play_earcon` reads the configured WAV and calls `sounddevice.play` then `sounddevice.wait` (in that order). Use `unittest.mock.patch` on `sounddevice.play` and `sounddevice.wait` and assert `wait` was called.
  - `play_earcon` swallows `sounddevice` errors (e.g. `PortAudioError("no output device")`) — patch `sd.play` to raise, call `play_earcon`, assert no exception bubbles up and a WARN is logged.
  - `play_earcon` does not raise if the WAV file is missing — log warning, return.

  Run: `cd satellite && python -m pytest tests/test_wakeword_earcon.py` — confirm it fails because `play_earcon` does not exist.

- [ ] **6.2 Implement `play_earcon(path: Path) -> None`** in `satellite/src/wakeword.py`. Use `wave.open(path, 'rb')` to read frames, `numpy.frombuffer(...)` to decode int16, then `sounddevice.play(arr, samplerate=...)` followed by `sounddevice.wait()`. Wrap in `try / except Exception` — on any error, `LOG.warning("earcon playback failed: %s", err)` and return. The blocking `sd.wait()` is critical: without it the earcon overlaps the capture window.

- [ ] **6.3 Verify** §6.1 tests pass: `cd satellite && python -m pytest tests/test_wakeword_earcon.py`.

---

## 7. Satellite: wake-loop dispatch sequence

- [ ] **7.1 Write the failing unit test** in `satellite/tests/test_wakeword_dispatch.py` (new file). Cover the `alsa`-mode and `fixture`-mode call sequences. Use a fixture WAV and the existing `fixture_frames` helper to drive `run_loop`. Mock `requests.post` (the satellite uses `requests` for orchestrator calls) and `play_earcon`. Assert:

  - **alsa mode + wake detected** (use a `Config` with `input_mode='alsa'` and inject frames via monkeypatch):
    1. First call to `requests.post` is to `{orchestrator_url}/listening/start` (no body, default 500 ms timeout)
    2. Then `play_earcon` is called (and returns before the next step)
    3. Then `requests.post` is called with `{orchestrator_url}/listen` carrying multipart WAV data
    4. Assert order of mock calls strictly: `/listening/start`, `play_earcon`, `/listen`

  - **alsa mode + `/listening/start` fails** (mock that endpoint to raise `requests.RequestException`):
    1. WARN logged
    2. `play_earcon` still called
    3. `/listen` still called
    4. Total mock-call sequence is: `/listening/start` (failed), `play_earcon`, `/listen`

  - **fixture mode + wake detected** (`Config` with `input_mode='fixture'`):
    1. `requests.post` is NOT called for `/listening/start`
    2. `play_earcon` IS called
    3. `requests.post` IS called for `/listen` (using the dispatch_async path; if testing the non-async branch directly, call `dispatch` instead)

  Run: `cd satellite && python -m pytest tests/test_wakeword_dispatch.py` — confirm tests fail.

- [ ] **7.2 Implement the new dispatch sequence** in `satellite/src/wakeword.py`. Modify `run_loop()` (currently around line 213). After the wake detection block (line 245-250 area: the `LOG.info("wake detected ...")` line), insert:

  ```python
  # New: pause audio (alsa mode only), then play earcon, then capture
  if cfg.input_mode == "alsa":
      try:
          requests.post(
              f"{cfg.orchestrator_url}/listening/start",
              timeout=cfg.listening_start_timeout_s,
          )
      except requests.RequestException as err:
          LOG.warning("listening/start failed; proceeding without pause: %s", err)
  play_earcon(EARCON_PATH)
  ```

  Place this BEFORE the existing `captured: list[np.ndarray] = []` line (currently 255). Add `listening_start_timeout_s: float` to the `Config` dataclass (default 0.5; env var `RADIOBOX_WAKE_LISTENING_START_TIMEOUT_S`). Update `load_config()` to read it.

- [ ] **7.3 Verify** §7.1 tests pass: `cd satellite && python -m pytest tests/test_wakeword_dispatch.py`. Also re-run any pre-existing satellite unit tests to confirm no regression.

---

## 8. End-to-end validation

- [ ] **8.1 Update fixture stop E2E** in `deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh` (or whichever file currently runs the wake-stop fixture). Add assertions:
  - After the fixture runs, query the orchestrator log for `/listen` with `source=wakeword` (existing assertion if present)
  - Confirm `/unpause` was NOT called on the resolver after the stop. Either grep the resolver log for `POST /unpause` (should be absent) or query the resolver state and confirm `state == "stopped"` rather than `state == "playing"`.
  - In fixture mode this only validates the implicit-unpause-skip-on-stop path; the pause/earcon path is not exercised because fixture mode skips `/listening/start`.

- [ ] **8.2 Add a live-mode E2E** in `deploy/satellite/tests/wake-stop-live-e2e.sh` (new file; mirror the structure of the existing fixture E2E). This SHALL run only when an audio loopback or a real mic is available; gate on env var (e.g. `RADIOBOX_E2E_LIVE_AUDIO=1`) and skip otherwise with a clear `skip:` message. The test:
  1. Starts playback (e.g. play Radio 4)
  2. Triggers a wake event in `alsa` mode (via ALSA loopback playing `sounds/wake-stop.wav` into the capture device, or by other live-injection means)
  3. Asserts wakeword logs include `listening/start` call and `paused: true` response
  4. Asserts wakeword logs include earcon playback completion before capture opens
  5. Asserts orchestrator received `/listen` with `source=wakeword`
  6. Asserts resolver state ends as `stopped`
  7. Asserts no `POST /unpause` was made on the resolver

- [ ] **8.3 Add a live-radio resume regression test**. In a new test file (e.g. `deploy/satellite/tests/wake-search-live-radio-resume-e2e.sh`, gated on the same `RADIOBOX_E2E_LIVE_AUDIO=1`):
  1. Start live radio (Radio 4)
  2. Trigger a wake event followed by a `Search` utterance (so the resolved command is NOT in the no-unpause guard set)
  3. Assert `/unpause` IS called by the orchestrator
  4. Assert resolver state returns to `playing` within 5 s (allowing for HLS edge skip)

  This test is the explicit guard against the live-radio-resume risk called out in `design.md`.

- [ ] **8.4 Run the full test suite**: `bash deploy/test-all.sh`. Confirm no regressions. The new live-mode E2Es will skip on CI without `RADIOBOX_E2E_LIVE_AUDIO=1` set; that is expected.

- [ ] **8.5 Manual smoke test on UTM/Pi** (operator-driven; not scriptable here):
  1. Start playback: "Hey Jarvis, play Radio 4"
  2. Wait for radio to be audibly playing
  3. Say "Hey Jarvis, stop"
  4. Confirm: audio pauses, boop is audible, then playback stops cleanly and stays stopped (no unpause)
  5. Repeat with "Hey Jarvis, what's playing" — confirm audio pauses, boop, TTS readout, audio resumes

---

## 9. Cleanup

- [ ] **9.1 Remove `STOP_BUG_ANALYSIS.md`** from the repo root once the live smoke test in §8.5 confirms the fix end-to-end. The bug doc was a transient diagnostic artefact, not something to carry in the repo.

- [ ] **9.2 Update `CLAUDE.md` "Current phase"** if this change closes out the slice it belongs to (check with operator before editing).

# AirPlay sidecar: four concerns in one file; the staleness predicate is a buried decision core

Status: done (2026-09-30 — all outstanding gates passed: `make test-all` EXIT=0 on 2026-09-30 (deploy-vm + VM e2e green with this code in) and Maz's Pi `update-pi` from the clean default workspace at cbf6b162 (Pi up and working, `make verify-pi` EXIT=0); the VM sidecar start/status check is part of that test-all) — was: ready-for-agent (code landed 2026-09-28: units 10-A + 10-B; `make deploy-vm` + `make test-all` VM sidecar start//status check, and Pi `update-pi` from a clean workspace (Maz) outstanding) — was: ready-for-agent (code landed 2026-09-28: unit 10-A; 10-B pure staleness core, `make deploy-vm` + `make test-all` VM check, and Pi `update-pi` from a clean workspace (Maz) outstanding) — was: ready-for-agent (decided 2026-09-28, Maz — extract now: units 10-A eiscp/fifo modules, 10-B pure staleness core. The 09-28 note naming `wake-warmup-boop-race/02` as the trigger was WRONG — that fix lives in the satellite (`warmup.py` poke / turn_policy wait), not the sidecar, so there is no natural trigger) — was: ready-for-human (parked 2026-09-28, on-touch — re-verified 2026-09-27: untouched since 2026-06-11, so the "next edit" trigger has not fired; the named trigger is now `wake-warmup-boop-race/02` (cold late boop after long idle), whose fix lives in exactly the warm-up/staleness predicate this item wants extracted as a pure, table-testable core — do the extraction as the first commit of that fix, not before) — was: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: medium-high (known hot file, 788 lines, churn rank #4)

## Problem

`airplay/src/airplay_sidecar.py` holds four separable concerns:
1. eISCP receiver control (L135-237) — packet framing + sockets, no pyatv
   dependency. Natural module.
2. `_FifoWavReader` (L239-364) — WAV/FIFO/silence-padding, already
   independently tested. Natural module.
3. `AirplaySession` (L367-690) — the god class: FIVE orthogonal state machines
   behind one object (connection, volume cache, receiver input/power
   lifecycle, staleness latching, retry/establishment loop); ten instance
   attributes, two locks. The `PWR01` + `SLI<input>` sequence is duplicated
   between `_begin_onkyo` and the retry re-drive in `_stream_loop:735-742`.
4. HTTP contract (L692-748) — thin, fine.

Sharpest seam: **staleness**. `_is_stale` / `_note_audio` / `_mark_stale` /
`_stale_latched` + two monotonic stamps form a pure predicate over
(last-audio, session-start, now, latch) — same shape as turn_policy, a
decision core buried in an I/O class, currently testable only through the
whole session. Given the A10 signal-sense/warm-up history, this predicate is
exactly the part you want table-testable.

Also: `_retry_delay` (L84) is a third hand-rolled backoff (cf.
`satellite/src/capture.py:43-44`, gluetun restart backoff).

## Direction

Extract `eiscp.py`, `fifo_reader.py`, and a pure `session_health.py`
(staleness predicate); leave AirplaySession as connection + stream loop.
Shrink-on-touch compatible — do it the next time the sidecar is edited.

## Comments

- 2026-09-27 (Claude, re-verification against HEAD 5ccc7d8f): **still valid; the sidecar has not been edited since 2026-06-11** (0298604c), so the "next time it is edited" trigger has not fired in 3.5 months.
  - 788 lines; concern ranges hold (eISCP :133-234, `_FifoWavReader` :237-363, `AirplaySession` :365-688, HTTP :690-747; `amain`/`main` :750-788 outside all four). `AirplaySession.__init__` sets **13** attributes (not 10), 2 `asyncio.Lock`s; all five state machines present.
  - PWR01+SLI duplication holds (`_begin_onkyo` :497/:505 vs `_stream_loop` :645-646). The duplication is a triple: the stale-reset trio (`_last_audio_monotonic=None`, `_session_started_monotonic=now`, `_stale_latched=False`) is written twice (:567-569, :589-591); `_established=False` in four places.
  - Staleness: `_note_audio` :531, `_mark_stale` :537, `_is_stale` :541-550, `_SESSION_STALE_SECS` :60. **No test calls `_is_stale()` directly**; `tests/test_helpers.py` (615 lines, 21 tests) reaches staleness via `start_session` with `_stream_loop` stubbed and private stamps poked — the "testable only through the session" point stands. Untested: `build_app` HTTP handlers, `_parse_eiscp_payload`.
  - Backoffs: now **three hand-rolled in code, three shapes** — closed-form `_retry_delay` :84-88 (2·2^(n-1), cap 60), `capture.py:43-44` inline doubling with reset, and the new `resolver/src/watchdog.ts:31` step table `[5,10,20,30] s` with a 10-min give-up (08b10e95, 09-24). Gluetun and driftwatch are **not** hand-rolled: systemd `RestartSec`/`RestartSteps`/`RestartMaxDelaySec` in their `.container`/`.service` templates.
  - Relevance today: `.scratch/wake-warmup-boop-race/02` (2026-09-27, cold late-boop after ≥3 h idle) is about the A10 warm-up window, which is exactly the staleness/warm-up predicate this item wants table-testable.

## 2026-09-28 — Decision (Maz): extract now

Correction: the 09-28 park note tied this to `wake-warmup-boop-race/02`. That
fix lives in the satellite (`warmup.py` pw-play poke, turn_policy boop wait),
not here, so this item had no natural trigger. Maz chose to do it now.

**Packaging landmine (same as satellite, see memory
`satellite-py-modules-manifest`):** `airplay/pyproject.toml` has
`py-modules = ["airplay_sidecar"]`. Every new `src/*.py` must be added there, or
local tests pass and the container crash-loops on import. Add a guard test that
every `airplay/src/*.py` is listed in `py-modules`.

Two units, serial, one commit each; behaviour-neutral.

### 10-A — move out `eiscp.py` and `fifo_reader.py`
- eISCP framing + sockets (`:133-234`) → `airplay/src/eiscp.py`;
  `_FifoWavReader` (`:237-363`) → `airplay/src/fifo_reader.py`. Pure moves.
- Add the missing tests for `_parse_eiscp_payload` (untested today).
- Fold the duplicated `PWR01` + `SLI<input>` sequence (`_begin_onkyo` :497/:505
  vs `_stream_loop` :645-646) into one eiscp helper.
- py-modules guard test lands here.

### 10-B — pure staleness core `session_health.py`
- Extract the predicate over (last-audio stamp, session-start stamp, now,
  latch) from `_note_audio` :531 / `_mark_stale` :537 / `_is_stale` :541-550 /
  `_SESSION_STALE_SECS` :60 into a pure module with table tests (same shape as
  satellite `turn_policy`). `AirplaySession` holds one state value and asks it.
- The stale-reset trio written twice (:567-569, :589-591) becomes one reset
  call.
- Existing `tests/test_helpers.py` staleness tests that poke private stamps
  move to the table tests where they test the predicate; keep the ones that
  test session wiring.
- Out of scope: `_retry_delay` backoff unification (three shapes across three
  languages; not worth a shared lib), `build_app` HTTP handler tests (nice to
  have; add only if trivial).

Gate: airplay pytest, `make test-local`, `make deploy-vm` + `make test-all`
(the VM runs the sidecar when `pipewire_enabled`; confirm the container starts
and `/status` answers). Pi: `update-pi` from a clean workspace, handed to Maz.

## Comments (2026-09-28, scratch-loop, opus-implementer + adversarial-critic) — 10-A landed

- **Done (10-A, retry):** eISCP framing/sockets moved to `airplay/src/eiscp.py`, `_FifoWavReader` to `airplay/src/fifo_reader.py`; `airplay_sidecar.py` re-exports the moved names and `AirplaySession` passes `send=eiscp_send` from its own namespace so existing monkeypatches still see every call. New `power_on_and_select_airplay` helper folds the duplicated PWR01 → remember input → SLI sequence (stop order unchanged: restore input, then PWR00). `py-modules` now lists `airplay_sidecar`, `eiscp`, `fifo_reader`; `airplay/uv.lock` added.
- **Tests added:** `test_eiscp.py::test_parse_eiscp_payload` (data_size bound cases rewritten: `!1PWR01XYZ` with data_size=7; a trailing second frame with no EOF byte), `::test_parse_round_trips_the_packet_builder`, `::test_power_on_and_select_airplay_orders_pwr_remember_then_select`, `::test_power_on_and_select_airplay_without_remember_is_the_bare_pair`; `test_packaging_manifest.py::test_all_src_modules_are_declared_in_py_modules`.
- **Critic finding (accepted, fixed):** the two original data_size cases were inert — each had a `\x1a` EOF byte before any out-of-bound bytes, so the EOF split hid the bound. Rewritten without EOF in the out-of-bound bytes; under the mutation `data[16:16+data_size]` → `data[16:]` both go red (returned `PWR01XYZ` / `PWR01\r\n!1PWR00`), restored byte-for-byte (cmp), suite green.
- **Mutation testing:** 5 mutations, all red. Airplay pytest: 33 passed.
- **Gate:** `make test-local` exit 0 — but it does NOT collect `airplay/tests` (log never mentions airplay), so the explicit airplay pytest run is the real gate for this unit.
- **Deferred:** unit 10-B (`session_health.py`); VM `deploy-vm` + `test-all` sidecar start/`/status` check; Pi `update-pi` from a clean workspace (Maz). Wiring `airplay/tests` into `make test-local` is worth a follow-up.

## Comments (2026-09-28, scratch-loop, opus-implementer + adversarial-critic) — 10-B landed

- **Done (10-B):** new `airplay/src/session_health.py` — frozen `SessionHealth(started, last_audio, latched)` + pure `reset(now)`, `note_audio(state, now)`, `mark_stale(state)`, `is_stale(state, now, window)` (keeps the `last_audio or started` fallback, strict `>`). `AirplaySession` holds one `self._health`; `_note_audio`/`_mark_stale`/`_is_stale` are thin wrappers (reader callback signatures unchanged); the duplicated reset in `_restart_stream` and the fresh-start branch of `start_session` is now one `session_health.reset(time.monotonic())` each. `session_health` added to py-modules. Behaviour unchanged: 30 s window, `RADIOBOX_AIRPLAY_STALE_SECS`, `note_audio` does not clear the latch.
- **Tests added:** `test_session_health.py::test_is_stale_table` (7 rows: never started, inside window, exactly at window, past window no audio, recent audio overrides old start, old audio past window, latched with fresh audio), `::test_note_audio_stamps_but_does_not_clear_latch`, `::test_mark_stale_latches`, `::test_reset_clears_all_three`; `test_helpers.py` wiring tests no longer poke private stamps, plus post-`_restart_stream` not-stale and fresh-start-after-latched-stop not-stale assertions. Red first (`ModuleNotFoundError`), then green.
- **Mutation testing:** 13 mutations, all red (incl. dropping the fresh-start reset, `note_audio` clearing the latch, `>` → `>=`). Airplay pytest: 43 passed (was 33).
- **Gate:** `make test-local` exit 0 (still does not collect `airplay/tests`; the explicit airplay pytest run is the real gate).
- **Deferred:** VM `deploy-vm` + `test-all` sidecar start/`/status` check; Pi `update-pi` from a clean workspace (Maz); wiring `airplay/tests` into `make test-local`.

# wake-word-loop: write the missing tests (65 gaps, 19 major, of which 2 have no test at all)

Status: done (2026-11-24: no gap of this work order is left in `.scratch/spec-traceability/TEST-GAPS.md`; what could not be proven is in `SET-ASIDE.tsv`) — was: ready-for-agent (work order over `.scratch/spec-traceability/TEST-GAPS.md`; a landed unit does not change this line, progress is in Comments. Maz, 2026-11-22: "test gaps can be ready for agent")
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 1)

The list, with the code location and the target test file for each gap, is the
`wake-word-loop` section of `.scratch/spec-traceability/TEST-GAPS.md`. That file is
generated; this ticket is the work order.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested, so the usual change is an extra assertion or one more case in an
existing test file.

## Order

Work the gaps, in the order `TEST-GAPS.md` lists them for
`wake-word-loop`:

1. major gaps where no test covers the scenario at all;
2. major gaps where a test covers part of it;
3. minor gaps.

"Major" means a regression would change what someone hears or whether a
spoken command works. Skip a gap whose scenario can only be proven against
real hardware or a live model; note it under Comments.

## Rules for every unit

- **Mutation-test the new test.** Break the code path it claims to cover,
  confirm it goes red, restore the code byte-for-byte, confirm green. A test
  that has not been seen to fail does not count.
- **A new test that fails on unchanged code is not a test gap.** "The code
  implements it" was a judgement from reading the code. If the honest test is
  red, stop, do not adjust the test to pass, set this unit aside with a note
  under Comments, and report it: the scenario goes back to adjudication as an
  out-trade.
- **Link it.** Put `// spec: <scenario id>` above the test and add the ledger
  row as verified by mutation:
  `python3 scripts/spec_trace.py apply --by <who> <links file>` then
  `python3 scripts/spec_trace.py promote --method mutation --by <who> <scenario id>`.
  A links file is `{"capability": ..., "chunk": ..., "rows": [{"scenario_id",
  "verdict": "linked", "tests": [{"file", "test_name", "line"}], "reason"}]}`
  (`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).
- Regenerate the list afterwards:
  `python3 .scratch/spec-traceability/tools/gen_test_gaps.py`.
- Do not edit `openspec/specs/` from this ticket. If a scenario turns out to be
  wrong, that is an out-trade for the main session.

## Unit size and landing (changed 2026-11-22)

A unit is a group of gaps for one capability that go in the same test file,
not a single gap; the run that works this ticket lists its units. One gap per
iteration would take the loop hundreds of hours.

When a unit lands, do not change the Status line and do not mark this ticket
done: it stays `ready-for-agent` until its part of `TEST-GAPS.md` is empty. Add
one Comments entry per unit naming the scenarios linked and the scenarios set
aside (red on unchanged code, or provable only on hardware), with the reason.
Regenerate `TEST-GAPS.md` and commit it with the unit.

## Comments

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U25

Linked wake-word-loop/satellite-container-ships-the-canned-phrase-set-including-the-tick-cue to
test_container_ships_canned_set_and_loader_reads_manifest in
satellite/tests/test_canned_image_contents.py (`# spec:` tag on line 40), verified by mutation.

Test checks: Containerfile COPY goes to the loader's default dir; .containerignore strips no
canned file; every manifest id has a committed WAV with boop and tick under [cues]; and
(critic fix, Option A) a fresh interpreter (`sys.executable -c`, RADIOBOX_CANNED_DIR=<repo>/sounds/canned,
PYTHONPATH=satellite/src) imports `canned`, and the test asserts `_ACK_PATHS` equals the manifest
[acks] WAVs (non-empty) and `_CANNED_BY_ID` keys equal every manifest id with tick/boop mapped.
Subprocess chosen over importlib.reload to avoid leaking state to other tests.

Mutations all red and restored byte-for-byte: canned.py:76 `_ACK_PATHS = []`; `.get("markers", [])`;
line 75 `= {}, {}`; `_load_manifest_views(Path("/nonexistent"))`; `by_id[phrase_id] = wav` -> `pass`;
Containerfile COPY dest `/opt/radiobox/cannedX/`; tick.wav removed.

No production code, spec, contract, py-modules changes. TEST-GAPS.md regenerated: 845 gaps, 103 major.
scan --gate exit 0; make test-local exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit U26

Linked wake-word-loop/service-starts-and-remains-in-listening-state to
satellite/tests/test_wakeword_startup.py::test_startup_uses_configured_model_and_device_and_survives_capture_stall
(`# spec:` tag there; ledger row verified/mutation). Critic finding fixed: the test now runs the real
start-up path. It sets RADIOBOX_WAKE_ENABLED/INPUT/CAPTURE_DEVICE/MODEL and RADIOBOX_ORCHESTRATOR_URL and calls
wakeword.main() (config.load_config, enabled gate, detect_loop.run_loop). run_health_server is stubbed;
idle_forever raises AssertionError; _Done is a BaseException. Fakes: recording Model, real capture.alsa_frames
over a fake InputStream giving 2 frames per open then stalling.
Asserts: wakeword_models == ['custom_wake_model']; InputStream device == configured device; >=2 opens and 5 frames consumed.

Mutations all red, restored byte-for-byte: inverted enabled gate (wakeword.py:79); wrong env name for
WAKE_MODEL (config.py:251) and WAKE_CAPTURE_DEVICE (config.py:249); hardcoded model (detect_loop.py:177) and
device (detect_loop.py:221); capture.py stall break->return.
Tests only; no production change. scan --gate exit 0; TEST-GAPS.md regenerated (844 gaps); make test-local exit 0.
Nothing deferred.

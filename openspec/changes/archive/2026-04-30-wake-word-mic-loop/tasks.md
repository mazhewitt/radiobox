## 1. Wakeword service skeleton (vm/satellite)

- [x] 1.1 Create `satellite/` directory with a Python project layout (pyproject.toml or requirements.txt) pinning OpenWakeWord and a small HTTP client (`httpx` or `requests`).
- [x] 1.2 Add `satellite/src/wakeword.py` entrypoint that loads config from environment, picks input source (`alsa` or `fixture`), and prints a startup line so it's visible in `journalctl`.
- [x] 1.3 Implement an ALSA capture loop using `pyaudio`/`sounddevice` reading from `RADIOBOX_WAKE_CAPTURE_DEVICE` at the OpenWakeWord-expected sample rate.
- [x] 1.4 Implement a fixture input loop reading `RADIOBOX_WAKE_FIXTURE_PATH` and feeding the same in-memory frames into the detector.
- [x] 1.5 Wire OpenWakeWord detection with `RADIOBOX_WAKE_CONFIDENCE` threshold; on detection, capture the next `RADIOBOX_WAKE_CAPTURE_MS` of audio into a single mono WAV buffer.
- [x] 1.6 POST the captured WAV to `${RADIOBOX_ORCHESTRATOR_URL}/listen` as multipart with form fields `source=wakeword`, `capture_ms`, `wake_confidence`, `wake_model`; log response/error and return to listening on failure (no retry).
- [x] 1.7 Honour `RADIOBOX_WAKE_ENABLED=false` by entering an idle state instead of opening the capture device or running the detector.

## 2. Wakeword container packaging (vm/satellite)

- [x] 2.1 Add `satellite/Containerfile` based on a slim Python image; install ALSA dev libs, OpenWakeWord, and runtime deps; bake the default wake-word model (decided at implementation time — see design.md OQ1).
- [x] 2.2 Add `satellite/.dockerignore` mirroring the resolver/orchestrator patterns.
- [x] 2.3 Add `deploy/satellite/build-and-push-wakeword.sh` mirroring `build-and-push-piper.sh` (build → `podman save | ssh vm podman load` → restart unit).
- [x] 2.4 Add `deploy/satellite/quadlets/radiobox-wakeword.container` with `Network=host`, `AddDevice=/dev/snd`, `EnvironmentFile=/etc/radiobox/wakeword.env`, and the wakeword container user added to the `audio` group.
- [x] 2.5 Update `deploy/satellite/provision-guest.sh` to install the new Quadlet source and write `/etc/radiobox/wakeword.env` with all variables specified in the wakeword-packaging spec (orchestrator URL, model, capture ms, capture device, input mode, fixture path, enabled flag, confidence).
- [x] 2.6 Document the build/deploy loop in `deploy/satellite/README.md` (install, env-file edits, log-watching).

## 3. Orchestrator `/listen` source field (vm)

- [x] 3.1 Extend `crates/radiobox-orchestrator/src/http.rs` `post_listen` to read optional multipart fields `source`, `capture_ms`, `wake_confidence`, `wake_model`; default `source=cli`.
- [x] 3.2 Include the source and capture metadata in tracing/log spans for `/listen`; do not include them in the response envelope (keep it diagnostic).
- [x] 3.3 Add a unit test asserting that a `/listen` request without a `source` field is processed as `source=cli` and the response envelope is unchanged.
- [x] 3.4 Add a unit test asserting that a `/listen` request with `source=wakeword` and capture metadata produces the same response envelope as a `source=cli` request for an equivalent WAV.

## 4. Verifier coverage (vm/satellite)

- [x] 4.1 Add a probe to `deploy/satellite/verify.sh` that asserts `radiobox-wakeword.container` is present in `/etc/containers/systemd/`.
- [x] 4.2 Add a probe that asserts `systemctl is-active radiobox-wakeword.service` reports active when `RADIOBOX_WAKE_ENABLED=true`.
- [x] 4.3 Add a probe that asserts the configured ALSA capture device is visible from inside the container (e.g. `arecord -l` in `podman exec`). **Conditional:** the probe is skipped on hosts where `/dev/snd` is not present (Lima vz CI) — those hosts validate fixture mode only.
- [x] 4.4 Add a fixture round-trip probe: temporarily set `RADIOBOX_WAKE_INPUT=fixture` with a known fixture, restart the unit, assert the orchestrator `/listen` was called and the resolver `/state` reports `playing` for the expected station, then restore prior settings.

## 5. Integration tests (vm)

- [x] 5.1 Add a fixture WAV under `sounds/` containing a wake word followed by "play Radio 4" suitable for the chosen wake-word model and Gemma's audio encoder.
- [x] 5.2 Add an end-to-end integration test (in `crates/radiobox-orchestrator/tests/` or as a deploy-side script) that drives the wakeword service in fixture mode against a running orchestrator + resolver and asserts a `playing` state for `bbc_radio_fourfm`.
- [x] 5.3 Mark the test gated on the same env flags the rest of the live-pipeline tests use, so CI without external services skips it cleanly.

## 6. Lima vz CI adaptation (vm/satellite)

The slice's terminal validation runs on a Lima vz guest with no audio HW. Three adapter changes land here so the existing fixture round-trip works there cleanly. (Live mic + speaker validation is **out of scope** for slice 9 — see slice 9.5 in `TODO.md`.)

- [x] 6.1 Make `/dev/snd` passthrough conditional in the wakeword Quadlet: provisioner emits `radiobox-wakeword.container` with `AddDevice=/dev/snd` + `GroupAdd=audio` on hosts where `/dev/snd` exists, and without those lines on hosts where it doesn't (e.g. vz). Mirror the conditioning into the resolver and Piper Quadlets so the full stack starts cleanly on vz.
- [x] 6.2 Provision a Lima vz instance (`VM_TYPE=vz LIMA_AUDIO_DEVICE='' deploy/vm/bootstrap_lima_vm.py`) and run `deploy/satellite/setup.sh` against it. Audit which probes pass, fail, or correctly skip; capture deltas in slice notes for follow-up.
- [x] 6.3 Run `deploy/satellite/tests/wakeword-fixture-e2e.sh` against the vz guest. The slice's done-when criterion is this script exiting 0 on a vz target.
- [x] 6.4 Verifier ZW3 (capture device visibility, task 4.3) is gated to only run when the host exposes `/dev/snd`; on vz the probe reports `skip` rather than `fail`.
- [x] 6.5 Switch the canonical dev VM driver from qemu to vz: update `deploy/vm/bootstrap_lima_vm.py` so the documented/default path provisions a vz guest (no `LIMA_AUDIO_DEVICE` required, no `linux-image-arm64` kernel swap), update `deploy/vm/VM-REQUIREMENTS.md` to drop qemu-as-required language and explain that audio I/O lives in UTM (slice 9.5) and Pi (slice 10), and update `deploy/satellite/README.md` operator notes accordingly.
- [x] 6.6 Retire the qemu-only dev VM and its audio-shim artifacts once vz fixture e2e (6.3) is green: `limactl delete radiobox-lima-validate-qemu`; remove `deploy/vm/qemu-shims/`, `deploy/vm/restart-with-mic.sh`, and `deploy/vm/share/qemu/` (introduced during the slice-9 audio-input investigation, superseded by the vz pivot); update `resolver/.env` `VM_INSTANCE_NAME` to point at the new vz instance.

Slice 6 validation note: `timeout 300 bash deploy/satellite/setup.sh`, `timeout 300 bash deploy/satellite/verify.sh`, and `timeout 300 bash deploy/satellite/tests/wakeword-fixture-e2e.sh` pass against `radiobox-lima-validate-vz`. vz correctly skips ALSA `/dev/snd` probes. Verifier J/K/L forced Gluetun restart probes are skipped on the Lima vz fixture target because they are browser-netns recovery probes outside slice-9 fixture validation and can make the VPN unavailable long enough to exceed the five-minute validation cap.

## 7. Documentation and slice closure

- [x] 7.1 Update `DESIGN.md` Current State + Gaps: wake-word architecture is live and CI-validated on vz; live-mic validation is owned by slice 9.5 (UTM) and slice 10 (Pi). Remove the bare "No wake-word loop" gap; reword to reflect that the architectural piece is in place but live audio is not yet exercised on the laptop.
- [x] 7.2 Update `TODO.md` Slice 9 entry with `[done]` status and delivered bullets matching the actual scope (architecture + fixture CI; no latency number — that lives in 9.5).
- [x] 7.3 Run `openspec validate wake-word-mic-loop` clean before archiving.
- [x] 7.4 Archive the change with `/opsx:archive` once vz fixture e2e is green.

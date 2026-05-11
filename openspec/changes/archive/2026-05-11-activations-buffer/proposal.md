## Why

Roadmap slice S1 (see [design/ROADMAP.md](../../../design/ROADMAP.md)). Today every wake-triggered utterance is processed and discarded — we have no record of what the kitchen actually says to Jarvis, only what the spans tell us about latency. That is fine for performance work and useless for accuracy work. The next slices (S2 skills router, S3 per-skill prompt diet, S-A audio-vs-text spike) all need to be measured against real usage, not against the 58-WAV manual eval corpus alone. Without a buffer of real activations to replay against, every change to the intent layer is a guess.

This change ships the smallest thing that lets us evaluate later changes empirically: a rolling on-disk capture of the last N wake-triggered utterances (audio + ASR transcript + final intent + outcome). It's deliberately scoped to capture-only — no replay tooling, no UI. A one-shot script can be written ad-hoc when an evaluation needs it. The schema is forward-compatible so S2 can fill `intent.skill` properly without migration.

Privacy is not a blocker here — the only Radioboxes are the developer's laptop and the kitchen Pi, and the household has been told. Default **on**; one env flag to turn off per host if that ever changes.

## What Changes

- **NEW** module `crates/radiobox-orchestrator/src/activations.rs` — owns the activation buffer. Public surface: `ActivationWriter::new(config) -> Self` and `ActivationWriter::record(&self, event: ActivationEvent)`. `record` is fire-and-forget: spawns a tokio task and returns immediately.
- **NEW** `ActivationEvent` struct populated by the `/listen` handler at the end of each turn. Contents map directly to the JSON schema below.
- **MODIFIED** `crates/radiobox-orchestrator/src/http.rs` `post_listen` handler — at the end of the request lifecycle (success and error paths both), build an `ActivationEvent` from the request bytes + ASR result + intent result + outcome and call `record`. The `try_asr_fast_path` outcome enum is extended to carry the ASR transcript and `dur_ms_server` back to the caller so they can be recorded (today they are dropped after the regex match runs).
- **NEW** config knobs on `Config`:
  - `RADIOBOX_ACTIVATIONS_ENABLED` (default `true`) — master switch. On everywhere; flip to `false` per host if needed.
  - `RADIOBOX_ACTIVATIONS_DIR` (default `/var/lib/radiobox/activations`) — writable directory.
  - `RADIOBOX_ACTIVATIONS_CAP` (default `100`) — FIFO entry cap.
  - `RADIOBOX_ACTIVATIONS_MAX_WAV_BYTES` (default `400000` ≈ 12.5 s of 16 kHz mono 16-bit PCM) — drop oversized WAVs rather than save them, so a stuck mic can't fill disk.
- **NEW** named Podman volume `radiobox-activations` declared in the Quadlet stack and bind-mounted into the orchestrator container at `/var/lib/radiobox/activations`. Survives container restarts; not synced anywhere.
- **MODIFIED** `deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2` — add the volume mount.
- **MODIFIED** `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2` — add the four new env vars with defaults from inventory variables.
- **MODIFIED** `deploy/ansible/roles/quadlet_install/templates/` — add a `radiobox-activations.volume` Quadlet so the named volume is declared alongside the others.
- **NEW** `.gitignore` entry covering the dev-default path (`~/radiobox/activations/`) for laptop runs.
- **NEW** spec capability `activations-buffer` describing the on-disk schema, eviction policy, opt-in default, and the recorded-fields contract that S2 will refine.

## Capabilities

### New Capabilities

- `activations-buffer`: rolling on-disk capture of the last N wake-triggered utterances (audio + ASR + intent + outcome) on the orchestrator host, opt-in per deployment, never synced off the host. Strictly capture-only — replay/eval tooling is out of scope for this slice.

## Impact

- **Code**: ~150 LOC of orchestrator: `activations.rs` (writer + FIFO eviction + JSON serialisation), `Config` additions, three call sites in `http.rs` (success-after-asr-regex, success-after-gemma, error paths). ~50 LOC of tests (unit tests for FIFO eviction and oversized-WAV rejection; one integration test that drives `/listen` and asserts the activation file appears).
- **Wire format**: none. No new HTTP endpoints, no proto changes. Pure local-disk side effect.
- **Configuration**: four new env vars on the orchestrator (capture is on by default; opt-out per host with `RADIOBOX_ACTIVATIONS_ENABLED=false`). No changes to satellite or resolver config.
- **Dependencies**: no new crates. Uses existing `tokio::fs`, `serde_json`, `uuid`, `chrono`.
- **Deployment**: one new named volume on the Pi+UTM Quadlet stack. One playbook run picks it up. Capture starts immediately on the next `/listen` after the deploy.
- **Risk**: Low. Isolated module, default-off, fire-and-forget writes can't block the user-facing path. The interesting risk is that the `try_asr_fast_path` refactor (to thread the transcript out) accidentally regresses the existing fast-path; covered by re-running the existing eval corpus.
- **Privacy**: Audio is written to a local volume only — never copied off the device, never synced. Volume is in the host's standard data path so removing the volume removes all captured audio. The household is informed; the kitchen Pi and the developer's laptop are the only Radioboxes. Per-host opt-out is wired (`RADIOBOX_ACTIVATIONS_ENABLED=false`) for any future deployment with different consent posture.
- **Out of scope**: Replay tooling, eval scripts, dashboards, multi-host aggregation, retention longer than `cap` entries, encryption at rest. Any of these can be added later as separate proposals; the schema is forward-compatible.

## Phase

Phase 3 (on-host containers). Adds one named volume to the existing Pi+UTM Quadlet stack. No Phase 4/5 capabilities needed.

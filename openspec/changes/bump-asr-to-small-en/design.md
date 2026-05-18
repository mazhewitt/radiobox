# Design: bump ASR model from base.en to small.en

## Context

The Mac Studio ASR server (`radiobox-asr-server`, LaunchDaemon `co.radiobox.asr-server`, port 8645) loads a GGML whisper.cpp model at startup via `RADIOBOX_ASR_MODEL_PATH` and reports `RADIOBOX_ASR_MODEL_ID` back to clients in every gRPC response. Today both variables point at `ggml-base.en.bin`. The orchestrator client on the Pi calls this server with a **1500 ms** client timeout (`RADIOBOX_ASR_TIMEOUT_MS`, set in `deploy/ansible/inventory/group_vars/pi.yml` and `laptop_vms.yml`; the Rust code default of `500` was deliberately overridden in production by commit 90f37c2 on 2026-05-15 — "bump UTM client timeout 500ms → 1500ms" — to absorb laptop base.en cold-start jitter where an 875 ms decode tripped the prior 500 ms ceiling).

The 2026-05-18 activations dump (39 captures, 12 of which timed out **at the 1500 ms boundary** and 14 of the remaining 27 had `Jarvis`-related misrecognitions) is the first time we have a full day of real household audio to evaluate against. Running those same WAVs through `mlx-community/whisper-small.en-mlx` on the laptop with the production `initial_prompt` of `"Stop, Jarvis, Avicii, Charli XCX, a-ha, The Weeknd, Placebo, Blur, Daily Mix, Release Radar, BBC, Radio 4, Radio 6 Music, Spotify."` produces correct or near-correct transcripts on every captured utterance — including all 12 production timeouts and every garbled "Jarvis" turn.

The 1500 ms timeouts are not a "warm decode is too slow" signal — base.en's warm p50 is ~159 ms on M1 Max. They're either contention (Ollama gemma4:e4b is the resident memory hog on the same Mac Studio), Metal kernel cache eviction, or process-level stalls. Either way the user-visible failure mode is the same: the orchestrator drops the transcript and either falls back to gemma audio (which often hallucinates) or silently fails.

Constraint: the orchestrator's 1500 ms client timeout is upstream of LLM routing, skill execution, and TTS, but it is a generous ceiling — the design lever is *accuracy* (which transcripts the model emits), not p50 latency. Small.en's measured laptop-warm of ~113 ms (M4 Pro spike) extrapolates to ~450 ms on M1 Max — comfortably within 1500 ms even with 700 ms of cold-start or contention headroom. The thing we actually need to verify on the real hardware is that small.en doesn't make the *tail* (p95, cold) breach 1500 ms more often than base.en does today.

## Goals / Non-Goals

**Goals:**
- Switch the production model on Mac Studio from `ggml-base.en` to `ggml-small.en` with no orchestrator code changes if measurement allows it.
- Preserve the existing `initial_prompt` vocabulary — it already works for small.en, so no churn there.
- Re-baseline the `asr-server` capability's latency requirement honestly against the new measured numbers on M1 Max, not extrapolated from the laptop.
- Keep the deploy story idempotent: one `make deploy-macstudio` flips the model.

**Non-Goals:**
- Migrating to whisper-MLX, faster-whisper, or any non-whisper.cpp engine. The Rust `whisper-rs` loader stays; only the weights file changes.
- Touching the wakeword model on the Pi.
- Changing the gRPC contract or the `Transcribe` request/response shape.
- Re-evaluating Moonshine / SenseVoice / distil-whisper. Those were already eliminated in the prior spike.
- Replacing the orchestrator's 500 ms client timeout pre-emptively. We bump it only if measurement says we have to.

## Decisions

### D1 — Stay on whisper.cpp / GGML, just change the model file

We already ship a Rust whisper-rs server with Metal + CoreML features wired in and an idempotent Ansible model-download step. small.en is the same engine, same family, same loader path — the only changes are the URL, the filename, the sha256, and the model-id string. No code path that hasn't been load-tested in production changes.

Alternatives considered:
- **mlx-whisper** — faster on Apple Silicon (laptop measurement: 113 ms M4 Pro, vs whisper-rs's ~159 ms M1 Max on the smaller model) but introduces a Python runtime on the Mac Studio that nothing else currently depends on, and the cold-start path is different. Rejected for scope: a separate change.
- **distil-whisper / whisper-large-v3-turbo** — bigger jumps but each adds variables (distil is a different family; turbo is large-v3 with a smaller decoder). Rejected; small.en is the smallest move that demonstrably fixes the observed WER.

### D2 — Pin the model URL and sha256 in `mac_studios.yml`, parallel to base.en

The base.en download already lives in `deploy/ansible/inventory/group_vars/mac_studios.yml` with both URL and sha256 (`a03779c...d002`). We replace those two values plus `radiobox_asr_model_filename` and `radiobox_asr_model_id` in-place, in one commit. The download role already handles "different filename → fetch + checksum-verify", so no role logic changes.

Why pinning matters: HuggingFace model files have moved silently in the past; the sha256 is the only thing keeping the deploy reproducible.

### D3 — Measure on real M1 Max; the 1500 ms client timeout is the ceiling, not 500 ms

The current `asr-server` spec's **Transcription latency budget** requirement says `p50 < 200 ms warm` and explicitly notes this was measured (not extrapolated) at ~159 ms on M1 Max for base.en. The spike's small.en number is 113 ms on M4 Pro, and the M1 Max-vs-M4 Pro ratio for whisper.cpp Metal was ~4× on base.en. Naively extrapolating: ~450 ms on M1 Max for small.en. Against the **1500 ms deployed client timeout**, that's ~3× headroom — not the "right at the boundary" risk the earlier draft of this design assumed.

The earlier draft was built on the wrong premise: it treated 500 ms (the Rust code default) as the ceiling, but the deployed Ansible inventory has carried `radiobox_asr_timeout_ms: "1500"` since commit 90f37c2 on 2026-05-15, precisely so that occasional 800–1000 ms cold-start decodes don't false-positive as outages. So the ceiling we're actually measuring against is 1500 ms.

The plan:
1. Deploy small.en to Mac Studio.
2. Run the change-local ASR eval harness (built in D4 below) against the live server — this gives us both transcript-level pass-rate and per-call decode latency (server-measured `dur_ms` from the gRPC response) on real hardware.
3. **If warm p50 < 800 ms AND timeout rate ≤ 15%**: ship. No orchestrator change. Update the spec's latency requirement to the actual measured number.
4. **If warm p50 is 800–1300 ms AND p95 ≤ 1500 ms AND timeout rate ≤ 15%**: ship, but flag in the spec that the tail is uncomfortably close to the timeout and open a follow-up to investigate (Metal kernel cache size? Ollama co-tenancy? short-utterance batching?).
5. **If warm p50 > 1300 ms OR p95 > 1500 ms OR timeout rate > 15%**: abort. This is the hard stop — at this point small.en is breaching the timeout under normal warm conditions and the accuracy win is canceled out by turns falling back to gemma.

Why 1300 ms is the p50 ceiling and not 1500 ms: the harness runs from the laptop (~2 ms LAN to Mac Studio), but the production critical path is Pi → Studio (~200–350 ms LAN per `deploy/ansible/inventory/group_vars/pi.yml` notes) plus a per-call gRPC channel setup that adds another ~200–350 ms (a known follow-up, see Open Questions). So a 1300 ms server-side p50 lands at ~1750–1950 ms wall time from the Pi — already over 1500 ms in the worst case. The 200 ms margin between the gate (1300) and the timeout (1500) is therefore *generous*; if anything it's too generous given the channel-per-call overhead. Tightening it further is left to follow-up work that fixes the channel-per-call issue first.

Why a timeout-rate gate at all: the harness computes p95 only over the calls that returned successfully (timeouts are by definition not in the latency distribution). Without a separate timeout-rate gate, a model that times out 50% of the time but is fast on the rest would show a happy p95. The 15% threshold is a touch generous — base.en hit 31% in the 2026-05-18 dump, so anything under that is an improvement; but 15% leaves room to interpret "this is real progress" without rubber-stamping a model that times out one turn in five.

The 1500 ms timeout is *not* something we're going to touch in this change. It was tuned three days ago against base.en's observed cold-start jitter; bumping it again would muddy the signal from this swap. If small.en needs more than 1500 ms warm we should reject small.en, not relax the timeout — a 1500ms+ ASR pipeline burns the rest of the wake→speak→ack budget.

Alternatives considered:
- **Bump the client timeout to 2000 ms pre-emptively.** Would absorb whatever small.en's tail looks like on the Mac Studio, but it conflates two questions — "is small.en fast enough?" with "is the timeout right?" — and the timeout was already tuned for the *other* model. Rejected.
- **Tighten the timeout back to 500 ms once small.en lands.** Would re-introduce the cold-start false-positives that 90f37c2 fixed. Rejected.

### D4 — Build an ASR-only eval harness; reuse `sounds/manifest.toml`'s transcripts as ground truth

The earlier draft of this design assumed `crates/radiobox-asr-server` already had an ASR pass-rate test (referencing task 8.3 of the whisper-asr-server change). That assumption was wrong on inspection: task 8.3 produced `scripts/eval-orchestrator.py`, which exercises the full `/listen` → gemma path end-to-end and grades on tool/entity routing, not on ASR text accuracy or per-call decode latency. `crates/radiobox-voice/tests/eval_corpus.rs` is similarly end-to-end and gated on Ollama. Neither answers "how accurate and how fast is the ASR server in isolation?" — the question this change actually needs to answer.

So we build a small, change-scoped harness:
- A Rust binary in `crates/radiobox-asr-server/src/bin/` (next to `server.rs`) that uses the existing `radiobox-asr-client` crate, reads a TOML manifest of `(wav_path, expected_transcript)` entries, POSTs each to the live ASR server, and emits per-call `(file, expected, actual, dur_ms, exact_match, normalized_match)` rows to stdout/CSV. Exact match is case-folded equality after stripping punctuation; normalized match collapses whitespace and ignores trailing punctuation.
- The manifest is assembled from two sources:
  1. The existing `sounds/manifest.toml` entries that already carry a `transcript = "..."` ground-truth field (the bulk; ~60 entries).
  2. A change-local `eval-manifest.toml` listing the 39 WAVs from `.scratch/asr-analysis-2026-05-18/wavs/` with hand-corrected transcripts (the new evidence).
- To get the ≥100 calls needed for p50/p95 stability, the harness loops the combined manifest twice — first pass discarded as warm-up, second pass is the recorded run.

The harness lives in the crate because `radiobox-asr-client` is a Rust crate, not because we expect it to become permanent infrastructure. It is shipped as part of *this* change for *this* measurement; if a future change finds it useful, that change can promote it.

Alternatives considered:
- **Cherry-pick today's 39 WAVs as the gate.** Too small a sample, and biased toward the failures that motivated the change. Today's clips supplement, they don't replace.
- **Python script with `grpcio` stubs.** Avoids touching the Rust crate, but adds Python protobuf generation, a venv on the deploy controller, and an alternate transport path. The Rust binary reuses the same client the orchestrator uses, which is the more honest measurement.
- **Reuse `scripts/eval-orchestrator.py`.** Different question. End-to-end orchestrator latency includes ASR + regex + (sometimes) gemma + resolver dispatch; it cannot isolate ASR p50 because the slow turns dominate it.

## Risks / Trade-offs

- **[Risk] Warm p50 or p95 breaches 1500 ms client timeout on M1 Max** → Mitigation: measure first (D3). Hard abort if warm p50 > 1300 ms or p95 > 1500 ms. Extrapolation says warm p50 lands ~450 ms (3× headroom under the timeout), so this is a tail-risk concern not a likely outcome.
- **[Risk] First-run Metal kernel compile is longer for small.en than base.en** → Mitigation: already documented in the spec's cold-start scenario (up to 240 s acceptable). small.en weights are ~3× base.en (465 MiB vs 147 MiB); expect 2–4 minutes worst case. The LaunchDaemon's `KeepAlive` plus the Ansible deploy's `wait_for: port` with a generous timeout already handles this.
- **[Risk] Mac Studio reboot leaves Ollama not auto-starting (existing known issue, `project_followup_ollama_macstudio_autostart`) and we conflate that with an ASR regression** → Mitigation: deploy is staged — ASR LaunchDaemon comes up before any orchestrator restart, and the eval harness has no dependency on Ollama (it hits ASR's gRPC directly).
- **[Risk] small.en under co-tenancy with the warm gemma4:e4b widens the tail** → The 2026-05-18 dump showed 12/39 base.en turns timing out at 1500 ms — and base.en's warm decode is ~159 ms, so those tails are *not* the model's decode latency, they're system contention. small.en will run on the same hardware under the same contention. If small.en's contention-affected p95 is worse than base.en's was, the swap loses turns to timeout even though decode is correct. This is the most likely failure mode and is exactly what task 3.3's p95 measurement is for.
- **[Trade-off] +318 MiB disk on the Mac Studio model dir** (465 MiB small.en vs 147 MiB base.en) → Acceptable; the dir already lives at `/usr/local/var/radiobox/models`, well off the boot volume's hot path.
- **[Trade-off] We don't ship a base.en fallback path.** A user-flag fallback was considered and rejected — the model file is one env var away from being reverted by re-running ansible with the old vars, so there's no production benefit to a runtime toggle. Memory rule: no backwards-compat shims pre-production.

## Migration Plan

1. Update `deploy/ansible/inventory/group_vars/mac_studios.yml`:
   - `radiobox_asr_model_id`: `whisper.cpp/ggml-small.en`
   - `radiobox_asr_model_filename`: `ggml-small.en.bin`
   - `radiobox_asr_model_url`: `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin`
   - `radiobox_asr_model_sha256`: (fetched + verified during implementation, pinned in the same commit)
2. Run `make deploy-macstudio`. The role downloads small.en, checksum-verifies, `launchctl bootout`s the daemon, `launchctl bootstrap`s with the new env, waits for port 8645.
3. Run the change-local ASR eval harness against the live server; record warm p50, p95, and transcript pass-rate in the change's implementation notes.
4. Update the `asr-server` spec's **Transcription latency budget** requirement to the new measured bound (delta in `specs/asr-server/spec.md`).
5. Soak test for one household-day; compare next day's activations dump to today's as the empirical "did it actually help" check.

Note: this plan deliberately does *not* touch `RADIOBOX_ASR_TIMEOUT_MS`. The 1500 ms value was tuned for base.en cold-start jitter three days ago and is being held constant across the swap so the measurement signal stays clean.

**Rollback:** revert the four group_vars values to base.en, re-run `make deploy-macstudio`. The base.en weights stay in the model dir untouched (the role downloads by filename, doesn't garbage-collect). Total rollback time: one ansible play.

## Open Questions

- Does small.en on M1 Max stay comfortably below the 1500 ms client timeout, both warm-p50 and warm-p95? (Measurement, not design — see task 3.3.)
- Does small.en's p95 under Ollama co-tenancy match or improve on base.en's current p95? (The 12/39 timeouts from 2026-05-18 are the baseline.)
- Should the eval corpus be extended with today's 39 captures before or after the model swap? Resolved: **before**, so both models can be graded on the same audio. Tasks 2.x build that corpus.

## Known follow-ups (out of scope for this change but flagged)

- **gRPC channel-per-call overhead.** `radiobox-asr-client::transcribe` opens a fresh `tonic::transport::Channel` on every call (`crates/radiobox-asr-client/src/lib.rs:44–58`). Measured ~200–350 ms per turn on the Pi → Studio LAN. With small.en's expected decode at ~450 ms, fixing this would cut total ASR wall time roughly in half (~455 ms vs ~750 ms). This is the most impactful unaddressed latency item on the critical path, but it's a separate change (touches the client transport, not the model). Tracked in `.scratch/asr-client-creates-new-grpc-channel-per-call/`.
- **Orchestrator Rust defaults for `RADIOBOX_ASR_TIMEOUT_MS` are stale.** `crates/radiobox-orchestrator/src/config.rs` defaults to 500 ms; `crates/radiobox-orchestrator/src/chime.rs` and `confirmation.rs` hardcode 500 ms. If the Quadlet env template ever fails to set `RADIOBOX_ASR_TIMEOUT_MS`, the orchestrator silently falls back to 500 ms and small.en would start timing out continuously. Out of scope here (no orchestrator code change), but worth a separate ticket to align all four call sites with the deployed 1500 ms.
- Does the soak-day comparison need a structured WER measurement, or is "eyeballing the next day's transcripts" enough for this household-scale project? (Lean toward eyeballing per the simplicity rule.)

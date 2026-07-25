## 1. Pin the medium.en model

- [x] 1.1 Update `deploy/ansible/inventory/group_vars/mac_studios.yml`: set `radiobox_asr_model_id: whisper.cpp/ggml-medium.en`, `radiobox_asr_model_filename: ggml-medium.en.bin`, `radiobox_asr_model_url: https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.en.bin`, `radiobox_asr_model_sha256: cc37e93478338ec7700281a7ac30a10128929eb8f427dda2e865faa8f6da4356` (verified 2026-07-25 against the exact 1,533,774,781-byte file used in the benchmark). Update the surrounding comment to note the bump from small.en and that small.en's sha256 stays documented for one-revert rollback.
- [x] 1.2 Update `Makefile`'s `asr-server-dev` target: default model path becomes `$HOME/.cache/radiobox/models/ggml-medium.en.bin`, download URL and `##` help text updated to match, so dev and prod don't drift.
- [x] 1.3 Check `deploy/ansible/inventory/group_vars/laptop_vms.yml` and `pi.yml` for any small.en/model-id references that need to move in lockstep. Neither file references the model id/filename/url/sha256 (only `mac_studios.yml` and the `Makefile` dev target do) — no changes needed there.

## 2. Write the OpenSpec change

- [x] 2.1 `proposal.md` — Why (F2/F3/F7 accuracy failures + small.en's 3/30 timeout rate), the measured decision table, why distil-large-v3 is disqualified, and the sibling coupling with issue 03 (fuzzy wake-prefix strip).
- [x] 2.2 `specs/asr-server/spec.md` delta — re-baseline the **Transcription latency budget** requirement to medium.en's measured p50/p95 with margin, keep the `RADIOBOX_ASR_TIMEOUT_MS` untouched, update the **Deployment** requirement's pinned model wording to medium.en.

## 3. Verify

- [x] 3.1 Build the eval harness: `cargo build --release -p radiobox-asr-server --bin eval-asr --features eval-harness`. — Done, clean build.
- [x] 3.2 Run the eval-asr gate against the bench server (medium.en already loaded on the Mac Studio) with the archived sounds+small.en manifest, and separately with the 2026-07-24 30-clip household corpus manifest. Confirm 0 timeouts and warm p50/p95 within the new spec bounds (p50 < 1100 ms, p95 < 1400 ms). — Done. Archive manifest run: p50=537 ms, p95=620 ms, 0/37 timeouts, gate PASS. Household-clips run: p50=572 ms, p95=671 ms, 0/30 timeouts, gate PASS. (Numbers recomputed directly from the per-call CSVs — `scratchpad/gate-medium-{archive-manifest,clips}.txt` — after the first write-up transcribed slightly different figures.) (The bench server on port 8646 had exited since the triage measurement; restarted it via `~/asr-bench/run-bench-servers.sh`'s medium.en invocation over SSH before running the gates. Also worked around a pre-existing broken relative path in the archived `eval-manifest.toml` — it was written assuming one fewer directory level of nesting than the change's actual archive location, so `../../../` under-resolves by one level; used a path-corrected scratch copy of the manifest content rather than editing the archived file.)
- [x] 3.3 `make test-local` passes. — Done, exit=0, 427 vitest + 133 python + 223 pytest + xvf_flash gate all green.
- [x] 3.4 `openspec validate bump-asr-to-medium-en` (if the CLI is available). — Done, CLI available, "Change 'bump-asr-to-medium-en' is valid".

## 4. Follow-up clarify decider coupling (found by the test-all gate)

- [x] 4.1 Fix `deploy/satellite/tests/follow-up-clarify-e2e.sh` class 3 regression:
      medium.en's differently-shaped transcript of "BBC Radio 4" flipped the
      `GemmaDecider` classification from `command` to `unrelated`. Made the
      OPEN-prompt station-reply path deterministic instead —
      `crate::follow_up::resolve_decision` short-circuits to `Command` via
      `BbcSkill::claims_live_station` (the BBC regex claim machinery, casing/
      punctuation-insensitive) before consulting Gemma. See proposal
      "Follow-up clarify decider coupling" for the mechanism.
- [x] 4.2 Unit tests in `crates/radiobox-orchestrator/src/follow_up.rs`
      (`resolve_decision_*`): both transcript shapes ("bbc radio 4" and "BBC
      Radio 4.") classify as `Command` WITHOUT the decider being consulted
      (asserted via a call-counting fake `FollowUpDecider`); an ambiguous
      reply and a closed-prompt station reply still consult the decider;
      stop/dismissal precheck short-circuits unchanged.
- [x] 4.3 Live A/B against the real orchestrator on the dev VM with medium.en
      loaded (`deploy/satellite/tests/follow-up-clarify-e2e.sh`) — run twice
      to guard against Ollama KV-cache session nondeterminism. Both runs
      green (classes 3/1/4 + one-hop), 2026-07-25.

## 5. Deploy

- [x] 5.1 Run `make deploy-macstudio`; confirm Ansible downloads `ggml-medium.en.bin`, sha256-verifies it, restarts the LaunchDaemon, and waits successfully on port 8645. This is the change's completion gate — it is also the first real exercise of the cold-start path for medium.en (the 240 s/300 s bounds are carried forward from small.en, see proposal Impact). Rollback if it fails: one-commit revert of the four group_vars + `make deploy-macstudio` (small.en weights are still on disk). — Done 2026-07-25: deploy green (ok=21 failed=0; first attempt hung on a dead ssh after a laptop network change, second attempt completed — download skipped via checksum since the model landed in attempt 1). LaunchDaemon restarted on port 8645 with medium.en; cold-start path was benign (port bound quickly, compile paid lazily). On-box eval gate vs 127.0.0.1:8645: p50=736 ms, p95=941 ms, 0/30 timeouts — PASS.
- [x] 5.2 After deploy: delete the bench leftovers on the Studio (`~/asr-bench/`, and the bench server on :8646 if still running). — Done 2026-07-25: bench server on :8646 killed (pid 56147), `~/asr-bench/` and `~/asr-gate/` removed.

Tasks run in order. Each numbered group is one agent-sized unit unless marked **[human]**. Every behaviour task is test-first: write the failing test, see it fail for the right reason, then make it pass. Until task 6.3, the code default `RADIOBOX_RANKER_BACKEND=gemma` keeps every step behaviour-neutral.

## 0. Decisions owed before code

- [x] 0.1 **[human]** Maz answers the open questions in `design.md` (1 to 6), or accepts the proposed defaults. Record the answers in `design.md`. Done 2026-11-24: the proposed defaults are accepted (`design.md`, "Decided 2026-11-24"). Questions 4 and 5 are facts, settled by tasks 1.4 and 1.1.

## 1. Kev service on the Studio (mac-studio)

- [x] 1.1 Read Kev at commit `0fe8fc97`: the `kev.serve` flags (host, port, temperature), whether it has a health route, and the exact `GET /v1/models` and `POST /v1/systemone` reply shapes. Find the Hugging Face revision of `jaredpalmer/kev-4b` that the spike loaded. Update design D2, D7 and open question 5 with what you find. No code. Done 2026-11-26: no `/health` (use `GET /v1/models`); no temperature flag (`KEV_TEMPERATURE` unset keeps the checkpoint's 2.41); the `serve` extra is required; the reply's `confidence` field is not the top probability; adapter revision `6cfce5c2…`, base `Qwen/Qwen3.5-4B-Base` at `1001bb4d…`.
- [x] 1.2 RED: a test in `deploy/_lib/tests/` (pattern: `test_corpus_replay_plist_path.py`) reads the new plist template and asserts: no `UserName` key (runs as root); the program is the synced interpreter `<src>/.venv/bin/python -m kev.serve`, with no shell and no `uv run` (design D7, changed 2026-11-26); `HF_HOME` and `HF_HUB_OFFLINE=1` are set; `KEV_TEMPERATURE` and `KEV_API_KEY` are not; it binds `0.0.0.0:8009`; code and weights are pinned to full revisions; `RunAtLoad` and `KeepAlive` are true. Done 2026-11-26: `deploy/_lib/tests/test_kev_server_plist.py`.
- [x] 1.3 GREEN: role `deploy/ansible/roles/macstudio_kev_server/` (tasks: checkout at the pinned commit, `uv sync --frozen --extra serve`, weights download at the pinned revisions, plist `co.radiobox.kev-server.plist.j2`, reload, health check that waits for the port and asserts `GET /v1/models` reports temperature 2.41 ± 0.01). Add values to `group_vars/mac_studios.yml`. Add it as its own play in `deploy/ansible/macstudio.yml`. Done 2026-11-26; the role has not run against the Studio yet (task 1.4).
- [ ] 1.4 **[human]** Run `make deploy-macstudio`. Then, from the Pi and from the dev VM, `curl http://192.168.1.117:8009/v1/models` and record the result (this also answers open question 4). Record Kev's RSS and `ollama ps` after loading.

## 2. Replayable fixture (no product code)

- [x] 2.1 Write `scripts/kev_ranker_fixture.py`. It holds the 22 ranker cases and their 4 candidate orders from `.scratch/kev-decision-model/spike/cases.py`, builds each request exactly as design D2 says (titles in order, case-insensitive duplicates dropped, `none` last), posts it to a Kev URL given on the command line, and writes one JSON file per call to `crates/radiobox-voice/tests/fixtures/kev-ranker/` with `request`, `response` and the case's accepted answers. It refuses to write if `GET /v1/models` does not report the pinned temperature. Done 2026-11-26. Each file also carries `request_body`, the exact bytes posted, because a parsed JSON object cannot pin key order for task 3.1.
- [x] 2.2 **[human or agent with Studio access]** Run the script against the Studio Kev. Check that the 88 rows reproduce the spike: 84 right, 18 of 20 must-refuse refused, 2 wrong plays. Any difference is a finding: stop and report it. Done 2026-11-26 against a Kev started by hand on the Studio, loopback only, from the pinned commit and weights (the service of task 1.4 is not deployed yet). All 88 choices and top probabilities equal the spike's `studio-kev-4b/ranker.jsonl` rows; the bands at 0.6 / 0.4 give 54 correct plays, 0 wrong plays, 6 asks (4 with the right top choice), 26 correct refusals and 2 false refusals. No row has a title below 0.4 and no row has duplicate titles, so those two paths need unit tests of their own (tasks 3.2 and 4.1).
- [x] 2.3 Add a short README in the fixture folder: how to regenerate, and "never hand-edit". Done 2026-11-26.

## 3. Kev client in `radiobox-voice` (test-first, fixture only)

- [ ] 3.1 RED: request bytes. For every fixture row, the client's serialised request equals the recorded `request`, including key order. This fails on a plain `json!` map, which sorts keys.
- [ ] 3.2 RED: parsing. For every fixture row, the parsed result is `Picked { index, confidence: Some(p) }` for a title or `NoMatch { confidence: Some(p) }` for `none`, with `p` equal to the recorded top probability and `index` pointing at the right candidate after de-duplication.
- [ ] 3.3 RED: failures, against an axum stub. A choice that was not offered, a missing probability and an unparseable body give `Invalid`. A 503 then success is retried once and succeeds. A stub that never answers gives `Err` after 2 attempts, under paused tokio time (no wall-clock waits). An empty title list gives `NoMatch` with no request made.
- [ ] 3.4 GREEN: the client (`crates/radiobox-voice/src/ranker.rs` or a new `kev.rs` beside it). Add `confidence: Option<f32>` to `RankResult::Picked` and `RankResult::NoMatch` (`ranker.rs:49-60`); the Gemma path sets `None`. Update the existing matches (`on_demand.rs:63-69`, `ranker_probe.rs:131-154`, `on_demand_tests.rs`, `tests/eval_corpus.rs`).

## 4. Band mapping in the orchestrator (pure functions)

- [ ] 4.1 RED: unit tests for `classify_llm_outcome` with band thresholds (`on_demand.rs:59-70`): p 0.6 → play, 0.59 → ask, 0.4 → ask, 0.39 → refuse `llm_none`; `none` at 0.1 and at 0.9 → refuse `llm_none`; `Err` with and without a plausible candidate → unchanged (`fallback_no_opinion` asks, `fallback_low_confidence` refuses); `confidence: None` (Gemma) → today's behaviour.
- [ ] 4.2 RED: `verdict_for_outcome` (`on_demand.rs:103-142`): a mid-band pick → `Ambiguous` with trigger `Unsure`; precedence `no_opinion` > `phonetic` > `unsure`; `ConfirmTrigger::Unsure.as_str() == "unsure"`, and the existing disjointness test against every `rank_path` value still holds (`ranking.rs:181-202`).
- [ ] 4.3 RED: the fixture test. Map all 88 fixture rows through the bands at 0.6 / 0.4 and assert the counts in design D3's table: 54 correct plays, 0 wrong plays, 6 asks (4 with the right top choice), 2 false refusals.
- [ ] 4.4 GREEN: implement. Add `ConfirmTrigger::Unsure`. Add a `RankerBands { play_at, ask_at }` type with `from_lookup` (validation and fallback as in design D3).

## 5. Wiring, logs and config (orchestrator)

- [ ] 5.1 RED: config tests in `config/subsystems.rs` for `RADIOBOX_RANKER_BACKEND`, `RADIOBOX_KEV_URL`, `RADIOBOX_KEV_PLAY_AT`, `RADIOBOX_KEV_ASK_AT`, `RADIOBOX_KEV_TEMPERATURE`, `RADIOBOX_KEV_TIMEOUT_MS`: defaults, overrides, invalid band values fall back with a warning, and `kev` with no URL is a startup error.
- [ ] 5.2 GREEN: add the settings to `SubsystemConfig` (`subsystems.rs:27-52`, `61-90`, `test_default`). In `resolve_programme`, replace `VoiceConfig::default()` (`on_demand.rs:482`) with the configured backend.
- [ ] 5.3 RED: an HTTP-level test with a Kev stub serving a fixture reply. Mid-band on a `/listen` turn → `PickFrom` window, the spoken prompt names Kev's choice first, nothing plays. The same reply on `/say` and on the MCP surface → `unknown_entity`, nothing plays. Kev unreachable with a plausible candidate → `PickFrom`; with nothing plausible → refusal. Assert that no request reaches an Ollama stub in any of these.
- [ ] 5.4 RED: log contract. Update `level4_http_e2e.rs::on_demand_rank_path_log_contract_is_unchanged` (or add a sibling) so the rank events carry `ranker`, `ranker_choice`, `ranker_p`, `ranker_band` on Kev answers and none of them on transport or malformed failures, and the `rank_path` value set is unchanged.
- [ ] 5.5 GREEN: emit the attributes on both events (`on_demand.rs:501-525`).
- [ ] 5.6 Move the existing ranker tests that stub `/api/chat` for ranking onto the Kev stub with `RADIOBOX_RANKER_BACKEND=kev`: `tests/level4_http_e2e.rs`, `tests/content_resolution_ollama_unreachable.rs`, `tests/content_resolution_low_confidence_not_found.rs`, `tests/content_resolution_llm_ranked_plausible_subset.rs`, `src/on_demand_tests.rs`. Keep one Gemma-backend test per outcome while the rollback setting exists.
- [ ] 5.7 RED then GREEN (decided 2026-11-24): a `PickFrom` answer whose `follow_up_candidate_id` is in the re-fetched shortlist plays that candidate without calling Kev, even when a Kev stub would answer mid-band.

## 6. Probe, alert and deploy config

- [ ] 6.1 RED: in `ranker_probe.rs` tests, against a Kev stub: a title at any p → ok; `none` → degraded "no match"; malformed → degraded; unreachable → degraded naming the transport; `GET /v1/models` temperature 2.30 with 2.41 configured → degraded naming both values. The tool-call probe still uses the Ollama config (`run_ranker_probe`, `ranker_probe.rs:259-294`; spawned at `server.rs:861-867`).
- [ ] 6.2 GREEN: the probe calls the configured backend and, for Kev, checks the temperature on each tick.
- [ ] 6.3 Ansible: add the settings to `orchestrator.env.j2` beside `OLLAMA_BASE_URL` (line 2) with a comment block; shared values in `group_vars/all.yml`; `radiobox_kev_url` in `group_vars/pi.yml` and `group_vars/laptop_vms.yml` (with the `RADIOBOX_VM_KEV_URL` override); a decision for `group_vars/ci_vms.yml`. Set `radiobox_ranker_backend: kev` for the Pi and laptop VMs. A test in `deploy/_lib/tests/` renders the env for each group and asserts the lines.
- [ ] 6.4 Update the runbook and summary text in `deploy/nas/loki-grafana/grafana/provisioning/alerting/ranker-probe-degraded.yml` and `rank-fallback.yml` ("Check Kev on the Mac Studio: `launchctl print system/co.radiobox.kev-server`, `curl :8009/v1/models`"). The rule queries do not change. `test_alert_rules_provisioned.py` stays green.

## 7. Verify checks

- [ ] 7.1 Add a Kev reachability check modelled on `deploy/ansible/verify-asr.yml` (TCP connect to `radiobox_kev_url` from the orchestrator host, 3 s), and run it from `verify.yml` for the Pi and the VM. Read-only.
- [ ] 7.2 Confirm the existing `ranker.status == ok` assertion (`deploy/ansible/roles/verification/tasks/main.yml:1169-1187`) now exercises Kev, and update its failure message to name Kev.
- [ ] 7.3 Add a `ranker_p` histogram and a `ranker_band` count panel to `deploy/nas/loki-grafana/grafana/dashboards/radiobox-on-demand-ranking.json` (decided 2026-11-24: now).

## 8. Spec traceability and local gate

- [ ] 8.1 Tag tests with `// spec: content-resolution/<slug>` and add ledger rows with `python3 scripts/spec_trace.py apply` for the new scenarios: `a-confident-ranker-pick-plays`, `an-unsure-ranker-pick-asks-which-programme-was-meant`, `an-unsure-ranker-pick-is-refused-where-no-window-can-open`, `a-weak-ranker-pick-is-refused-without-asking`, `a-weak-none-is-still-a-refusal`, `the-ranker-s-probability-is-on-every-ranker-log-event`, `the-thresholds-are-settings`, `a-ranker-serving-at-the-wrong-temperature-reports-degraded`, `an-answer-to-the-question-plays-the-chosen-candidate-without-asking-the-ranker-again`.
- [ ] 8.2 Renamed scenarios: move their `spec:` tags and ledger rows. `ambiguous-query-is-resolved-by-llm-ranking-over-the-merged-list` → `ambiguous-query-is-resolved-by-the-ranker-over-the-merged-list`; `llm-returns-no-confident-match` → `the-ranker-finds-no-confident-match`; the three `ollama-unreachable-*` scenarios → `an-unreachable-ranker-*`. Removed: `the-ranker-s-pick-plays-at-any-score` (delete its tags and rows; its tests now prove `a-confident-ranker-pick-plays` or are rewritten).
- [ ] 8.3 Edited scenarios turn `suspect`. Re-read each linked test against the new text, then `spec_trace.py promote --method human --by <who> <id>` only where it still proves the scenario; otherwise fix the test.
- [ ] 8.4 `make test-local` green. `python3 scripts/spec_trace.py scan --gate` green. No hand edits to `traceability/baseline.txt`.

## 9. Dev VM and test-all (vm)

- [ ] 9.1 `make deploy-vm`, then check the VM orchestrator's `/health` shows `ranker.status: ok` and its env carries `RADIOBOX_RANKER_BACKEND=kev`.
- [ ] 9.2 `make test-all` green. Any on-demand e2e that changes outcome because Kev bands differ from Gemma is a finding to report, not a test to loosen.
- [ ] 9.3 Rollback rehearsal on the VM: set `radiobox_ranker_backend: gemma`, `make deploy-vm`, one `/say` on-demand play works through Gemma; set it back.

## 10. Prod deploy and live checks owed

- [ ] 10.1 **[human]** In a deploy window, from a clean jj workspace off `main`: `make update-pi`, then `make verify-pi`.
- [ ] 10.2 **[human]** Live checks on the Pi: `/health` `ranker.status: ok`; one spoken on-demand request that should play (e.g. "play the food programme"); one that should be refused ("play definitely not a show"); Loki shows `ranker_p` and `ranker_band` on both rank lines.
- [ ] 10.3 **[human]** Outage check in a quiet hour: `launchctl bootout system/co.radiobox.kev-server` on the Studio, wait for the `ranker-probe-degraded` alert to fire on ntfy (15 to 20 min), then bootstrap the service again and see it clear.
- [ ] 10.4 After two weeks, query Loki for `ranker_p` by band and by outcome, and propose new thresholds in `.scratch/kev-decision-model/` if the data says so. Revisit the weak-`none` decision with the same data.

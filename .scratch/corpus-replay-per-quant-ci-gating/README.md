# Corpus-replay harness needs per-quant CI gating

Status: code landed 2026-11-14 (units 1 and 2) and deployed to the Studio 2026-11-14 (kickstart check passed, line in Loki); human steps outstanding: NAS Grafana import of the alert rule and the ntfy contact point, ntfy fire drill — was: ready-for-agent (unit 1 landed 2026-11-13; remaining: unit 2 (nightly ntfy alert), decided 2026-11-14, Maz — **the nightly alert fires only when rows drift, not on an environment change alone**; see "### Decision 2026-11-14 (Maz)") — was: ready-for-agent (re-queued 2026-11-13, Maz — **an Ollama version or model digest change alone also reds the `test-all` leg, with no drifted row needed: stop and fix by re-capturing**; unit 1 is re-run with the two bug fixes from the 2026-11-12 escalation comment; see "### Decision 2026-11-13 (Maz)") — was: ready-for-human (escalated 2026-11-12, scratch-loop: two attempts failed) — was: ready-for-agent (refined 2026-11-11, Maz — **`test-all` leg red on drift + stamped baseline + nightly ntfy alert; accept today's 2-row drift**; two serial units, see "## Refined 2026-11-11") — was: needs-info (deferred 2026-07-21, user decision) — runner choice (Mac Studio over LAN vs pinned-digest container) explicitly deferred until more data; note the risk stands: quant swaps / Ollama upgrades still reach the household with no automated signal (this class of drift has bitten twice — 0.30.9 tool-call regression, KV-cache nondeterminism)
Reported: 2026-05-18
Reporter: mazda (called out as a follow-up in `tighten-voice-turn-latency-budget` design.md and surfaced concretely by the laptop-vs-Mac-Studio nondeterminism observed at deploy time)

## What

`crates/radiobox-voice/tests/corpus_replay.rs` is a 55-utterance routing
regression test gated by `RADIOBOX_RUN_CORPUS_REPLAY=1`. The in-tree
fixture's `thinkT_tool` baseline is pinned to the **deployed Mac Studio
Ollama** on `gemma4:e4b-nvfp4` (confirmed 2026-05-18: 55/55 reproduces
against `OLLAMA_BASE_URL=http://192.168.1.117:11434`). Running against
laptop Ollama on the same model+quant produces 1–2 boundary-row drifts
due to kernel/instance nondeterminism at the precision floor.

The harness catches drift between the recorded baseline and the **same
quant on the same Ollama instance**. It does NOT catch drift introduced
by:

- A Gemma quant swap (e.g. `gemma4:e4b-nvfp4` → `gemma5:something`).
- An Ollama version upgrade that subtly changes kernel selection.
- The model file itself being re-downloaded with different bytes.

Today, those changes would silently regress routing and only surface as
household complaints ("Jarvis got worse at understanding 'play X'").

## Fix sketch

CI workflow that, on PR or main, runs the corpus replay against the
deployed Mac Studio Ollama (or a known-good in-CI Ollama spinup pinned
to a specific image digest). Two options:

1. **PR-time, against Mac Studio over Tailscale/LAN** — fastest to
   stand up; couples CI to home-LAN reachability (fragile).
2. **PR-time, against a pinned-digest `ollama/ollama` container with
   `gemma4:e4b-nvfp4` pre-baked** — clean, reproducible, slower because
   the image is huge.

Either way, baseline drift fails the PR with an explicit message
("re-capture via `RADIOBOX_CAPTURE_CORPUS_BASELINE=1` or revert the
regression").

## Impact

Without this, a future "bump to gemma5" or "ollama 0.4.0 → 0.5.0" PR
could ship a routing regression with no automated signal. The household
is the canary today; CI should be.

## Scope note (2026-07-27): the aggregator replay is not the whole route

The voice-help rollout proved the gap concretely: G2 aggregator replay +
closed-loop both passed on the prod endpoint, yet live "what can you do?"
turns failed — the **picker classifier** (in front of the aggregator)
confidently misrouted them to `weather` at 0.94. The LLM-prompt replay can
never see that layer. Whatever CI gate this issue lands must ALSO replay
the routing decision (claim → classifier/picker → aggregator) over the
corpus — `crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs` and
the committed-weights regression test
(`classifier::tests::committed_weights_route_help_questions_to_the_aggregator`)
are the seams to build on. New aggregator-only tools MUST ship classifier
corpus rows (`sounds/picker_aug.csv`) in the same change.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

1. **Run the replay as a `test-all` leg that fails on drift.** The baseline is stamped with the
   Ollama version and model digest, so a failure names its cause.
2. **Also run it nightly on the Studio** and alert through ntfy. Ollama upgrades happen outside
   commits.
3. **Accept today's drift and re-record the baseline:** "play radio for." → `play_live_radio`.
4. The runner question (Studio vs a container) is closed. `test-all` runs on the Studio, and the
   VM already uses the Studio's prod Ollama (`deploy/fusion/README.md`:
   `VM_OLLAMA_BASE_URL=http://192.168.158.1:11434`).
- The routing matrix (`corpus_routing_matrix.rs`, 10–30 min) **stays manual**.
- The scope note's claim → picker → aggregator replay is **not** in scope here. It stays a
  follow-up.

### Decision 2026-11-13 (Maz)

This settles finding 3 of the 2026-11-12 escalation (see Comments).

- **A stamp mismatch alone is red.** If the live Ollama version or model digest differs from the
  baseline's `meta`, the `test-all` leg fails with `ENVIRONMENT CHANGED: <old> → <new>`, even when
  no routing row moved. Maz: "yes it should go red and cause a stop and fix."
- The fix for that red is a re-capture (`RADIOBOX_CAPTURE_CORPUS_BASELINE=1`) committed with the
  new stamp. The failure message must say so, and `deploy/TESTING.md` must describe the leg as
  failing on drift **or** on an environment change.
- So the first attempt's `failure_message` behaviour and its
  `digest_change_is_environment_changed_even_without_drift` test were right. Decision 1 above
  ("fails on drift") is widened by this.
- Still to fix in the re-run of unit 1 (plain bugs, findings 1 and 2 in Comments):
  - the gate shell test must clear the caller's `RADIOBOX_CORPUS_REPLAY` (and
    `RADIOBOX_VOICE_MODEL`), and gain a case that runs the suite with the variable exported;
  - `live_stamp` must use a `reqwest` client with a timeout for both GETs.
- Not decided here (Claude's reading, not Maz's words): whether unit 2's nightly alert also fires
  on `env_changed` alone. Settled on 2026-11-14, see below.

### Decision 2026-11-14 (Maz)

"Environment change" here means only this: the live Ollama version or the model digest differs
from the baseline's `meta` stamp.

- **The nightly alert fires only when rows drift.** Maz chose: "Alert only when rows drift: the
  phone stays quiet for harmless updates, and you find out about the stamp at the next test-all
  run."
- An environment change with no drifted row sends **no** phone alert. The `test-all` leg still
  goes red on it (decision 2026-11-13, unchanged).
- The Loki line keeps `env_changed=<bool>` so the change is visible in Grafana; it is not an alert
  condition.

### Facts checked 2026-11-11 (on the Studio)

- Prod Ollama is **0.40.15**, with `gemma4:e4b-nvfp4` resident (ID `64af8205368d`). The fixture
  was last recorded on 2026-07-27 (`67e3d82c`), on the M1 Max Studio running 0.30.x.
- `RADIOBOX_RUN_CORPUS_REPLAY=1 OLLAMA_BASE_URL=http://127.0.0.1:11434 cargo test -p radiobox-voice --test corpus_replay`:
  - the test itself takes **17.4 s**; the full command takes ~22 s warm, including the
    compile check;
  - **2/64 rows drift, 4/4 runs identical, so it isn't flaky.** Both rows are "play radio for.":
    the fixture expects no tool call, and Gemma now picks `play_live_radio`.
- The fixture is a bare JSON array of 64 rows. The test header still says 55. The failure
  message is printed at `corpus_replay.rs:168`. Capture mode is
  `RADIOBOX_CAPTURE_CORPUS_BASELINE`.
- Alert rules live in `deploy/nas/loki-grafana/grafana/provisioning/alerting/*.yml`. The nightly
  turn audit runs on the Studio through launchd
  (`deploy/ansible/roles/macstudio_turn_audit/`). It is a Python package with no repo checkout or
  cargo, and it pushes lines to Loki through `tools/turn_audit/src/loki_client.py`.

### Unit 1 — stamp the baseline, re-record it, add the `test-all` leg

1. **Change the fixture shape** to `{ "meta": {...}, "rows": [...] }`. `meta` holds:
   - the Ollama version (`/api/version`);
   - the model name and digest (`/api/tags`);
   - the capture date and git rev.

   Capture mode writes `meta`. The test reads it and also accepts the old bare array during
   migration, then that path is deleted in the same commit.
2. **Make the failure message name its cause:**
   - If the live version or digest differs from `meta`, print
     `ENVIRONMENT CHANGED: <old> → <new>; if the drift is acceptable re-capture with RADIOBOX_CAPTURE_CORPUS_BASELINE=1`,
     followed by the drifted rows.
   - Otherwise print `ROUTING DRIFT: your change moved N rows` with the rows.

   Both cases stay red.
3. **Re-record the baseline** against the Studio's prod Ollama (Maz accepted the drift). The only
   row changes should be the two "play radio for." rows. Any other change means stop and report.
   Fix the header row count, or remove the hard-coded count.
4. **Add the `test-all` leg** in `deploy/test-all.sh`, running in the local phase:
   - It runs only on the Studio: `hostname -s` = `Mac-Studio`. It can be overridden with
     `RADIOBOX_CORPUS_REPLAY=1` (force) or `=0` (skip).
   - Anywhere else, print a visible `SKIP corpus-replay (not on the prod Studio)`, never a
     silent pass.
   - It also SKIPs, loudly, when `127.0.0.1:11434` doesn't answer.
   - Exclude it from `test-local` so offline iteration isn't affected.
5. **Tests:**
   - unit-test the message selection (environment changed vs routing drift) as a pure function
     with fake `meta` and live stamps;
   - a shell test for the leg's skip/force logic, alongside the existing `deploy/test-all.sh`
     tests if there are any, otherwise under `scripts/tests/`;
   - mutation check: removing the stamp comparison must red the "environment changed" test.

### Unit 2 — nightly replay with an ntfy alert (after unit 1; delivery needs `pi-wifi-dropoff-and-silence-alert`)

1. **Run it from a clean build, never from the dev checkout.** That checkout is a working tree
   that often carries WIP; see memory `deploy-from-clean-workspace`.
   - Preferred: at Studio deploy time, build a small release binary with the fixture embedded
     (`include_str!`), for example a `corpus-replay` bin in `radiobox-voice` that wraps the same
     comparison, and install it the way the turn-audit role installs its tool.
   - Schedule it with a launchd plist next to `co.radiobox.turn-audit`, about 30 min after the
     audit. Export `PATH` in the plist command (memory `launchd-login-shell-no-homebrew-path`).
2. **Push one line per run to Loki**, for example
   `{job="corpus-replay"} drifted=<N> env_changed=<bool> ollama=<ver> digest=<short>`, through
   the same Loki URL the turn audit uses.
3. **Add a Grafana rule** `corpus-replay-drift.yml`:
   - it fires on `drifted > 0`;
   - it does **not** fire on `env_changed=true` with `drifted=0` (decision 2026-11-14); the
     provisioning test pins this with a line of that shape;
   - it also fires when **no line arrived in 36 h**, so a dead nightly job is itself an alert;
   - it routes through the ntfy contact point that `pi-wifi-dropoff-and-silence-alert` adds.

   If that issue hasn't landed, ship the rule anyway and record that delivery is pending.
4. **Tests:** extend the YAML provisioning test from `pi-wifi-dropoff-and-silence-alert` to the
   new rule, and test the push-line format.

### Human checks

- After the Studio deploy, run the nightly job once by hand
  (`launchctl kickstart`). A `{job="corpus-replay"} drifted=0` line appears in Loki.
- Fire drill: temporarily edit one fixture row on the installed copy, or force the rule. The
  phone gets an ntfy push.

## Cross-references

- `crates/radiobox-voice/tests/corpus_replay.rs` — the harness.
- `crates/radiobox-voice/tests/fixtures/corpus_replay_nvfp4.json` —
  the fixture (Mac Studio nvfp4 baseline).
- Memory `project_ollama_hybrid_think` — context on why routing
  stability is load-bearing.
- `.scratch/voice-help/05-tts-timeout-and-error-taxonomy.md` — the
  incident write-up that exposed the routing-layer gap.

## Comments

### 2026-11-12 - scratch-loop escalation (two attempts failed)

Changes reverted with jj restore. Attempt 1 was rejected by the critic with three confirmed major findings; attempt 2 produced nothing usable ("done" with no result).

1. The documented RADIOBOX_CORPUS_REPLAY=0/1 override fails test-all's local phase. scripts/tests/test_corpus_replay_gate.sh run() calls `env "$@" bash -c "source '$lib'; run_corpus_replay"` without clearing RADIOBOX_CORPUS_REPLAY, so the caller's value leaks into every case. With =0, five cases fail; with =1, two fail. The override breaks `make test-all`/`test-local` before the skip switch is reached. Fix: `env -u RADIOBOX_CORPUS_REPLAY -u RADIOBOX_VOICE_MODEL` in the harness, plus a case that runs the suite with the var exported.
2. live_stamp in corpus_replay.rs uses `reqwest::get` for /api/version and /api/tags with no timeout (production Ollama calls all set one; run_corpus_replay has no outer bound). A wedged Ollama hangs test-all. Fix: a reqwest Client with a timeout for both GETs.
3. failure_message goes red on Ollama version/model digest change alone, even with zero drifted rows, contradicting Decision 1 (fail on drift; the stamp only names the cause) and unit 2 (alert on drifted > 0). Every Studio Ollama update would redden test-all and abort before run_vm. Fix: return None when drifts is empty; use the stamp only to pick the header; print an informational line on green; change the `..._even_without_drift` test. Alternatively record that Maz accepts red-on-upgrade.

### 2026-11-13 - re-queued after Maz's decision on finding 3

Maz decided finding 3 the other way from the critic's proposed fix: a version or digest change
alone reds the leg (see "### Decision 2026-11-13 (Maz)"). Findings 1 and 2 stand as bugs to fix.
Relabelled `ready-for-agent` for unit 1.

## Comments

### 2026-11-13 (scratch-loop, opus-implementer + adversarial-critic) — unit 1 landed

- Fixture `corpus_replay_nvfp4.json` is now `{meta, rows}` (Ollama 0.40.15, gemma4:e4b-nvfp4, digest 64af8205368d, rev cf4f6c98). Re-recorded: only rows 4 and 8 ("play radio for.") changed, (no tool call) -> play_live_radio; stale KNOWN_V1_DIVERGENCES entry removed.
- `failure_message()` gives ENVIRONMENT CHANGED (red even with no drift) vs ROUTING DRIFT. Bug 2 fixed: live_stamp uses a timeout-bound reqwest client.
- Tests in corpus_replay.rs: verdict::matching_stamp_and_no_drift_is_green, digest_change_is_environment_changed_even_without_drift, version_change_with_drift_names_environment_and_lists_rows, matching_stamp_with_drift_is_routing_drift, parses_real_ollama_bodies, committed_fixture_is_stamped, live_stamp_times_out_on_a_wedged_ollama; plus scripts/tests/test_corpus_replay_gate.sh (9 cases incl. RADIOBOX_CORPUS_REPLAY=0/1 exported; bug 1 fixed via env -u).
- test-all leg: deploy/lib/corpus_replay.sh run_corpus_replay, Studio-only, called in `all` mode only. Docs in deploy/TESTING.md.
- Mutation check: 14 mutations inside the diff, all red. Gate: make test-local exit 0.
- Deferred: make test-all not run; live replay passed once after re-capture. Unit 2 untouched.

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic) - unit 2 landed

Nightly corpus-replay (Studio launchd role `macstudio_corpus_replay`, `corpus_replay` bin) plus Grafana alert rule `corpus-replay-drift.yml` (ntfy), alerting on row drift only. Critic findings, both confirmed and fixed test-first:

1. Drift alert kept firing after a clean run: bare `| logfmt` made env stamps labels, so older drifted series survived `max(last_over_time)`. Rule now `| logfmt drifted | unwrap drifted [36h]` (one series). Test evaluator models Loki series behaviour. New tests: `CorpusReplayDriftRules::test_drift_resolves_after_an_ollama_rollback`, `::test_drift_resolves_after_a_recapture` (both failed before the fix).
2. Re-captured baseline never reached the Studio binary (fixture compiled in). Red messages now tell you to `make deploy-macstudio` from a clean workspace (`RECAPTURE_REDEPLOY`); runbook and `deploy/TESTING.md` updated. New test: `verdict::every_red_verdict_says_to_redeploy_the_studio_after_a_recapture` (failed first).

Mutation: 3 mutations in the diff, all red. Gate: `make test-local` EXIT=0. Rebutted findings: none. Deferred (human): Studio deploy + `launchctl kickstart` check, NAS Grafana import of the ntfy contact point, ntfy fire drill.

### 2026-11-14 (Claude, deploy and fix approved by Maz) — Studio deploy, push blocked by macOS, fixed

- First `make deploy-macstudio` (20:21 CET, tree at `8617d5ac`, exit 0) installed the job. `launchctl kickstart` ran the replay clean (`drifted=0 env_changed=false ollama=0.40.15 digest=64af8205368d`) but exited 1: `loki push: error sending request`.
- Cause, verified: macOS local-network privacy. A freshly built, ad-hoc-signed binary run as a user gets EHOSTUNREACH (errno 65) connecting to `192.168.1.9:3100`; loopback works; the same binary run as root connects. `curl` and the turn audit's Python are not affected. A 10-line `TcpStream::connect` probe reproduced it outside the job.
- Decision (Maz, 2026-11-14, chosen from three options): "Run the job as root (Recommended)".
- Fix `f4aca4fb`: the LaunchDaemon has no `UserName`; the binary is root:wheel at `/usr/local/bin/radiobox-corpus-replay` (next to the ASR server); the role removes the first deploy's `/usr/local/radiobox/corpus-replay`. Two new tests in `deploy/_lib/tests/test_corpus_replay_plist_path.py` were red first. `make test-local` exit 0.
- Second deploy (22:25 CET, clean tree at `f4aca4fb`, exit 0), then `launchctl kickstart`: last exit code 0, and Loki has `{job="corpus-replay"} drifted=0 env_changed=false ollama=0.40.15 digest=64af8205368d` at 22:26.
- Not covered by any offline test: this failure only shows on a real Studio run. The kickstart check after a deploy is the guard.
- Still owed: import the alert rule and ntfy contact point into Grafana on the NAS, then the phone fire drill.

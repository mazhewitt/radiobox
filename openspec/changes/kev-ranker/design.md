## Context

The on-demand ranker runs when the resolver returns several candidate programmes and none is a clear deterministic winner (`RankDecision::LlmNeeded`, `crates/radiobox-orchestrator/src/ranking.rs:126-129`, decided by `select`, `ranking.rs:233-290`). Today it is one Gemma call (`rank_candidates`, `crates/radiobox-voice/src/ranker.rs:84-106`) that returns an index or null.

Kev-4B is a "decision model": a small LoRA adapter and a pointer head on a Qwen 4B base. You send a text (the `state`) and a question with fixed options; it returns a probability for each option from one forward pass. It generates no text, so there is no JSON to parse and no thinking to time out.

Sources for every number and decision here: `.scratch/kev-decision-model/01-kev-for-classification-calls.md` (results 2026-09-30 and 2026-11-11; decisions 2026-11-24) and `.scratch/decision-ladder/README.md` ("Decided 2026-11-24", step 1).

### Measured numbers that matter

Ranker arm, 22 queries × 4 candidate orders = 88 calls per model, measured on the prod Studio (M5 Ultra) on 2026-11-11 with Gemma resident:

| | Kev-4B (`choice` + `none`) | Gemma (prod request replica) |
|---|---|---|
| Right, all orders | 84/88 (95 %) | 62/88 (70 %) |
| Must-refuse queries refused | 18/20 | 2/20 |
| A wrong programme would play | 2/88 | 26/88 |
| Latency p50 / p95 | 33 ms / 52 ms (max 144 ms) | 204 ms / 261 ms |
| Kev p95 while a Gemma call is in flight | 66 ms | — |
| Kev process memory | 9.3 GB RSS; swap unchanged; Gemma stayed loaded | — |

Band cut-offs from the same 88 rows (Kev serves at temperature 2.41, so probabilities are compressed):

| Play at ≥ / ask at ≥ | Correct plays | Wrong plays | Asks, top right | Asks, top wrong | False refusals |
|---|---|---|---|---|---|
| 0.5 / 0.4 | 56 | 2 | 2 | 0 | 2 |
| **0.6 / 0.4 (chosen)** | 54 | 0 | 4 | 2 | 2 |
| 0.7 / 0.4 | 46 | 0 | 12 | 2 | 2 |

Both wrong plays are one query ("definitely not a show" → "Not the Nine O'Clock News", p 0.517 and 0.576). The evidence for the thresholds is thin. They are expected to move.

## Goals / Non-Goals

**Goals:** replace the Gemma ranker with Kev-4B; turn Kev's probability into play, ask or refuse; keep every existing refusal and confirmation rule; make a Kev outage visible within the existing alert's window; keep `make test-local` free of any model.

**Non-Goals:** moving the follow-up decider or the skill picker to Kev; the decision-ladder `PassUp` shape and `ladder.*` spans (step 2, a separate item); fine-tuning Kev; asking on a weak `none`.

## The current path, and where the probability has to go

| Step | Code today | Change |
|---|---|---|
| Choose fast path or ranker | `select`, `ranking.rs:233-290` → `RankDecision::LlmNeeded { indices, below_min_plausible }` | None. |
| Ranker call | `rank_candidates(name, &titles, &VoiceConfig::default())`, `on_demand.rs:482-484`. `VoiceConfig::default()` reads `OLLAMA_BASE_URL` per call (`crates/radiobox-voice/src/types.rs:36-41`). 8 s timeout (`ranker.rs:20`), 2 attempts 250 ms apart (`ranker.rs:28-29`). | A Kev client. Its config comes from `state.config.subsystems` (read once at boot), not from the environment per call. |
| Ranker result | `RankResult::{Picked { index, reason }, NoMatch, Invalid}`, `ranker.rs:49-60`; transport failure is `Err`. | `Picked` and `NoMatch` gain `confidence: Option<f32>` (Kev's top probability; `None` from Gemma). |
| Outcome policy | `classify_llm_outcome(ranked, below_min_plausible) -> (LlmOutcome, rank_path, no_opinion)`, `on_demand.rs:59-70`. `LlmOutcome` is `Play(idx) | Refuse`, `on_demand.rs:28-35`. | Takes the band thresholds too. A pick below the ask threshold becomes `Refuse`. A mid-band pick stays `Play(idx)` but is flagged `unsure`. |
| Verdict | `verdict_for_outcome(outcome, subset, no_opinion)`, `on_demand.rs:103-142`. Triggers are `NoOpinion` and `Phonetic` (`ranking.rs:181-191`). Any trigger → `ResolutionVerdict::Ambiguous`. | Takes the `unsure` flag. New `ConfirmTrigger::Unsure`, logged as `"unsure"`. |
| Ask or refuse | `Ambiguous` → `ProgrammeResolution::Ask` → `PlayOutcome::Ask` (`on_demand.rs:548-556`, `590`). The BBC skill speaks `pick_from_prompt` ("I'm not sure. Did you mean A, B, or C?", `skills/bbc.rs:612-620`) and opens a 15 s `PickFrom` window (`bbc.rs:517`, `540-580`). If `may_open_window` is false (`bbc.rs:600-602`: the channel cannot open a window, or the turn is a follow-up), it refuses (`bbc.rs:844-857`). The MCP surface refuses through `played_or_refuse` (`on_demand.rs:325-336`). | None. Decision 4 is met by the existing code. |
| Log line | `"on-demand ranked: candidate selected"` and `"…: refused as unknown_entity"`, `on_demand.rs:501-525`. There is no tracing span for the ranker today. | Both lines gain `ranker`, `ranker_choice`, `ranker_p` and `ranker_band`. |
| Liveness probe | `probe_once` calls the real `rank_candidates`, `ranker_probe.rs:130-155`; spawned at `server.rs:861-867` with the Ollama `VoiceConfig`, which also drives the tool-call probe (`ranker_probe.rs:259-294`). | The ranker half calls the Kev client and also checks the served temperature. The tool-call half keeps the Ollama config. |

"Logged on every ranker span" in the decisions is met by these two log lines. They are the per-turn record that Loki stores and that the dashboards and the `rank-fallback` alert already read. A real `orch.rank` span belongs with the ladder spans (step 2).

## Decisions

### D1. Kev-4B, ranker only

The ranker is the site with the worst prod history (a month dead in 2026-06/07, then wrong plays) and the clearest win (26 → 2 wrong plays in 88). The decider was a wash with more transcript-shape flips (8 vs 1 of 34 cases); the picker was a tie and slower. **Rejected:** Kev-0.8B. It is faster (p95 18 ms) and never played a wrong programme, but it refused six real titles. It stays the fallback if Studio memory gets tight.

### D2. The Kev request

One `choice` question, the shape the spike measured (`spike/run_spike.py:229-241`):

```
POST {RADIOBOX_KEV_URL}/v1/systemone
{
  "model": "kev-latest",
  "state": "The user asked to play: \"<heard query>\"",
  "questions": {
    "r": {
      "type": "choice",
      "instructions": "Which BBC programme title genuinely matches what the user asked for? A wrong programme is worse than none.",
      "criteria": {
        "<title 1>": null,
        "<title 2>": null,
        "none": "None of the listed titles genuinely matches what the user asked for"
      }
    }
  }
}
```

Reply (read from `kev/serve.py` and `kev/api.py` at `0fe8fc97`, task 1.1):

```
{"model": "kev-latest",
 "answers": {"r": {"type": "choice", "choice": "<title>|none", "confidence": 0.61,
                   "probabilities": {"<title 1>": 0.71, …, "none": 0.12}}},
 "usage": {"input_tokens": 212, "output_tokens": 38},
 "latency_ms": 31}
```

The top probability `p` is `probabilities[choice]`. **`confidence` is not p.** It is `(p_max − 1/K) / (1 − 1/K)` for K options, so it moves with the length of the shortlist; the bands were cut on p, and the client must not read `confidence`. Probabilities are rounded to 4 decimals and keyed in the order the options were sent. `choice` is the first option with the highest probability.

Other replies the client will see: 422 for a request Kev rejects (no options, more than 255 options, a body that does not fit the schema); 503 `the server is stopping` during shutdown; 401 only if the server was started with `KEV_API_KEY`, which this deployment does not set.

Rules for the client:

- **Option order is part of the input.** Titles go in the order the ranker was given (the resolver's score order, from `select`), and `none` goes last. Kev's answer can change with option order. `serde_json` in this workspace is built without `preserve_order` (`Cargo.lock`: no `indexmap` dependency), so a `json!` map sorts its keys. The client must write `criteria` in a fixed order, and a wire test pins the bytes.
- **Titles must be unique keys.** The shortlist can hold two candidates with the same title under different PIDs (the "More or Less" case noted at `on_demand.rs:167-172`). Proposed default: keep the first (highest-scoring) of any titles that are equal after `trim().to_lowercase()`, and map Kev's choice back to that candidate. This matches how `offered_shortlist` already dedupes by spoken label.
- **No tier, no `phonetic` flag** in the request, as today.
- **An invalid reply is `Invalid`:** a choice that is not one of the keys, a missing probability, or a body that does not parse. This refuses as `llm_invalid`, as today.
- **Timeout and retries (proposed defaults):** 1,000 ms per attempt (`RADIOBOX_KEV_TIMEOUT_MS`), 2 attempts 250 ms apart. The worst case is about 2.25 s, against about 16 s for the Gemma call today. The slowest Kev call measured was 144 ms.

### D3. Bands

| Kev's answer | Outcome | `rank_path` | `confirm_trigger` | `ranker_band` |
|---|---|---|---|---|
| A title with p ≥ `play_at` (0.6) | Play, unless the candidate is `phonetic` (then ask, as today) | `llm_ranked` | `none` (or `phonetic`) | `play` |
| A title with `ask_at` (0.4) ≤ p < `play_at` | Ask (`PickFrom`), or refuse when no window can open | `llm_ranked` | `unsure` (or `phonetic`) | `ask` |
| A title with p < `ask_at` | Refuse | `llm_none` | absent | `refuse` |
| `none`, at any p | Refuse | `llm_none` | absent | `refuse` |

- **Why 0.6 / 0.4:** on the spike rows it is the cut with no wrong plays and the fewest false refusals (the band table under Context). It asks on 6 of 88 calls, and 2 of those 6 had the wrong top choice, which is exactly when asking helps. **Rejected:** 0.5 / 0.4 (both wrong plays get through); 0.7 or 0.8 / 0.4 (12 or 21 asks for a right answer; too much talking).
- **Both thresholds are settings** (`RADIOBOX_KEV_PLAY_AT`, `RADIOBOX_KEV_ASK_AT`), read once at boot like `Thresholds::from_lookup` (`ranking.rs:97-110`). Proposed default for bad values: if either is outside 0 to 1, or `ask_at` > `play_at`, both fall back to 0.6 / 0.4 and a warning is logged at boot.
- **Keep the `rank_path` values unchanged.** A mid-band ask is a ranker success (`llm_ranked`) and a below-threshold refusal is a ranker decline (`llm_none`). So the `log-aggregation` 24 h fallback-rate rule, whose two sides are exactly five `rank_path` values, needs no change and keeps its meaning. The band is its own attribute, as `confirm_trigger` already is. **Rejected:** new `rank_path` values such as `llm_unsure`. They would change the alert's denominator.
- **The new trigger is `unsure`.** It must not collide with a `rank_path` value (`low_confidence` is one). When more than one trigger applies, the order is `no_opinion` > `phonetic` > `unsure` (proposed default). A Kev error carries no p, so `no_opinion` and `unsure` cannot both apply.
- **The temperature is pinned.** The probabilities depend on Kev's fitted temperature (2.41 in the spike, reported by `GET /v1/models`). The Kev commit and the model revision are pinned in the Studio role. The orchestrator's probe compares the served temperature with `RADIOBOX_KEV_TEMPERATURE` (D6).

### D4. A weak `none` stays a refusal

Asking means opening a follow-up window, and follow-up windows are where cross-talk gets run as a command (`.scratch/follow-up-cross-talk-run-as-command/01`). The two false refusals in the spike ("more or less" → `none` at 0.415, "kermode and mayo" → `none` at 0.489) are the cost. `ranker_p` on the log line lets this be revisited with prod data. **Rejected:** asking on `none` with p < 0.5.

### D5. Ask reuses `PickFrom`; no window means refuse

The ask path already exists end to end (table above). **Rejected:** playing a mid-band pick on `/say` and WhatsApp. Two of the six mid-band matches in the spike were wrong.

A known effect: on WhatsApp and `/say`, a query that Gemma would have played at any confidence is now refused when Kev is mid-band. These channels already refuse a phonetic match the same way.

### D6. Kev unreachable or failing

| Kev result | Plausible candidate? | Outcome | `rank_path` |
|---|---|---|---|
| Transport error, timeout or non-2xx after both attempts | yes | Ask (`PickFrom`, highest score first) | `fallback_no_opinion` |
| Same | no | Refuse | `fallback_low_confidence` |
| Malformed reply | either | Refuse | `llm_invalid` |

This is `classify_llm_outcome` (`on_demand.rs:63-69`) unchanged, with Kev in Gemma's place. The box never calls the Gemma ranker as a fallback: Gemma would play a wrong programme on 30 % of these turns.

**Noticing an outage:**

- **The probe.** `ranker_probe::probe_once` calls the Kev client every 15 minutes with the fixed probe query (`ranker_probe.rs:57-62`). Healthy: Kev answers with a title, in any band. Degraded, each with its own reason: unreachable; malformed; `none` on the unambiguous query; or the served temperature (from `GET /v1/models`) differs from `RADIOBOX_KEV_TEMPERATURE` by more than 0.01. The temperature check runs on the probe schedule, never on a turn.
- **The alert.** The existing `ranker-probe-degraded.yml` rule fires on degraded probe lines with no ok line in 30 minutes. It already covers Kev once the probe calls Kev. Only its runbook text ("Check Ollama on the Mac Studio") changes. The 24 h `rank-fallback.yml` rule also still works, because the `rank_path` values are unchanged.
- **Deploy-time checks.** The Studio role waits for the port and checks `GET /v1/models` (like `macstudio_asr_server/tasks/health_check.yml`). The verification role already asserts `ranker.status == ok` on the Pi and the VM (`deploy/ansible/roles/verification/tasks/main.yml:1169-1187`); that becomes a Kev check without new code. A TCP reachability check like `verify-asr.yml` is added for the Kev URL.

### D7. One Kev instance on the Studio

| Item | Value (proposed defaults where not decided) |
|---|---|
| Unit | LaunchDaemon `co.radiobox.kev-server`, `RunAtLoad`, `KeepAlive` |
| Runs as | root (no `UserName`), like `co.radiobox.asr-server` and `co.radiobox.corpus-replay` |
| Command | `<src>/.venv/bin/python -m kev.serve --run jaredpalmer/kev-4b@<revision> --host 0.0.0.0 --port 8009`, working directory `<src>`, with `HF_HOME` and `HF_HUB_OFFLINE=1` in the plist's environment. The role runs `uv sync --frozen --extra serve` once; the daemon runs the synced interpreter. **Rejected (2026-11-26, task 1.3):** `/bin/sh -lc '… uv run …'`, the first draft. It needs a PATH export for Homebrew and a HOME for uv's cache under launchd, and it checks the environment against the lock at every start. |
| Flags (task 1.1) | `kev.serve` takes `--run` (a local run directory or a Hub id, `@<revision>` pins it; default `runs/kev`), `--fallback`, `--host` (default `127.0.0.1`) and `--port` (default 8008). FastAPI and uvicorn are in the `serve` extra, so both `uv sync` and `uv run` need `--extra serve`. |
| Temperature | No flag. The checkpoint carries its fitted temperature and the server applies it unless `KEV_TEMPERATURE` is set. The plist must not set `KEV_TEMPERATURE`. The served value is 2.406050072164233 (read from `GET /v1/models` on 2026-11-26); "2.41" is that number rounded, so every check allows ± 0.01. |
| Health | No `/health` route. The routes are `POST /v1/systemone`, `POST /v1/systemone/permute`, `POST /v1/systemone/separate` and `GET /v1/models`. `GET /v1/models` is the health check: `{"models": [{"name": "kev-latest", "temperature": 2.41…, "run": …, "base": …, "backend": "mlx", "dtype": …, …}, {"name": "jev-latest", …}]}`. Both entries describe the same checkpoint; read `models[0].temperature` (a float, not rounded). |
| Access | Open to the LAN: `KEV_API_KEY` is not set, as Ollama on the same host has no key. |
| Code | Kev checkout pinned to commit `0fe8fc97` (the measured one) at `/usr/local/lib/radiobox-kev/src`, root-owned, with a uv-managed Python beside it. Not under `/usr/local/radiobox`: that directory belongs to the login user, and a root daemon must not execute files that user can replace. |
| Weights | Two repositories, both downloaded once by the role into a fixed `HF_HOME` and served offline. The adapter and head: `jaredpalmer/kev-4b` at revision `6cfce5c2fa4b4bd64026336ab649c5ca78857d52` (the snapshot the Studio spike loaded on 2026-11-11). The base: `Qwen/Qwen3.5-4B-Base` at `1001bb4d826a52d1f399e183466143f4da7b741b`, which the adapter's own `training_config.json` names as `base_revision`, so pinning the adapter pins the base. Offline, the model card's `release_date` falls back to the cached file's date; nothing else asks the Hub. |
| Port | 8009 on all interfaces (the spike's port) |
| Logs | `/usr/local/var/log/radiobox-kev-server.{out,err}.log` |
| Ansible | new role `macstudio_kev_server`, its own play in `deploy/ansible/macstudio.yml` (a play per role, because `reload_service.yml` ends the play when nothing changed) |

Why root and an explicit PATH: a new ad-hoc-signed program run as a user on the Studio gets `EHOSTUNREACH` to LAN hosts (macOS local-network privacy), and root daemons are exempt. The daemon starts no shell, so the Homebrew PATH problem of the other Studio jobs (`co.radiobox.corpus-replay.plist.j2`) does not arise. Kev serves rather than calls out, but it runs as root so that it cannot be hit by the same privacy rule.

Why one shared instance: Kev holds no state between calls, a call takes about 33 ms, and the overlap probe showed no slowdown. A second instance would cost another 9.3 GB. `make test-all` therefore sends real ranker calls to the prod Kev. That is the same sharing the dev VM already does with prod Ollama when it runs on the Studio.

**Orchestrator settings:**

| Variable | Pi | Dev VM | Code default |
|---|---|---|---|
| `RADIOBOX_RANKER_BACKEND` | `kev` | `kev` | `gemma` (proposed; see Rollback) |
| `RADIOBOX_KEV_URL` | `http://192.168.1.117:8009` | `http://192.168.1.117:8009`, overridable by `RADIOBOX_VM_KEV_URL` (proposed) | unset |
| `RADIOBOX_KEV_PLAY_AT` / `RADIOBOX_KEV_ASK_AT` | 0.6 / 0.4 | 0.6 / 0.4 | 0.6 / 0.4 |
| `RADIOBOX_KEV_TEMPERATURE` | 2.41 | 2.41 | 2.41 |
| `RADIOBOX_KEV_TIMEOUT_MS` | 1000 | 1000 | 1000 |

Values go in `group_vars/all.yml` (shared) with the URL per group (`pi.yml`, `laptop_vms.yml`), rendered by `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2` next to `OLLAMA_BASE_URL` (line 2) and `RADIOBOX_ON_DEMAND_RANKING` (line 8). They are read once into `SubsystemConfig` (`crates/radiobox-orchestrator/src/config/subsystems.rs:27-52`, `61-90`). `RADIOBOX_RANKER_BACKEND=kev` with no `RADIOBOX_KEV_URL` is a boot error, so a half-configured host fails loudly rather than ranking with nothing.

### D8. Tests without Kev

`make test-local` replays a fixture. A capture script (`scripts/kev_ranker_fixture.py`, proposed) sends the 22 spike ranker queries, each in the 4 spike candidate orders, through the client's exact request shape to a real Kev. It writes one file per call under `crates/radiobox-voice/tests/fixtures/kev-ranker/`: the request body, the reply body, and the expected label from the spike. Like the resolver contracts, these files are generated only and never hand-edited.

Tests that read the fixture:

- the Rust client's request bytes equal the recorded request (option order, `none` last, no tier or `phonetic`);
- parsing every recorded reply gives the recorded choice and p;
- the band mapping over all 88 rows gives the same play, ask and refuse counts as the spike table at 0.6 / 0.4. A threshold change that alters these counts must update the expected counts on purpose.

Orchestrator tests that need a ranker answer run an axum stub that serves `/v1/systemone` from a fixture reply, the same way they stub `/api/chat` today (`crates/radiobox-orchestrator/tests/level4_http_e2e.rs:226-230`, `593-600`).

## Rollout

1. Studio: install the Kev service (human runs `make deploy-macstudio`) and check `GET /v1/models` from the Pi and the VM.
2. Capture the fixture against it.
3. Code and tests, with the code default `gemma`, so every step is behaviour-neutral until the env says `kev`.
4. Dev VM: `RADIOBOX_RANKER_BACKEND=kev`, `make deploy-vm`, `make test-all`.
5. Pi: `make update-pi` from a clean workspace in a deploy window; `make verify-pi`; live checks.
6. Watch two weeks of `ranker_p` and `ranker_band` in Loki, then re-cut the bands if needed.

## Rollback

One setting (decided 2026-11-24). `RADIOBOX_RANKER_BACKEND=gemma` in inventory and a redeploy put the ranker back on today's Gemma call with today's semantics: a pick plays at any score, no bands, no `unsure`. The Kev service can stay running. This is a manual switch. Nothing falls back to Gemma at run time (decision 5).

Keeping the Gemma ranker costs about 180 lines in `ranker.rs` plus its tests, and it is a second path that will rot. Decided 2026-11-24: it stays for two weeks of prod data, then a follow-up change deletes it.

## Risks / Trade-offs

- **An answered question can be refused.** A `PickFrom` answer re-enters by re-resolving the chosen label (`crates/radiobox-orchestrator/src/http/listen/follow_up.rs:145-170`; "BBC's title-shaped ids ignore it and keep resolving the label"). That turn is a follow-up, so if Kev is mid-band on the label, it is refused (`bbc.rs:844-857`). With Gemma that turn played at any score. Exact titles usually score high (query "pm" → "PM" at 0.71 to 0.87), but "more or less" scored `none` at 0.415 in one order. Decided 2026-11-24: an answer that matches an offered candidate skips the ranker (task 5.7), which removes this risk for answers.
- **Thin evidence for the thresholds.** The two wrong plays come from one query. The thresholds are settings and p is logged.
- **Order sensitivity.** 3 of 22 queries changed their pick with option order in the spike. The client sends the resolver's score order, which is stable for a given result.
- **Shared instance.** A Kev crash takes the ranker down for prod and for `test-all` at once. The probe and alert cover prod; `test-all` will show it as a red run.
- **Kev is a young, single-author project.** The commit and weights are pinned and nothing updates them automatically.
- **Memory.** Kev adds 9.3 GB on a 96 GB Studio that also runs Gemma (up to 22 GB), the dev VM (about 17 GB) and the ASR (about 3.4 GB).

## Decided 2026-11-24 (Maz)

Maz accepted the proposed default for each question below. Questions 1 to 3 were put to him directly; 6 and 7 were accepted with them as the draft's defaults.

1. **The Gemma ranker stays behind `RADIOBOX_RANKER_BACKEND`** until two weeks of prod data show the bands work. A follow-up change then deletes it.
2. **An answer to a ranker question skips the ranker.** On a follow-up turn whose `follow_up_candidate_id` matches a candidate in the re-fetched shortlist by `programme_id`, that candidate is taken as `Confident` without calling Kev. The user has already chosen. Without this, a mid-band answer would be refused, because a follow-up turn cannot open another window. Task 5.7.
3. **The code default for `RADIOBOX_RANKER_BACKEND` is `gemma` while the change lands**, so tests and hosts move one at a time. It changes to `kev` when the change is archived.
6. **The dashboard panels are added now** (task 7.3): a `ranker_p` histogram and a `ranker_band` breakdown in `radiobox-on-demand-ranking.json`. Re-cutting the bands is the reason p is logged.
7. **The requirement keeps its name** ("On-demand resolution produces one verdict, and confirms the no-opinion paths") so the archive is a plain MODIFIED. A later tidy-up may rename it.

## Open questions

These two are facts to find, not decisions. The tasks named settle them.

4. **Dev VM URL.** The VM now runs on the Studio. Is the Studio's LAN address (`192.168.1.117:8009`) reachable from the Fusion NAT guest, or should the VM use the NAT host address (`192.168.158.1:8009`), as `radiobox_asr_url` does? Checked in task 1.4. The `ci_vms` group (`group_vars/ci_vms.yml`) also needs a value or `gemma`. **Answered 2026-11-27 (task 1.4):** the Fusion NAT guest reaches `192.168.1.117:8009` directly (200 in 8 ms), so the VM uses the LAN address, the same value as the Pi. The Pi does not reach it yet: the UniFi rule that lets the Pi (IoT VLAN) reach the Studio covers 11434 and 8645, not 8009. That rule is a prerequisite for task 6.3's `radiobox_ranker_backend: kev` on the Pi. **2026-11-29:** the rule ("Kev", IOT Zone → `192.168.1.117:8009`, source the Pi) is in place and the Pi reaches the port; `pi.yml` sets the backend to `kev`. `ci_vms` is still to decide in 6.3.
5. ~~Does `kev.serve` at `0fe8fc97` have a health route and the flags assumed in D7?~~ Answered 2026-11-26 by task 1.1 (D2 and D7 carry the detail): `--host` and `--port` exist; there is no temperature flag (the checkpoint's 2.41 applies unless `KEV_TEMPERATURE` is set); there is no `/health`, so `GET /v1/models` is the health check; the server needs the `serve` extra.

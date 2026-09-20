# Radiobox observability surfaces

What you can observe, per phase of a diagnosis. This file covers the surfaces and where they live; for ready-made log *query recipes* (LogQL, Grafana Explore, DuckDB SQL) use the `/analyse-logs` skill.

**Environment rule of thumb:** prod Pi (`radiobox-pi`) ships journald to Loki on the NAS; the dev VM (`radiobox-vm`, Fusion NAT) does NOT — read its journal directly. Mac Studio ASR logs live at `/usr/local/var/log/radiobox-asr-server.{out,err}.log`.

## Quick health checks (fastest first)

- `deploy/satellite/health-check.sh` — operator-grade snapshot; `--json` for machine-readable; exit 0/1/2 = healthy/degraded/failed. Checks unit state + loopback `/health` endpoints.
- `make verify-pi` / `make verify-vm` — full ansible verification (`deploy/ansible/roles/verification/tasks/main.yml`): unit-active, health endpoints, restart-storm guards, Loki delivery, in-container `arecord -l`, `pcm_dmix` slave-error scan, piper `/speak` probe, orchestrator span emission.
- `make verify-pi-asr` / `make verify-vm-asr` — TCP preflight to ASR :8645.
- Orchestrator CLI: `radiobox-orchestrator status` (`cmd_status` in `crates/radiobox-orchestrator/src/main.rs`).

## HTTP health/status endpoints

| Service | Endpoint | Notes |
|---|---|---|
| Orchestrator (axum) | `127.0.0.1:8080/health` | Probes Ollama (`/api/tags`), resolver, TTS, WhatsApp concurrently; cached. Wired to Quadlet `HealthOnFailure=kill`. Routes in `crates/radiobox-orchestrator/src/http/mod.rs` |
| Resolver (Fastify) | `:3000/health`, `:3000/status` | `/status` returns `{session, page:{url,title}, playback}`; **503 if browser unavailable**. Also `/state`, `/output/zone` |
| Wakeword (satellite) | `127.0.0.1:8081/health` | Rich payload: `audio_loop_alive`, `audio_loop_last_tick_ms_ago`, capture/playback device visibility, `orchestrator.reachable`. **503 only for `audio_loop_stalled`** — dependency degradation stays 200, so read the body, not just the code |
| Piper TTS | `:8091/health` | |
| WhatsApp bridge | `127.0.0.1:8092/api/health` | Dormant until paired — see memory: logout looks like "down" |
| Gluetun (VPN) | `127.0.0.1:9999/` | |
| ASR | gRPC `:8645` | No HTTP health; TCP-connect check only |

## Live tracing a voice turn

- `make trace-pi` / `make trace-vm` → `scripts/trace.sh` — merged one-turn stream (WAKE/ASR/ROUTE/TTS/PLAYBACK) across the 4 containers + Mac Studio ASR tail. Filter with `| grep <turn-id-prefix>`.
- **Turn correlation:** every component emits `radiobox.span/v1` JSON spans carrying `turn_id`, `stage`, `dur_ms`, `ok`. Two on-wire formats: bare JSON (satellite/resolver) vs `tracing`-prefixed (`… INFO radiobox.span: {json}`, Rust). Implementations: `crates/radiobox-common/src/span.rs`, `satellite/src/span.py`, `resolver/src/span.ts`.
- journalctl unit names: `radiobox-{orchestrator,wakeword,resolver,piper,pipewire,gluetun,bbc-chromium,bbc-netns,librespot,airplay,whatsapp,alloy}`.

## Latency / performance

- `scripts/latency-waterfall.py` — offline span analyser: per-turn ASCII waterfall + p50/p95/success-rate per stage. Capture commands per component in `scripts/README.md`. Stage names: `wake.capture`, `wake.dispatch`, `voice.asr`, `voice.intent`, `orch.resolve`, `orch.tts.confirm`, `resolver.*`.
- Wake confidence: logged free-text in `satellite/src/wake_turn.py` (`confidence=…`) and as span `attrs.wake_confidence`; prod gate 0.72. Grafana dashboard "Radiobox — Wake Confidence" on `192.168.1.9:3000`.
- Activations buffer: `crates/radiobox-orchestrator/src/activations.rs` — rolling on-disk `radiobox.activation/v1` records (transcript, intent/skill, `dur_ms_server`) per wake-triggered utterance.
- No Prometheus/`/metrics` anywhere — spans are the metrics.

## Turning up verbosity

- Rust: `RUST_LOG` (rendered from `rust_log` var in `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2`). The single Rust lever; default `info`.
- Resolver: pino always on (`Fastify({logger:true})`); no LOG_LEVEL env wired.
- Satellite: standard Python `logging`; dumps wakeword config (model/confidence/capture_ms) at startup.
- Env templates for all services: `deploy/ansible/roles/env_rendering/templates/*.env.j2`.

## Exercising the live system

- `scripts/eval-orchestrator.py` — POSTs corpus WAVs to a deployed `/listen`, asserts tool/entity vs `sounds/manifest.toml`.
- `crates/radiobox-orchestrator/tests/level*_*.rs` — level0 hits resolver `/health`+`/status`; level4 is HTTP e2e.
- `crates/radiobox-voice/tests/eval_corpus.rs` — in-process corpus eval.
- `make test-local` / `make test-all` — the standard pre-done gates.

## Log shipping + Grafana (NAS stack)

- **Pipeline:** every service is a Podman Quadlet container → stdout/stderr → journald (persistent ~30d on-box). On the **Pi only**, the `radiobox-alloy` container (Grafana Alloy) tails the journal and pushes to **Loki on aduki-nas** (`192.168.1.9:3100`), labelled `job="systemd-journal"`, `host`, `unit`. Shipper config: `deploy/ansible/roles/env_rendering/templates/config.alloy.j2` (+ `alloy.env.j2` — `LOKI_ENDPOINT`, `JOURNAL_MAX_AGE` default 12h). WAL-buffered, so brief NAS outages replay.
- **Grafana:** `http://192.168.1.9:3000` (admin creds in the NAS `.env`). Provisioned dashboards in `deploy/nas/loki-grafana/grafana/dashboards/`: `wake-confidence.json`, `radiobox-wake-tuning.json`, `radiobox-health-errors.json`.
- **Loki retention:** ~90d (`deploy/nas/loki-grafana/loki/loki-config.yml`). Query via Grafana Explore or `GET /loki/api/v1/query_range` on :3100.
- **DuckDB span archive:** the NAS `loki-span-export` job writes date-partitioned NDJSON spans to `/volume1/radiobox-logs/spans` — all three components (satellite, orchestrator, resolver) as bare JSON since 2026-07-21; NB resolver rows are pino-wrapped and lack `ts` (tracked: `.scratch/archive/span-archive-resolver-rows-lack-ts/`), so filter on `t_start_unix_ns`. Sample query: `deploy/nas/loki-grafana/span-export/confidence-bands.sql`.
- **NAS access:** `ssh adukiman@aduki-nas.local`; stack lives at `/volume1/docker/radiobox-loki-grafana` (legacy Docker: `docker-compose -f …` v1, socket needs sudo). Operator runbook: `deploy/nas/loki-grafana/README.md`.
- **Shipping health:** `make verify-pi` asserts Loki delivery end-to-end. LogQL/DuckDB query recipes live in the `/analyse-logs` skill.

## Audio-pipeline diagnostics

- In-container: `arecord -l` inside the wakeword container; pipewire HealthCmd is `pw-cli info 0`.
- AEC toolkit: `deploy/scripts/xvf_aec_measure.sh`, `aec_analyse.py` (ERLE/SNR), `xvf_aec_calibrate.sh`, `xvf_flash.sh` (+ `XVF_FLASH_RUNBOOK.md`).
- Known failure signature: silent audio / no spoken answer on the Pi = two PipeWire daemons fighting over the XVF card (see verify-pi checks).

## Background docs

- `CONTEXT.md` §"Observability — off-box log aggregation"; spec `openspec/specs/log-aggregation/spec.md`; NAS runbook `deploy/nas/loki-grafana/README.md`.
- Known observability gap: no aggregate wake→confirmation latency per dispatch path (`.scratch/wake-to-confirmation-latency-observability/`).

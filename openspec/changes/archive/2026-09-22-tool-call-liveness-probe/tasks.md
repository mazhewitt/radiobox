## 1. Probe

- [x] 1.1 `probe_tool_call_once` calling the real `ollama::chat(.., think=false)` with the shopping-list skill's real scoped prompt, the intent-path deadline (`VoiceConfig::for_intent`) and the shipped shopping-list tool list
- [x] 1.2 Classify healthy / transport-unreachable / no-tool-call / wrong-tool-name with distinguishable reasons
- [x] 1.3 INFO `tool-call liveness probe ok` + WARN `tool-call liveness probe DEGRADED` on `target: "ranker_probe"`
- [x] 1.4 Run it on the existing loop, one tick = ranker then tool-call; no new env vars

## 2. Health

- [x] 2.1 `tool_call` block on `GET /health`, cached read only, never flips the response
- [x] 2.2 Never-run reads `"unknown"`, not `"ok"`
- [x] 2.3 `ranker` block left byte-identical

## 3. Tests + deploy

- [x] 3.1 Unit tests: healthy / transport / wrong tool / prose reply / shared loop / never-run (all mutation-checked)
- [x] 3.2 `/health` snapshot test asserting the `tool_call` shape AND the unchanged `ranker` block
- [x] 3.3 `orchestrator.env.j2` comment: the schedule drives both probes

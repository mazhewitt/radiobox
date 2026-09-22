## Why

The ranker probe (`ranker-liveness-probe`, archived 2026-09-13) proved one LLM
call shape is alive. It exercises `ollama::chat_text` — a prose completion
parsed as JSON — and therefore says nothing about **tool calling**, which is the
shape the scoped per-skill intent extraction (`skills::scoped_extract`) and the
aggregator both use on every turn.

Tool calling has its own failure mode, and we have already been hit by it:
Ollama 0.30.9 broke MLX tool calls outright while prose completions kept
working (`ollama-0309-mlx-toolcall-regression`), and the nvfp4 `think: false`
hallucination / JSON-fencing incidents are the same alive-but-answering-wrong
class the ranker probe exists to catch. Process liveness and `/api/tags`
reachability say nothing about either.

Filed as
`.scratch/inference-liveness-probes/03-probe-intent-extraction-and-picker.md`;
decided 2026-09-21 (Maz): **one shared probe**, extending `ranker_probe.rs` —
not one probe per call shape (three times the traffic for no additional outage
class seen so far).

## What Changes

- **Add** `ranker_probe::probe_tool_call_once`: one call to the REAL
  `radiobox_voice::ollama::chat(.., think = false)` — the same function
  `scoped_intent_chat` uses — with a fixed utterance
  ("add spaghetti to the shopping list") and the shipped one-entry
  shopping-list tool list. Healthy iff a tool call comes back whose name is
  `add_to_shopping_list`. Nothing about the request is reimplemented.
- **Add** a `tool_call` block to `GET /health`, a sibling of `ranker` with the
  same shape (`status` `unknown`/`ok`/`degraded`, `last_probe_at`, optional
  `reason`), read from cached state only and informational only.
- **Change** the existing background probe task to run both probes on one tick,
  on the existing schedule (`RADIOBOX_RANKER_PROBE_INTERVAL_SECS` /
  `..._INITIAL_DELAY_SECS`). No new environment variables.
- The `ranker` block, its log lines and its behaviour are **unchanged** — the
  verification role, the provisioned Grafana rule and the existing spec
  requirement all key off them.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `content-resolution`: adds a requirement for tool-call liveness alongside the
  existing ranker-liveness requirement, which is untouched.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/ranker_probe.rs`,
  `src/server.rs`, `src/http/status.rs`, `tests/http_tool_schemas.rs`,
  `tests/ranker_liveness_probe.rs`.
- **Deploy**: comment-only update to
  `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2` (the
  schedule now drives both probes).
- **Runtime**: one extra short LLM call per probe interval (default 900 s)
  against an already-resident model.
- **Out of scope**: a Grafana alert rule for the new block (follow-up on
  `.scratch/inference-liveness-probes/01`), reading `tool_call` in
  `health-check.sh` / the verification role, and separate probes for the
  picker and aggregator call shapes.

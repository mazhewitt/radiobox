# Ranker slice 1: LLM ranker is 100% dead in prod — nvfp4 thinking overruns the 8 s timeout

Status: done (implemented 2026-07-12)
Reported: 2026-07-12
Reporter: mazda (from the asked-vs-served log investigation, 2026-07-12; slice 1 of 4 in this directory)

## Resolution (2026-07-12)

Implemented as proposed: `rank_candidates_once` now POSTs Ollama-native
`/api/chat` with `think: false`, `stream: false`, `format: "json"` and
`options.temperature: 0`; parse switched to `message.content`; fence stripping
kept. Test evidence:

- ranker.rs stub tests migrated to the `/api/chat` shape + new
  `request_disables_thinking_and_streaming` wire-shape test (9/9 green).
- `level4_http_e2e.rs` `spawn_ranking_ollama_stub` migrated (10/10 green).
- Live hallucination guard: three prod wrong-serve cases added as `#[ignore]`
  tests in `eval_corpus.rs` (`prod_case_*`); run against the real
  `gemma4:e4b-nvfp4` on the Mac Studio all 6 live tests pass in ~4 s total —
  "the today programme" → Today, "miles david" → NoMatch, "the charge of his
  death" → Light Brigade episode. No think:false hallucination on this shape.
- `make test-local` + `make test-all` green.

Still needed: deploy to the Pi, then watch a real ambiguous turn log
`rank_path="llm_ranked"` — and ship [[02-fallback-rate-alerting]] so a
recurrence is visible.

## What

Every `on-demand ranked` line in the Pi's Loki logs since at least 2026-06-15 that
reached the LLM branch shows
`ollama_err=Some("POST http://192.168.1.117:11434/v1/chat/completions")` and
`rank_path="fallback_deterministic"` — the ranker has a **100% failure rate** and
every ambiguous query blind-plays the resolver's merged candidate index 0.

Root cause, reproduced from the laptop on 2026-07-12 against the Mac Studio
(Ollama 0.30.9): `gemma4:e4b-nvfp4` now emits ~1,900 chars of thinking-mode
`reasoning` before its answer on the ranker's prompt shape. The exact prod-shaped
call (temp 0, `response_format json_object`, ranker system prompt) takes
**~10 s warm** — the ranker's per-request timeout is `RANK_TIMEOUT_SECS = 8`
(`crates/radiobox-voice/src/ranker.rs:20`), so both attempts
(`RANK_MAX_ATTEMPTS = 2`) time out on every single call.

The cost is real: run uncapped, the model **correctly picks the right
programme** for the observed misses (e.g. query "the today programme" over the
actual candidate list → the model reasons its way to the Today programme, while
prod served *Farming Today* via fallback index 0). A working ranker fixes most
of the last month's wrong-serves.

## Approach

Switch `rank_candidates_once` (`ranker.rs:105`) from the OpenAI-compat
`/v1/chat/completions` endpoint to Ollama's **native `/api/chat` with
`think: false`**, so the model answers immediately instead of monologuing past
the timeout.

- Known landmine: `think:false` caused hallucination on the scoped BBC
  *extraction* call (verbatim-copy prompt rule was the fix there). The ranker
  is a different, safer call shape — pick-an-index-from-a-short-list — but
  validate against the corpus anyway (see test surface).
- Keep `extract_json_object`'s markdown-fence stripping: nvfp4 ```json-fences
  its output regardless of format hints (confirmed again in the 2026-07-12
  repro).
- Do NOT just raise the timeout instead: ~10 s of thinking is a bad voice-UX
  tax on every ambiguous turn, and the thinking budget isn't bounded — it can
  exceed any timeout we pick.
- Response shape differs between `/api/chat` and `/v1/chat/completions`
  (`message.content` vs `choices[0].message.content`); adjust the parse and the
  stubbed-Ollama tests.

## Test surface

- `crates/radiobox-voice/src/ranker.rs:178-376` stubbed-Ollama tests: update the
  stub to the `/api/chat` request/response shape; keep the existing matrix
  (valid index, null → NoMatch, malformed → Invalid, out-of-range → Invalid,
  fenced JSON, transport error, retry-then-succeed, give-up-after-retries).
- Add one live-ish validation before calling it done: run the ranker prompt
  with `think:false` against the real nvfp4 model for the observed prod cases
  ("the today programme", "miles david", "the charge of his death") and check
  it picks/refuses sensibly — this is the hallucination guard.
- End-to-end on the dev VM: an ambiguous query should log
  `rank_path="llm_ranked"` (or `llm_none`), not `fallback_deterministic`.

## Where it lives

- `crates/radiobox-voice/src/ranker.rs:20` — `RANK_TIMEOUT_SECS = 8`
- `crates/radiobox-voice/src/ranker.rs:105-160` — `rank_candidates_once` (endpoint, body, parse)
- `crates/radiobox-voice/src/ranker.rs:68` — `extract_json_object` fence stripping
- `crates/radiobox-orchestrator/src/on_demand.rs:142-188` — LLM branch + `classify_llm_outcome`

## Related

- [[02-fallback-rate-alerting]] — why this was invisible for a month; ship together
- Memory/context: gemma nvfp4 JSON fencing; gemma nvfp4 think:false extraction
  hallucination; Ollama 0.30.9 MLX regression (Mac Studio is on 0.30.9)

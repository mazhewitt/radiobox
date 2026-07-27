# Corpus-replay harness needs per-quant CI gating

Status: needs-info (deferred 2026-07-21, user decision) — runner choice (Mac Studio over LAN vs pinned-digest container) explicitly deferred until more data; note the risk stands: quant swaps / Ollama upgrades still reach the household with no automated signal (this class of drift has bitten twice — 0.30.9 tool-call regression, KV-cache nondeterminism)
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

## Cross-references

- `crates/radiobox-voice/tests/corpus_replay.rs` — the harness.
- `crates/radiobox-voice/tests/fixtures/corpus_replay_nvfp4.json` —
  the fixture (Mac Studio nvfp4 baseline).
- Memory `project_ollama_hybrid_think` — context on why routing
  stability is load-bearing.
- `.scratch/voice-help/05-tts-timeout-and-error-taxonomy.md` — the
  incident write-up that exposed the routing-layer gap.

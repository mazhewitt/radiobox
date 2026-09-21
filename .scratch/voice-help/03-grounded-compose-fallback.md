# Grounded compose fallback: tailored answers for long-tail help questions

Status: ready-for-human (no-go 2026-09-21, Maz — parked: a second nvfp4 think:false call with the known hallucination/latency history, default-off, is not worth building until 04's teaching backstop has shipped and someone wants to switch this on and watch it; revisit after)
Reported: 2026-07-22
Reporter: mazda (from the voice-help explore session)

Layer on top of 02 for questions no authored subtopic anticipates ("can I
set a timer while music is playing?"). Second LLM call composes a tailored
answer **grounded strictly in the authored help docs** — Gemma composes,
never recalls.

## Design sketch

- Trigger: `help` tool fired but subtopic match is absent/weak (02's
  nearest-subtopic path). Instead of the generic fallback, make a second
  Ollama call: system prompt = the matched topic's authored doc(s) + hard
  instruction to teach ONLY phrasings that appear verbatim in the doc,
  ≤ 2 sentences; user = the transcribed question. think:false, temp 0.
- Speak the result via the same confirmation seam. On any failure
  (timeout, empty, fenced junk) fall back silently to 02's authored
  nearest-subtopic answer — the user should never perceive this layer
  failing.
- **Config-flagged** (env-gated, default off — same pattern as the wake
  detector hardening knobs, 7d043a2) so it can be disabled in prod
  independently of 02 if drift appears after a model/quant change.

## Known model risks this must respect

- nvfp4 + think:false unfaithful-generation family: hallucinated
  programmes, ignored response_format, ```json fencing, KV-cache session
  nondeterminism. Mitigations: strict grounding doc, short output budget,
  strip fences, `keep_alive` discipline per prod config.
- Latency: second call must fit the ~8–10s turn deadline alongside
  extraction; think:true is not an option (blew the ranker deadline).
  Use 01's measured p95 as the budget check.

## Gates to land

- **G3**: 01's Mode B verdict passed — ~100% closed-loop fidelity (every
  taught phrasing re-parses to the expected tool) and p95 latency in
  budget. One invented phrasing in the eval = fail; a help system that
  teaches phrases the parser rejects is worse than no help.
- Runtime closed-loop guard considered in design: optionally re-parse
  taught phrasings at answer time and fall back to authored text on
  mismatch (cost: extra extractor call — decide with latency data).
- Fallback path (timeout/junk → authored answer) covered by tests.
- `make test-all` green; corpus replay unaffected (this layer adds no new
  aggregator prompt surface — verify that claim in design).


## Comments

- 2026-09-21 (Maz, via scratch-loop): no-go for now. Not deleted — the design sketch and gates stand; revisit once `04` is live.

# Enable the skill picker on the Pi to realise the aggregator-path latency win

Status: resolved
Resolved: 2026-05-18 — landed as OpenSpec change `enable-pi-skill-picker`, archived to `openspec/changes/archive/2026-05-18-enable-pi-skill-picker/`. Pi host_vars now set `radiobox_skill_picker: "1"`, `radiobox_skill_picker_kind: "hybrid"`, `radiobox_skill_picker_confidence_threshold: "0.6"`; deployed via `make update-pi`; free-form `/say` utterances now route through the scoped (~1 s) path instead of the aggregator (~4 s). Spec contract codified in `openspec/specs/pi-deployment/spec.md` "Pi orchestrator runs the skill picker in hybrid mode".
Reported: 2026-05-18
Reporter: mazda (surfaced concretely by `tighten-voice-turn-latency-budget` post-deploy measurement on the kitchen Pi 2026-05-18)

## What

`tighten-voice-turn-latency-budget` shipped a ~4.1× scoped-vs-aggregator
latency drop (voice.intent.dur_ms: 4206 ms aggregator → 1023 ms scoped
BBC, measured against the deployed Mac Studio Ollama on
`gemma4:e4b-nvfp4`). But the win is currently realised **only** for:

1. Regex-claim turns ("play radio 4", "stop", "play X on spotify",
   "what's playing") — these never hit Ollama at all, so they pay no
   intent latency.
2. Explicit-keyword scoped turns ("play that bbc programme about X",
   "play X on spotify") — these scope-claim by skill keyword and use
   the `think: false` scoped path.

Free-form prose that doesn't keyword-claim (e.g. *"find me a podcast
about climate"*, *"can you put on something jazzy"*) still falls
through to the aggregator with `think: true` and pays the full 4.2 s.
The proposal's predicted ~2.0 s **weighted-median** assumed roughly
36% of household traffic falls into this bucket; today on the Pi
they're 4.2 s, not the 1.0–1.6 s the picker would route them to.

The picker (`crates/radiobox-orchestrator/src/skills/picker.rs`) already
exists, gated by `RADIOBOX_SKILL_PICKER_ENABLED=false` on the Pi. With
it enabled, free-form utterances would be classified into one of the
advertised scoped skills (weather, bbc, timer, shopping-list) and
dispatched via the cheap `think: false` scoped path.

## Fix sketch

Flip three env vars in `deploy/ansible/inventory/host_vars/<pi host>.yml`:

```yaml
radiobox_skill_picker_enabled: true
radiobox_skill_picker_kind: hybrid          # classifier first, LLM fallback on low-confidence
radiobox_skill_picker_confidence_threshold: 0.6
```

Then `make update-pi` and re-run the corpus replay against the
deployed Pi for one more before/after measurement. Expected impact on
free-form aggregator-bound traffic: ~4200 ms → ~1050–1600 ms (classifier
~50 ms + scoped LLM ~1000 ms; LLM-picker fallback ~600 ms + scoped LLM
~1000 ms).

## Why not in scope of `tighten-voice-turn-latency-budget`

Enabling the picker is a host-config flip, not a code change. The
latency-budget change deliberately stayed within "make scoped paths
fast" rather than "force more traffic onto scoped paths". The picker
spec is gated by `add-skill-picker` / `skill-routing` capability work
that already shipped — this is an operational decision, separate from
the latency mechanics this change owns.

## Risks to weigh

- Picker mis-routes can drop into a scoped skill that doesn't have the
  right tool. Pre-existing `skill-routing` invariant: aggregator
  retains every advertised tool as a safety net (see memory
  `feedback_picker_as_overlay_not_replacement`).
- The Hybrid classifier weights file
  (`/etc/radiobox/picker_weights.json` or similar) must be in place
  before `kind: hybrid` works — `Llm`-only is the safer first step.

## Impact

Closes the proposal's "weighted-median ~2.0 s" goal for the aggregator
slice of household traffic.

## Cross-references

- Memory `project_ollama_hybrid_think` — the mechanics behind the
  scoped-vs-aggregator latency split.
- Memory `feedback_picker_as_overlay_not_replacement` — the safety-net
  invariant.
- Memory `feedback_picker_corpus_actual_family_phrasings` — picker
  classifier training data sourcing.

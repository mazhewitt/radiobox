## 1. Teaching wording (one source of truth)

- [x] 1.1 `help_topics::CATEGORIES` — the capability categories the authored `OVERVIEW` names, shared spine for both spoken surfaces
- [x] 1.2 `help_topics::no_route_teaching()` composed from `CATEGORIES`; ≤ 30 words (24 as authored), no tool identifiers, ends with "Ask me what I can do."
- [x] 1.3 Doc-shape test `no_route_teaching_is_short_and_derived_from_the_overview`: word budget, no tool names, invitation ending, and every category also named by `OVERVIEW`
- [x] 1.4 `OVERVIEW` and its existing test left unchanged

## 2. No-route branch

- [x] 2.1 Confident-wake no-route speaks `no_route_teaching()` via the existing `speak_error()` Piper path (no new canned asset)
- [x] 2.2 `suppress_wakeword_no_toolcall_error`, `no_route_wake_confidence` and `suppress_no_route_tests.rs` byte-identical
- [x] 2.3 `existing_error_tts` arm, generic-error arm, `no_speech` result shape, `outcome`/`route_path` span attrs unchanged
- [x] 2.4 `orch.recv` span attr `no_route_response` = `teaching` | `silent`
- [x] 2.5 `config.rs` doc comment for `no_route_wake_confidence` names the new wording

## 3. Tests

- [x] 3.1 Confident wake + no route → Piper speaks exactly the teaching line (flipped `listen_confident_no_route_speaks_apology` → `..._speaks_the_teaching_line`)
- [x] 3.2 Low-confidence wake → Piper never called, span `no_route_response=silent`
- [x] 3.3 Confident wake → span `no_route_response=teaching`, `outcome=no_speech`
- [x] 3.4 Non-wakeword (`source=cli`) → teaching line spoken once
- [x] 3.5 Missing `wake_confidence` fail-open test (`mcp_contract_say.rs`) flipped to the teaching line
- [x] 3.6 RED observed before GREEN on all four; wording swap mutation-checked

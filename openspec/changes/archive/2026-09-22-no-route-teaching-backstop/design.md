## Context

The no-route branch lives in `http/listen/mod.rs`: `is_no_route` (failure
message contains "did not pick any tool") → `should_speak` from
`failure.speak_error_on_failure && !suppress_wakeword_no_toolcall_error(..)` →
`speak_error(&state, "Sorry, I didn't get that.")` → `no_speech` result. The
gating function and its five unit tests
(`src/http/listen/suppress_no_route_tests.rs`) are the shipped
`audible-no-route-feedback` behaviour and are deliberately untouched here.

## Decisions

**D1 — wording composed from a shared category list, not forked prose.**
`OVERVIEW` expands each category into a full phrase ("set kitchen timers"), so
the two surfaces cannot share a single string. `CATEGORIES: &[&str]` is the
shared spine: `no_route_teaching()` renders it as a bare list, and a doc-shape
test asserts every entry appears verbatim in `OVERVIEW`. `OVERVIEW` itself
stays a `&'static str` (it is spoken verbatim and compared by `assert_eq!` in
`skills/help.rs`), so it is not re-rendered from `CATEGORIES` — the test, not
the type, is what holds them together.

**D2 — ≤ 30 words, a hard test budget.** This line can fire on a marginal wake,
so it must not become a monologue. 24 words as authored. The bare-capability
`OVERVIEW` (≤ 60 words) remains the long answer, reached by *asking*.

**D3 — `no_route_response` span attribute.** The wake-confidence analytics
(`analyse-logs`) previously separated spoken from suppressed no-route turns by
the apology text. With the wording changed, the distinction is made explicit on
the `orch.recv` span: `"teaching"` / `"silent"`. `outcome=no_speech` and
`route_path` are left byte-identical so nothing keyed off them breaks.

**D4 — a function, not a `const`.** Joining `CATEGORIES` needs runtime
formatting. `speak_error` takes `&str`, so the call site passes
`&no_route_teaching()`; the allocation is once per no-route turn.

**D5 — only this branch.** The `existing_error_tts` arm (a lower layer already
voiced something) and the generic-error arm below it are untouched, so
ASR-unreachable and resolver failures keep their own wording. The
`stripped_empty` wake-only short-circuit returns long before this `Err(..)`
arm, so "ASR heard nothing" is structurally a different path and keeps its
late-boop behaviour — no conflation, as the issue required.

## Risks

- **Spoken-length coupling.** Checked: prod `tts_timeout_secs: 30`
  (`deploy/ansible/inventory/group_vars/pi.yml`), default 10; the help overview
  (~60 words) already speaks through the same Piper path. A 24-word line is
  well inside the budget.
- **Teaching an empty room.** Mitigated by leaving the confidence gate exactly
  as shipped, and covered by a test asserting Piper is never called on a
  low-confidence wake.

## Open Questions

None.

## Post-review notes (2026-09-22)

- Wording: bare nouns after "I can do" read robotically ("I can do radio").
  The line now says "I can help with radio and podcasts, music, timers, weather,
  the shopping list, maths and the lights", which keeps the noun list bound to
  `OVERVIEW` by substring and reads naturally; budget raised 25 → 30 words.
- The span attr `no_route_response` has a third value, `skill_voiced`: a lower
  layer already spoke its own wording (`existing_error_tts`), so neither the
  teaching line nor silence describes the turn. Set from the branch that ran,
  not from `should_speak`.
- Known residual: the doc-shape test proves `CATEGORIES ⊆ OVERVIEW`, not the
  reverse; a category added to `OVERVIEW` only would be missing from the
  backstop until someone notices. Rendering `OVERVIEW` from the list was
  rejected (D1) because it is spoken verbatim and asserted on.
- The `voice-help` delta is a MODIFIED requirement (the requirement exists in
  the main spec); `openspec archive` rejects an ADDED collision outright.
- Also touched: `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2`
  (comment describing the threshold now names the backstop).


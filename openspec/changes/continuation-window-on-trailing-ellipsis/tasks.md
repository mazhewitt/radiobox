## 1. Continuation window

- [x] 1.1 Pure `continuation_needed` / `resolve_continuation_reply` / `continuation_clarification` + unit tests
- [x] 1.2 `ClarificationKind::Continuation`; router split into `route_claimed` + `route_unclaimed`
- [x] 1.3 `/listen` opens the window (no tts, `expecting_followup`) after the pre-claims miss; the held turn records an activation
- [x] 1.4 Follow-up capture joined and routed through the full router; stop/dismiss/courtesy drop the prefix
- [x] 1.5 `/listen` integration tests (two real calls, decider never called, activations recorded), mutation-checked
- [x] 1.5a Satellite: a tts-less follow-up arm boops + drains before capturing (`plan_follow_up_cue` + pytest)
- [ ] 1.6 Human check on the Pi: "hey jarvis, put eggs on the…" pause "shopping list" → boop, confirmation, Loki `continuation_opened` then `continuation_joined`

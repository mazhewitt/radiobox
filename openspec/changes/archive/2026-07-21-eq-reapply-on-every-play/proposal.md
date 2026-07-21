# EQ re-applies on every play (drop the profile-change dedupe)

## Why

The A10 ships EQ globally OFF after every power-cycle/reboot. The spec'd
dedupe ("switch only when the profile changes") meant that after an A10
power-cycle, a user who kept listening to the same content class (speech →
speech) never got EQ re-armed: the orchestrator's remembered profile was
unchanged, so no `EQOn`+`EQLoad` was sent and the speaker played flat
indefinitely. Observed live 2026-07-08 (see
`.scratch/a10-eq-rearm-after-power-cycle/README.md`). The spec's own claim
that "`EQOn` SHALL be sent on every profile change so the EQ re-arms after a
speaker power-cycle" was false in exactly this case.

## What changes

- The EQ preset is applied unconditionally on every successful play (kitchen
  zone) — the "switch only when the profile changes" requirement and the
  remembered-profile state are removed.
- Cost: two extra best-effort HTTP GETs per user play action (verified: every
  `apply_content_eq` call site fires once per play, no amplification).
- The best-effort requirement no longer references the remembered profile;
  retry-after-failure now falls out naturally (every play re-applies).
- Decision recorded in triage 2026-07-21 (mazda): "drop the dedupe
  (`needs_apply`) and always apply on play". The optional
  persistent-unreachable warning is deferred (still open in the .scratch
  issue).

## Impact

- Affected spec: `content-aware-eq`
- Affected code: `crates/radiobox-orchestrator/src/eq.rs` (`needs_apply`
  removed), `crates/radiobox-orchestrator/src/server.rs` (`last_eq_profile`
  cache removed, gate dropped), new regression test
  `tests/a10_eq_reapply_after_power_cycle.rs`.

# Tighten skills-router: collapse the dispatch trait + split http.rs tests

Status: ready-for-agent
Reported: 2026-05-12
Reporter: mazda
Source: walkthrough of the skills-router deepening (commits eb0de19 + e5cb7de)

## Summary

Two related cleanups identified during the post-deepening walkthrough.
Both are about reducing ceremony in code paths that were shaped by the
deepening's first-pass design choices — neither is a correctness issue,
both are quality-of-life improvements that make the skills layer easier
to extend.

## Item A: collapse `try_match` + `dispatch` into one trait method

### Files

- [crates/radiobox-voice/src/skill.rs](../../crates/radiobox-voice/src/skill.rs) — `Skill` trait, `SkillMatch`, `SkillDispatchFuture`
- [crates/radiobox-orchestrator/src/skills/bbc.rs](../../crates/radiobox-orchestrator/src/skills/bbc.rs) — 4-line downcast preamble + `Box::pin(async move {})` wrapper
- [crates/radiobox-orchestrator/src/skills/timer.rs](../../crates/radiobox-orchestrator/src/skills/timer.rs) — same shape
- [crates/radiobox-orchestrator/src/skills/playback_control.rs](../../crates/radiobox-orchestrator/src/skills/playback_control.rs) — same shape
- [crates/radiobox-orchestrator/src/skills/now_playing.rs](../../crates/radiobox-orchestrator/src/skills/now_playing.rs) — same shape
- [crates/radiobox-orchestrator/src/skills/shopping_list.rs](../../crates/radiobox-orchestrator/src/skills/shopping_list.rs) — same shape
- [crates/radiobox-orchestrator/src/skills/stop_everything.rs](../../crates/radiobox-orchestrator/src/skills/stop_everything.rs) — same shape
- [crates/radiobox-orchestrator/src/skills/router_tests.rs](../../crates/radiobox-orchestrator/src/skills/router_tests.rs) — stub skill mirrors the same shape
- [crates/radiobox-orchestrator/src/skills/mod.rs](../../crates/radiobox-orchestrator/src/skills/mod.rs) — `SkillRouter::route` walks `try_match` then `dispatch`

### Problem

The current `Skill` trait has two methods (cheap regex check + expensive
dispatch) connected by an opaque `SkillMatch` (Box<dyn Any + Send + Sync>).
Every skill's dispatch starts with:

```rust
fn dispatch<'a>(&'a self, ctx: &'a Ctx, m: SkillMatch) -> SkillDispatchFuture<'a> {
    Box::pin(async move {
        let payload = m.downcast::<XMatch>().map_err(|_| {
            SkillFailure::new(SkillFailureKind::Internal, "...unexpected payload...")
        })?;
        // real work
    })
}
```

That's ~5 lines of pure ceremony per skill (×6 skills = ~30 LOC of
identical boilerplate). The root cause is dyn-safety: `Vec<Box<dyn
Skill>>` forces type erasure somewhere, so the match payload becomes
`Any` and dispatch's body needs `Pin<Box<dyn Future>>` because `async fn`
in dyn-traits isn't stable. The split was justified in design.md as
"cheap try, expensive dispatch — router decides on cheap", but in
practice the only expensive arm is `BbcSkill`'s LLM call, and that runs
on the *fallthrough* path which doesn't go through `try_match` anyway.
The split buys us nothing.

### Deepening sketch

Collapse the two methods into one, returning `Option<Future>`:

```rust
#[async_trait]
pub trait Skill<Ctx: SkillContext>: Send + Sync {
    fn id(&self) -> &'static str;
    /// Returns `Some` if this skill claims the utterance — the future
    /// is then awaited for the result. Returns `None` to pass.
    async fn try_dispatch(
        &self,
        ctx: &Ctx,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>>;
}
```

Adding `async-trait` as a workspace dep gets the `async fn` ergonomics
inside `dyn Trait`. The router becomes:

```rust
for skill in &self.skills {
    if let Some(result) = skill.try_dispatch(ctx, &utt).await {
        return (skill.id(), result);
    }
}
self.fallthrough.try_dispatch(ctx, &utt).await
    .unwrap_or_else(/* no-match outcome */)
```

`SkillMatch`, `FallthroughMatch`, `SkillDispatchFuture`, and the
`downcast` machinery all go away. Each skill's body becomes one
contiguous block — match regex, build resolved command, run side
effects, return outcome.

### Cost / effort

One afternoon. Mechanical change to all 6 skills + router + tests. The
`router_tests.rs` stub becomes simpler. The behavioural contract is
unchanged so the eval corpus is the regression gate.

### Open question

The "skill runs a cheap regex, returns Some" pattern still works in the
collapsed form — skills that want to bail early just `return None` after
their regex miss without entering the awaiting branch. But the
type-level distinction between "matched, here's the work" and "matched,
ran the work, here's the result" is lost. For the current 6 skills this
isn't a problem; it might matter if future skills want a "matched but
let me defer" pattern (none currently planned).

## Item B: split the `http.rs` test module

### Files

- [crates/radiobox-orchestrator/src/http.rs](../../crates/radiobox-orchestrator/src/http.rs) — ~1200-line `mod tests` at the bottom

### Problem

http.rs is 2604 lines, and ~1200 of those are a single `mod tests`
covering /say timer tests, /say BBC tests, /listen activation tests,
/listen ASR fallback tests, post_tool tests, chime tests, end-to-end
playback tests. They're tokio integration tests that spin up stub
Ollama / stub satellite / real ServerState. They group naturally by
concern but currently they're concatenated.

The test module being in http.rs has two costs:
1. http.rs is hard to navigate — the production code is buried in the
   first ~1400 lines, the rest is tests.
2. When a skill regresses, the test that catches it is in http.rs, not
   next to the skill. The "where do I add a test for this?" question
   has a non-obvious answer.

### Deepening sketch

Move the integration tests into `crates/radiobox-orchestrator/tests/`
(cargo integration-test convention), split by concern:

- `tests/listen_activation_buffer.rs` — the existing
  `listen_writes_activation_record_for_successful_turn` and friends
- `tests/say_timer.rs` — the 6 `say_*_timer_*` tests
- `tests/say_playback.rs` — pause/stop/resume/chime tests
- `tests/say_shopping_list.rs` — WhatsApp bridge tests
- `tests/say_bbc.rs` — play_live_radio / play_audio / search tests
- `tests/listen_asr_fallback.rs` — ASR fallback shape tests (the
  `asr_fast_path_tests` module already in http.rs)

What stays in http.rs `mod tests`: unit-level helpers (Envelope
serialization, AppError → status mapping, SkillFailure ↔ AppError
adapters). Those are tightly coupled to types in http.rs and don't
benefit from moving.

### Cost / effort

One afternoon. Mostly cut-and-paste with `use` statement adjustments
(the test helpers — `spawn_ollama_returning_tool`, `cfg_with_satellite`,
`multipart_listen_request` etc. — need to live in a shared
`tests/common/mod.rs`). Eval corpus + smoke test stays the regression
gate.

### Why these two together

They're not independent — both touch the same "what does a skill look
like" surface. The trait refactor (A) changes how each skill's
production code is written; the test split (B) changes where each
skill's tests live. Doing them together means a contributor writing a
new skill sees one consistent pattern: skill body in `skills/<name>.rs`,
tests in `tests/<name>.rs`. Doing them separately means churning the
skill files twice.

## Suggested order

1. **Test split first** (smaller, no behaviour change, no API change).
   Land in one commit.
2. **Trait collapse second** (mechanical refactor across 6 skills,
   eval-corpus gates the merge).

## Out of scope

- Splitting http.rs's *production* code further (ASR fast-path module,
  error-mapping module). That's a separate deepening — see
  `.scratch/architecture-deepening/05` notes about the remaining
  http.rs LOC target.
- Adding dispatch-level unit tests to each skill module. Possibly
  worth doing alongside item A if the new shape makes context-stub
  construction easier; otherwise its own item.

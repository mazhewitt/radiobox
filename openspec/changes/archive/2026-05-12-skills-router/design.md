## Context

The orchestrator's voice-intent layer grew organically. [`intent_regex.rs`](../../../crates/radiobox-orchestrator/src/intent_regex.rs) (573 LOC) holds anchored regexes for the closed-vocab paths (timer, playback control, live radio); everything else falls into a single Gemma-with-13-tools call constructed in `crates/radiobox-voice/src/lib.rs`. The dispatch side — `execute_voice_play`, `execute_playback_control`, `execute_start_timer`, `execute_stop_everything`, `execute_add_to_shopping_list`, `execute_voice_post_action`, `execute_resolved_command`, `execute_voice_play_deferred`, plus the six `execute_*_timer` helpers — lives in [http.rs](../../../crates/radiobox-orchestrator/src/http.rs), which has crossed 3679 LOC and routes every concern (HTTP wiring, intent dispatch, tool dispatch, confirmation voice, error mapping, timer state, now-playing state) through a single module.

Two consequences:

1. Every new intent (S4 Spotify, S5 weather, S6 maths) touches both `intent_regex.rs` and `http.rs` and forces re-reading the whole prompt + 13-tool surface that Gemma sees. Cost-per-skill grows superlinearly.
2. The confirmation voice path (canned ack → satellite POST → TTS fallback) is decided inside `execute_voice_play`'s body via `try_canned_short_circuit` and `speak_for_voice` calls. The decision tree is not localised; future canned-confirm refinements will keep editing handler bodies.

This slice is **roadmap S2** — the structural prerequisite for S3 (prompt diet), S4–S6 (new skills), and S7/S8 (modes). It is explicitly a refactor: same eval pass rate, same HTTP contract, same tool descriptions.

It also closes [`.scratch/architecture-deepening/05`](../../../.scratch/architecture-deepening/05-orchestrator-http-elephant.md) (the `http.rs` elephant) and consolidates the seam targeted by [`.scratch/architecture-deepening/01`](../../../.scratch/architecture-deepening/01-confirmation-voice.md) without fully extracting a `Confirmation` module.

## Goals / Non-Goals

**Goals:**

- Reshape voice intent as a `Skill` trait + `SkillRouter` registry. Adding a new skill is one new file + one registration-line change; no edits to other skills.
- Drop `http.rs` to under 1200 LOC by lifting every `execute_*` helper into the skill that owns the intent. Target: `http.rs` contains HTTP wiring, `SkillRouter` invocation, the activations-buffer write, and nothing else of substance.
- Localise the canned-vs-TTS confirmation decision behind one `dispatch_confirmation(outcome)` function — the seam that issue 01's follow-up can later deepen.
- Populate `intent.skill` and `intent.via` truthfully in the activations buffer so the S1 corpus becomes per-skill-evaluable on day one.
- Preserve the 50-utterance eval corpus pass rate exactly. Same prompt, same tool descriptions, same regexes.

**Non-Goals:**

- Per-skill prompt or tool-description diet — that is **S3**, gated by an accuracy matrix.
- Full `Confirmation` module extraction (merging `canned_lookup` / `satellite_client` / `tts` into one deep module) — left for a follow-up slice keyed off [`.scratch/architecture-deepening/01`](../../../.scratch/architecture-deepening/01-confirmation-voice.md).
- Provider routing for Spotify / multi-provider — that arrives with **S4**.
- Mode infrastructure (`Mode` trait, `ModeManager`) — **S7**, deferred until S8 demands it.
- Resolver, satellite, ASR, wakeword changes. This slice is orchestrator-only.
- Replacing the existing `Command` enum with per-skill action types (see Decisions).

## Decisions

### The `Skill` trait

```rust
pub trait Skill: Send + Sync {
    fn id(&self) -> &'static str;
    fn try_match(&self, utt: &Utterance) -> Option<SkillMatch>;
    async fn dispatch(&self, ctx: &SkillContext, m: SkillMatch) -> SkillOutcome;
}
```

- `id()` is the value written to `intent.skill` in the activations buffer. Kebab-case (`playback-control`, `timer`, `bbc`).
- `try_match` is synchronous and cheap — it's the regex-pass step of the router. A skill that uses an LLM still returns `None` here and lets the BBC fallthrough skill drive the LLM call. (The only LLM-using fallthrough is `BbcSkill`; `ShoppingListSkill`'s LLM fallback is invoked inside its own `dispatch` after a coarser regex match.)
- `dispatch` owns the side effects: resolver calls, state mutations, satellite POSTs. It returns a `SkillOutcome` that carries both the structured result (for the HTTP envelope) and the confirmation hint (text + optional canned-id).
- `SkillContext` is an `Arc<ServerState>` newtype that exposes the handles a skill needs (resolver client, timer state, now-playing state, activation hook, tracing span). It does **not** expose `http.rs` internals; skills should never reach back through it.

### Alternatives considered

- **Per-skill action enums**: each skill defines its own `Action` variant rather than reusing the shared `Command` enum. Rejected for S2 — it would balloon the diff (the JSON contract on `/say` and `/listen` references `Command` variants today) and adds ceremony with no clear payoff. The shared `Command` enum stays; per-skill action types can be revisited if a real collision appears.
- **Confidence-ranked routing** (each skill returns a score, router picks the highest): rejected for S2 in favour of registration-order-first-match-wins. Confidence ranking requires every skill to define a comparable score, which is a design problem we don't have evidence for. Anchored regexes (`^...$`) plus careful ordering have so far been sufficient.
- **Move skills to a new `crates/radiobox-skills` crate**: rejected as a default. The skills want the same `SkillContext` that today's `http.rs` builds from `ServerState`; a separate crate would force re-exporting half the orchestrator. Keep skills under `crates/radiobox-orchestrator/src/skills/` for now; promote to their own crate later if the workspace grows enough to justify it.
- **Generic over Skill rather than `Box<dyn Skill>`**: rejected. Heterogeneous registration is the whole point; dynamic dispatch cost is irrelevant on a path that already calls Ollama.

### Router behaviour

`SkillRouter::route(utterance) -> SkillOutcome` walks the `Vec<Box<dyn Skill>>` in registration order:

1. For each skill, call `try_match`. On `Some(m)`, call that skill's `dispatch` and return.
2. If no skill matches, dispatch to the fallthrough skill (`BbcSkill`) with the original utterance. `BbcSkill` then either runs its LLM path or returns a "couldn't understand" outcome.

Registration order (highest precedence first):

```rust
vec![
    Box::new(StopEverythingSkill::new()),
    Box::new(TimerSkill::new()),
    Box::new(PlaybackControlSkill::new()),
    Box::new(NowPlayingSkill::new()),
    Box::new(ShoppingListSkill::new()),
    Box::new(BbcSkill::new()),  // also wired as the fallthrough
]
```

`StopEverythingSkill` first so that "stop" never gets shadowed by a podcast-named "Stop". `BbcSkill` last so that closed-vocab intents win over the open-vocab LLM path.

### `SkillOutcome` and the confirmation seam

```rust
pub struct SkillOutcome {
    pub via: IntentVia,                       // "regex" | "llm" | "none"
    pub result: serde_json::Value,            // HTTP envelope payload
    pub confirmation: Option<Confirmation>,   // None = silent (e.g. now-playing-no-track)
    pub activation_args: serde_json::Value,   // for the activations-buffer record
}

pub struct Confirmation {
    pub text: String,
    pub canned_id_hint: Option<&'static str>, // skill knows when canned exists
}
```

The router (not the skill) calls `dispatch_confirmation(outcome.confirmation)` after `dispatch` returns. `dispatch_confirmation` runs the canned-id-lookup → satellite POST → TTS fallback decision once, in one place. This is the seam that issue 01's follow-up will deepen: today it's a function, later it can become a `Confirmation` module with its own tests.

### What stays in `http.rs`

After S2 lands, `http.rs` contains:

- `router(state)` and the axum route declarations.
- `Envelope` / `ErrorBody` / `AppError` and the error response mapping (these are HTTP concerns, not skill concerns).
- `post_listen` / `post_say` / `post_tool` reduced to: parse request → build `Utterance` → `SkillRouter::route(utt).await` → run confirmation dispatcher → record activation → serialise envelope.
- `get_now_playing` / `get_health` / `get_tool_schemas` / `post_voice_warmup` / `post_listening_start` (these are not intent paths; they stay as-is).

Target: ~1100–1200 LOC. Everything else moves.

### Test surface

The skill router becomes the new test surface for intent behaviour. Tests live in two places:

- Per-skill unit tests under each `skills/<skill>.rs` exercise `try_match` and `dispatch` directly with a fake `SkillContext`. The 50-utterance eval corpus stays in `crates/radiobox-voice/` and continues to run as the integration gate.
- A new `skills/router_tests.rs` covers ordering invariants (StopEverything beats Timer; Timer beats BbcSkill; BbcSkill receives every no-match) and the no-skill-matched-and-fallthrough-disabled error path.

Existing `intent_regex.rs` unit tests move into the skill that owns each regex. Existing `try_canned_short_circuit` tests move next to the new `dispatch_confirmation` function and assert on its observable branches.

## Risks / Trade-offs

- **Regex shadowing during the move** → Mitigation: keep anchored patterns (`^...$`); add a router-order test that exercises each skill's positive cases through the full router, not just `try_match` in isolation. Also run the 50-utterance eval corpus as a pre-merge gate.
- **Confirmation dispatcher extraction subtly changes canned-vs-TTS behaviour** → Mitigation: lift `try_canned_short_circuit` and `speak_for_voice` into the new module *first*, with their existing tests, before any skill migration. Land that extraction as its own commit so a regression bisects cleanly.
- **`SkillContext` becomes a god-object** → Mitigation: keep it narrow at the start (resolver client, timer state, now-playing state, tracing span). Refuse to add a handle until a skill needs it; if a skill needs something off `ServerState` that doesn't fit those, that is signal to revisit the seam, not to widen the context.
- **Diff size makes review hard** → Mitigation: land in three or four commits — (1) confirmation extraction, (2) `Skill` trait + router scaffold + `BbcSkill` (which absorbs the largest chunk of `http.rs`), (3) closed-vocab skills (`TimerSkill`, `PlaybackControlSkill`, `StopEverythingSkill`, `NowPlayingSkill`, `ShoppingListSkill`), (4) `intent_regex.rs` removal + activations-buffer field flip. Each commit keeps the existing tests green.
- **Eval corpus drift** → Mitigation: do not edit the prompt or tool descriptions in this slice. S3 owns the eval matrix; S2 owns the structural change. If a corpus case regresses, debug the move, don't reword the prompt.
- **`Input::Audio` legacy** → The audio-only fallthrough (BbcSkill accepts text + audio, falls through to audio-only on ASR failure) is preserved as-is. The S-A spike decides whether to retire it; S2 carries it forward unchanged.

## Migration Plan

S2 is internal-only — no schema migration, no wire-format change. Activation records produced before S2 carry `intent.skill: "monolithic"` and `intent.via` populated from the request shape; records produced after S2 carry per-skill values. Replay tooling (when it eventually exists) must accept both. The activations-buffer spec delta makes that contract explicit.

Rollback: revert the merge. There is no on-disk state to migrate; the only durable side effect is past activation records, and those remain readable by S2-aware tooling.

## Context

Radiobox already keeps voice intent selection and spoken-response execution separate. The LLM in `crates/radiobox-voice/` emits only a tool call plus `heard_text`; the Rust orchestrator in `crates/radiobox-orchestrator/src/http.rs` decides when to call TTS and what fixed confirmation or error string to speak.

The current bug comes from that deterministic layer. `execute_voice_play` always calls `speak_for_voice()` before `execute_resolve_and_play()`, regardless of whether the resolved command is a high-confidence canonical ID (`LiveStation`, curated `Podcast`) or the fallback `Programme(_)` path that relies on the VM resolver's on-demand search flow, often through Tier 3 browser automation. If the resolver then returns `unknown_entity` or another failure, `voice_error_response` reuses the earlier TTS diagnostic instead of attempting a second, user-safe error utterance.

This is a Phase 3 voice-bridge polish change across the Rust orchestrator and the local TTS service. It changes the user-visible sequencing on laptop, UTM, and eventual Pi deployments, but it does not add a new dependency, change the resolver contract, or modify the LLM prompt/tool surface.

## Goals / Non-Goals

**Goals:**
- Make the uncertain `Programme(_)` path deterministic and non-misleading by deferring its spoken confirmation until resolver `/play` has succeeded.
- Preserve the current latency-optimized optimistic confirmation path for canonical live-radio and curated-podcast requests.
- Ensure the voice bridge always attempts a safe spoken error message when command execution fails, even if an earlier confirmation attempt already happened in the same request.
- Preserve the primary HTTP result contract while exposing enough diagnostics to reconstruct the audible sequence for tests and operators.

**Non-Goals:**
- Changing the LLM system prompt, tool schemas, or the model's role in phrasing confirmations.
- Improving on-demand match quality in the resolver; that belongs to the follow-on confidence-scoring slice.
- Changing direct MCP tool behavior; `/mcp/tools/*` remains JSON-only.
- Adding a new resolver endpoint, new environment variables, or any deployment/migration step outside the orchestrator image.

## Decisions

### Decision 1: Keep spoken-response policy deterministic and orchestrator-owned

**Chosen:** leave the model as a tool selector only.

The repo already enforces this boundary in `crates/radiobox-voice/src/lib.rs`: the system prompt asks for a single tool call, and the tool schemas in `crates/radiobox-common/src/tool_schemas.rs` do not carry any model-authored response text. Keeping wording and ordering inside the orchestrator avoids introducing a second response-planning surface for a bug that is purely about execution timing.

**Alternative considered:** add prompt instructions or a model-authored response hint. Rejected for this slice because it would not fix the existing short-circuit in `voice_error_response`, and it would make the smallest UX repair depend on model behavior rather than on deterministic server logic.

### Decision 2: Split voice-play confirmation timing by resolved-command certainty

**Chosen:** keep optimistic pre-flight confirmation for `ResolvedPlayable::LiveStation(_)` and canonical `ResolvedPlayable::Podcast(_)`, but defer confirmation for `ResolvedPlayable::Programme(_)` until after `execute_resolve_and_play()` succeeds.

This maps to the actual confidence split already present in `crates/radiobox-voice/src/resolve.rs`: live stations and curated podcasts carry canonical IDs before the resolver is called, while `Programme(_)` is the fallback free-text path, including unknown podcast names that fall through from the podcast catalog miss. The fix therefore targets the real uncertainty boundary instead of special-casing a few names.

**Alternative considered:** defer confirmation for all play commands. Rejected because it would regress the faster, better-behaved live-radio and curated-podcast happy paths without addressing a real correctness problem there.

### Decision 3: Always attempt error speech on voice-command failure

**Chosen:** `voice_error_response` always performs an error-speech attempt when TTS is enabled, even if a prior confirmation diagnostic already exists.

The current `Some(prior_tts) => reuse it` branch is what produces silence after a failed optimistic confirmation. Replacing that with an explicit second attempt keeps the HTTP error primary while guaranteeing that the user hears either the safe error utterance or, at minimum, the TTS failure is reflected in diagnostics.

**Alternative considered:** only do this for `Programme(_)` failures. Rejected because the short-circuit lives in a shared error path, and the broader rule is simpler and more user-safe: voice failures should not go silent just because an earlier utterance was attempted.

### Decision 4: Preserve backward compatibility with additive TTS diagnostics

**Chosen:** keep the existing single `tts` diagnostic field for compatibility and add a second diagnostic structure that can hold both `confirmation` and `error` attempts when a request made two speech calls.

The orchestrator test surface already asserts against `result.tts.attempted` and `result.tts.success`. Replacing `tts` outright with a nested object would turn this small UX repair into a response-contract migration. The additive shape keeps existing readers working while allowing new tests to assert the full audible sequence.

The compatible rule is:
- `result.tts` continues to represent the last TTS attempt in the request
- `result.tts_attempts.confirmation` and `result.tts_attempts.error` are populated only when relevant

**Alternative considered:** replace `tts` with `tts: { confirmation, error }`. Rejected because it would force every existing consumer and test to move at once for a change that is otherwise local to the voice bridge.

### Decision 5: Do not change resolver, prompt, or deployment contracts in this slice

**Chosen:** implement the behavior entirely inside `crates/radiobox-orchestrator/src/http.rs` and its adjacent TTS serialization helpers.

No resolver API change is needed because the fix depends only on whether `/play` succeeded or failed, which the orchestrator already knows. No deployment migration is needed because the orchestrator already ships the TTS client and the user-safe error strings.

**Alternative considered:** add resolver-side uncertainty metadata or model-authored acknowledgement hints. Rejected because they would enlarge the change surface without solving the current audible failure mode more cleanly.

## Risks / Trade-offs

- **[Risk] Optimistic live-radio or curated-podcast failures can now produce two utterances** (`"Playing BBC Radio 4"` followed by a safe error) → Mitigation: accept this in the deterministic slice because it is less misleading than silence; a follow-up can soften optimistic copy if the double-utterance proves awkward.
- **[Risk] Additive diagnostics duplicate some data** between `tts` and `tts_attempts` → Mitigation: keep `tts_attempts` optional and populate it only when more than one speech attempt occurred.
- **[Risk] The slice does not improve bad on-demand matches that resolve successfully to the wrong show** → Mitigation: this is intentionally deferred to the confidence-scored resolver slice; this design only fixes confirmation/error ordering.

## Migration Plan

1. Update the spoken-response delta spec to capture the new confirmation ordering and failure-speech requirement.
2. Add orchestrator tests for three cases: uncertain `Programme(_)` failure, optimistic live/podcast failure, and existing confirmation-failure-on-success behavior.
3. Ship the change as an orchestrator-only rollout; no resolver, satellite, or deployment artifact migration is required.
4. Roll back, if needed, by reverting the orchestrator change alone.

## Open Questions

- Should a later polish slice replace optimistic `"Playing X"` copy with a softer acknowledgement such as `"Trying X"` for the pre-flight paths?
- Once the resolver confidence-scoring slice lands, do we still need the catalog-driven split between optimistic `Podcast(_)` and deferred `Programme(_)`, or should all non-station content converge on one response policy?
## Why

Radiobox's current Phase 3 voice bridge speaks an optimistic "Playing X" confirmation before the resolver has proved that uncertain on-demand content can actually be played. When a request falls through to `ResolvedPlayable::Programme(_)` and the VM-side resolver returns `unknown_entity` or another failure, the user hears a cheerful confirmation followed by silence, which is indistinguishable from a hung system.

This needs a deterministic orchestrator-side fix now because the failure is in response ordering, not in LLM intent selection. The affected path crosses the Rust orchestrator/TTS layer and the VM resolver's on-demand path (typically Tier 3 browser search), and it shows up on every deployment target that uses `/say` or `/listen`, from the laptop and UTM dev targets to the eventual Pi runtime.

## What Changes

- Defer the spoken confirmation for `ResolvedPlayable::Programme(_)` until after resolver `/play` succeeds. Keep the current pre-flight confirmation timing for live stations and curated podcasts, where the request already carries a canonical ID and the optimistic path is materially safer.
- Change the voice error path so it always attempts a short, safe spoken error message even when a confirmation TTS attempt already happened earlier in the same request.
- Preserve the primary HTTP result semantics: successful commands stay successful even if TTS fails, and failed commands keep their original typed error envelope even if error speech also fails.
- Record both confirmation and error TTS attempts in an additive diagnostic shape so callers can inspect the full audible sequence without breaking the existing `tts` field contract.
- Keep this slice fully deterministic and orchestrator-owned: no LLM prompt changes, no tool-schema changes, and no new resolver API surface.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `spoken-response`: voice confirmations become content-dependent, and voice failures MUST still speak a safe error message even if an earlier confirmation attempt already occurred in the same `/say` or `/listen` flow.

## Impact

- **Rust orchestrator**: `crates/radiobox-orchestrator/src/http.rs` changes the ordering of `execute_voice_play`, updates `voice_error_response`, and adds additive TTS-attempt diagnostics for voice-bridge responses.
- **TTS diagnostics**: `crates/radiobox-orchestrator/src/tts.rs` or adjacent response-shaping helpers may grow a second-attempt diagnostic structure while preserving existing single-attempt consumers.
- **Tests**: orchestrator `/say` contract tests need to cover the uncertain `Programme(_)` failure path, the optimistic live/podcast failure path, and the existing "playback succeeds, confirmation fails" contract.
- **Deployment targets / tiers**: user-visible behavior changes on the root-netns orchestrator/TTS path; the immediate failure case is most visible on on-demand requests that resolve through the VM resolver's Tier 3 browser path, while live-radio and curated-podcast happy paths remain unchanged.
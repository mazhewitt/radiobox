## 1. Trait surface in radiobox-voice

- [x] 1.1 Add `SkillManifest` struct to `crates/radiobox-voice/src/skill.rs` with fields `claims_via_regex: bool`, `picker_advertised: bool`, `aggregator_order: Option<u32>`, `before: &'static [&'static str]`
- [x] 1.2 Add required `manifest(&self) -> &'static SkillManifest` method to the `Skill` trait — no default impl, so omitting it is a compile error
- [x] 1.3 Re-export `SkillManifest` from `radiobox_voice::skill`
- [x] 1.4 Add a small unit test in `radiobox-voice` that the manifest is `Send + Sync` and accessible through `&dyn Skill`

## 2. SkillRegistry in radiobox-orchestrator

- [x] 2.1 Add `crates/radiobox-orchestrator/src/skills/registry.rs` with `SkillRegistry` and `SkillRegistry::builder()` (`.skill(...)`, `.fallthrough(...)`, `.build() -> Result<SkillRegistry, RegistryError>` panicking on invariant violation per design D3)
- [x] 2.2 Implement topological sort over `before` with stable registration-order tiebreaking; panic on cycles or unknown ids
- [x] 2.3 Implement the aggregator-safety-net check: `picker_advertised && aggregator_order.is_none()` → panic naming the offending skill
- [x] 2.4 Expose `dispatch_list()`, `picker_advertised_ids()`, `aggregator_skills_in_order()` views — each derived purely from manifests
- [x] 2.5 Unit tests:
  - [x] 2.5.1 Topological sort produces the expected dispatch order for a hand-built fixture
  - [x] 2.5.2 Unknown `before` id panics with the right message
  - [x] 2.5.3 Cycle (`A before B`, `B before A`) panics
  - [x] 2.5.4 `picker_advertised: true` + `aggregator_order: None` panics with the named-skill message
  - [x] 2.5.5 `picker_advertised: true` + `aggregator_order: Some(_)` validates

## 3. Manifest for each existing skill

- [x] 3.1 `NowPlayingSkill` — `claims_via_regex: true`, `picker_advertised: false`, `aggregator_order: Some(<existing position 2>)`, `before: &["spotify"]`
- [x] 3.2 `PlaybackControlSkill` — `claims_via_regex: true`, `picker_advertised: false`, `aggregator_order: Some(<position 1>)`, `before: &["bbc", "spotify"]`
- [x] 3.3 `BbcSkill` — `claims_via_regex: true`, `picker_advertised: true`, `aggregator_order: Some(<position 0>)`, `before: &["spotify"]`
- [x] 3.4 `SpotifySkill` — `claims_via_regex: true`, `picker_advertised: false`, `aggregator_order: Some(<position 7>)`, `before: &[]`
- [x] 3.5 `StopEverythingSkill` — `claims_via_regex: true`, `picker_advertised: false`, `aggregator_order: Some(<position 5>)`, `before: &[]`
- [x] 3.6 `TimerSkill` — `claims_via_regex: true`, `picker_advertised: true`, `aggregator_order: Some(<position 4>)`, `before: &[]`
- [x] 3.7 `ShoppingListSkill` — `claims_via_regex: true`, `picker_advertised: true`, `aggregator_order: Some(<position 3>)`, `before: &[]`
- [x] 3.8 `WeatherSkill` — `claims_via_regex: false`, `picker_advertised: true`, `aggregator_order: Some(<position 6>)`, `before: &[]`
- [x] 3.9 `MathsSkill` — `claims_via_regex: false`, `picker_advertised: true`, `aggregator_order: Some(<position 8>)`, `before: &[]`
- [x] 3.10 `LlmFallthroughSkill` — figure out whether it's registered through the registry (with a special "is-fallthrough" flag) or stays a separate `.fallthrough(...)` builder slot. Default to the latter to minimise churn — its manifest still exists but the registry treats it distinctly.

## 4. Wire the registry into server.rs

- [x] 4.1 Add `SkillRouter::from_registry(&SkillRegistry) -> SkillRouter` in `skills/mod.rs` that consumes the registry's dispatch list
- [x] 4.2 Add `SkillRouter::with_picker_from_registry(&SkillRegistry, PickerConfig)` that consumes the registry's `picker_advertised_ids()`
- [x] 4.3 Add `LlmAggregate::from_registry(&SkillRegistry) -> LlmAggregate` that consumes the registry's aggregator-ordered skills
- [x] 4.4 Replace the three registration blocks in `server.rs:248-340` with a single `SkillRegistry::builder()` call; verify all comments about ordering rationale migrate to comments on each skill's `manifest()` (where the `before` declarations now live)
- [x] 4.5 Remove `build_llm_aggregate()` from `skills/mod.rs` and the `SpotifyClient::for_prompt_assembly()` dummy constructor

## 5. Tests at the registry seam

- [x] 5.1 Run `cargo test -p radiobox-orchestrator --lib skills::` — all existing router tests must pass unchanged
- [x] 5.2 Run the snapshot test `assembled_prompt_matches_pre_s25_baseline` — MUST pass without `cargo insta accept`. If it fails, the `aggregator_order` numbers in section 3 are wrong; fix them, do not update the baseline. **Note:** that named snapshot test does not actually exist in the repo (only a stale code comment in `server.rs` referenced it). The aggregator order is pinned instead by the new `registry_aggregator_order_matches_pre_change` test, plus the existing `per_skill_tool_ownership_is_exclusive` structural test now running against the registry-built aggregate.
- [x] 5.3 Add a new test `registry_dispatch_order_matches_pre_change_order` pinning the order `NowPlaying → PlaybackControl → Bbc → Spotify → StopEverything → Timer → ShoppingList → Weather → Maths`
- [x] 5.4 Add a new test `registry_picker_advertised_set_matches_pre_change` pinning the picker set `{bbc, weather, timer, shopping-list, maths}` plus the fallthrough id
- [x] 5.5 Add a new test `registry_rejects_picker_advertised_without_aggregator` constructing a bad manifest pair and asserting the panic message

## 6. Structural invariant check

- [x] 6.1 Add a build-script-free repo-level test (or a `cargo test` that runs a `grep`) confirming each skill constructor is referenced at most once in production code under `crates/radiobox-orchestrator/src/`, per the spec's "Adding a new skill requires editing exactly one file" requirement. If that's too brittle, replace with a doc comment + reviewer convention and drop the test.

## 7. Apply review feedback

- [x] 7.1 Run `cargo build --workspace` — must succeed with no warnings. **Note:** workspace builds cleanly; the 5 pre-existing warnings (dead `programme_id`/`vpid`/`expires_at`, `TriedTier.reason`, `PickerOutcome.raw`, `Picker::kind`) are unrelated to this change and predate it. No new warnings introduced.
- [x] 7.2 Run `cargo test --workspace --no-fail-fast` — full suite green (677 passed, 0 failed)
- [x] 7.3 Read the `Cargo.toml` for `radiobox-voice` and `radiobox-orchestrator` to verify no new dependencies were introduced
- [x] 7.4 Sanity-boot the orchestrator locally — verified via two surfaces: (a) `cargo run -p radiobox-orchestrator --bin radiobox -- --help` starts and exits cleanly; (b) the registry-validation step that gates real-server boot (`SkillRegistry::build()` against the same nine real skill manifests) is exercised by `assembly_snapshot_tests::build_test_registry` and the four pinning tests, which all pass. Full HTTP `/health` curl deferred to UTM.
- [ ] 7.5 If verification is wanted on UTM before merge, `make deploy-utm` and replay 3-5 corpus utterances covering claim, picker, and aggregator paths — deferred (user decision; behaviour-preserving refactor with strong unit-test coverage).

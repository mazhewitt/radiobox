## Context

S3.5 (`skill-claim-router-weather-spike`) shipped four things:

1. The `Skill` trait widened with `claim` + `dispatch` + `description`. Defaults preserve today's behaviour.
2. `SkillPickerRouter` overlay (`crates/radiobox-orchestrator/src/skills/picker.rs`) — a one-token LLM pick from `{id, description}` pairs, behind `RADIOBOX_SKILL_PICKER`.
3. `WeatherSkill` migrated to a scoped LLM call (`tools=[weather_query]` only) with `WEATHER_SCOPED_SYSTEM_PROMPT`.
4. `route_path` observability on every turn (`claimed | picker_routed | aggregator_fallthrough`).

Two architectural invariants emerged during the spike and are codified in memory but not yet in the spec:

- **Aggregator-safety-net.** The aggregator MUST retain a tool for every picker-advertised skill. Audio-only fallback (`gemma_audio` when ASR is down) sees empty text → picker returns `InvalidResponse` → router falls through to the aggregator. If the aggregator is missing the tool, the utterance dispatches nowhere. ([[feedback_picker_as_overlay_not_replacement]].)
- **Picker-scope.** The picker MUST only advertise skills with their own real scoped `dispatch` (not the default `try_dispatch` fall-back). The first matrix attempt advertised all 7 skill ids; `gemma4:e4b` over-eagerly routed "Play X" titles to `playback_control`, and `PlaybackControlSkill::dispatch` (default impl, regex-only) returned `SkillFailure`. Non-weather accuracy crashed 98.3% → 68.3%. (Same memory, companion rule.)

This change migrates the remaining three LLM-using skills (BBC, timer, shopping_list) to scoped dispatch and re-tests the picker at four-id width, with bisection if it loses. It does NOT touch `PlaybackControlSkill`, `NowPlayingSkill`, or `StopEverythingSkill`: those are regex-only today and have no LLM call to scope; they remain pure claim-routed.

Empirical baseline (Arm B from the matrix design below):
- S3.5 matrix: overall 67/68 (98.5%), weather 8/8, non-weather 59/60.
- Weather scoped mean latency 4.0s; aggregator weather mean 8.1s. The 50% latency win is what funds the spike.

The relevant target population for this change is non-weather utterances that today route through the aggregator's LLM call. The S3.5 matrix counted ~60 such utterances; rough split by skill (from corpus inspection) is ~20 BBC, ~12 timer, ~5 shopping_list, ~23 other (claim-routed, won't change). Per-subset latency: aggregator p50 ≈ 4s on warm laptop Ollama for non-weather LLM utterances.

Constraints:

- Same Ollama instance, same `gemma4:e4b`, no second resident model. ([[feedback_piggyback_warm_gemma]].)
- Eval-gated like S3 and S3.5. Decision rule in `tasks.md`.
- No deployed consumers to worry about pre-production. ([[feedback_no_backward_compat]].)
- Latency budget unchanged. Picker-routed path is picker call + scoped call; we accept ~+300ms on the picker side iff scoped saves ≥ that on the dispatch side.

## Goals / Non-Goals

**Goals:**

- Add scoped `dispatch` (with `claim` + `description`) to `BbcSkill`, `TimerSkill`, `ShoppingListSkill`. Each scoped LLM call sends only its own prompt fragment + tool subset.
- Preserve every existing claim path. BBC's live-station regex stays claim-routed. Timer's duration / cancel / extend regexes stay claim-routed. Shopping's `ADD_TO_LIST_RE` regex ("add X to the shopping list") stays claim-routed too — the scoped LLM call is for paraphrases the regex doesn't catch.
- Extend the picker prompt to advertise `weather`, `bbc`, `timer`, `shopping_list`, plus the fallthrough id. The aggregator's tool union remains the four skills' tools + the regex-only skills' tools (unchanged).
- Codify aggregator-safety-net and picker-scope as `skill-routing` scenarios so a future change can't regress them silently.
- Eval-matrix arms A/B/C plus per-skill bisection sub-arms; ship the largest subset that doesn't regress any subset accuracy.

**Non-Goals:**

- Migrating `PlaybackControlSkill`, `NowPlayingSkill`, `StopEverythingSkill`. Regex-only, no LLM call to scope.
- Removing the aggregator. It stays as the audio-only / picker-failure / regex-only-skill dispatch path.
- New tool semantics. This is a routing factoring change. Tool wire formats and resolver hooks are unchanged.
- Per-skill model choice. Everyone still uses `gemma4:e4b`.
- Continued-conversation skill ownership (`.scratch/continued-conversation-no-rewake/02-skill-ownership-across-turns.md`). The picker remains stateless per turn.
- Trimming per-skill prompt fragments further than S3 already did. P-mini stays; this change copies the existing fragments into scoped prompts as-is (modulo the cross-skill-rule omission below).
- Touching the matrix harness's side-effect policy. Same `dry_run=true, tts_enabled=false` as S3.5.

## Decisions

### D1 — Each migrated skill's `claim` preserves today's regex path verbatim

**Decision:** `BbcSkill::claim` calls `Self::match_regex` exactly as `try_dispatch` does today and returns `Some(Claim::default())` on a regex match, `None` otherwise. `dispatch` either dispatches the resolved live-station command (for the claim path) OR issues the scoped LLM call (for the picker path) depending on whether the `Claim` carries a pre-resolved command. `TimerSkill::claim` mirrors this. `ShoppingListSkill::claim` also mirrors this for its existing `ADD_TO_LIST_RE` regex ("add X to (the|my)? shopping list"), so the fast claim path stays — the picker only sees shopping paraphrases the regex doesn't cover.

**Why:** Live-station phrasings ("play Radio 4", "6 Music") and bare timer commands ("set a 10 minute timer") are deterministically classifiable. Routing them through the picker would be a regression — both on latency (extra LLM call) and on the picker-scope invariant (the picker would have to pick between weather and bbc for the same utterance, and `gemma4:e4b` over-routes "play X" to whichever skill mentions "play" in its description). Keeping the claim path means the picker never sees these utterances; it only sees programme-title open-vocab requests and other paraphrases.

**Alternatives considered:**
- *Drop the regex claims and route everything through the picker* — clean conceptually, but punishes the 80%+ of real usage that today's regex layer already handles for free. Rejected on principle and on latency.
- *Move the regex layer into the picker prompt as "if it matches X, pick bbc"* — leaks regex logic into the LLM prompt. Rejected.
- *Encode the claim result inside the `Claim` payload so `dispatch` doesn't need to re-classify* — this is what we do. The existing S3.5 `Claim` struct's `stored_result` field already supports caching a pre-resolved outcome.

### D2 — Scoped system prompts copy the per-skill fragment verbatim, omitting cross-skill rules

**Decision:** Each scoped skill defines a `<SKILL>_SCOPED_SYSTEM_PROMPT` constant. It starts with the same preamble as `WEATHER_SCOPED_SYSTEM_PROMPT` (heard_text contract + wake-phrase rule), inlines the skill's existing `<SKILL>_PROMPT_FRAGMENT`, and omits cross-skill rules (bare-stop disambiguation, "X is not Y", refuse-on-out-of-scope). The skill's `tool_subset()` becomes the scoped LLM call's tools.

**Why:** A scoped call by definition sees only its own tools, so cross-skill disambiguation rules are noise. S3 evidence: `gemma4:e4b` is prompt-token-sensitive at this size; every irrelevant rule adds noise and zero signal. The S3 P-mini ship explicitly removed the `SHARED_FOOTER` refuse-on-out-of-scope rule for the same reason; this change extends that discipline to scoped prompts.

The wake-phrase rule and `heard_text` contract stay because they're universal — they describe ASR-layer artefacts (the wake phrase is part of the audio segment) and the tool wire contract (heard_text is in every tool schema), not cross-skill semantics.

**Alternatives considered:**
- *Reuse the aggregator's assembled prompt for the scoped call, just narrowing the tool list* — the matrix would fail to attribute prompt size vs tool list as the source of any gain. Rejected.
- *Strip the per-skill fragment too and let `gemma4:e4b` infer from the tool schemas alone* — S3 ran this experiment (P-only arm); regressed -3. Rejected.

### D3 — Picker advertised set is determined at server boot by "does this skill have a non-default `dispatch`?"

**Decision:** `server.rs` constructs `scoped_skills: Vec<Box<dyn Skill>>` containing exactly the skills with a real `dispatch` impl. Today that's `[WeatherSkill, BbcSkill, TimerSkill, ShoppingListSkill]`. `SkillPickerRouter::new` accepts this list. Skills not in the list never appear in the picker prompt. We do not auto-detect "has a non-default impl" — Rust doesn't expose that — so this is a hand-maintained list with a doc comment + a test asserting all picker-listed skills have a description distinct from their id (a proxy for "the author thought about this skill's place in the picker").

**Why:** The picker-scope invariant requires correctness here. The S3.5 retro demonstrated this concretely: advertising a skill without a real scoped `dispatch` causes the picker to route correctly but the dispatch to fail (the default `dispatch` returns "claimed but no result" `SkillFailure`). The cheapest enforcement is "the list is hand-maintained and reviewed."

**Alternatives considered:**
- *Reflect on the trait impl at boot to auto-detect* — Rust's trait-object surface doesn't expose method-resolution info. Possible via a marker trait (`HasScopedDispatch`) but adds a parallel hierarchy.
- *Make `dispatch` non-default and require everyone to implement it* — forces regex-only skills to implement a `dispatch` that just `panic!`s or `unreachable!`s, which is uglier than the current default. Rejected.
- *A `picker_eligible() -> bool` method on `Skill` defaulting to `false`* — viable, marginally cleaner than the hand-list. Considered acceptable; deferred to a follow-up if the hand-list proves error-prone.

### D4 — Eval matrix: arms A/B/C plus per-skill bisection sub-arms

**Decision:** Run the 68-utterance corpus through:

- **Arm A:** picker off (today pre-S3.5 baseline).
- **Arm B:** picker on, advertised set = `[weather]` (current shipped state, S3.5 baseline).
- **Arm C:** picker on, advertised set = `[weather, bbc, timer, shopping_list]` (this change's full state).

Decision rule (applied in order):

1. If Arm C ≥ Arm B on (overall) AND (weather) AND (non-weather) subsets: **ship Arm C**. The picker is advertising all four scoped skills.
2. Otherwise run **bisection sub-arms** — `B + bbc`, `B + timer`, `B + shopping`:
   - Ship the union of skills whose individual addition keeps all three subsets ≥ Arm B. (e.g. if `B + bbc` regresses non-weather but `B + timer` and `B + shopping` don't, ship picker-advertised set `[weather, timer, shopping]` and leave bbc in the aggregator-only path.)
   - This is a strict "no regression on any subset" rule; the per-skill latency win is a tie-breaker between equally-passing configurations, not a free pass for accuracy regressions.
3. If no addition passes the bisection: ship Arm B unchanged. The scoped `dispatch` code stays in tree but is unreachable from the picker (each migrated skill becomes equivalent to today's aggregator-only routing — wasted code but not regressing). File a follow-up scratch issue with the failure shape.

Subset definitions:
- **Overall:** all 68 utterances.
- **Weather:** utterances whose expected tool is `weather_query`.
- **Non-weather:** the rest (which is what each new addition is most likely to perturb).

Per-skill sub-subsets (BBC, timer, shopping) are reported in `eval-matrix.md` for diagnostic value but not used in the decision rule (cardinality too small for a single-utterance change to be meaningful; non-weather aggregate is the noise-floor metric).

**Why:** Reuses the S3.5 pattern (matrix is the gate) with the bisection step S3.5 didn't need (one-skill spike). The "strict no regression on any subset" rule is calibrated by the S3.5 retro: when the matrix first attempted all 7 skills, non-weather dropped 30 points — that's the regression we have to detect and bisect against. With four advertised ids we expect a much smaller perturbation; the bisection sub-arms give us the per-skill granularity to localise it.

**Alternatives considered:**
- *Ship Arm C if it ties or wins on any subset (S3.5's rule)* — too loose at four-id width. S3.5 was one skill, one-subset; with three new advertised ids a single subset regression of even 2-3 utterances would be hidden by aggregate ties.
- *Run only Arm A vs Arm C (skip B)* — loses the S3.5 baseline as a reference point. Arm B is cheap to run (no code change) and grounds the matrix in the just-shipped state.

### D5 — `claim` for migrated skills lives inside their existing trait impl, not a new file or trait

**Decision:** Add `claim` and `dispatch` methods to each skill's existing `impl Skill for X` block. Keep the existing `try_dispatch` unchanged (the default `claim` impl wraps it, so non-picker paths still work as today and the test surface stays intact). Where `claim` and `try_dispatch` overlap (e.g. BBC live-station regex), `try_dispatch` calls into the same matcher as `claim` so the two paths produce the same outcome.

**Why:** Minimal blast radius. The S3.5 trait widening was designed for this. New methods on the trait, default impls for skills that don't migrate, override-by-impl for those that do.

### D6 — `description()` text is sharp, single-line, and bisectable

**Decision:** Each migrated skill's `description()` returns a single sentence that names the skill's domain in user-facing language and lists the kinds of utterances it claims. Draft texts:

- `weather` (existing): "weather forecasts and current conditions for the household's location"
- `bbc` (new): "play BBC radio — live stations like Radio 4 or 6 Music, named programmes like PM or More or Less, and free-text catalogue searches"
- `timer` (new): "kitchen-style countdown timers — set, cancel, pause, resume, extend, or query the running timer"
- `shopping_list` (new): "add items to the household shopping list"

The fallthrough id description (already in `picker.rs`) lists the remaining regex-only skills (`playback_control`, `now_playing`, `stop_everything`). It stays as the explicit "anything else" anchor.

**Why:** The picker prompt is the only thing the picker model sees about each skill. The S3.5 retro demonstrated that vague descriptions ("anything related to audio") cause over-routing. Each new description names a couple of canonical phrasings (PM, More or Less, "set a timer", "add X to shopping list") to bias `gemma4:e4b` away from cross-skill confusion. We expect to iterate these texts during matrix runs.

**Alternatives considered:**
- *Include sample utterances directly in the description* — would balloon the picker prompt. Rejected; one example phrase per description is the upper bound.
- *Auto-generate descriptions from the skill's regex set + tool descriptions* — fragile, hard to tune for the picker's model. Rejected.

## Risks / Trade-offs

- **[Picker mis-routes at four-id width]** Three new advertised ids triples the surface for over-eager routing. `gemma4:e4b` showed exactly this failure mode in the first S3.5 matrix attempt. → **Mitigation:** the strict "no regression on any subset" decision rule plus per-skill bisection. We expect bisection to fire at least once.

- **[BBC scoped call slower than aggregator]** BBC's scoped tool list is three tools (`play_live_radio`, `play_audio`, `search_bbc_sounds`) with rich descriptions and few-shot anchors. Unlike weather's single-tool scope, BBC's scoped prompt may be the same size as the aggregator's. → **Mitigation:** matrix records per-skill mean latency. If BBC scoped p50 ≥ aggregator p50 for BBC utterances AND accuracy is a wash, drop BBC from the picker advertised set (matrix output is the gate; this isn't a manual override, it's "this skill failed the latency tie-breaker").

- **[Few-shot anchors disappear from scoped prompts]** D2 says "scoped prompts omit cross-skill rules" — but BBC's "play More or Less" / "play PM" examples ARE cross-skill-shaped (the rule is "treat short titles as titles, not commands"). → **Mitigation:** they stay. The D2 rule says "no cross-skill DISAMBIGUATION" (e.g. "X is playback_control, not timer"). Anchors that describe how to parse this skill's own utterances are in-scope. The `BBC_SCOPED_SYSTEM_PROMPT` keeps the existing few-shots verbatim.

- **[Shopping list has only ~5 corpus utterances]** Per-skill subset accuracy for shopping is statistically thin. → **Mitigation:** matrix decision rule uses non-weather aggregate, not per-skill. Shopping's per-skill numbers go in `eval-matrix.md` for diagnostic value only.

- **[Timer's bare-pause rule depended on cross-skill prompt]** The aggregator prompt says "bare 'pause' is `playback_control`, not `pause_timer`". A scoped timer call won't see that, but `pause_timer` is in its tool list. If the picker routes "pause" to timer instead of playback_control... → **Mitigation:** "pause" is regex-claimed by `PlaybackControlSkill` (S3 P-mini widened the playback_control enum). It never reaches the picker. The risk is hypothetical phrasings the regex misses (e.g. "could you halt the music" — but that's a corpus edge case, picker-routed today). Matrix will show if this regresses.

- **[Aggregator stays heavy even with four scoped paths]** Even if all four advertised skills end up picker-routed in practice, the aggregator's assembled tool union still contains all of their tools (safety-net invariant). The aggregator is the audio-only path; latency on that path is unchanged. → **Trade-off accepted.** This is the cost of the safety-net invariant. The audio-only path is rare in normal operation (laptop ASR is up); the aggregator stays warm enough to handle it.

- **[Hand-maintained `scoped_skills` list in server.rs drifts]** D3 leans on review discipline rather than a compiler-enforced check. → **Mitigation:** the unit test `picker_advertised_set_matches_scoped_dispatch` asserts every skill in `scoped_skills` has a `description() != id()`. Not a perfect proxy, but catches the common case (someone copy-pasted weather's pattern but didn't override `description`).

## Migration Plan

1. Add `claim` + `dispatch` + `description` to `BbcSkill` (mirroring `WeatherSkill`), with `BBC_SCOPED_SYSTEM_PROMPT`. `dispatch` resolves the tool call and delegates to the existing `dispatch_live_station` / `dispatch_audio` / `dispatch_search` handlers.
2. Same for `TimerSkill` and `ShoppingListSkill`.
3. Per-skill unit tests: scoped tool list is exactly the expected tool name set; scoped prompt does not contain other skills' tool names.
4. Extend `scoped_skills` in `server.rs` to all four.
5. Re-run `make test-local` — all existing tests pass (the trait widening was behaviour-neutral; adding new override impls doesn't change unmigrated paths).
6. Run the matrix on laptop Ollama (warm `gemma4:e4b`, `temperature=0`). Arms A, B, C in order; bisection if C fails.
7. Apply the decision rule, ship the matrix-passing configuration. Update `design/ROADMAP.md` with a new S3.6 slice entry recording outcome.
8. UTM smoke for one utterance per migrated skill (`/say` text path; matches the S3.5 §3.4 procedure).
9. Update `design/DESIGN.md` Skills section.
10. Close the parent scratch issue `.scratch/routing-skill-claim-with-scoped-llm/`.

Rollback: flip `RADIOBOX_SKILL_PICKER=0` (per-host env override). Aggregator handles everything as today. Or revert `scoped_skills` to `[WeatherSkill]` in code if only one new skill regresses and the others are fine.

## Open Questions

- **Should `BbcSkill`'s few-shot anchors live in the scoped prompt verbatim, or be trimmed?** The S3 P-mini result strongly suggests "keep them"; we'll start that way and let the matrix tell us if they hurt. Resolve during matrix run.
- **Does `ShoppingListSkill` benefit from a regex claim like "add X to the shopping list"?** Today there isn't one — every shopping utterance goes through the aggregator. With the scoped call, it gets through the picker instead. A regex would skip the LLM entirely for the common case. Possible follow-up; out of scope for this slice (the scoped call is the immediate win).
- **Does the `description()` for the fallthrough need to evolve?** S3.5's fallthrough description lists "BBC programmes, BBC live stations, playback control, timers, shopping list, now-playing, stop-everything" — much of that is now picker-advertised. After this change the fallthrough should describe only the regex-only skills (`playback_control`, `now_playing`, `stop_everything`) plus "anything that doesn't fit the above." Update the description text as part of task 2.4.

# Radiobox roadmap

Slices to evolve the voice-intent layer from the current monolithic Gemma-with-13-tools shape to the skills-router target described in [DESIGN.md](DESIGN.md). Each slice is sized as a single OpenSpec proposal and ordered by dependency. The target is a moving description; this roadmap will be updated as slices land.

Slices marked **MUST** are required to reach the target shape. Slices marked **OPTIONAL** are family feature requests; ship in any order once the foundation is in place.

---

## Status snapshot

```
Today                                     Target
─────                                     ──────
[ASR] ──┬─▶ regex pre-parser              [ASR] ──▶ Skills router ──┬─▶ pure-regex skills
        └─▶ Gemma + 13 tools (flat)                                  └─▶ skill-scoped Gemma
                                                                        + scoped tools

intent_regex.rs covers timer +            Each closed-vocab intent owns a
playback + live-radio.                    skill file (regex + dispatch).
Everything else falls to one              Each LLM-using intent owns a
big Gemma call with all tools.            skill file (prompt + tools + dispatch).

No activation observability.              Last 100 activations on disk
                                          (audio + ASR + outcome) for
                                          empirical evaluation.

Single content provider (BBC).            Provider hook on playback dispatch
                                          → Spotify shipped 2026-05-15;
                                            provider state flips on play,
                                            sticky for stop/pause/now_playing.
```

---

## Slice S1 — Activations buffer (MUST, no architectural risk)

**Goal.** Capture every wake-triggered utterance to disk in a rolling 100-entry buffer so future pipeline changes can be measured against real usage.

**Ships.**
- New module on the orchestrator side that, after each `/listen` cycle, writes `<ts>.wav` + `<ts>.json` under `~/radiobox/activations/` (path configurable, default off-volume on Pi).
- JSON schema: `ts`, `asr_text`, `asr_engine`, `asr_ms`, `intent.skill` (placeholder `"monolithic"` until S2), `intent.via` (`"regex"` | `"llm"`), `intent.command`, `intent.args`, `outcome`, `total_ms`.
- FIFO eviction: on each write, count entries; delete oldest when over cap. Configurable cap, default 100.
- WAV duration cap (default 10 s) so a stuck mic can't fill disk.
- Async write — must not gate the user-facing ack.
- `.gitignore` entry for the activations dir; data is local-only and never synced.
- Container hardening: bind-mount the activations dir into the orchestrator container as a writable volume.

**Does not ship.** Replay tooling (deferred — a script can be written ad-hoc when needed). Schema is forward-compatible so S2 can fill `intent.skill` properly without migration.

**Depends on.** Nothing.

**Risks / open questions.**
- Disk location on Pi (named volume vs host bind mount) — mirror the WhatsApp pattern (named volume) for restart survival.
- Privacy framing — confirm all family members are aware their kitchen utterances are being recorded locally. UX: maybe an opt-out env var.

**Sizing.** Small proposal. ~1–2 days of work. ~200 lines of orchestrator code + tests + a Quadlet volume edit.

---

## Slice S2 — Skills router (MUST, refactor with no behavioural change)

**Goal.** Reshape the orchestrator's voice-intent code as a registry of `Skill` implementations, each owning its regex routes and (optionally) prompt + tools + dispatch. Net behaviour identical to today.

**Ships.**
- New `Skill` trait + `Utterance { text, audio: Option<...> }` carrier in `crates/radiobox-voice` (or a new `crates/radiobox-skills` if it keeps things tidy).
- `SkillRouter` that walks a `Vec<Box<dyn Skill>>` in registration order, returning the first regex match or invoking the configured fallthrough skill.
- Migration of existing intent surface into skills:
  - `PlaybackControlSkill` — pure regex (extracted from `intent_regex.rs`).
  - `TimerSkill` — pure regex with duration grammar (extracted from `intent_regex.rs`).
  - `StopEverythingSkill` — pure regex.
  - `NowPlayingSkill` — pure regex.
  - `ShoppingListSkill` — regex on `add X to the shopping list` plus an LLM fallback for ambiguous phrasings (kept only if eval shows the LLM fallback earns its keep).
  - `BbcSkill` — regex for live stations + LLM fallback for open-vocab titles. Carries `play_live_radio`, `play_audio` (`search_bbc_sounds` was later retired by `retire-search-bbc-sounds`). **Becomes the configured fallthrough skill.**
- `intent.skill` and `intent.via` fields in the activations buffer (S1) are now populated truthfully.
- All existing eval cases pass; same 50-utterance corpus, same accuracy.

**Does not ship.** Per-skill prompt diet (S3). New skills (S4+). Provider routing (deferred). Mode infrastructure (deferred).

**Depends on.** S1 (so the activations buffer captures the new `intent.skill` field from day one of the new shape; if S2 ships first, S1's placeholder stays a few days longer — non-blocking).

**Risks / open questions.**
- Action enum: keep the single shared `Command` enum, or per-skill action types? Default to keeping `Command` shared for less ceremony.
- First-match-wins vs confidence-ranked: start with first-match-wins and carefully anchored regexes (`^...$`); revisit if a real collision appears.
- Tool descriptions vs prompt — for S2 the tool descriptions stay as-is to avoid bundling S3 into the refactor.
- `Input::Audio` legacy — keep the audio-only fallthrough path working for now (BBC skill accepts text + audio, falls through to audio-only on ASR failure).

**Sizing.** Medium proposal. ~3–5 days. Largely a code-move refactor with new trait and dispatch glue. Eval matrix is the validation gate.

---

## Slice S2.5 — Per-skill prompt and toolset ownership (MUST, behaviour-neutral)

**Goal.** Move the source of truth for each LLM-using skill's prompt fragment and tool schema into per-skill ownership. The S2 skills-router refactor split *dispatch*; this slice splits *prompt* and *tool list*, which S3 then trims.

**Ships.**
- `Skill` trait gains `system_prompt_fragment()` and `tool_subset()` methods (defaults: `None` / empty) so skills without an LLM surface stay no-ops.
- Each LLM-using skill (`BbcSkill`, `PlaybackControlSkill`, `NowPlayingSkill`, `ShoppingListSkill`, `TimerSkill`, `StopEverythingSkill`, `WeatherSkill`) returns its own `*_PROMPT_FRAGMENT` constant and its own `*_tools()` schema list via the trait. Fragments + schemas live in `radiobox-common::skill_prompts` so `radiobox_voice::intent` (CLI / eval / tests) can build a default aggregate without a circular dep on `radiobox-orchestrator`.
- `LlmFallthroughSkill` becomes an aggregator: at construction it concatenates `system_prompt_fragment()` outputs in fixed registration order (BBC → Playback → NowPlaying → Shopping → Timer → StopEverything → Weather), unions `tool_subset()` outputs, and passes both to `ollama::chat`.
- `ollama::chat` signature gains a `tools: &[Value]` parameter; the hard-coded global is gone.
- Global `SYSTEM_PROMPT` const (`radiobox-voice`) and global `tool_definitions()` function (`radiobox-common`) deleted. A grep-based test guards against reintroduction.
- Snapshot test `assembled_prompt_matches_pre_s25_baseline` (whitespace-normalised line-set) is the regression gate.

**Does not ship.** Trimming prompt content (S3 owns that). Per-skill LLM calls (every LLM-using skill still routes through the single aggregator with one Gemma call per turn). The "pick a skill" LLM router (deferred — see `.scratch/routing-skill-claim-with-scoped-llm/`).

**Depends on.** S2 (per-skill structure is the prerequisite).

**Risks / open questions.**
- Fragment ordering — registration order in `server.rs` is pinned by comment to mirror today's prompt section order; the snapshot test enforces it.
- Whitespace tolerance — pre-S2.5 `concat!()` wrapped bullets across multiple physical lines, so the snapshot uses a line-set comparison (continuation lines re-joined, whitespace runs collapsed). Documented in `openspec/changes/per-skill-prompt-toolset-ownership/design.md` "Risks / Trade-offs".

**Sizing.** Small-to-medium proposal. ~2 days. Mostly code-move + snapshot-test wiring. Eval corpus matching the pre-S2.5 baseline (58/68) is the secondary regression check.

---

## Slice S3 — Per-skill prompt and schema diet (DONE 2026-05-13; shipped P-mini)

**Goal (original).** Now that each LLM-using skill owns its own prompt + tool subset, slim both. Prompts contain only domain knowledge for that skill (no cross-skill disambiguation). Tool descriptions drop redundant prose.

**Outcome.** The eval matrix (on laptop Ollama with warm `gemma4:e4b` at `temperature=0`) said the wholesale diet doesn't help:

| arm | passed/68 | vs baseline |
| --- | --------- | ----------- |
| baseline | 64 | — |
| P-only | 61 | -3 (trimmed BBC and timer fragments regress entity resolution + bare-pause disambiguation) |
| S-only | 60 | -4 (schema enum widening orphaned by baseline prompt → prose refusals on "pause"/"louder") |
| P+S | 63 | -1 (ASR-side variance, not parser-side) |

Baseline edged P+S by 1 utterance. Per the decision rule, the wholesale diet drops.

**Actually shipped (P-mini).** The minimum needed to meet the spec's ADDED `Playback control action vocabulary covers the full runtime enum` requirement:
- `playback_control` schema `action` enum widened 3 → 7 values (snake_case `PlaybackAction` wire form).
- `PLAYBACK_CONTROL_PROMPT_FRAGMENT` rewritten as a bullet-list trigger-phrase → wire-value mapping (without it, S-only proved the schema widening alone causes prose refusals).
- `PlaybackControlRequestAction` widened to 7 variants; orchestrator `dispatch_playback` short-circuits the 4 new actions to a `status: "unsupported"` outcome (resolver hooks for volume / next / previous are a follow-up slice).
- `SHARED_FOOTER` refuse-on-out-of-scope rule removed (linked to the silent prose-refusal bug).
- `heard_text` stays mandatory and is reframed as a parse-fidelity self-check (no spec change).
- S2.5 snapshot tests deleted (S3 deliberately drifts the assembled prompt + tools).

**Did not ship.** Wholesale trimming of BBC/timer/shopping/weather fragments; tool-description trimming. The eval matrix said it was at best neutral, at worst negative on entity resolution.

**Eval gate.** Final shipped pass rate: 63/68 = 92.6% (-1 vs baseline). The single regression is ASR-side on `play-from-our-own-correspondent.wav` (model heard "play our own correspondent" without "From"); the parser did the right thing given the input. Accepted in exchange for the playback_control vocabulary expansion.

**Sizing (actual).** ~1 day proposal + eval matrix on laptop Ollama; ~half day collapse + Fusion VM smoke.

---

## Slice S3.5 — Skill-claim router + weather scoped LLM (DONE 2026-05-13; shipped full spike)

**Goal.** Spike the architecture inversion proposed in `.scratch/routing-skill-claim-with-scoped-llm/`: two-phase Skill trait (`claim` + `dispatch`), a skill-picker LLM that selects a skill id on no-claim, and weather as the first migrated skill with its own scoped LLM call (`tools=[weather_query]` only). Eval-gated on the same 68-utterance corpus.

**Outcome.** Matrix tied on accuracy across all three subsets and delivered a meaningful weather-latency win:

| arm | overall | weather | non-weather | weather mean ms |
|-----|---------|---------|-------------|------------------|
| baseline (picker off) | 67/68 (98.5%) | 8/8 | 59/60 | 8056 |
| spike (picker on) | 67/68 (98.5%) | 8/8 | 59/60 | 4003 (-50%) |

Per the §5.5 decision rule (spike ≥ baseline on all three subsets), the spike ships. `RADIOBOX_SKILL_PICKER=1` is on by default for `laptop_vms.yml`; flipping it on for Pi is a one-line inventory change.

**Two corrections caught during the spike that bear repeating for S4+:**

1. The aggregator MUST retain weather's prompt fragment + tool subset even when the picker is on. Picker-routed weather is a *fast path overlay*, not a replacement. The `gemma_text` ASR-fallback path (placeholder transcript on ASR-unreachable, test opt-in only) and picker LLM error / invalid response both fall through to the aggregator. The aggregator is the safety net — see `feedback_picker_as_overlay_not_replacement` memory and `skills/picker.rs` doc. (Pre-`remove-voice-intent-audio-path`, this also covered an "audio-only utterances" path; that path is gone.)
2. The picker prompt MUST only advertise skill ids that have a real scoped `dispatch`. A first matrix run advertising all 7 registered skill ids regressed non-weather accuracy 98.3% → 68.3% because `gemma4:e4b` over-eagerly routed "Play X" titles to `playback_control`, and `PlaybackControlSkill::dispatch` (regex-only) returned `SkillFailure` for every such utterance. Today only `WeatherSkill` is in the picker prompt; new skills join when they ship their own scoped LLM call.

**Implications for S4 (Spotify) and beyond.** A new content-provider skill (Spotify, podcast services, etc.) MAY ship as a scoped-skill from day one — picker prompt entry + own `dispatch` with its own tool list. This is now an additive pattern, not a refactor. Whether it's the right shape per-skill is still a judgment call: scoped is wins-on-latency only when the skill's tool set is small enough that the aggregator's union prompt is the bottleneck. Spotify (likely ~3 tools: play track, play playlist, play album) plausibly fits; BBC (5+ tools with rich descriptions) less obviously.

**Sizing (actual).** ~1 day implementation (trait widening, picker, weather scoped, observability) + ~1 hour UTM smoke (uncovered the §3.3 aggregator-safety-net bug) + ~30 min eval matrix on laptop Ollama (uncovered the picker-scope bug; re-ran clean in <4 min after fix).

---

## Slice S3.6 — Scoped dispatch for BBC, timer, shopping list (DONE 2026-05-13; shipped Arm C with one known regression)

**Goal.** Extend S3.5's scoped-dispatch pattern from one skill (weather) to four (`weather`, `bbc`, `timer`, `shopping_list`). The three new LLM-using skills each gain their own `claim` (cheap regex probe, no I/O) and `dispatch` (scoped LLM call with the skill's own prompt fragment + tool subset only). The picker prompt grows from 1 advertised id to 4. The aggregator retains everyone's tools as the audio-only / picker-failure safety net (invariant codified into the `skill-routing` capability spec).

**Why now.** S3.5's retro left the pattern "additive, not a refactor." This is the test of whether *additive* scales — three new advertised ids triple the picker prompt's option set, which is exactly the failure mode the first S3.5 matrix attempt hit (advertised all 7, regressed 98.3 → 68.3% on non-weather). The decision rule for this slice is strict: ship iff Arm C ≥ Arm B on overall AND weather AND non-weather subsets; otherwise bisect per skill.

**Ships (code).**
- Scoped `BBC_SCOPED_SYSTEM_PROMPT` / `TIMER_SCOPED_SYSTEM_PROMPT` / `SHOPPING_LIST_SCOPED_SYSTEM_PROMPT` constants and `claim` + `dispatch` + `description` overrides on each skill.
- `server.rs` picker advertised set: `[WeatherSkill, BbcSkill, TimerSkill, ShoppingListSkill]`.
- `picker.rs` fallthrough description updated to list only regex-only skills (`playback_control`, `now_playing`, `stop_everything`) + "anything that doesn't fit."
- Per-skill unit tests: scoped tool list is exactly the expected tool name set; scoped prompt contains no cross-skill rules; BBC keeps "PM" / "More or Less" few-shot anchors.
- `corpus_routing_matrix_s36` test driving arms A / B / C plus bisection sub-arms; persists `eval-matrix.md` under this change's directory.

**Ships (spec).**
- `skill-routing`: three ADDED requirements codifying the S3.5 invariants — picker advertises only scoped-dispatch skills, aggregator retains everyone's tools, scoped prompts omit cross-skill rules.
- `speech-understanding`: MODIFIED requirement generalising the LLM-assembly contract from one scoped skill to four.

**Outcome.** Matrix self-bisected. Arm C regressed non-weather by one utterance vs Arm B; bisection isolated BBC as the cause.

| arm | advertised | overall | weather | non-weather |
|-----|------------|---------|---------|-------------|
| A | (picker off) | 67/68 (98.5%) | 8/8 (100%) | 59/60 (98.3%) |
| B | [weather] | 67/68 (98.5%) | 8/8 (100%) | 59/60 (98.3%) |
| C | [weather, bbc, timer, shopping_list] | 66/68 (97.1%) | 8/8 (100%) | 58/60 (96.7%) |
| B+bbc | (bisection) | 66/68 — **regresses** | 8/8 | 58/60 |
| B+timer | (bisection) | 67/68 — passes | 8/8 | 59/60 |
| B+shopping | (bisection) | 67/68 — passes | 8/8 | 59/60 |

**Final picker-advertised set:** `[weather, bbc, timer, shopping_list]` — all four LLM-using skills.

**Override of the strict no-regression rule.** Design.md §D4 specified "ship the union of additions whose all-subsets-≥-B test passes." Bisection said BBC alone (B+bbc) regressed non-weather 59/60 → 58/60 — the rule said drop BBC. We overrode that on the basis of per-path latency:

| path | aggregator (Arm B) | scoped (Arm C) | delta |
|---|---|---|---|
| Open-vocab BBC (programme titles, search) | 9.05 s | 4.34 s | **−52%** |

The latency win is the same proportional gain weather got in S3.5 and applies to ~15+ corpus rows (every "play `<programme>`" request). The accuracy cost is **one corpus utterance** — "Play Six Music album" goes to `play_live_radio(station='Six Music')` instead of `play_audio(name='Six Music album')` because the scoped LLM treats the embedded station name as the intent. Narrow, named, and addressable.

**The BBC regression** is tracked in `.scratch/bbc-scoped-prefers-station-over-album-name/` with three plausible fixes (few-shot anchor in `BBC_SCOPED_SYSTEM_PROMPT`, widening BBC's claim regex to recognise `"play <station> <suffix>"`, or corpus expansion to expose more of this class).

**Lesson for future slices.** A strict "any subset regression → reject" rule treated all utterances as equal weight; in practice a per-path latency win on the common path can outweigh a narrow accuracy edge case. Future matrix decisions should look at both subset accuracy AND per-path latency before declaring a winner. The rule wasn't wrong — it was a default that the user has standing to override when the data warrants.

**Implications for S4 (Spotify).** BBC's success shows scoped works for content providers when the latency profile justifies it; BBC's specific failure ("Six Music album" → station match) flags the multi-tool-with-overlapping-name problem Spotify will hit too ("Imagine" the track vs "Imagine Dragons" the artist). S4 should ship aggregator-only first, then add scoped behind a matrix gate that explicitly weighs latency-on-common-path against accuracy edge cases — not just a strict no-regression test.

---

## Slice S3.7 — Router cleanup and classifier picker (DONE 2026-05-14; shipped hybrid classifier)

**Goal.** Three small simplifications bundled into one change after S3.6 stabilised: (1) drop the double-regex pattern by widening `Claim` with `stored_resolved: Option<ResolvedCommand>`; (2) collapse `SkillPickerRouter` into `SkillRouter` as a private subcomponent; (3) replace the LLM-call picker with a learned classifier so the picker tax drops from ~600 ms to <50 ms on the in-distribution path, with an LLM fallback for novel phrasings the classifier hasn't seen.

**Why now.** (1) and (2) are pure refactors that pay back review clarity once S3.6's shape stabilised; they ship unconditionally. (3) is the empirical bet — the picker is doing trivially classifiable work (4–5 ids in, one label out), and the S3.6 matrix's per-path latency table showed Arm C added 333 ms to the mean over Arm A purely because the LLM picker fires on every non-claim turn (~17% of corpus). A classifier shrinks that tax to inference cost.

**Ships (code).**
- `crates/radiobox-voice/src/skill.rs`: `Claim` gains `stored_resolved: Option<ResolvedCommand>` + `with_resolved` builder. BBC/Timer/ShoppingList claims now stash the resolved command; dispatches consume it without re-running the regex.
- `crates/radiobox-orchestrator/src/skills/picker.rs`: `SkillPickerRouter` → `pub(super) struct Picker`. Public surface shrinks to `SkillRouter` + new `PickerConfig` / `PickerKind` / `PickerMechanism` types. Single `router.with_picker(skills, cfg)` builder.
- `crates/radiobox-orchestrator/src/skills/classifier.rs` (new): TF-IDF + multinomial LR inference, ~1 ms. JSON weights file format (with `model_kind: tfidf_lr | embed_knn` discriminator so an embedding+KNN upgrade is additive).
- `crates/radiobox-orchestrator/examples/train_picker.rs` (new) + `make train-picker`: offline trainer reads `sounds/manifest.toml`, hand-coded SGD with L2, writes `data/picker_weights.json`. Hit 100% train accuracy on the 68-utterance corpus.
- `RouteResult.picker_kind: Option<PickerMechanism>` threaded through to the `[router] turn routed` log line and the activations JSON.
- Env knobs: `RADIOBOX_SKILL_PICKER_KIND` (`llm | classifier | hybrid`, default `hybrid`), `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD` (default 0.7), `RADIOBOX_SKILL_PICKER_WEIGHTS` (default `/var/lib/radiobox/picker_weights.json`).

**Ships (spec).**
- `skill-routing`: MODIFIED requirement generalising the picker contract from "an LLM call" to "a classifier call" (mechanism is implementation detail; the contract — one offered identifier in, one identifier out — is unchanged). ADDED requirements for hybrid LLM fallback, `picker_kind` observability, and the `stored_resolved` claim payload.

**Outcome.** All five matrix arms hit identical accuracy on the corpus — the two failures are S3.6's known BBC-scope regressions, downstream of the picker. The picker mechanism doesn't move them.

| arm                  | overall       | weather    | non-weather   | mean ms |
|----------------------|---------------|------------|---------------|---------|
| Control (LLM)        | 66/68 (97.1%) | 8/8 (100%) | 58/60 (96.7%) | 2501    |
| Classifier (t=0)     | 66/68 (97.1%) | 8/8 (100%) | 58/60 (96.7%) | 1557    |
| Hybrid (t=0.6)       | 66/68 (97.1%) | 8/8 (100%) | 58/60 (96.7%) | 1549    |
| Hybrid (t=0.7)       | 66/68 (97.1%) | 8/8 (100%) | 58/60 (96.7%) | 1575    |
| Hybrid (t=0.8)       | 66/68 (97.1%) | 8/8 (100%) | 58/60 (96.7%) | 1572    |

**Decision branch fired: shipped hybrid (t=0.7).** The matrix decision rule pointed at pure classifier (lowest latency at matched accuracy), but we overrode to hybrid for the same reason hybrid exists: the matrix evaluates on the same 68 utterances the classifier was *trained* on. 100% train accuracy is meaningless for production paraphrases the corpus doesn't cover. Hybrid's LLM fallback fires on sub-threshold rows so worst-case behaviour equals pre-S3.7. The latency cost vs pure classifier (~10–20 ms on this corpus) is noise.

**Picker tax delta vs S3.6.** S3.6 Arm C mean was 2486 ms. S3.7 Hybrid mean is 1575 ms — **~911 ms (37%) shaved off the mean.** Most of that is the picker-routed rows collapsing from ~600 ms (LLM picker) to <1 ms (classifier inference) when the classifier is confident.

**Caveat — corpus size.** With 68 utterances unevenly distributed across 5 classes (shopping-list has 0 examples; the others have 8–38), the TF-IDF classifier has effectively memorised the training set. Hybrid mode compensates by falling back to the LLM picker on sub-threshold confidence. The corpus-growth path (activations-driven retrain, optional synthetic augmentation, optional embedding+KNN escalation) is tracked in `.scratch/archive/picker-classifier-corpus-growth/`.

**Lesson for future slices.** A matrix that evaluates on the training set verifies "we didn't break routing," not "the model generalises." When a classifier or learned component lands, plan the second test up front — production data via activations buffer, held-out synthetic paraphrases, or a separate eval split. The hybrid architecture made shipping safe without that second test; future slices may not have the equivalent fallback to lean on.

---

## Slice S4 — Spotify skill (DONE 2026-05-15; shipped album + playlist MVP)

**Goal.** Add Spotify as a new content provider alongside BBC, validating that adding a domain is additive — no edits to BBC code.

**Shipped shape.**
- `SpotifySkill` in the orchestrator with a single regex claim on `\b(spotify|album|track|artist|playlist)\b` (case-insensitive, word-bounded). BBC retains precedence on `\bbbc\b`.
- Scoped LLM dispatch on the warm `gemma4:e4b` chat surface with tool list `[play_spotify]`. Universal preamble only — no cross-skill rules in the prompt.
- Fast-path regex query extraction (`play X on spotify`) lands the canonical shape in <1ms and bypasses the LLM; falls through to the scoped LLM for anything the regex doesn't catch.
- `play_spotify` is a regex-claim-only tool — NOT in the aggregator's tool union. (Follow-up to revisit: an aggregator entry as a safety net for ASR-degraded turns.)
- `SpotifyClient` lives in the orchestrator (`crates/radiobox-orchestrator/src/spotify/`), not in the resolver. PKCE OAuth bootstrap (`make spotify-auth`) writes a long-lived refresh token to `/var/lib/radiobox/spotify/spotify-token.json`; the client auto-refreshes on 401/expiry and atomic-rename-writes rotated refresh_tokens back to disk.
- Search uses a pure-heuristic 4-step ranking (artist exact match → Spotify-owned playlist → top album → fallback playlist → empty), trusting Spotify's relevance order on each surface. The LLM re-rank explored mid-implementation was dropped: it solved nothing the heuristic didn't.
- `Provider { Bbc, Spotify }` state hook on `playback_control` and `now_playing`. Default at boot is `Bbc`; `Spotify` is sticky once a Spotify play succeeds and flips back when BBC plays. Surfaced under `routing.current_provider` in every activations record.
- librespot Quadlet container (`docker.io/giof71/librespot:bookworm-2026-03-14`) with `--ipc=host` for ALSA dmix sharing, `--enable-oauth` for first-boot pairing, and `--zeroconf-backend libmdns` (no avahi-daemon dep).
- MCP endpoint `POST /mcp/tools/play_spotify`; `play_spotify` schema served by `GET /mcp/tools`.

**Did not ship.** Single-track playback. Skip/next. Volume control. Cross-provider queue. Spotify as default at boot.

**Decisions resolved in flight.**
- Auth: long-lived refresh token on the host, bind-mounted into the orchestrator container as a directory (single-file bind-mount blocks atomic-rename-write of rotated tokens).
- Playback transport: librespot in its own Quadlet container, not the resolver. `--enable-oauth` over SSH port-forward — needed because mDNS hostname resolution is unreliable behind WireGuard.
- Tool surface: separate `play_spotify` tool, not folded into `play_audio` — caller intent is explicit and BBC's tool surface stays untouched.
- "Play More or Less" disambiguator: family-taught keyword (`spotify` anywhere claims) trumps the unbounded name-collision space. BBC keeps the `bbc` keyword to win when both appear.

**Sizing in retrospect.** ~3 days end-to-end, including Fusion VM smoke. Most of the friction was librespot operationalisation (image choice, ALSA device piping, OAuth-vs-mDNS) rather than orchestrator-side skill code.

---

## Slice S5 — Weather skill (OPTIONAL, introduces the INFO pattern)

**Goal.** Add weather forecasts. Introduces a new pattern — closed-intent + external API + LLM-generated prose response — that maths and recipe-side queries will reuse.

**Ships.**
- New `WeatherSkill`: regex routes for `what's the weather`, `is it going to rain`, `weather (today|tomorrow|this week)`. No LLM tools; the skill does its own work.
- Skill `dispatch` calls open-meteo with the MeteoSwiss `icon_ch2,icon_ch1` model, then has Gemma compose a one-sentence English summary from the structured forecast (no extra tools). Deterministic English template kicks in as a fallback if open-meteo or Gemma errors/times out so the user always hears something.
- Default location lives in a new `Preferences` JSON file at `$RADIOBOX_PREFERENCES_PATH` (default `/var/lib/radiobox/preferences.json`); ships pre-populated with Zürich.
- TTS pipeline change if needed: variable-length prose responses may benefit from streaming TTS rather than render-then-play.

**Does not ship.** Multi-day forecast deep dive. Weather alerts. Air-quality.

**Depends on.** S2 (skills router).

**Status (2026-05-12).** Shipping with LLM-prose composition rather than the originally planned template-only stub — that path is reserved as the deterministic fallback. First skill in Radiobox where Gemma generates free-form prose beyond canned confirmations; sets the pattern for future INFO skills.

**Risks / open questions.**
- Location: hard-coded for the kitchen, or geolocated? Hard-code via config; revisit later.
- ~~Templated vs LLM-generated response~~: resolved — LLM-generated, with template as the error fallback.
- ~~Picks the API~~: resolved — open-meteo with the MeteoSwiss ICON-CH model.

**Sizing.** Small-to-medium proposal. ~3–4 days. Mostly API integration + prose generation.

---

## Slice S6 — Maths and conversions skill — SHIPPED 2026-05-21

**Change:** [`openspec/changes/add-maths-and-conversions-skill/`](../openspec/changes/add-maths-and-conversions-skill/).

**Ships.**
- New `MathsSkill` — picker-routed, `claim=None`, parser-first with Gemma fallback (Option B). Architecture deviates from the original "LLM-driven" sketch because empirical probing of `gemma4:e4b-nvfp4` found a stable refusal on the bare "X percent of Y" construction. The parser routes around that quirk deterministically.
- Deterministic grammar parser in [`crates/radiobox-orchestrator/src/skills/maths/parser.rs`](../crates/radiobox-orchestrator/src/skills/maths/parser.rs) handles percent/fraction/arithmetic/multiplier-verb/ratio/convert/ingredient-density/stick/gas-mark/semantic-oven shapes.
- LLM tools: `calculate(expression, heard_text)` (backed by `evalexpr`), `convert(value, from_unit, to_unit, ingredient?, heard_text)` (backed by a hand-rolled lookup table — NOT the `uom` crate; voice phrasings are too varied for strict typing).
- Lookup tables: ~25 unit aliases (mass/volume/distance/temperature + `stick` + `gas_mark` + 4 semantic ovens), a 12-entry ingredient density map, a 9-entry gas-mark table.
- Cup = metric 250 ml (Küsnacht household).
- Spoken response uses deterministic template prose — **no Gemma prose hop** (deliberate deviation from S5; one number doesn't justify a 600 ms LLM round-trip with hallucination risk).
- Picker corpus seeded with 15 actual family phrasings per [`feedback_picker_corpus_actual_family_phrasings`](../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_corpus_actual_family_phrasings.md).

**Does not ship.** Symbolic maths. Currency conversion. Square roots / non-arithmetic operators. Recipe scaling with implicit ingredient state (only the bare scale factor "multiply everything by 1.5" is returned).

---

## Slice S7 — Foreground mode framework (DEFERRED until S8)

**Goal.** Add the infrastructure needed for a stateful foreground mode (recipe, phone call). Designed but not implemented until the first concrete mode demands it.

**Ships (when triggered).**
- `Mode` trait alongside `Skill`: a mode owns `(skill_subset, mode-specific prompt, context state, entry/exit triggers, bleed-through skills)`.
- `ModeManager` on the orchestrator: tracks the active mode, routes utterances through the mode's skills first (with default skills available via bleed-through), handles entry/exit, persists mode state.
- Mode timeout policy (probably idle-based, e.g. 30 min).
- Audible mode-entry / mode-exit cues.
- Mode-state persistence so a restart mid-mode survives.

**Does not ship.** Multiple concurrent modes. Mode stacks.

**Depends on.** S2 (skills router). S8's design must establish what a real mode actually needs.

**Risks / open questions.**
- Nothing concrete until a mode actually needs it; pre-building risks YAGNI.
- Discoverability — voice has no UI, so mode-entry utterances need to be intuitive ("help me cook X").

**Sizing.** Medium proposal. ~1 week. Co-shipped with S8 most likely.

---

## Slice S8 — Recipe mode (OPTIONAL, biggest single feature)

**Goal.** Interactive cooking assistant. Multi-turn dialogue, recipe context, step navigation, substitution Q&A, mid-recipe action invocation.

**Ships.**
- S7's mode framework, applied.
- Recipe source: chosen during proposal design (BBC Food via existing browser automation? curated user list? LLM improvisation? probably a tiered combination).
- `RecipeMode` containing skills: `RecipeNavSkill` (next, previous, repeat, current step), `RecipeQaSkill` (substitutions, ingredient questions, scaling).
- Bleed-through declared: timers, playback control, shopping list, stop_everything.
- LLM choice: probably a larger or differently-prompted Gemma call — cookery Q&A is harder than intent parsing.
- TTS handles longer prose responses.

**Does not ship.** Recipe creation. Multi-recipe sessions. Voice-driven recipe browsing.

**Depends on.** S2, S7 (or S8 brings S7 along).

**Risks / open questions.**
- Source of truth — biggest design decision, gets its own spike.
- Cross-mode action invocation — "set a 20 minute timer for the rice" mid-recipe must work without exiting the mode.
- LLM accuracy on substitutions — "can I use brown butter instead?" — gemma4:e4b's culinary knowledge is bounded; consider a knowledge-base layer.

**Sizing.** Large proposal, possibly split into design + implementation. ~2–4 weeks.

---

## Cross-cutting: audio-vs-text accuracy spike (S-A)

**Goal.** Decide whether `BbcSkill`'s LLM fallback should send `text + audio` or `text only`. Empirical question, decided from real activation data — not a slice in itself but a one-day investigation that informs S3 and may motivate retiring `Input::Audio` entirely.

**Triggered when** S1 has accumulated 100+ activations and S2 has shipped (so we know which activations actually reached the LLM).

**Ships.** A short report; possibly a one-line config change in `BbcSkill`.

---

## Sequencing summary

```
S1 (activations) ──┐
                   ├──▶ S2 (skills router) ──▶ S3 (prompt + schema diet)
                   │                                       │
                   │                                       ├──▶ S4 (Spotify) ✓ DONE 2026-05-15
                   │                                       ├──▶ S5 (Weather)
                   │                                       └──▶ S6 (Maths)
                   │                                       
                   │                                       ┌──▶ S7 + S8 (Mode + Recipes)
                   │                                       │   (deferred until family-ask materialises)
                   │
                   └──▶ S-A (audio-vs-text spike)
                       (after ~weeks of S1 data)
```

**Recommended order to start.** S1 immediately (no risk, foundational). S2 next (refactor; no behaviour change but unlocks everything else). S3 once S2 is stable. After that, pick from S4/S5/S6 based on family demand. Defer S7/S8 until a concrete recipe-shaped need arrives — the design will be sharper after building one or two more skills.

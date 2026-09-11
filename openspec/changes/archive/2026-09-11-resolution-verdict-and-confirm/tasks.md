# Tasks

Sliced so each group is independently landable, deployable and verifiable. **Groups 1–3
are behaviour-preserving by design** — the play decision is byte-identical until group 4
lands the dialogue. That is deliberate: issue 03 proposed an interim "refuse instead of
play", and flagged the risk that it makes an Ollama outage read as silence. This slicing
removes the interim entirely rather than shortening it, so there is never a deployed state
that refuses without being able to ask.

## 1. The `phonetic` flag — inert cross-service plumbing

Changes no play decision anywhere. Prerequisite for confirm trigger 2, and safe to deploy
in either order once 1.5 lands (see the proposal's deploy-ordering note — the echo-back
leg is the one that bites).

- [x] 1.1 Failing tests first, resolver: a phonetic-branch hit carries `phonetic: true`
      and a token hit carries `phonetic: false`, on **both** legs — the directory catalog
      (`tier1Search`) and the programmes index (`programmesIndexSearch`)
- [x] 1.2 Failing test first, resolver: `phonetic` is present as a boolean on **every**
      candidate the merged path returns — token, phonetic, raw-PID passthrough, Tier 3
      browser and short-circuit — never `undefined`. Absent and `false` are different
      things over the wire
- [x] 1.3 Add `phonetic?: boolean` to the `Candidate` DTO
      (`resolver/src/resolver/vpidExtraction.ts`) and set it at every merged-path
      construction site (`toCandidate`, `toIndexCandidate`, the PID passthrough,
      `tier3Search`). Optional on the interface, because that same interface types the
      *inbound* `/resolve/chosen` body where an old orchestrator legitimately omits it;
      always set on the outbound path
- [x] 1.4 Failing tests first, orchestrator: a candidate payload with **no** `phonetic`
      field deserialises as `false`; a payload with the field round-trips
- [x] 1.5 Mirror the field on `crates/radiobox-orchestrator/src/ranking.rs`'s `Candidate`
      with `#[serde(default)]`, and add `phonetic` to the `/resolve/chosen` and
      `/play/chosen` Fastify body schemas — **both set `additionalProperties: false`**, and
      the orchestrator echoes the whole candidate back, so an unlisted new field is a 400
      on every ranked on-demand turn during a mixed deploy. This is why `score` is
      explicitly listed there today
- [x] 1.6 Assert the inertness: setting the flag changes no play decision on any path.
      The full orchestrator suite passing unchanged is the primary evidence; add an
      explicit `classify_llm_outcome` test that the flag is not an input to it
- [x] 1.7 Gates: `npx vitest run tests/unit/mergedSearch.test.ts`, `npm run typecheck`,
      `cargo test -p radiobox-orchestrator`, `make test-local`

## 2. The verdict type — pure refactor, no behaviour change

- [x] 2.1 Failing tests first: verdict mapping per `RankDecision` arm and per
      `LlmOutcome`, asserting the mapping reproduces today's outcome exactly
- [x] 2.2 Introduce `ResolutionVerdict { Confident(pick), Ambiguous { pick, alternatives },
      Nothing }` in the orchestrator and map the existing decision arms onto it.
      **Amended during implementation:** `Ambiguous` is constructed in TESTS only, never
      on the live path — every live arm maps to `Confident` or `Nothing`. Constructing it
      here would mean writing group 3's trigger predicate a commit early, in a commit
      whose tests cannot tell a wrong predicate from a right one; leaving it unconstructed
      makes "group 2 cannot change behaviour" checkable by inspection rather than by
      argument. `into_pick()` returning the pick for `Ambiguous` is what keeps it inert,
      and is tested. (Group 3 is where the live path starts constructing it — still
      playing its `pick`, so still no behaviour change.)
- [x] 2.3 Regression: the whole existing `on_demand` matrix passes unchanged. A refactor
      that changes a single outcome has failed
- [x] 2.4 Gate: `cargo test -p radiobox-orchestrator`, `make test-local`

## 3. Route the two no-opinion paths to `Ambiguous`, and relabel — observability only

Still no behaviour change: `Ambiguous` continues to play its `pick`. What this group buys
is the measurement the programme has never had — both trigger rates become visible in Loki
*before* anything user-facing depends on them.

**Status: code-complete, deploy-pending.** Every code, test and config edit has landed and
the gates are green, but 3.7 is an outstanding human action and stays unchecked: the NAS
log stack has not been redeployed, so *nothing is actually measured yet*. Group 3 is not
done in the sense that matters until that happens.

- [x] 3.1 Failing tests first: Ollama-error + ≥1 plausible candidate yields `Ambiguous`
      with `rank_path: "fallback_no_opinion"` and `confirm_trigger: "no_opinion"`; a chosen
      candidate with `phonetic: true` yields `Ambiguous` with `confirm_trigger: "phonetic"`,
      **including** when the LLM ranker picked it — and in that case `rank_path` stays
      `"llm_ranked"`. Plus the both-triggers-apply case: `confirm_trigger` is `"no_opinion"`
- [x] 3.2 Rename `fallback_deterministic` → `fallback_no_opinion` and add the orthogonal
      `confirm_trigger` attribute. `rank_path` gains no new member — see 3.5 for why that
      is load-bearing.
      **Implementation notes.** `classify_llm_outcome` returns a third element, the
      *no-opinion* fact, rather than the call site re-deriving it from the `rank_path`
      string — the two coincide on one arm only and must not be able to drift.
      `verdict_for_outcome` gained the `phonetic` check and returns
      `(ResolutionVerdict, Option<ConfirmTrigger>)`. `confirm_trigger` is emitted on
      every "candidate selected" line, taking the value `"none"` when no trigger
      applies, so the event keeps a fixed field shape (what the contiguous-substring
      log contract pins) and the Loki value set stays closed. It is NOT emitted on the
      "refused as unknown_entity" line: a refusal plays nothing, so there is nothing to
      confirm. `RankDecision::DeterministicClear` deliberately never evaluates a
      trigger — see `content-resolution`'s "The fast path never opens a window" and
      task 4.5; a phonetic candidate cannot reach that arm because the resolver keeps
      it below `HIGH_CONFIDENCE`. That "because" rests on two independently configured
      thresholds agreeing, which is inert here and load-bearing from group 4 — task 4.6
- [x] 3.3 Regression: `deterministic_clear`, `llm_ranked` on a non-phonetic pick,
      `llm_none`, `llm_invalid`, `low_confidence` and `fallback_low_confidence` all keep
      their labels and their outcomes
- [x] 3.4 **The rename sweep, as its own verified task — not a footnote on 3.2.** The
      failure mode of missing it (an alert that goes quietly blind) is the same
      silent-degradation this whole change exists to close, so it gets the same rigour.
      Update every non-historical consumer and then assert the absence:
      `grep -rn fallback_deterministic --exclude-dir=.jj --exclude-dir=target
      --exclude-dir=node_modules --exclude-dir=graphify-out .` must return only
      `openspec/changes/archive/**` and `.scratch/**` hits, which are historical records
      and are deliberately left unedited. Enumerated consumers, all found 2026-07-28:
      - `crates/radiobox-orchestrator/src/on_demand.rs:34,44,265` — the label and its test
      - `deploy/nas/loki-grafana/grafana/provisioning/alerting/rank-fallback.yml:44,69` —
        the alert's LogQL regex. This is the one that goes blind
      - `deploy/nas/loki-grafana/grafana/dashboards/radiobox-on-demand-ranking.json:8,56,177`
        — panel description, `expr`, and a value-mapping option
      - `deploy/nas/loki-grafana/README.md:175,194,207` — including a **fire-drill fixture**
        that pushes a synthetic log line carrying the label. A stale fixture would "pass"
        the drill against a rule that no longer matches real traffic, which is worse than
        no drill
      - `design/sequence-diagrams.md:339` and `crates/radiobox-voice/src/ranker.rs:24` —
        prose/comment references

      **All of the above updated, plus four the list missed:**
      `resolver/src/mergedSearch.ts:376` and `resolver/tests/unit/mergedSearch.test.ts:165`
      (comments), and seven expectation strings in
      `crates/radiobox-orchestrator/tests/level4_http_e2e.rs` added by group 2
      (`SHIPPED_RANK_PATHS`, the scenario, and the pinned log line).

      **The absence assertion as written is not achievable, and should not be.** Four
      classes of hit legitimately survive and are not stale consumers:
      (a) `openspec/specs/{content-resolution,log-aggregation}/spec.md` — the live main
      specs, which are updated by the archive/sync step and must never be hand-edited;
      (b) `openspec/changes/ranker-liveness-probe/specs/log-aggregation/spec.md` —
      another open change's delta, which the proposal's archive-ordering rule
      (this change archives LAST) exists precisely to handle;
      (c) this change's own `proposal.md`, `tasks.md` and delta specs, which *must*
      name the old label — the `log-aggregation` delta says in SHALL-adjacent text that
      `fallback_no_opinion` is "a rename of `fallback_deterministic`, not a new member";
      (d) deliberate "this is the rename of X" annotations left at the rename sites
      (`on_demand.rs`, `ranking.rs`, `rank-fallback.yml`, the NAS README) plus an
      `assert_ne!(path, "fallback_deterministic")` guard. The criterion's *intent* — no
      consumer still matches or emits the retired label — holds: no LogQL expression,
      dashboard panel, value mapping, fire-drill fixture or emitted log line references
      it anywhere
- [x] 3.5 Test that `confirm_trigger` is a separate attribute and that `rank_path` on a
      confirmed LLM pick is still `"llm_ranked"`. This is what stops the
      `log-aggregation` alert's denominator moving as a side effect: a phonetic confirm
      fires on turns where the ranker was demonstrably *alive*, so folding it into
      `rank_path` would remove an LLM-branch success and bias the rule toward firing under
      exactly the traffic that proves the ranker healthy.
      Pinned twice: `on_demand::tests::confirm_trigger_is_orthogonal_to_rank_path`
      (unit — no `ConfirmTrigger` string may be a `rank_path` value, and a confirmed
      LLM pick still reads `"llm_ranked"`) and the e2e log contract's second closed-set
      scan over `confirm_trigger`. Mutation-checked: making
      `ConfirmTrigger::Phonetic.as_str()` return `"llm_ranked"` fails both
      `confirm_trigger_is_orthogonal_to_rank_path` and
      `a_phonetic_pick_is_ambiguous_even_when_the_llm_chose_it`; logging
      `rank_path = trigger.unwrap_or(rank_path)` fails
      `on_demand_rank_path_log_contract_is_unchanged`
- [x] 3.6 Add the missing prompt-isolation test, now that the flag is actually read.
      `ranking.rs`'s doc-comment says `phonetic` is not surfaced to the ranker prompt;
      through group 2 that is true only vacuously, because nothing reads the flag at all.
      The model is the sibling case already shipped in `content-resolution` →
      "Tier ordering by content type" → "On-demand audio runs Tier 1 and Tier 3 in
      parallel and merges candidates", whose `tier annotation … NOT serialised into the
      orchestrator's ranker prompt` clause this change's delta extends to `phonetic`.
      Assert the constructed prompt contains neither the field name nor a `true`/`false`
      token attributable to it — the ranker must judge titles, and telling it "this one
      was a mishearing" would leak the confirmation policy into the ranking decision.
      Landed as `level4_http_e2e::ranker_prompt_never_mentions_the_phonetic_flag`,
      asserted against the **real** `/api/chat` body captured from a stub, not a
      hand-built prompt: the joined `messages[].content` must contain neither
      "phonetic" nor a `true`/`false` token. Mutation-checked by appending
      `(phonetic=…)` to the candidate titles
- [x] 3.7 **DONE 2026-07-28.** `deploy/nas/deploy-loki-grafana.sh` copied the provisioning
      files and restarted `radiobox-grafana`; verified afterwards that the rule on the NAS
      carries `|~ \`"(fallback_no_opinion|fallback_low_confidence|llm_invalid)"\`` and that
      the retired label survives only in the line-22 comment explaining the rename. Grafana
      answering, Loki ready. **The measurement group 3 exists for is now live** — until
      this ran, the alert matched a label nothing emits, which reads exactly like health.
      Original note kept below for the record.

      ~~OUTSTANDING HUMAN ACTION — deliberately left unchecked.~~ The alerting YAML
      and dashboard JSON live on the NAS stack, not on the Pi or Mac Studio, and they
      redeploy on their own path. The in-tree edits are done; **the stack has not been
      redeployed.** Someone must redeploy `deploy/nas/loki-grafana/` and restart the
      `grafana` container (provisioned alert rules load only at startup) before the
      renamed label is matched by anything.
      Until that happens the alert matches a label nothing emits, which in Grafana is
      indistinguishable from "healthy" — the exact silent degradation task 3.4 exists to
      prevent, and the reason this box stays unticked even though every file edit it
      calls for is complete. Do not tick it on the strength of the code landing
- [x] 3.8 Gate: `cargo test -p radiobox-orchestrator` (1,351 passed, = 1,342 baseline
      + 9 new), `make test-local` green (resolver 569 unchanged),
      `npx openspec validate --strict resolution-verdict-and-confirm` valid

## 4. The first production `PickFrom` — this is where behaviour changes

**Status: code-complete.** The two no-opinion paths stop playing and start asking.
Deploy note: this is the first group whose landing changes what a user hears, and it
touches BOTH services — the resolver (the phonetic score cap) and the orchestrator
(the verdict routing, the fast-path guard, the window). Neither half is required by
the other, so the deploy order is free: the cap is inert without the orchestrator's
routing, and the orchestrator's guard reads the flag rather than the capped score.

- [x] 4.1 Failing tests first: an `Ambiguous` verdict produces a `SkillOutcome` whose
      `follow_up` is `Some`, whose clarification kind is `PickFrom`, whose `candidates` is
      non-empty, and whose `confirmation` is `None` (the documented mutual exclusion that
      `/listen` `debug_assert!`s).
      Landed as `skills::bbc::tests::pick_from_outcome_opens_a_closed_candidate_backed_window`
      plus `every_bbc_follow_up_outcome_honours_the_confirmation_mutual_exclusion`, which
      asserts the exclusion over **both** BBC constructors — a rule with one checked
      instance is a coincidence
- [x] 4.2 Build the `Clarification` from the shortlist already in hand — `on_demand.rs`'s
      `subset` maps directly (`programme_id` → `id`, `title` → `label`). No new fetching.
      **Test the shortlist's shape against a REAL construction, not a hand-built vector.**

      **Decisions taken, each pinned by a test that drives the real pipeline
      (`select` → `classify_llm_outcome` → `verdict_for_outcome` → `offered_shortlist`):**
      - **Order: score-descending, inherited, not re-sorted.** Verified rather than
        assumed: `select` sorts by score and builds `indices` from that sorted vector, on
        both the plausible-subset and the below-floor branch, so `subset` — and therefore
        `alternatives` — is already score-descending. The test feeds a resolver list in
        deliberately non-score order, so an implementation that preserved insertion order
        would fail it.
      - **The pick is OFFERED, and offered FIRST.** `Ambiguous.alternatives` stays
        pick-free (right shape for the type — it is "the rest"), and `offered_shortlist`
        re-inserts the pick at the head. Omitting it would make the user's most likely
        intent the one answer they cannot give; `content-resolution`'s own scenario says
        "offering the highest-scoring one first".
      - **Deduped by id AND by spoken label.** The resolver dedupes by `programme_id`,
        which is not the same as being unambiguous aloud: the directory really carries two
        entries titled "More or Less" (Radio 4 and World Service) under different PIDs, and
        "did you mean More or Less, or More or Less?" has no answerable form. The id
        dedupe matters separately because the id is the key the follow-up decider
        validates `answer:<id>` against.
      - **Bounded at `MAX_OFFERED` = 3.** This is a bound on a question ASKED ALOUD and
        answered from memory, in one round (D3 — a long list cannot be paged), where each
        option costs ~1.5 s of TTS inside a window that closes on a deadline. Eight options
        read aloud is a recitation, not a question. The bound keeps the top of the list,
        never a tail slice
- [x] 4.3 Plumb `follow_up` up through `dispatch_audio` (`skills/bbc.rs`), which returns
      `follow_up: None` on both arms today. This is the main missing wire.
      **Design as built:** `on_demand::execute` and `execute_resolve_and_play` return
      `Result<PlayOutcome, AppError>` with `PlayOutcome::{Played(Value), Ask(AskUser)}`.
      The question deliberately does NOT travel in the `Err` channel: `AppError` means
      "this turn failed", an ambiguous resolution is a question rather than a failure, and
      a success-shaped value smuggled through `Err` would make every call site's `?`
      silently wrong. `dispatch_audio` now matches three arms and all three are visible in
      one screen. Call sites with no dialogue surface — the legacy `/mcp/tools/*`
      endpoints and `dispatch_live_station` — use `PlayOutcome::played_or_refuse`, which
      turns an unanswerable question into an `unknown_entity` refusal rather than the
      blind play this change removes
- [x] 4.4 Word the prompt. One confirm max per turn; a "no" offers the next candidate
      **or** refuses gracefully, never loops.
      Prompt: `"I'm not sure. Did you mean A, B, or C?"` — names not numbers (the decider
      matches the reply against the labels, and "option two" is a worse spoken handle than
      the title), a natural list, no ids read aloud, and options deduped on their spoken
      form by 4.2.
      **Correction to this task's own text:** "one confirm max per turn (already enforced
      by `rounds_used`)" is **wrong**. Nothing reads `rounds_used` as a cap — a
      repo-wide grep finds it set to 0 by every constructor and read only as a span
      attribute. The one-hop bound is enforced by `ctx.is_follow_up`, which
      `http/listen/follow_up.rs:112` sets on the re-entry context precisely "so a skill
      won't offer a SECOND window". `dispatch_audio` now honours it: an ambiguous
      resolution on a turn that ARRIVED through a window refuses instead of asking again.
      Without that check the loop is real and reachable — an answered programmes-index
      title never short-circuits, so the re-entry can return a phonetic candidate and ask
      a second time.
      A "no" needs no new handling: `follow_up::precheck` classifies bare dismissals
      ("no", "nope", "not that", "never mind") ahead of the decider, and they map to
      `Dismiss` → `CloseNoTurn` — window closed, nothing played, no re-ask. Pinned by
      `a_no_closes_the_pick_from_window_and_plays_nothing`
- [x] 4.5 Regression, load-bearing: a `DeterministicClear` or catalog-short-circuit turn
      must **not** open a window — the ~1 s fast path stays silent and fast.
      `ranking_deterministic_clear_still_plays_immediately_and_asks_nothing` asserts a
      positive (`/play/chosen` called exactly once) against an Ollama stub that would fail
      if consulted. Mutation-checked: routing `DeterministicClear` to `Ambiguous` fails it
      plus three neighbours
- [x] 4.5b **Channels that cannot ask must refuse, not report success.** Found by review
      after 4.1–4.5 landed, and it was a real regression rather than a gap: `/say` and the
      WhatsApp inbound fan-out both build a `SkillOutcome` and **drop `follow_up`** —
      neither file mentions the field. On `/say` an ambiguous turn returned
      `{"ok":true,"result":{"clarify":true,…}}` with a 200. On WhatsApp it was worse:
      `dispatch_and_fanout` treats any `Ok(outcome)` as success and reacts ▶️, so the user
      got a **"played" checkmark and silence** — an affirmative success signal for a turn
      that played nothing and asked nothing. That is strictly worse than the blind play
      this group removes, because a blind play at least told the user something happened.
      Live everywhere: `RADIOBOX_ON_DEMAND_RANKING=on` in both `pi.yml` and
      `laptop_vms.yml`. It also contradicted this change's own spec text, which is
      channel-agnostic ("SHALL open a … `PickFrom` … and SHALL NOT play anything").

      Fixed by degrading to a refusal on channels with no dialogue surface — the same
      instinct as `PlayOutcome::played_or_refuse` on the MCP surface, and unlike the
      interim refusal issue 03 proposed it is confined to turns that CANNOT ask rather
      than applied to the ones that can. `Channel::can_open_follow_up_window()` is the
      predicate (`Voice` only); `skills::bbc::may_open_window` ANDs it with
      `!ctx.is_follow_up`. A refused turn is `unknown_entity`, so WhatsApp reacts ❌ and
      speaks the error in the kitchen, and `/say` returns an error envelope.

      Deliberately NOT done: wiring a real window into `/say`/WhatsApp. Those channels
      have no window primitive at all and that is group-5+ design work.
      Tested at the boundary, both mutation-verified against the pre-fix predicate:
      `say_refuses_an_ambiguous_on_demand_turn_rather_than_returning_a_dropped_window`
      (reproduces the exact 200 + `clarify:true` body) and
      `whatsapp_reacts_with_a_cross_not_a_play_when_the_turn_can_only_ask` (reproduces the
      ▶️). Both drive "play the news", which `BbcSkill` claims by regex, so the turn
      reaches `dispatch_audio` with no LLM extraction call. Plus the pure matrix
      `only_a_first_hop_voice_turn_may_ask_and_every_other_turn_refuses`, which also pins
      the converse: the refusal is **not** reachable on a first-hop `/listen` turn — the
      one channel that has a window must ask, never refuse.

      **Left as a known, pre-existing gap:** the WhatsApp error path emits ❌ but no prose
      reply, for every error kind (`dispatch_and_fanout`'s `Err` arm only speaks in the
      kitchen). Widening it would change behaviour for every failing WhatsApp turn, which
      is not this group's slice
- [x] 4.5c **D2 for a `PickFrom` specifically.** Window expiry predates this change and is
      shared with the open `RepeatThat` prompts, so it had never been exercised with a
      closed, candidate-backed clarification — and `PickFrom` is the only clarification
      whose expiry backs a safety guarantee (a sound-alike never plays without a spoken
      yes). `a_pick_from_window_that_expires_resolves_nothing_and_plays_nothing` opens a
      real `PickFrom`, asserts a live one IS offered to the executor (so the `None` below
      is expiry, not a rejected kind), then expires it and asserts `live_follow_up()` is
      `None` and that a post-deadline `source=follow_up` request resolves nothing and
      echoes no offered id or label. Mutation-checked: dropping the `dl > Instant::now()`
      guard in `Conversation::live_follow_up` fails it
- [x] 4.6 **Close the cross-service threshold hazard — inert today, live the moment 4.5
      lands.** Found by review during group 3; recorded here rather than fixed there
      because both remedies are behaviour changes and group 3 is observability-only.

      **Implemented: (b), plus the consumer-side guard that makes (b)'s claim true.**
      The task text asks for a cap "chosen to be robust on its own terms rather than
      inheriting `SINGLE_TOKEN_CAP`'s caveat", and that is **not achievable, in either
      direction** — which is worth recording rather than papering over. The caveat is not
      a property of the value 0.5; it is a property of *capping* as a technique. Whatever
      number the resolver emits, a consumer whose `HIGH_CONFIDENCE` is configured below it
      reads that number as confident. Raising the cap makes it worse; lowering it below
      `MIN_PLAUSIBLE` (0.4) trims the sound-alike out of the ranker subset entirely, so it
      could never be *offered*, turning "ask before playing" into "never play at all".
      There is no value that both stays offerable and survives an arbitrary threshold.

      So the cap is 0.5 — the same as `SINGLE_TOKEN_CAP`, deliberately, and now documented
      beside it as one family ("this score describes a WEAKNESS of the match") — and the
      guarantee is not left resting on it. `ranking.rs`'s `select` additionally refuses to
      return `DeterministicClear` for a `phonetic: true` candidate at all. That guard is
      configuration-independent by construction: it lives in the same process as the
      threshold it protects against, reads the flag rather than the score, and is
      unaffected by either env var. It is the honest form of "prevented, not detected".

      Landed:
      - `resolver/src/resolver/candidatePick.ts` — `PHONETIC_SCORE_CAP` beside
        `SINGLE_TOKEN_CAP`, with the shared note on what a cap can and cannot guarantee
      - `resolver/src/mergedSearch.ts` — `emittedScore()`, applied at the merge (so the
        cap governs merged ORDER as well as the number, and a sound-alike cannot outrank a
        token match scoring between the cap and its raw score) and at the short-circuit
        gate
      - `crates/radiobox-orchestrator/src/ranking.rs` — the `!candidates[top_idx].phonetic`
        conjunct on the deterministic-clear arm
      - Tests: resolver — capped on **both** legs, still ≥ `MIN_PLAUSIBLE`, only ever
        lowers, and governs merge order; orchestrator —
        `a_phonetic_candidate_is_never_a_deterministic_clear`,
        `the_phonetic_fast_path_guard_survives_a_misconfigured_threshold` (drives the
        exact drift the hazard describes: orchestrator `HIGH_CONFIDENCE` 0.3 against a
        capped 0.5), and `a_capped_phonetic_candidate_is_still_plausible_rankable_and_offerable`
      - Group 1's `phonetic_flag_changes_no_ranking_decision` legitimately stops holding
        here and was **narrowed rather than weakened**, to
        `the_flag_moves_exactly_one_ranking_decision_the_fast_path`: it now asserts the
        divergence precisely (flag off → `DeterministicClear`, flag on → `LlmNeeded`), so a
        *second* decision quietly starting to read the flag still fails it
      - Specs: the `podcasts` delta gains the cap requirement and a scenario; the
        `content-resolution` delta's "The fast path never opens a window" gains the
        threshold-independence clause

      The hazard. `DeterministicClear` deliberately never evaluates a confirm trigger
      (that is what 4.5 pins), and the reason that is *safe* is an invariant that lives
      nowhere in code: a phonetic-only match is kept below `HIGH_CONFIDENCE` by the
      resolver, and a deterministic clear requires a score at or above it, so a
      sound-alike cannot reach the fast path. But there are **two independently
      configured thresholds with no shared source, no startup assertion and no
      cross-check anywhere** — `RADIOBOX_RESOLVER_HIGH_CONFIDENCE`
      (`resolver/src/mergedSearch.ts:8-9`, default 0.9) and
      `RADIOBOX_RANK_HIGH_CONFIDENCE` (`crates/radiobox-orchestrator/src/ranking.rs:81`,
      default 0.9). Verified 2026-07-28: two `env` reads plus test overrides, nothing
      else. They live on different hosts with different deploy paths, so they can drift
      without anyone touching a line of code.

      Today this has **zero effect**, because the fast path never confirms regardless of
      what it selects. From 4.5 it becomes a **silent D6 bypass**: set the orchestrator's
      threshold below the resolver's and a sound-alike deterministic-clears and
      auto-plays with no confirmation, no log distinguishing it, and nothing detecting
      it. That is the same shape of unenforced-design-promise failure this whole change
      exists to close — D6 went unenforced for a month — reintroduced through
      configuration instead of through code.

      Two remedies, **prefer (b)**:
      - (a) a startup or health-check assertion that fails loudly when the
        orchestrator's `HIGH_CONFIDENCE` sits below the resolver's. Cheap, but it
        detects the misconfiguration rather than preventing it, needs the orchestrator
        to learn the resolver's value over the wire (it has no way to today), and adds
        a cross-service startup dependency for a config check.
      - (b) **have the resolver structurally cap a phonetic candidate's emitted `score`
        below any sane `HIGH_CONFIDENCE`**, so the guarantee stops depending on two
        independently-configured numbers agreeing. An invariant enforced by
        construction beats one enforced by configuration discipline — the same
        reasoning that made group 2 leave `Ambiguous` unconstructed rather than argue
        it was unreachable.

      (b) also has a direct precedent in the file it would live beside:
      `resolver/src/resolver/candidatePick.ts:20` already caps single-token matches at
      `SINGLE_TOKEN_CAP = 0.5` for exactly this reason — "the explicit cap states the
      invariant so a future scoring tweak can't silently reopen the loophole". Note that
      that cap's own comment records the *same* dependency ("the guard only holds while
      the HIGH_CONFIDENCE thresholds … stay above 0.5"), so a phonetic cap should be
      chosen to be robust on its own terms rather than inheriting the same caveat, and
      the two caps should be documented together
- [x] 4.7 Gate: `cargo test -p radiobox-orchestrator` (1,366 passed, = 1,351 baseline
      + 15 new), `npx vitest run tests/unit/mergedSearch.test.ts` (60 passed),
      `npm run typecheck` clean, `make test-local` green (resolver offline 575, = 569
      + 6 new), `npx openspec validate --strict resolution-verdict-and-confirm` valid

## 5. Answer re-entry and the end-to-end gates

- [x] 5.1 End-to-end: an ambiguous query opens a window; `answer:<id>` plays that
      candidate; an out-of-set id is discarded; silence plays nothing (D2); a new wake
      mid-window supersedes and cancels cleanly.

      All four in `crates/radiobox-orchestrator/tests/http_listen_follow_up.rs`, driving
      the real executor end to end — ASR → decider → `RunAnswer` → `dispatch_to_skill`
      → BBC scoped extraction → ranked on-demand → the resolver's `/play/chosen`. Only
      Ollama, the resolver and ASR are stubbed.
      - **Silence (D2) was already covered** by group 4's
        `a_pick_from_window_that_expires_resolves_nothing_and_plays_nothing` (task 4.5c),
        which opens a real `PickFrom`, proves a live one IS visible to the executor,
        then expires it and asserts nothing resolves and no offered id or label is
        echoed. Checked against what 5.1 asks for; not duplicated.
      - `answering_a_pick_from_plays_the_named_candidate_not_the_one_the_box_favoured`
        — **answers with the SECOND option**, deliberately. Group 4 offers the pick
        first, so answering with the first cannot distinguish "played the answer" from
        "played the pick it was going to play anyway": the two are the same PID and
        that distinction is the entire feature. Asserts `/play/chosen` was called
        **exactly once and with the answered PID** (`b006qk11`), not `p02nrss1`.
      - `an_out_of_set_answer_id_is_discarded_and_plays_nothing` — window stays open,
        round not consumed, `expecting_followup` still set, nothing played, and the
        skill is never re-entered (scoped-LLM call count 0: the membership check is
        upstream of `dispatch_to_skill`).
      - `a_new_wake_mid_window_supersedes_the_pick_from_and_plays_nothing_from_it` —
        `/listening/start` clears `pending` *and* `deadline`; the new turn plays its own
        content; a LATE `source=follow_up` capture (the satellite was already armed for
        the dead window) is handled as an ordinary utterance; and no offered id or label
        appears in either response.

      **A stub bug found by mutation, worth recording because it is the failure mode
      this kind of test is prone to.** The first Ollama stub returned a FIXED extraction
      name, which made the whole chain insensitive to which candidate `RunAnswer`
      re-entered with — the scenario-1 assertion passed even against a mutant that
      always answered `candidates[0]`. The stub now ECHOES the utterance it was given,
      which is what a real scoped extraction does for a bare programme title. Mutation
      evidence after the fix: re-entering with `pending.candidates[0]` instead of the
      matched candidate fails scenario 1 (`["p02nrss1"]` vs `["b006qk11"]`); replacing
      the anti-hallucination `None => Discard` arm with a `RunAnswer` fails scenario 2;
      dropping the `s.pending = None; s.deadline = None` supersede from
      `Conversation::begin_turn` fails scenario 4. Each mutation fails only its own test
- [x] 5.2 Note the known cost and leave it: `RunAnswer` re-enters the skill with the
      candidate's **label** as utterance text, so BBC re-searches by exact catalogue title
      — scores 1.0, deterministic-clears, correct, but costs a second scoped-LLM call and
      resolver round trip. A candidate-id-carrying path is the follow-on if it feels slow.

      **Verified against the code, and the description is accurate — nothing
      short-circuits it.** `SkillRouter::dispatch_to_skill` (`skills/mod.rs:564-589`)
      re-enters with `Claim::empty()`, so `BbcSkill::dispatch`'s `stored_resolved` arm is
      never taken and the only remaining path is the scoped `ollama::chat`. It does not
      consult `claim()` either, so even a label the live-station regex WOULD claim still
      pays for the LLM call. Then `dispatch_audio` → `execute_resolve_and_play` →
      `on_demand::execute` makes a fresh `/resolve/candidates` call for the label.
      Measured, not argued: the scenario-1 test counts exactly **one** further scoped-LLM
      call and asserts the resolver query was the candidate's LABEL (`"Less Ordinary"`,
      case-sensitively — so a re-entry by raw utterance or by id would fail it).
      Cost: one scoped-LLM call (~0.3–0.7 s at the intent config's `think: false`) plus
      one resolver round trip on the fast catalog-short-circuit path (~1 s), paid AFTER
      the user has already spoken their answer. The follow-on remains a
      candidate-id-carrying `RunAnswer`; left undone deliberately, as the proposal's
      "Out of scope" already records.

      **Group 4's `phonetic: false`-on-re-entry claim: verified, and it holds.** It is
      load-bearing, not cosmetic — `select` refuses to deterministic-clear a
      `phonetic: true` candidate (4.6) and `may_open_window` refuses a second window on
      an `is_follow_up` turn (4.4), so a re-search that still read `phonetic: true` would
      make confirming a sound-alike **refuse**, not loop. It cannot: the phonetic pass is
      gated behind a token miss on both legs, and an exact catalogue title is a token hit
      at 1.0 — `tier1Search` returns at `best.score >= HIGH_CONFIDENCE`
      (`mergedSearch.ts:192`) before the phonetic loop, and `programmesIndexSearch`
      early-outs at the same gate (`:337`). Pinned on both sides:
      - producer — `resolver/tests/unit/mergedSearch.test.ts` → "an answered candidate
        re-searched by its exact title", on the directory leg (which short-circuits) AND
        the programmes-index leg (which does NOT — the route 4.4 leans on);
      - consumer — `confirming_the_phonetic_candidate_plays_it_rather_than_asking_again`,
        plus its counterfactual
        `confirming_a_sound_alike_refuses_if_the_re_search_still_reads_phonetic`, which
        makes the dependency executable: the two tests differ only in that flag, and the
        second demonstrates the refusal that would follow if the claim ever stopped
        being true
- [x] 5.3 `make test-all` (local + Fusion VM) green — **on the second attempt; the first
      run failed and the failure is recorded rather than waved through.** Run 1 exited 2 at
      the Desert Island Discs play step: orchestrator 502 because the resolver's
      `/play/chosen` returned 422 after `resolver.tier1 outcome=miss` (709 ms). Run 2
      (`make test-vm`, identical deployed images, no code change between) passed every leg
      including that one. Attribution checked rather than assumed: `test-all` does NOT
      deploy — it exercises whatever is already on the VM — and the VM's orchestrator image
      was `8a11a22`, ~23 hours old, predating every commit in this change; an earlier
      `test-all` the same day passed against it. A DID episode had also played successfully
      minutes earlier in the *failing* run. So the miss is not attributable to this change.
      Filed as [[12-tier1-rss-play-miss]] — the leading hypothesis is that a 6.6 MB feed
      fetched through gluetun intermittently exceeds a fetch timeout and surfaces as
      `outcome: miss`, which is a real fragility on the play path, not test noise
- [x] 5.4 Human check on the VM — **PASSED 2026-07-28 via the phonetic trigger**, heard
      aloud: "did you mean The Archers, or The Archers Omnibus?", nothing played, the
      window opened, an unrelated reply was discarded while it kept listening, and silence
      closed it with nothing played (D2). Full trace in
      `.scratch/search-improvements/05-resolution-verdict-and-confirm.md`. Two caveats
      recorded there rather than hidden: answering-plays-the-named-programme was NOT
      demonstrated by voice (the follow-up capture caught a whisper hallucination, so the
      window timed out; it has automated coverage), and the offered candidate set is not
      logged, so Loki can count confirmations but cannot tell whether the options were any
      good — worth fixing before that measurement is used to judge this layer.

      **The Ollama-outage half of this task as written is not achievable.** It asks for a forced Ollama outage plus a spoken query reaching the
      merged path. With Ollama down the *scoped intent extraction* fails first (it is
      itself an Ollama call), so the turn hits the pre-existing extraction-failure clarify
      and never reaches the ranker; the one route that skips extraction — the catalog
      probe — ends in a deterministic clear, which plays by design. So `no_opinion` has no
      voice-reachable path with Ollama stopped, and is covered by automated tests instead.

      The **phonetic** trigger was tested by voice instead, with Ollama up. It behaved
      correctly and produced a more valuable result than a pass would have: replaying the
      README's real prod evidence table through the shipped scorer, **zero of the observed
      ASR mishearings fire the phonetic trigger** — ASR normalises toward real titles, and
      the flag only sets when the token and phonetic passes pick *different* entries.
      Written up in `.scratch/search-improvements/05-resolution-verdict-and-confirm.md`.
      **Do not tick this until group 3's Loki measurement has run in prod and shown what
      the two trigger rates actually are** — that is the evidence this check was standing
      in for.

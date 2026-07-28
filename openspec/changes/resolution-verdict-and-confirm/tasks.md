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
- [ ] 3.7 **OUTSTANDING HUMAN ACTION — deliberately left unchecked.** The alerting YAML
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

- [ ] 4.1 Failing tests first: an `Ambiguous` verdict produces a `SkillOutcome` whose
      `follow_up` is `Some`, whose clarification kind is `PickFrom`, whose `candidates` is
      non-empty, and whose `confirmation` is `None` (the documented mutual exclusion that
      `/listen` `debug_assert!`s)
- [ ] 4.2 Build the `Clarification` from the shortlist already in hand — `on_demand.rs`'s
      `subset` maps directly (`programme_id` → `id`, `title` → `label`). No new fetching.
      **Test the shortlist's shape against a REAL construction, not a hand-built vector.**
      Group 2's `alternatives` tests only prove order in = order out, because nothing
      constructed an `Ambiguous` on the live path yet; that the real shortlist is
      score-descending, deduped, and excludes (or includes) the pick itself is asserted
      NOWHERE today. Decide the pick-exclusion question explicitly here and pin it — a
      clarification that offers the user the thing it already picked is a distinct bug
      from one that omits it
- [ ] 4.3 Plumb `follow_up` up through `dispatch_audio` (`skills/bbc.rs`), which returns
      `follow_up: None` on both arms today. This is the main missing wire
- [ ] 4.4 Word the prompt. One confirm max per turn (already enforced by `rounds_used`); a
      "no" offers the next candidate **or** refuses gracefully, never loops
- [ ] 4.5 Regression, load-bearing: a `DeterministicClear` or catalog-short-circuit turn
      must **not** open a window — the ~1 s fast path stays silent and fast
- [ ] 4.6 **Close the cross-service threshold hazard — inert today, live the moment 4.5
      lands.** Found by review during group 3; recorded here rather than fixed there
      because both remedies are behaviour changes and group 3 is observability-only.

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
- [ ] 4.7 Gate: `cargo test -p radiobox-orchestrator`, `make test-local`

## 5. Answer re-entry and the end-to-end gates

- [ ] 5.1 End-to-end: an ambiguous query opens a window; `answer:<id>` plays that
      candidate; an out-of-set id is discarded; silence plays nothing (D2); a new wake
      mid-window supersedes and cancels cleanly
- [ ] 5.2 Note the known cost and leave it: `RunAnswer` re-enters the skill with the
      candidate's **label** as utterance text, so BBC re-searches by exact catalogue title
      — scores 1.0, deterministic-clears, correct, but costs a second scoped-LLM call and
      resolver round trip. A candidate-id-carrying path is the follow-on if it feels slow
- [ ] 5.3 `make test-all` (local + Fusion VM) green
- [ ] 5.4 Human check on the VM: force an Ollama outage, speak a query that reaches the
      merged path, confirm the box asks rather than plays, and that answering plays the
      named programme

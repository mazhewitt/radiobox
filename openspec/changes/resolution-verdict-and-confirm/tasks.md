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
      and is tested.
      `Ambiguous` is constructed but still **plays its `pick`** at this stage — the type
      exists, the branch does not yet
- [x] 2.3 Regression: the whole existing `on_demand` matrix passes unchanged. A refactor
      that changes a single outcome has failed
- [x] 2.4 Gate: `cargo test -p radiobox-orchestrator`, `make test-local`

## 3. Route the two no-opinion paths to `Ambiguous`, and relabel — observability only

Still no behaviour change: `Ambiguous` continues to play its `pick`. What this group buys
is the measurement the programme has never had — both trigger rates become visible in Loki
*before* anything user-facing depends on them.

- [ ] 3.1 Failing tests first: Ollama-error + ≥1 plausible candidate yields `Ambiguous`
      with `rank_path: "fallback_no_opinion"` and `confirm_trigger: "no_opinion"`; a chosen
      candidate with `phonetic: true` yields `Ambiguous` with `confirm_trigger: "phonetic"`,
      **including** when the LLM ranker picked it — and in that case `rank_path` stays
      `"llm_ranked"`. Plus the both-triggers-apply case: `confirm_trigger` is `"no_opinion"`
- [ ] 3.2 Rename `fallback_deterministic` → `fallback_no_opinion` and add the orthogonal
      `confirm_trigger` attribute. `rank_path` gains no new member — see 3.5 for why that
      is load-bearing
- [ ] 3.3 Regression: `deterministic_clear`, `llm_ranked` on a non-phonetic pick,
      `llm_none`, `llm_invalid`, `low_confidence` and `fallback_low_confidence` all keep
      their labels and their outcomes
- [ ] 3.4 **The rename sweep, as its own verified task — not a footnote on 3.2.** The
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
- [ ] 3.5 Test that `confirm_trigger` is a separate attribute and that `rank_path` on a
      confirmed LLM pick is still `"llm_ranked"`. This is what stops the
      `log-aggregation` alert's denominator moving as a side effect: a phonetic confirm
      fires on turns where the ranker was demonstrably *alive*, so folding it into
      `rank_path` would remove an LLM-branch success and bias the rule toward firing under
      exactly the traffic that proves the ranker healthy
- [ ] 3.6 Add the missing prompt-isolation test, now that the flag is actually read.
      `ranking.rs`'s doc-comment says `phonetic` is not surfaced to the ranker prompt;
      through group 2 that is true only vacuously, because nothing reads the flag at all.
      The model is the sibling case already shipped in `content-resolution` →
      "Tier ordering by content type" → "On-demand audio runs Tier 1 and Tier 3 in
      parallel and merges candidates", whose `tier annotation … NOT serialised into the
      orchestrator's ranker prompt` clause this change's delta extends to `phonetic`.
      Assert the constructed prompt contains neither the field name nor a `true`/`false`
      token attributable to it — the ranker must judge titles, and telling it "this one
      was a mishearing" would leak the confirmation policy into the ranking decision
- [ ] 3.7 Deploy note: the alerting YAML and dashboard JSON live on the NAS stack, not on
      the Pi or Mac Studio. They redeploy on their own path — landing 3.2 without
      redeploying that stack leaves the alert matching a label nothing emits
- [ ] 3.8 Gate: `cargo test -p radiobox-orchestrator`, `make test-local`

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
- [ ] 4.6 Gate: `cargo test -p radiobox-orchestrator`, `make test-local`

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

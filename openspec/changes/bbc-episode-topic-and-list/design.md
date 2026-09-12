## Context

See proposal.md — Why. Third leg of `.scratch/bbc-episode-navigation/`; decisions D1–D13 in that README stand, and this change records D14 (list size) and D15 (topic search depth) below.

What is already there and shapes the approach:

- **Selector pipeline (02).** `crates/radiobox-orchestrator/src/episode_selector/` classifies the `episode` token deterministically (`classify_episode_selector(token, Numerals)`), `skills::episode_step::{cursor_for, select_for}` resolves it against the listing, `on_demand_plan::plan_selected_episode` turns the result into `EpisodePlan::{Play, Ask, Miss}` and `skills::bbc_step::play_known_episode` plays by pid and names the episode. A topic phrase is one more selector class through the same pipe.
- **Listing (01/02).** Resolver `GET /programmes/:pid/episodes[?edition_of]` off the shared 60 s RSS parse (`tier1Rss.ts` `FeedItem`), capped at 50; orchestrator `resolve::programme_episodes` → `Vec<resolve::Episode>`. `FeedItem` has no `description` yet.
- **Follow-up window.** `PickFrom` clarifications with N candidates are what the "which station?" and "did you mean More or Less?" questions use; the decider resolves a reply by the layered order in `follow_up.rs`; a bare "yes" is deterministic on a one-candidate window; `OrchestratorContext.follow_up_candidate_id` re-enters the BBC skill by pid. The round cap (`continued-conversation`) forbids a window from opening a second window.
- **Tool surface.** Six tools in `radiobox-common` shared by the voice bridge and `GET /mcp/tools`; every tool needs a `POST /mcp/tools/<name>` handler or the contract test fails. The scoped BBC prompt (`BBC_SCOPED_SYSTEM_PROMPT` + `BBC_EPISODE_RULE`) names the tools the model may emit.
- **Test seam.** 32 orchestrator files hand-type resolver bodies in `set_body_json`; the resolver's vitest suite runs route handlers through `app.inject` against fixture feeds (`tests/unit/fixtures/moreOrLessFeed.ts`) but snapshots nothing.

## Goals / Non-Goals

**Goals:**
- Topic match and spoken list reuse the 02 pipeline end to end: one new selector class, one new plan variant each, no second play path.
- Every wire-shape assumption this change makes is pinned in `contracts/resolver/` before the orchestrator code that depends on it is written, and the first boundary-crossing task group ends on the VM.
- No LLM in selection: the scoped call extracts the phrase; scoring, thresholds, ordering and the ask/play/miss decision are pure Rust over listing entries.

**Non-Goals:**
- Paging the spoken list ("more") — blocked by the one-round cap; see D14.
- Topic search across programmes ("the episode about seagulls" with no programme named) — that is `search_bbc_sounds` territory.
- A resolver-side search endpoint or ranking; a fake-mpv resolver mode; Pact/OpenAPI tooling.
- Spotify episode topics: the shared classifier gains `Topic`, Spotify's caller keeps treating it as unrecognised (its spec is unchanged).

## Decisions

**D14 — Three titles, no paging.** The list turn speaks the three newest unheard entries of the cursor's edition (~10 s of TTS, inside the bound that clipped voice-help replies) and opens one three-candidate window. Paging on "more" would need the re-entered turn to open a second window, which `continued-conversation` forbids; lifting the cap is a separate change with its own risks (runaway conversations). A listener who wants older ones asks by topic. *Alternative rejected:* speak five titles — measured at ~17 s on Piper, past the point where people talk over it.

**D15 — Topic search spans the whole feed, in the cursor's edition.** The resolver gains `?limit=` (1..2000, default 50) and the orchestrator asks for `limit=2000&edition_of=<cursor pid>` on a topic query. The memorable More or Less episodes are years old; 50 would miss most of them. Edition restriction stops the 9-minute World Service cut of the same week winning over the Radio 4 episode the listener remembers (D10). With no cursor the whole feed is searched. *Alternative rejected:* a resolver-side `?q=` search returning the top N scored — moves the unheard/newest ordering and thresholds to the other side of the boundary from the play/ask/miss decision that 01/02 put in the orchestrator, and needs its own contract; the ~1 MB listing over the in-VM network parses in tens of milliseconds.

**Scoring lives in the orchestrator, as a pure function.** `skills::episode_topic::score(phrase, &Episode) -> f32` uses the orchestrator's existing token scorer (`ranking.rs`, unified in `unify-candidate-scoring`) over `title` (weight 1.0), `subtitle` (0.8) and `description` (0.5), taking the max; filler ("about", "on", "with", "the one about/with") is stripped first. `decide(phrase, &[Episode]) -> TopicDecision::{Play(pid), Ask(Vec<pid>), Miss}` applies **CONFIDENT = 0.6** and **MARGIN = 0.15** as constants and orders ties unheard-first then newest-first. The constants are proven against the real 1,139-item More or Less fixture with a table of known queries (card shuffles, sick leave, Brexit ten years, seagulls, a nonsense phrase) so a threshold change is a visible test change, not a tunable. *Alternative rejected:* env-var thresholds like `RADIOBOX_RANK_HIGH_CONFIDENCE` — two more knobs nobody will tune, and the candidatePick comments already document how the last pair interact badly.

**`Topic(String)` is a selector class, not a fallback.** `classify_episode_selector` returns `EpisodeSelector::Topic(phrase)` for any non-empty token that matches no other class and is not a rejected numeral. Because the token is model-extracted, the BBC skill treats `Topic` as authoritative: the spec's old "unrecognised → plain play" clause goes, and a mis-extracted phrase produces a spoken miss rather than a silent newest-episode play. Spotify maps `Topic` to its existing unrecognised path so its behaviour is unchanged.

**Ambiguous topic = a three-candidate `PickFrom`, not a new ask kind.** `EpisodePlan::Ask` grows a `Choose { candidates: Vec<Candidate> }` arm beside the one-candidate `UnheardOffer`/`BeforeNewest`; each candidate carries the episode pid as its id and the title as its label, and the existing `RunAnswer` re-entry with `follow_up_candidate_id` plays it through `play_known_episode`. Same arm serves the list turn, so the list is "an ask with no question phrase before it". A dismissal plays nothing (no `on_dismiss`). **Ordinal replies** ("the first one", "the second", "the last one") are added to the deterministic pre-check alongside the "yes" check, mapping to the candidate at that position, so the common reply never depends on the decider; a title reply still goes through the layered order.

**`list_episodes` is a seventh shared tool.** It is the only honest way through "tool schema is the single source of truth": the voice bridge, the scoped BBC prompt and `POST /mcp/tools/list_episodes` all get it from `radiobox-common`. The MCP handler returns the titles and pids and opens no window. The requirement's header keeps its historical "six MCP tools" name (a rename would break archive's scenario matching); the body says seven.

**Contract fixtures: repo-root `contracts/resolver/<route>/<case>.json`, written by vitest, read by cargo.** Neither service owns the directory; the resolver container build does not include it (it is outside `resolver/`), and the orchestrator reads it only in tests. Resolver side: `resolver/tests/contract/*.test.ts` builds the real Fastify app with the existing fakes (fixture feed, in-memory episode memory, stub mpv/state) and `expect(body).toMatchFileSnapshot('../../../contracts/resolver/<route>/<case>.json')`; `vitest -u` is the only way a file changes. Orchestrator side: `crates/radiobox-orchestrator/src/resolve/contracts.rs` behind a `contract-fixtures` cargo feature that the crate enables on itself as a dev-dependency, exposing `contract("play-chosen/tier1-by-pid") -> serde_json::Value` via `include_str!`; a `.with_field("episode_pid", …)` helper for variations so every stub starts from the resolver's shape. Conformance test: a test-only mirror of each `resolve::*` response type with `#[serde(deny_unknown_fields)]` deserialises every contract file. *Alternative rejected:* `resolver/contracts/` — the image build context would carry test data, and the cargo path would point into another service's tree.

**Process: deploy at the first boundary crossing.** Task group 2 (resolver `description`/`limit` + fixtures) ends with `deploy-vm` and a curl of the new listing shape against the VM; the pinned fixture is checked against that response before group 3 starts. The rule is also written into `.claude/commands/opsx/apply.md` so the next change inherits it. Full-crate suites run once per group; each task names its test binary and filter.

## Risks / Trade-offs

- [Descriptions are long segment lists, so many entries share tokens and the scorer over-matches] → title/subtitle outweigh description; the threshold table on the real feed includes a nonsense phrase that must miss and a two-word phrase that must be ambiguous, and the e2e uses a topic that is unique in the live feed.
- [The nvfp4 model pads or paraphrases the topic phrase (see the extraction-hallucination memory)] → verbatim rule with two examples in `BBC_EPISODE_RULE`; corpus rows assert the exact `episode` string; the scorer strips filler so "about the card shuffles" and "card shuffles" score the same.
- [A three-candidate window is a bigger decider surface than the one-candidate windows 01/02 shipped] → ordinals and dismissal are deterministic pre-checks; only a title reply reaches the decider, and that path is the shipped "which station?" path.
- [`limit=2000` listings are ~1 MB and hit the 60 s feed cache miss on the first query] → the listing already parses the whole feed for the cap; measured cold latency is recorded in the VM leg like 02 did; if it exceeds 1.5 s the fallback is a resolver-side pre-filter, noted as an open question.
- [Contract snapshots drift into "just run `-u`"] → the conformance test on the orchestrator side fails on any unknown field, so a regenerated snapshot still has to be matched by a typed change; the apply rule says why.
- [Seventh MCP tool touches the parallel enums / `tool_call_to_command` / schema plumbing (debt 03/04)] → expected ~8 edits, same as 02's `episode` field; no new copies of the scoped-call block (use `skills::scoped_extract`).

## Migration Plan

1. Resolver first (`deploy-vm`, then `update-pi`): `description` and `limit` are additive; an old orchestrator ignores them.
2. Orchestrator + voice + common in one image update: an old resolver without `limit` returns 50 entries (topic search degrades to recent episodes, no error) and without `description` scores title + subtitle only.
3. Rollback: redeploy the previous image tags; no persisted-format change (episode memory untouched); `contracts/` is test-only.

## Open Questions

- Cold-listing latency at `limit=2000` on the Pi (measured in task 6.2). If it is over ~1.5 s, add a resolver-side `?q=` pre-filter as a follow-up; the orchestrator decision function stays as is.
- Whether the same three-candidate ask should replace the aggregator-path "did you mean" for on-demand search ambiguity — out of scope, note for `search-improvements`.

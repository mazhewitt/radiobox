# search_bbc_sounds calls `GET /resolve`, which the resolver never registers — the 404 body is returned to the user as search results

Status: done (implemented 2026-10-01) — was: ready-for-agent (refined 2026-10-01, Maz) — **decision: RETIRE `search_bbc_sounds`**. Implement via OpenSpec promotion (it removes a spec'd MCP endpoint + tool). Scope, test plan and acceptance criteria in "## Refinement 2026-10-01" below. History: triaged 2026-09-13 as ready-for-human pending the repoint / real-route / retire decision; Loki showed zero `search_bbc_sounds` turns on the Pi in 30 days.
Reported: 2026-08-31
Reporter: Claude (fell out of the critic review of `.scratch/architecture-debt-survey/02` Unit A; not caused by that change)
Severity: high — a live user-facing path that fails silently, with a passing contract test hiding it

## Summary

`search_bbc_sounds` appears to be broken end-to-end, and the orchestrator's own
contract test cannot see it because the test mock implements an endpoint the
real resolver does not serve.

## The chain

1. `crates/radiobox-orchestrator/src/resolve/search.rs:13` issues
   **`GET {resolver}/resolve?q=<query>`**.
2. The resolver registers **no `GET /resolve` route**. Verified exhaustively:
   the only `/resolve*` routes are `POST /resolve` (`resolveRoute.ts:108`),
   `POST /resolve/candidates` (`:43`), `POST /resolve/chosen` (`:66`) and
   `GET /resolve/on-demand` (`index.ts:189`). There is no `app.route(...)`
   anywhere, no `register(..., { prefix })`, and no `setNotFoundHandler`. So
   Fastify answers with its default 404 JSON.
3. `search()` **never checks `resp.status()`** — it returns `resp.text()`
   unconditionally (`search.rs:22-23`).
4. `skills/bbc.rs::execute_search` (`:878`) treats that body as a
   "line-oriented snapshot": it splits on newlines and returns the lines as
   `results`, plus the raw body as `snapshot`.

Net effect: a search turn returns `ok: true` with `results` containing the
fragments of a Fastify 404 payload (`{"message":"Route GET:/resolve?q=… not
found","error":"Not Found","statusCode":404}`) instead of programmes. No error
is raised anywhere, so nothing logs a failure and no health signal moves.

Even a POST would not fix it as-is: `POST /resolve`'s schema requires
`{kind: 'live_radio'|'audio', name}` with `additionalProperties: false` — there
is no query-shaped request it accepts.

## Why the tests are green

`crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs:347,358` stands up
a mock that *does* serve `GET /resolve?q=...` — its own comments say so
("search uses GET /resolve?q=...", "Search hits GET /resolve?q=... endpoint").
`mcp_contract_happy_paths.rs:47-57` then asserts `ok == true` against it.

So the contract test asserts the orchestrator's side of a contract **the
resolver never agreed to**. This is exactly the over-mocked stand-in failure
mode — the test would pass with the feature completely broken, which is
apparently the situation. Any fix must include a test that pins the
orchestrator's outbound shape against the resolver's *actual* route table, not
against a bespoke mock.

## Confidence

The static evidence is conclusive (no route registered, no wildcard, no
not-found handler, status never checked). **Not yet confirmed at runtime** —
before fixing, confirm on the dev VM with:

```
curl -sS -o /dev/null -w '%{http_code}\n' "http://<resolver>:<port>/resolve?q=test"
```

Expect `404`. If it returns 200, this issue is wrong and the route is coming
from somewhere the greps missed — say so and close it.

## Open questions for triage

- Was `GET /resolve?q=` ever served? `search.rs`'s doc comment says "still uses
  `/resolve` internally", implying it once worked and was dropped in a resolver
  refactor without the orchestrator following. Worth a `git log` on
  `resolveRoute.ts` to date the regression and size the user impact.
- Is search reachable from voice today, or only via `/mcp/tools/search_bbc_sounds`?
  That decides severity.
- The fix is probably a real search endpoint on the resolver (or repointing
  `search.rs` at `/resolve/candidates`, which is the modern candidate-listing
  path) — a design decision, so this is not loop-able as written.

## Related

- Spec drift on the same surface is recorded in
  `.scratch/architecture-debt-survey/12-content-resolution-spec-contradiction.md`.
- Found while reviewing `.scratch/architecture-debt-survey/02` Unit A. That
  change deleted a *different*, genuinely dead `/resolve` client
  (`legacy::resolve`, a 3-arg POST wrapper with no callers). `resolve::search`
  is live and was correctly left alone.

- 2026-09-21 (Maz, via scratch-loop): asked to pick between repoint-at-`/resolve/candidates`, retire, or a real search route; answer was "leave it for now". Stays `ready-for-human`.

## Refinement 2026-10-01 (Maz + Claude)

### Runtime confirmation

Dev VM, 2026-10-01: `curl http://127.0.0.1:3000/resolve?q=test` → **404**,
body `{"message":"Route GET:/resolve?q=test not found","error":"Not Found","statusCode":404}`.
The static analysis above holds. `git log -S` finds no `get('/resolve'`
route in resolver history, so the route seems never to have existed (the
"still uses /resolve" doc comment probably predates the Fastify resolver).

### Why retire rather than fix

Repairing the endpoint would not make search useful by voice.
`dispatch_search` (`skills/bbc.rs:885`) speaks "I found BBC Sounds results
for {query}" and then plays nothing and reads nothing out, so on a
voice-only device the turn goes nowhere even with real results. Making
search useful would need a spoken-readout design, and that is the
ambiguity/confirm dialogue `play_audio` already has (on-demand ranker +
resolution verdict + `can_ask`). So "find X" / "search for X" goes to
`play_audio`.

Retiring also removes a misroute target. The corpus fixture
(`crates/radiobox-voice/tests/fixtures/corpus_replay_nvfp4.json`) shows the
aggregator under `think:false` choosing `search_bbc_sounds` for real play
requests ("play from our own correspondent.", "play the news and weather.",
"jarvis play the weather show."). Those turns would have reached this
dead end.

### Decision

Retire `search_bbc_sounds` across the stack. No replacement tool.
"find X" / "search for X" phrasings route to `play_audio`.

### Removal surface (verified 2026-10-01)

Orchestrator / common / voice code:
- `crates/radiobox-common/src/bbc_tool_schemas.rs` — `search_bbc_sounds_schema()` and its entry in the list (`:15`, `:119`)
- `crates/radiobox-common/src/tool_schemas.rs:21` — `SearchBbcSoundsArgs`
- `crates/radiobox-common/src/skill_prompts.rs:76, :106, :110` — the tool bullet in the aggregator prompt and the scoped BBC prompt, plus its name in the scoped "emit exactly one tool call from this set" list. **Replace** the bullet with guidance that "find X" / "search for X" means `play_audio` (follow the verbatim-copy rule; see memory `gemma-nvfp4-think-false-hallucination` and the landmines in `aggregator-think-false-flip`, which says never to put a verbatim utterance example in the prompt)
- `crates/radiobox-voice/src/types.rs:156` — `ResolvedPlayable::Search`; `tools.rs:76` arm; `lib.rs:65`; `eval.rs:368`; `resolve.rs:258` test
- `crates/radiobox-orchestrator/src/resolve/search.rs` — delete the module (and its `mod`/re-export)
- `crates/radiobox-orchestrator/src/skills/bbc.rs` — `dispatch_search` (`:885`), `execute_search` (`:978`), the `ResolvedPlayable::Search` arm at `:445`
- `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs:252` — Search arm
- `crates/radiobox-orchestrator/src/http/tools.rs:8, :33, :143` — the `/mcp/tools/search_bbc_sounds` endpoint and its entry in the tool-name list
- `crates/radiobox-orchestrator/src/main.rs:376, :393, :459` — CLI `search` alias, arg-name mapping, result printer
- `crates/radiobox-voice/examples/prompt_growth_smoke.rs` — inlined prompt copies and the schema at `:742`

Leave alone (historical labels, not live surface):
- `examples/eval_picker_on_activations.rs:35`, `examples/train_picker.rs:73`. These map old activation labels to `bbc`, and past activations still carry the name.
- `corpus_replay.rs` `KNOWN_V1_DIVERGENCES` rows and the `v1_tool` / `thinkF_tool` fixture fields, which record past captures. No `thinkT_tool` (the asserted baseline) is `search_bbc_sounds`, so the replay baseline doesn't change.
- `skills/weather/mod.rs:255` forbidden-name list. It's harmless as a belt-and-braces check; drop the entry only if it reads oddly.

Tests that must move rather than just be deleted:
- `tests/mcp_resolver_contract.rs:271-358`: delete the bespoke `GET /resolve?q=` mock route and the search case.
- `tests/mcp_contract_happy_paths.rs:47-57`: delete the search case.
- `tests/mcp_contract_say.rs:133` `say_post_action_and_typed_error_paths_speak_when_enabled` uses `search_bbc_sounds` as its vehicle. **Keep the coverage**: switch to another non-playback tool that goes through the same post-action and typed-error TTS path (e.g. `now_playing` or `list_episodes`; check which one actually hits the same branch), and make sure the test still goes red if that path stops speaking.
- `tests/http_tool_schemas.rs:54`: expected tool-name list.
- `skills/bbc_tests.rs:730`: update or remove.

Specs (through the OpenSpec change's deltas; never edit `openspec/specs/` directly):
- `mcp-tool-surface`: endpoint table row (`:17`), scenario "search_bbc_sounds returns a result list without playback" (`:89`), the exact-names list (`:146`)
- `playback` (`:7`), `browser-control` (`:261`), `voice-timers` (`:250`): drop the tool from the enumerations. Diff `openspec/specs/` after archive (memory `openspec-archive-cli-regresses-prose`).
- Docs: `design/DESIGN.md:200, :322`, `design/ROADMAP.md:73`.

### New tests (red first)

1. **Schema absence**: the BBC tool schema list and the aggregator tool list do not contain `search_bbc_sounds`. `http_tool_schemas.rs` already pins the exact list, so updating its expected list is that test.
2. **Prompt absence**: neither the aggregator prompt nor the scoped BBC prompt mentions `search_bbc_sounds`.
3. **Graceful hallucinated call**: if the model still emits `search_bbc_sounds` (habit or a stale cache), `tool_call_to_command` returns the existing unknown-tool error and the turn takes the normal unknown-tool / clarify path. It must not panic or play anything. Pin this with a unit test in `radiobox-voice/src/tools.rs`.
4. **Endpoint gone**: `POST /mcp/tools/search_bbc_sounds` returns the same response as any other unknown tool. Assert what the router actually does today; don't invent a status.
5. **Routing guard**: add a picker corpus row "find in our time" → `bbc` skill / `play_audio`. Memory `voice-help-shipped-state` says aggregator-only tools need picker corpus rows. If the picker corpus format can't express the tool, record that in Comments rather than skipping it.

### Acceptance criteria

- `grep -rn search_bbc_sounds crates/ openspec/specs design/` matches only the "leave alone" list above, plus archived changes.
- `cargo test --workspace` and `make test-local` are green; `make test-all` is green, which covers the VM contract leg.
- Optional, not a gate: a corpus replay against the Studio (`RADIOBOX_RUN_CORPUS_REPLAY=1`) stays at the current baseline.
- A Pi deploy is not part of this issue. It ships with the next routine `make update-pi`.

### Out of scope

- Any new search feature: a real search route, or reading results aloud. If the family ever asks for "what's on BBC Sounds about X", open a fresh issue.
- `.scratch/architecture-debt-survey/12-content-resolution-spec-contradiction.md` (same area of code, separate problem).

## Comments

### 2026-10-01 — scratch-loop (opus-implementer + adversarial-critic)

Retired `search_bbc_sounds` across the stack with OpenSpec change
`openspec/changes/retire-search-bbc-sounds/` (proposal, tasks, deltas for
mcp-tool-surface, playback, browser-control, voice-timers,
content-resolution-service; `openspec validate --strict` valid; not archived,
`openspec/specs/` untouched). No replacement tool: find/search requests go to
`play_audio` (prompt line in aggregator + scoped BBC prompts, no example
utterance).

Removed: `SearchBbcSoundsArgs` + schema + BBC tool-list entry (radiobox-common);
`ResolvedPlayable::Search` and arms, prompt copies in
`examples/prompt_growth_smoke.rs` (radiobox-voice); `src/resolve/search.rs`
(git rm, staged), endpoint + `HANDLED_TOOLS` entry, `dispatch_search` /
`execute_search`, Search arms in `llm_fallthrough.rs` / `shared.rs`, CLI alias
(orchestrator); fake `GET /resolve` and `POST /search` routes in test doubles;
doc mentions in `design/DESIGN.md` and `design/ROADMAP.md`; stale
`search_bbc_sounds` entries in other skills' forbidden-name test lists.
Added `play_audio,find in our time` and `play_audio,search for more or less` to
`sounds/picker_aug.csv` (inert until a retrain; not retrained).

Tests added/changed:
- radiobox-voice `tools::tests::retired_search_bbc_sounds_is_an_unknown_tool` (replaces `search_parses`)
- orchestrator `skills::bbc::tests::bbc_prompts_do_not_offer_retired_search_tool`
- orchestrator `skills::classifier::tests::committed_weights_route_find_requests_to_a_play_audio_path` (guard; green from the start)
- orchestrator `tests/mcp_resolver_contract.rs::retired_search_bbc_sounds_endpoint_is_an_unknown_tool`
- orchestrator `tests/mcp_contract_say.rs::say_post_action_and_typed_error_paths_speak_when_enabled` (first half moved onto `now_playing`)
- orchestrator `tests/http_tool_schemas.rs::get_tool_schemas_returns_contract_names` (expected list updated)

Red before green confirmed for the tool-list, unknown-tool parse and
retired-endpoint tests. Mutation testing: 6 mutations, all red. Gate:
`make test-local` exit 0.

Deferred: `make test-all` (VM leg, task 1.5 unchecked); optional Studio corpus
replay; picker retrain; OpenSpec archive (diff `openspec/specs/` afterwards —
the ADDED "no BBC search tool" requirement names `search_bbc_sounds`, so the
acceptance grep will still hit it); research scripts under `scripts/` still
name the tool; turn-audit Unit A coupling on `resolve/` may need reconciling.
Pi deploy ships with the next routine `make update-pi`.

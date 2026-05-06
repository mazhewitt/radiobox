## Context

The voice→tool→resolver pipeline currently splits on-demand playback across two tools that share an intent ("play this thing") but differ on latency tier. `play_podcast` hits Tier 1 (RSS, no VPN, ~hundreds of ms) and is gated by an in-resolver TS catalog of ~8 curated brands; `play_programme` hits Tier 3 (Chromium ARIA search inside the `bbc` netns, multi-second, VPN-dependent) and works for anything findable on BBC Sounds. The voice LLM (`gemma4:e4b`, audio mode, called from `crates/radiobox-voice`) is asked to pick which tool to call.

Two failure modes are well-documented (see `CATALOG_SLICES.md` Slice 3):

1. **Over-matching the curated catalog.** "Play the food chain" → LLM picks `play_podcast(name="the food chain")` → Ollama tool-call layer auto-corrects to `name="the food programme"` (a curated brand) → resolver returns `b006qnx3` confidently → wrong show plays. The Slice 2 ranker never sees the candidate set because Tier 1 was a single-result lookup.
2. **`selectionunavailable` on brand pages with RSS.** "Play the BBC programme called the kitchen cabinet" forces `play_programme` → resolver navigates `/sounds/brand/<id>` for a VPID → MediaSelector returns `selectionunavailable` (auth required) → playback fails. The same brand has a public RSS feed (`b01klvhq.rss`) the dual-tool design never gives Tier 3 a chance to consult.

The catalog also acts as a hard 404 gate: `resolveRoute.ts::resolvePodcast` returns 404 on TS-catalog miss before browser search runs.

This design unifies the on-demand intent into a single `play_audio` tool and replaces the dual-resolver paths with a merged Tier 1 + Tier 3 candidate path that feeds the existing on-demand ranker (Slice 2).

Constraints inherited from earlier slices and the platform:
- Ranking lives in the orchestrator (root netns); the resolver MUST NOT call Ollama.
- Browser/Tier 3 paths are bound to the `bbc` netns inside Gluetun; Tier 1 RSS is reachable from anywhere.
- Pre-production: no deployed consumers of `play_podcast`/`play_programme`; cut cleanly, no compatibility shims.

## Goals / Non-Goals

**Goals:**
- One on-demand tool surfaced to the LLM (`play_audio`) — no per-request decision about which catalog the request lives in.
- Curated-catalog short-circuit preserved: queries that map deterministically to a known PID still play via Tier 1 alone, with no Chromium round-trip and no VPN dependency for the resolver leg.
- For ambiguous or non-catalog queries, the merged candidate set (Tier 1 hits ∪ Tier 3 hits, deduped by `programme_id`) flows into the existing Slice 2 ranker — no new ranking strategy.
- The chosen candidate's tier is the playback tier. No post-hoc Tier 1 fallback after the ranker has chosen.
- "play the kitchen cabinet" plays end-to-end via Tier 1 RSS (it has a feed) without manual ceremony.
- Curated-catalog short-circuit usage is observable, so the future "retire the catalog" thread has data.

**Non-Goals:**
- Retiring the curated catalog. The catalog stays; this change only demotes it from gate to optimisation.
- Replacing the on-demand ranker. Slice 2 stays; this change feeds it a richer candidate list.
- Touching live-radio resolution (`play_live_radio`), `playback_control`, `now_playing`, or `search_bbc_sounds`. Tool count drops from 6 to 5 only because two on-demand tools become one.
- Migrating off `gemma4:e4b` audio mode (Slice 4 territory).
- Adding a Tier 1 RSS path for live radio or for arbitrary brand discovery beyond what BBC publishes today.

## Decisions

### Decision 1: Single `play_audio(name, heard_text)` tool, not a typed-discriminator parameter

Replace the two tools with one named `play_audio`. Schema mirrors the existing `play_podcast` shape minus the type bias in the description.

```
POST /mcp/tools/play_audio   { "name": string, "heard_text": string }
```

**Alternatives considered:**
- `play_audio(name, kind?: "podcast"|"programme")` — leaves the kind field nullable so the LLM can hint. Rejected: re-introduces the failure mode the change is supposed to remove. The model will set the field, get it wrong, and bias resolution.
- Keep two tools but add a router behind them. Rejected: doesn't fix the LLM's wrong-tool tendency, just hides it.

**Why this:** the LLM has one decision (is this a play-something request? what's the name?) and zero choice about content tier. Tier selection becomes a pure resolver concern with full information.

### Decision 2: Merged Tier 1 + Tier 3 candidate path with short-circuit on a deterministic-clear Tier 1 hit

The resolver's on-demand entrypoint runs Tier 1 (curated-catalog PID lookup → RSS metadata) and Tier 3 (ARIA search) in parallel. Behaviour by Tier 1 outcome:

- **Deterministic-clear Tier 1 hit** (single curated catalog match with score above the existing `HIGH_CONFIDENCE` clear-win threshold and `MARGIN` lead, applied against the heard query — same thresholds the orchestrator's ranker uses): cancel/ignore the Tier 3 leg, return a single-candidate list, orchestrator's ranker picks it via the existing `deterministic_clear` path. Logs `catalog_short_circuit: true`.
- **Otherwise**: wait for both, merge by `programme_id`, dedupe (Tier 1 wins on ties), return the merged list. Logs `catalog_short_circuit: false` with `tier1_count`, `tier3_count`, `merged_count`.

Each candidate carries a `source: "tier1" | "tier3"` annotation server-side. This annotation is *not* serialised into the ranker prompt — titles are titles — but it is preserved on the chosen candidate.

**Alternatives considered:**
- Always-merge (no short-circuit). Rejected: imposes a Chromium round-trip and a VPN requirement on every "play in our time"-style query that today completes in Tier 1. Latency and cost regression for the most common case.
- Tier-1-first, Tier-3-on-miss (today's `play_podcast` shape). Rejected: this is the catalog-as-gate model the change is meant to dismantle. It re-introduces the "the food chain → the food programme" failure: a confident Tier 1 single result wins before Tier 3 even runs, and the ranker doesn't get to see Tier 3's better candidate.
- Tier-3-first, Tier-1-on-miss. Rejected: penalises the curated fast-path; reverses the Phase 2 latency story.

**Why this:** preserves the curated short-circuit for genuine catalog hits while letting the merged candidate set deflect catalog over-matches into the ranker.

### Decision 3: Carry tier through to playback; no post-hoc Tier 1 fallback after candidate choice

Once the orchestrator's ranker picks a candidate, the resolver plays it via the carried tier. A Tier 1 candidate plays from RSS; a Tier 3 candidate goes to VPID extraction + MediaSelector. There is no second-chance Tier 1 lookup after a Tier 3 candidate fails MediaSelector.

The `selectionunavailable` failure mode is solved at *candidate-merge* time: if a brand has a public RSS feed, the merged-by-PID dedupe step makes the Tier 1 candidate the surviving entry, so the ranker (and playback) sees Tier 1.

**Alternatives considered:**
- Try MediaSelector, catch `selectionunavailable`, re-attempt via Tier 1 RSS. Rejected: relies on MediaSelector's error taxonomy, adds latency on the failure path, and silently smudges the tier annotation. Solving it at the candidate layer is cleaner and verifiable.

### Decision 4: Ranker prompt and orchestrator ranker are unchanged

The orchestrator continues to drive ranking (`crates/radiobox-orchestrator`, root netns). The candidate list shape it consumes is unchanged. The merged path's output is `Candidate[]` of the existing `{ programme_id, title, href }` shape. Tier annotation is server-side metadata only.

**Why:** ranker correctness and the boundary that keeps Ollama out of the `bbc` netns are both load-bearing and validated. This change should be invisible to them.

### Decision 5: `resolver/src/catalog.ts` becomes pure optimisation; drop PID self-mapping

`resolvePodcast` no longer 404s on catalog miss — that path goes away as a public surface. The catalog is consumed only by the merged path's Tier 1 leg as a name→PID hint. The `b006qykl: 'b006qykl'` self-mapping entries (which existed to make a canonical-ID input survive the lookup) are removed; canonical IDs (`/^b[0-9a-z]{7}$/`) are detected by regex when needed.

**Alternatives considered:**
- Keep the catalog as a name→PID dict, add a parallel `regex` branch in the lookup. Rejected: the regex check is one line at the call site and doesn't need a catalog entry; self-mappings are dead weight that obscures what the catalog is for.

### Decision 6: Resolver request shape — `kind: "audio"` (single unified shape)

The resolver's `POST /resolve` gains `kind: "audio"`. The existing `kind: "podcast"` and `kind: "on_demand"` paths are removed in the same change. The orchestrator only ever posts `kind: "live_radio"` or `kind: "audio"` after this slice.

**Alternatives considered:**
- Reuse `kind: "on_demand"` as the unified shape (avoid renaming). Rejected: "on-demand" is BBC platform jargon for "not live"; "audio" matches the tool name and reads correctly when the candidate ends up being a podcast episode.

### Decision 7: Logging schema for catalog short-circuit observability

Resolver logs (one line per `/resolve` of `kind: "audio"`):

```
{ rank_path_pre: "catalog_short_circuit"|"merged",
  tier1_count: int, tier3_count: int, merged_count: int,
  short_circuited_tier3: bool }
```

This is the data input for the future "retire the catalog" thread — gives a real measurement of how often the catalog's fast path actually saves a Tier 3 round-trip vs. how often the merged path handles the request anyway.

## Risks / Trade-offs

- **[Risk] Cancelling an in-flight Tier 3 leg on Tier 1 short-circuit could leak browser state.** → Mitigation: Tier 3 in `resolveRoute.ts` already runs each search in a fresh Playwright context; on short-circuit, fire-and-forget the in-flight search and let the context's existing teardown handle cleanup. Don't block the response on Tier 3 cancellation.
- **[Risk] Merged path doubles VPN/Tier 3 traffic for catalog hits that *aren't* deterministic-clear.** A near-miss curated query (e.g. "play more or less" matching both "More or Less" and an episode title) loses the short-circuit and pays for a Tier 3 search every time. → Mitigation: the existing `HIGH_CONFIDENCE`/`MARGIN` thresholds are tuned for this; if measurement shows a regression, raise the catalog short-circuit threshold (it can be more aggressive than the cross-tier ranker because the catalog has hand-curated names).
- **[Risk] Tier 1 candidate "wins" a tie on `programme_id` even when the curated catalog name is wrong.** Today's catalog has known correct names, but a future addition could ship a typo. → Mitigation: the dedupe is by PID, not name. If Tier 3's title for the same PID differs from the catalog's, log a warning so catalog drift is visible. Don't let it block the change.
- **[Risk] LLM still emits the old tool name from prompt-cache or training drift.** → Mitigation: pre-production, no shims; the orchestrator returns a typed `validation` error for unknown tool names. Voice eval corpus runs the ambiguous queries on every CI run.
- **[Risk] Catalog short-circuit hides the eval-corpus cases for ambiguous-name queries.** If "play the kitchen cabinet" gets a deterministic-clear catalog hit one day (because someone adds it to the curated list), it stops exercising the merged path. → Mitigation: the eval corpus covers *both* short-circuit and merged outcomes — explicitly assert which `rank_path_pre` each case takes, so adding a brand to the catalog flips the assertion deliberately, not silently.
- **[Trade-off] Tool count drops from 6 → 5.** Schema-parity test, MCP envelope contract tests, and `GET /mcp/tools` golden assertions all change. Cheap (pre-production) but unavoidable.
- **[Trade-off] One additional code path in the resolver (the merge/short-circuit logic) for a payoff that's mostly about removing failure modes, not adding capability.** Acceptable: the alternative is two paths that disagree about what the catalog is for.

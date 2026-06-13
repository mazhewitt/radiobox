## Context

Phase 2, content resolution, Tier 1 + Tier 3 on-demand audio. A live WhatsApp request on the Pi — `play Ten Years After Brexit 1. The Economy` — was refused (❌) even though the correct episode was in the candidate list. Two services are involved:

- **Resolver** (TypeScript, Playwright, runs in the `bbc` netns on the VM/Pi): `resolver/src/resolver/vpidExtraction.ts` turns a BBC Sounds search-results ARIA snapshot into `[{ programme_id, title, href }]`.
- **Orchestrator** (Rust, root netns): `crates/radiobox-orchestrator/src/ranking.rs` `select()` scores those candidates by token overlap and decides deterministic-pick / LLM-rank / refuse. `on_demand.rs` drives it and calls Ollama (`gemma4:e4b-nvfp4`).

Root cause is now confirmed by a read-only aria-snapshot spike against the live Pi browser. For the episode link `/sounds/play/m002xjkx`, the search result is:

```
- link "Politically, Ten Years After Brexit, 1. The Economy, Alex Forsyth and guests discuss…, release date: 08 Jun 2026, duration: 14 mins":
    - /url: /sounds/play/m002xjkx
    - text: Politically
    - paragraph: Ten Years After Brexit     ← season / sub-series
    - paragraph: 1. The Economy             ← episode title
    - paragraph: Alex Forsyth and guests discuss…   ← description
    - paragraph: 08 Jun 2026 , 14 mins       ← date · duration
```

`parseSearchCandidates` keeps only `title.split(',')[0]` → **"Politically"** (the brand). The episode-distinguishing text is present both in the link's accessible name (later comma segments) and as discrete child `paragraph` nodes — but it is discarded. Downstream, `ranking.rs::select()` (constants `high_confidence=0.9`, `min_plausible=0.4`, `margin=0.3`) scores the heard query against title "Politically" → `0.0`, and the gate at `ranking.rs:122` (`top_score < min_plausible → LowConfidence`) returns refusal **before** the `LlmNeeded` branch. gemma — which the spec already provisions for ambiguous queries — is never consulted.

## Goals / Non-Goals

**Goals**
- Tier-3 search candidates carry an **episode-aware title** (brand + season + episode), so episode-specific queries have meaningful tokens to match.
- The LLM ranker (gemma) is **reachable for any non-trivial candidate set** lacking a deterministic clear winner — the deterministic token-overlap score must not gate it out.
- Preserve genuine refusal: an empty candidate list, or gemma returning "none", still refuses cleanly (no false plays).

**Non-Goals**
- No change to VPID extraction or playback — a chosen `/sounds/play/<id>` candidate already resolves and plays the exact episode.
- No change to the brand-only `play <brand>` path (catalog short-circuit / latest-episode) or Tier-1 RSS.
- Not building a structured multi-field candidate (subtitle/description/date as separate fields). Title stays a single field; richer fields are a possible future refinement, not this change.
- Out of scope: Spotify token revocation, voice/wakeword routing.

## Decisions

### D1 — Episode title from child `paragraph` nodes, not comma-splitting (resolver)

Extend the block-form parse in `parseSearchCandidates` to read the link's child `text`/`paragraph` nodes and compose an episode-aware `title` for `/sounds/play/` (and `/sounds/series/`) candidates. Brand (`/sounds/brand/`) candidates keep brand-only titles.

- **Why not fix the comma-split** (keep more segments of the accessible name)? Descriptions themselves contain commas (`"…release date: 08 Jun 2026, duration: 14 mins"`), so comma position is not a reliable title boundary. The child `paragraph` nodes are already structurally separated by BBC.
- **Composition rule:** `brand (text node) + the episode-distinguishing paragraph(s)`, excluding the trailing **description** and **date·duration** paragraphs. The date·duration paragraph is regex-detectable (`\d{1,2} \w{3} \d{4}.*min`); the description is the long free-text sentence. Example result: `"Politically — Ten Years After Brexit — 1. The Economy"`.
- **Alternative considered — include everything (incl. description) in the title:** more tokens can help overlap, but risks false matches and noisy LLM prompts. Rejected for the title; the description could instead be surfaced to the LLM later (future refinement).
- The exact paragraph-selection heuristic (how many leading paragraphs are "title" vs "description") is a small implementation detail; see Open Questions. Worst case, including one extra paragraph only adds context — it does not regress the brand-only baseline.

### D2 — `LowConfidence` only on an empty list; otherwise gemma arbitrates (orchestrator)

Change `ranking.rs::select()` so the `min_plausible` floor no longer short-circuits to `LowConfidence` when candidates exist:

- `candidates.is_empty()` → `LowConfidence` (unchanged — nothing to choose from).
- A single runaway winner (`top_score ≥ high_confidence` and `margin`) → `DeterministicClear` (unchanged — fast-path, no LLM).
- Otherwise → `LlmNeeded(<indices>)`. When at least one candidate clears `min_plausible`, send that plausible subset (today's behaviour). **When none clears it, send the full candidate list** rather than refusing.
- gemma's `{ "index": null }` / malformed / out-of-range response still maps to `unknown_entity` (the `llm_none` / `llm_invalid` paths) — genuine non-matches still refuse.

`min_plausible` is thereby demoted from a *hard gate* to a *plausible-subset filter + deterministic fast-path signal*. It still trims obvious junk from the LLM prompt when a good match exists; it can no longer starve the LLM of a list.

- **Alternative — lower/zero the default `min_plausible`:** Setting `RADIOBOX_RANK_MIN_PLAUSIBLE=0` already makes the gate unreachable (scores are ≥ 0) and sends all candidates to the LLM — so it is a valid **zero-code stopgap / rollback lever**. Rejected as the *permanent* fix because it overloads one knob for two roles (gate vs subset filter) and silently makes the plausible-subset trim a no-op. D2 keeps the roles separate and explicit.
- **Why this is safe with D1:** once titles are episode-aware, this exact query clears `min_plausible` on its own (likely `DeterministicClear`/plausible-subset). D2 is defense-in-depth for imperfect/sparse titles, not the sole fix.

## Risks / Trade-offs

- **More LLM calls** → every ambiguous multi-candidate on-demand query now reaches gemma, including hopeless ones that previously refused instantly. *Mitigation:* candidate sets are tiny (≈2–6); a single constrained ranking call; the `index:null` path still refuses. Latency rises only on queries that previously *failed*, which is an acceptable trade.
- **Title composition over-/under-captures** (grabs description, or misses a title paragraph) → noisy or weak match. *Mitigation:* exclude the regex-detectable date·duration paragraph; extra context only helps the LLM; cover with resolver unit tests over real snapshot fixtures (incl. the `m002xjkx` shape).
- **BBC search DOM drift** (paragraph structure changes) → extraction regresses. *Mitigation:* keep the brand-only path as a fallback when no paragraphs are found; the existing `searchCandidates` already falls back to a `main` snapshot. Note: the spike showed `[data-testid="search-results"]`/`[role=list]` did **not** match (count 0) and parsing fell back to `main` — the fix must work on the `main`-region snapshot shape shown above.
- **False positives from gemma** on a full junk list → wrong episode plays. *Mitigation:* the prompt already forbids tier leakage and asks for `index|null`; reinforce "choose null if no candidate genuinely matches the request" in the prompt.

## Migration Plan

1. Resolver TS change + unit tests → rebuild `radiobox-resolver` image.
2. Orchestrator Rust change + ranking tests → rebuild `radiobox-orchestrator`.
3. `make test-local`, then `make test-all` (local + UTM) per project policy. Value/logic change to existing units — `update.yml` re-applies; **no** from-scratch deployment needed.
4. Deploy via `make update-pi`; verify with `make verify-pi`.
5. **Rollback:** revert the two commits and redeploy. Immediate field lever without a build: `RADIOBOX_RANK_MIN_PLAUSIBLE=0` reproduces the gate-removal half of the fix on the orchestrator.
6. **Validation:** replay `play Ten Years After Brexit 1. The Economy` via WhatsApp; expect ▶️ and `m002xjkx` playing; check the orchestrator log shows `rank_path: "deterministic_clear"` or `"llm_ranked"` (not `"low_confidence"`).

## Open Questions

- **Paragraph selection heuristic:** take exactly the leading non-date paragraphs as title, or `brand + first two paragraphs`? Resolve against a few real fixtures (single-episode programmes with no season vs season+numbered episodes). Leaning: include all paragraphs except the description and the date·duration line.
- **Should the description be passed to gemma** (as separate context) to improve disambiguation among same-season episodes (e.g. "The Economy" vs "The Union")? Out of scope for this change but worth noting — it would need a Candidate shape change.
- **Prompt wording** for the broadened LLM-rank path — confirm the existing prompt's "return null if nothing matches" instruction is strong enough now that fully-implausible lists can reach it.

## Why

`.scratch/bbc-search-endpoint-missing/01`: `search_bbc_sounds` called `GET {resolver}/resolve?q=`, a route the resolver never served. The orchestrator did not check the status, so every search returned `ok: true` with the fragments of Fastify's 404 body as "results" (confirmed on the dev VM 2026-10-01). A real endpoint would not help a voice-only device either: the tool spoke "I found BBC Sounds results" and then played and read out nothing. The `think:false` aggregator also picked it for real play requests, which sent them to this dead end. `play_audio` already handles ambiguity (on-demand ranker, play / ask / refuse verdict), so it takes find and search requests.

## What Changes

- **BREAKING** Retire `search_bbc_sounds` across the stack: the MCP endpoint `POST /mcp/tools/search_bbc_sounds`, its schema in the BBC tool list and the aggregator, its prompt bullets, `ResolvedPlayable::Search`, the voice dispatch arms and `resolve::search`. No replacement tool.
- The BBC scoped prompt and the aggregator prompt say that a find or search request for a programme is `play_audio`. They do not quote a verbatim utterance.
- The retired endpoint answers as an unknown MCP tool, and a stale model call to the tool takes the ordinary unknown-tool path.
- The orchestrator no longer has any production caller of the resolver's `/resolve`.

## Impact

- Specs: `mcp-tool-surface`, `playback`, `browser-control`, `voice-timers` and `content-resolution-service`.
- Code: `radiobox-common` (schemas, prompts), `radiobox-voice` (types, tool parsing, eval, prompt_growth_smoke example) and `radiobox-orchestrator` (`http/tools.rs`, `main.rs`, `skills/{bbc,llm_fallthrough,shared}.rs`, `resolve/search.rs` deleted), plus test doubles that served the phantom `GET /resolve` and `POST /search` routes. Docs: `design/DESIGN.md` and `design/ROADMAP.md`.
- No resolver change and no `contracts/resolver/` change. The resolver never served the route. No Pi deploy is needed; it ships with the next routine update.

## 1. Retire search_bbc_sounds

- [x] 1.1 Red tests: GET /mcp/tools list, BBC + aggregator prompt absence and find/search guidance, unknown-tool parse, retired endpoint answers as unknown tool
- [x] 1.2 Remove schema, args type, prompt bullets (replaced with play_audio guidance), `ResolvedPlayable::Search`, dispatch arms, `resolve::search`, MCP endpoint and CLI mapping
- [x] 1.3 Move `mcp_contract_say` post-action coverage onto `now_playing`; delete the phantom `GET /resolve` / `POST /search` test-double routes
- [x] 1.4 Update `design/DESIGN.md` and `design/ROADMAP.md`
- [x] 1.5 `make test-all` (VM leg) — green 2026-10-03 (scratch-loop final gate, deploy-vm + test-all on main incl. this change); optional Studio corpus replay not run

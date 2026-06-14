# Radiobox

Voice-controlled BBC audio player. See design/DESIGN.md for full architecture.

## Tech stack

- **Rust** (axum, reqwest, tokio) — orchestrator on Linux VM (Mac Studio)
- **Node/TypeScript** (Playwright, Fastify) — unified resolver (T1/T2/T3) on Linux VM
- **Python** (OpenWakeWord) — wake word detection on Raspberry Pi

## Repository layout

- `crates/` — Rust workspace: orchestrator, voice, common
- `resolver/` — unified resolver service (deploys to VM via Podman)
- `satellite/` — Python wake word + audio bridge (deploys to Pi)
- `openspec/specs/` — centralised specs describing system capabilities
- `deploy/` — provisioning and deployment scripts per target

## Conventions

- Specs describe user-facing capabilities, not implementation components
- Rust crates are split by dependency tree for incremental build speed
- Browser automation uses the accessibility tree (ARIA roles), never CSS selectors
- Content access prefers the simplest tier that works (RSS > API > browser)
- Development is done on main unless explicity directed

## Development environment

- Development happens on a MacBook laptop
- The VM (radiobox-vm) runs on the laptop under VMware Fusion with NAT networking — with dev ASR and Ollama on laptop
- Prod is RadioBox Pi with ASR and ollama on Mac Studio

## Testing

`make test-local` for offline iteration, then `make test-all` (= local + Fusion VM) before calling a change done.

`make test-from-scratch-deployment` only for structural bootstrap changes to `update.yml` (= `deploy-vm` + `test-all`); never re-runs `bootstrap*` / role provisioning (packages, users, udev/ALSA, modules, perms) or adding/removing/renaming a Quadlet `.container`/`.network`/`.volume`. Skip it for value-only `group_vars`/`host_vars` and existing-unit/`.env.j2` tweaks — `update.yml` re-applies those every deploy.

## Bug Fixes

When you see an issue or bug, fix it with TDD: find the right test surface, locate an existing test or write a failing test that reproduces the problem, then make that test pass.

## Agent skills

### Issue tracker

Two-tier: informal incoming work (bug reports, half-formed ideas) lives as local markdown under `.scratch/<feature>/`; promoted work becomes an OpenSpec change under `openspec/changes/<name>/`. See `docs/agents/issue-tracker.md`.

### Triage labels

Canonical defaults (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`) recorded as a `Status:` line in each `.scratch/` issue file. See `docs/agents/triage-labels.md`.

### Domain docs

Multi-context. `CONTEXT-MAP.md` at the root explains the relationship between `design/DESIGN.md` (architecture), `CONTEXT.md` (lazy cross-cutting glossary), and `openspec/specs/` (capability-specific terms). See `docs/agents/domain.md`.

## graphify

This project has a knowledge graph at graphify-out/ with god nodes, community structure, and cross-file relationships.

Rules:
- For codebase questions, first run `graphify query "<question>"` when graphify-out/graph.json exists. Use `graphify path "<A>" "<B>"` for relationships and `graphify explain "<concept>"` for focused concepts. These return a scoped subgraph, usually much smaller than GRAPH_REPORT.md or raw grep output.
- If graphify-out/wiki/index.md exists, use it for broad navigation instead of raw source browsing.
- Read graphify-out/GRAPH_REPORT.md only for broad architecture review or when query/path/explain do not surface enough context.
- After modifying code, run `graphify update .` to keep the graph current (AST-only, no API cost).

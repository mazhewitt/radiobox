# Context Map

Radiobox is a polyglot system with three sub-systems and an existing OpenSpec spec set. Domain knowledge is split across several files; this map tells skills (and humans) where to look for what.

## Where each kind of knowledge lives

| Looking for… | Read… |
| --- | --- |
| Overall architecture, component boundaries, data flows | `design/DESIGN.md` |
| Current phase / slice status / roadmap | `design/ROADMAP.md` |
| Request and event sequences | `design/sequence-diagrams.md` |
| Capability-specific terminology and behaviour | `openspec/specs/<capability>/spec.md` |
| Cross-cutting vocabulary (terms that don't belong to one capability) | `CONTEXT.md` *(lazy — created on first use)* |
| In-flight or recently archived changes | `openspec/changes/`, `openspec/changes/archive/` |
| Architectural decisions | `docs/adr/` *(from ADR 0001, 2026-09; earlier decisions live in commit messages and change directories)* |

## Sub-systems

| Sub-system | Path | Language | Deploys to |
| --- | --- | --- | --- |
| Orchestrator + voice | `crates/` | Rust | Pi (prod) / Fusion VM (dev) |
| Resolver (T1/T2/T3) | `resolver/` | Node/TypeScript | Pi / Fusion VM via Podman |
| Wake word + audio bridge | `satellite/` | Python | Pi / Fusion VM via Podman |

A sub-system MAY grow its own `CONTEXT.md` (e.g. `crates/CONTEXT.md`) when local vocabulary diverges enough to warrant it. Read that first, then fall back to root `CONTEXT.md`, then `design/DESIGN.md`.

## Drawing the line between CONTEXT.md and openspec/specs/

- `openspec/specs/<capability>/spec.md` — terms that are defined by how a single capability behaves (Given/When/Then form). The spec *is* the definition.
- `CONTEXT.md` — terms used across multiple capabilities or at the system level: "Tier 1/2/3", "satellite", "wake-word loop", "ReSpeaker", "Fusion dev VM", etc. Add a term here when you find yourself wanting to link to a single definition from multiple specs.

If a term lives in both, the spec wins for capability-internal meaning; `CONTEXT.md` summarises and links.

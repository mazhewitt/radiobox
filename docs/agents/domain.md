# Domain Docs

How the engineering skills should consume Radiobox's domain documentation when exploring or modifying the codebase.

## Before exploring, read these (in priority order)

1. **`CONTEXT-MAP.md`** at the repo root — explains how the domain knowledge is split across files.
2. **`CONTEXT.md`** at the repo root, if it exists — cross-cutting vocabulary that applies across multiple capabilities.
3. **Per-sub-system `CONTEXT.md`**, e.g. `crates/CONTEXT.md`, if it exists — terms specific to that sub-system.
4. **`openspec/specs/<capability>/spec.md`** — the canonical source for capability-specific behaviour and terminology. Read the specs relevant to the area you're working in.
5. **`design/DESIGN.md`** — overall architecture, component boundaries, deployment model. Read the sections relevant to the area you're working in.
6. **`docs/adr/`** — ADRs that touch the area you're about to work in. Currently empty for Radiobox; decisions still live in commit messages and in `openspec/changes/archive/`.

If any of these files don't exist, **proceed silently**. Don't flag their absence; don't suggest creating them upfront. The producer skills (`/grill-with-docs`, `openspec-new-change`) create them lazily when terms or decisions actually get resolved.

## File structure (multi-context)

```
/
├── CONTEXT-MAP.md                       ← explains the split
├── CONTEXT.md                           ← lazy, cross-cutting glossary
├── design/
│   ├── DESIGN.md                        ← system architecture
│   ├── ROADMAP.md
│   └── sequence-diagrams.md
├── openspec/
│   ├── specs/<capability>/spec.md       ← canonical capability terms
│   └── changes/<name>/                  ← in-flight & archived changes
├── docs/adr/                            ← lazy, system-wide ADRs
├── crates/                              ← Rust orchestrator + voice
│   └── CONTEXT.md                       ← (lazy) Rust-side vocabulary
├── resolver/                            ← Node resolver
│   └── CONTEXT.md                       ← (lazy) resolver vocabulary
└── satellite/                           ← Python wake-word + audio
    └── CONTEXT.md                       ← (lazy) satellite vocabulary
```

## Use the glossary's vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the term as defined in `CONTEXT.md` or in the relevant `openspec/specs/<capability>/spec.md`. Don't drift to synonyms.

If the concept you need isn't documented yet, that's a signal — either you're inventing language the project doesn't use (reconsider) or there's a real gap. For capability-internal terms, raise it for an OpenSpec change. For cross-cutting terms, raise it for `/grill-with-docs` or add it to `CONTEXT.md` directly.

## Flag ADR and spec conflicts

If your output contradicts an existing spec or ADR, surface it explicitly rather than silently overriding:

> _Contradicts `openspec/specs/wake-word-loop/spec.md` ("the satellite owns audio capture") — but worth reopening because…_

For capability-level conflicts, the right response is usually to open an OpenSpec change rather than to silently work around the spec.

# Deepen: Tier 1 / Tier 2 fallback policy leaks into callers

Status: needs-triage
Reported: 2026-05-11
Reporter: mazda
Source: /improve-codebase-architecture review

## Files

- [resolver/src/tiers/tier1Rss.ts](../../resolver/src/tiers/tier1Rss.ts)
- [resolver/src/tiers/tier2MediaSelector.ts](../../resolver/src/tiers/tier2MediaSelector.ts)
- [resolver/src/mergedSearch.ts](../../resolver/src/mergedSearch.ts) (187)
- Branching: [resolver/src/resolveRoute.ts](../../resolver/src/resolveRoute.ts)

## Problem

Each tier returns a `Resolved` with a `tier` tag, but "which tier to try, in what order, with what fallback" is reconstructed by callers. The simplest-tier-that-works principle in CLAUDE.md is policy, but it lives nowhere concrete — every caller invents its own version.

## Deletion test

If the two tiers merged behind a single "find a playable for X" interface, the fallback policy would have one home and callers would stop knowing tier numbers (except in diagnostics).

## Deepening sketch

A `ContentResolution` module (already a spec name — see `openspec/specs/content-resolution/`) that owns Tier 1 → Tier 2 → Tier 3 escalation, hiding tier identity from callers except in diagnostics. Tier 3 plugs in via issue 02's deepened module once that lands.

## Notes

- Cross-cuts with issue 02 (Tier 3) — sequencing matters: do 02 first so Tier 3 is a single seam to fold in.
- Check `openspec/specs/content-resolution/spec.md` for existing vocabulary before naming the deepened module.

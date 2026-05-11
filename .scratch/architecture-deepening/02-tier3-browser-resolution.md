# Deepen: BBC Tier 3 browser resolution split across five files

Status: needs-triage
Reported: 2026-05-11
Reporter: mazda
Source: /improve-codebase-architecture review

## Files

- [resolver/src/auth.ts](../../resolver/src/auth.ts) (137)
- [resolver/src/navigation.ts](../../resolver/src/navigation.ts) (62)
- [resolver/src/bbcChallenge.ts](../../resolver/src/bbcChallenge.ts) (78)
- [resolver/src/browser.ts](../../resolver/src/browser.ts) (242)
- [resolver/src/resolver.ts](../../resolver/src/resolver.ts) (154)
- Callers: [resolver/src/resolveRoute.ts](../../resolver/src/resolveRoute.ts), [resolver/src/playRoute.ts](../../resolver/src/playRoute.ts)

## Problem

Reading a single Tier 3 flow requires bouncing between five files. Each exports 1–3 functions with very thin bodies (DOM-ready waits, cookie reads, ARIA snapshot parses). The ordering invariant — navigate → check login redirect → solve BBC challenge → snapshot → extract VPID — lives in the two route handlers, which both replicate it.

## Deletion test

Merging the five concentrates the Tier 3 pipeline at one seam. Callers stop knowing about login/challenge/snapshot phases. Complexity reappears in callers if deleted naively, so the modules are earning their keep — but at the wrong seam.

## Deepening sketch

A `Tier3Browser` (or `BbcBrowserTier`) module whose interface is "resolve this PID / search this query." Login redirect, challenge solve, and snapshot parse become internal steps with a single external test surface.

## Notes

- Live BBC behaviour is gated by VPN + locale (see Lima vs UTM memory). New tests should be runnable through the in-memory adapter; UTM remains the truth source.
- ariaSnapshot format change (recent) already lives in resolver.ts — pull the parser in with the merge.

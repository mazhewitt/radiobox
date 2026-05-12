# Deepen: confirmation voice path (canned vs TTS dispatch)

Status: ready-for-agent (decision tree consolidated; deeper module extraction remains)

The decision tree now lives in one place: `confirmation::dispatch_confirmation`
(crates/radiobox-orchestrator/src/confirmation.rs). The canned-vs-Piper
seam is no longer fragmented across handler bodies. Closed by the
skills-router slice (S1 §1, 2026-05-12).

What remains for a follow-up: folding `canned_lookup` + `satellite_client` +
the TTS sink into a single `Confirmation` module that owns the WAV
manifest, satellite RPC, and TTS fallback behind one interface — that's
the deeper deletion test the original ticket called for. With the
current single-seam shape, the cost of doing that move is bounded
(one module to edit, not three plus handler bodies).

Original status: needs-triage
Reported: 2026-05-11
Reporter: mazda
Source: /improve-codebase-architecture review

## Files

- [crates/radiobox-orchestrator/src/canned_lookup.rs](../../crates/radiobox-orchestrator/src/canned_lookup.rs) (146)
- [crates/radiobox-orchestrator/src/satellite_client.rs](../../crates/radiobox-orchestrator/src/satellite_client.rs) (175)
- [crates/radiobox-orchestrator/src/tts.rs](../../crates/radiobox-orchestrator/src/tts.rs) (291)
- Decision logic currently lives in [crates/radiobox-orchestrator/src/http.rs](../../crates/radiobox-orchestrator/src/http.rs) (3679)

## Problem

Three shallow modules each wrap one audio sink (canned WAV via satellite POST, Piper TTS, satellite chime). The interesting logic — "for *this* confirmation text, prefer canned, fall back to TTS, never both" — lives in `http.rs`. Each wrapper's interface is nearly as complex as its body (one HTTP call + status mapping). Recent canned-confirm short-circuit work confirms the decision tree is hot and likely to grow.

## Deletion test

Inlining the three wrappers would lose nothing — but the decision tree across them would still need to exist somewhere. The wrappers are the shallow pieces; the missing module is the one that owns "speak this confirmation."

## Deepening sketch

A `Confirmation` module owning the canned-lookup → satellite-POST → TTS-fallback decision, returning a unified outcome tagged with which sink fired. Hides the multi-attempt diagnostics from callers.

## Notes

- Adjacent to issue 05 (http.rs size) — confirmation logic is one of the things to extract.
- Touches the canned-confirm short-circuit path; regression coverage needed before any move.

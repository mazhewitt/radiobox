# Architecture deepening candidates

Surfaced by `/improve-codebase-architecture` on 2026-05-11. Each issue is one deepening opportunity — collapsing a cluster of shallow modules into a deeper one with locality at the seam.

All Status: `needs-triage` pending review.

| # | Issue | Risk | Cross-deps |
| - | ----- | ---- | ---------- |
| [01](01-confirmation-voice.md) | Confirmation voice path (canned vs TTS dispatch) | Medium | Blocked by 05 for clean extraction |
| [02](02-tier3-browser-resolution.md) | BBC Tier 3 browser resolution split across five files | Medium | Feeds into 04 |
| [03](03-playback-serial-invariant.md) | Playback serial invariant should live at the seam | Low | None — start here |
| [04](04-tier-fallback-policy.md) | Tier 1 / Tier 2 fallback policy leaks into callers | Medium | Do after 02 |
| [05](05-orchestrator-http-elephant.md) | `http.rs` is 3679 lines and pulls everything inward | High | Unblocks 01 |

Suggested order: 03 → 02 → 04 → 05 → 01.

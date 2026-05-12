# Architecture deepening candidates

Surfaced by `/improve-codebase-architecture` on 2026-05-11. Each issue is one deepening opportunity — collapsing a cluster of shallow modules into a deeper one with locality at the seam.

All Status: `needs-triage` pending review.

| # | Issue | Status | Risk | Cross-deps |
| - | ----- | ------ | ---- | ---------- |
| [01](01-confirmation-voice.md) | Confirmation voice path (canned vs TTS dispatch) | ready-for-agent | Medium | Decision tree consolidated by skills-router; deeper module extraction remains |
| [02](02-tier3-browser-resolution.md) | BBC Tier 3 browser resolution split across five files | needs-triage | Medium | Feeds into 04 |
| [03](03-playback-serial-invariant.md) | Playback serial invariant should live at the seam | needs-triage | Low | None — start here |
| [04](04-tier-fallback-policy.md) | Tier 1 / Tier 2 fallback policy leaks into callers | needs-triage | Medium | Do after 02 |
| [05](05-orchestrator-http-elephant.md) | `http.rs` is 3679 lines and pulls everything inward | wontfix | High | Closed by skills-router slice |

Suggested order: 03 → 02 → 04 → 01.

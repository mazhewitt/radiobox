## 1. Resolver

- [x] 1.1 Failing span tests: empty_feed / not_found → tier3 brand → tier2 win; brand miss → tier_exhausted with tier1+tier3 in `tried`, no browser; with `episode_pid` → old error, no brand lookup
- [x] 1.2 Fallback in `resolveAudioByCandidate`, guarded on no `episode_pid`; other tier1 failures unchanged
- [x] 1.3 MODIFIED deltas carving the exception out of content-resolution, content-resolution-service and podcasts

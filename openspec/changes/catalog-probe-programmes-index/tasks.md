## 1. Resolver

- [x] 1.1 Failing unit tests: index-only title → `programmes_index` ≥ 0.9; directory title → `directory`; nonsense → null; cross-corpus tie → directory
- [x] 1.2 `catalogMatch` scores both corpora and returns `source`
- [x] 1.3 Contract cases `catalog-match/directory` and `catalog-match/programmes-index` generated

## 2. Orchestrator

- [x] 2.1 `CatalogMatch.source` parsed (optional for older resolvers); contract mirror + production-type check
- [x] 2.2 Failing routing tests: a `programmes_index` hit routes `index_probed`, no picker; "play the next episode" issues no probe with live radio / Spotify / nothing current
- [x] 2.3 Bare-stepping guard on the phase-1.5 probe, reusing `step_selector_token`
- [x] 2.4 `attrs.source` on `orch.catalog_probe` (own test binary)

## 3. Acceptance

- [ ] 3.1 VM: `POST /say "play the world at one"` ×3 → The World at One, `index_probed`, span `source`; "play the world service" still live

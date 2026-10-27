## 1. Weather client

- [x] 1.1 Failing tests: no-data 400 falls back unpinned; other 400 / 500 do not; unpinned double failure surfaces its error; Swiss path is one pinned request; dispatch-level Madrid turn speaks a forecast
- [x] 1.2 `build_url` takes `pin_model`; `fetch_once` types the no-data 400; `fetch` falls back once without `models=`, skipping the pinned retry; INFO log on fallback
- [x] 1.3 Module doc comment describes the fallback
- [x] 1.4 Critic fixes: fall back on a no-data 400 from the pinned retry too (spec says ~12.6 s); in-process memo of out-of-domain coordinates; URL-equality and fallback-retry tests
- [ ] 1.5 Prod check after deploy: a non-Swiss weather query speaks a forecast and Loki shows the fallback INFO line (human)

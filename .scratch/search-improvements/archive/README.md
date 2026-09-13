# Archived search-improvements issues

Archived 2026-07-29. Nothing here is live work. Two reasons a file lands here:

1. **Done** — the work shipped and the issue closed.
2. **Promoted** — the issue became an OpenSpec change, which is now the tracker.
   Per `docs/agents/issue-tracker.md` the `.scratch/` file could be deleted at
   that point; it is kept because the *reasoning* behind the decisions is here
   and the change directories record only the outcome.

The live directory therefore holds exactly the un-promoted work.

| File | Why archived | Where the work lives now |
|---|---|---|
| `01-verify-ranker-live-in-prod.md` | **Done** — stage-0 gate passed 2026-07-27, first `rank_path="llm_ranked"` ever seen in prod | closed; durable half became 10 |
| `02-provider-routing-index-probe.md` | Promoted 2026-07-27 | `openspec/changes/archive/2026-09-13-provider-routing-index-probe/` — **8 open tasks, one open scope decision** (see the live README) |
| `03-never-blind-play.md` | Promoted 2026-07-28, shipped as one change with 05 | `openspec/changes/archive/2026-09-11-resolution-verdict-and-confirm/` — archived 2026-09-11 |
| `04-spotify-match-confidence.md` | Consolidated 2026-07-29 | live `04-spotify-side.md`, section A |
| `05-resolution-verdict-and-confirm.md` | Promoted 2026-07-28 | `openspec/changes/archive/2026-09-11-resolution-verdict-and-confirm/` — archived 2026-09-11; shipped to prod and human-verified 2026-07-28 |
| `06-resolve-by-description.md` | Consolidated 2026-07-29 | live `04-spotify-side.md`, section B |
| `07-sounds-exclusives-catalog.md` | **Done 2026-07-28** — 5,264-entry index live on the Pi, human check passed | archived as `openspec/changes/archive/2026-07-28-sounds-programmes-index/` |
| `08-spotify-query-extraction-misfires.md` | Consolidated 2026-07-29 | live `04-spotify-side.md`, section C |
| `09-mergedsearch-test-flake.md` | **Done 2026-07-27** — the "flake" was real network I/O in a unit test | closed |
| `13-spotify-response-model.md` | **Done 2026-08-02** — `artists`/`album` kept at the deserialisation boundary, Release Radar pinned; moved here 2026-09-13 | closed |
| `10-ranker-liveness-probe.md` | Promoted 2026-07-28 | `openspec/changes/archive/2026-09-13-ranker-liveness-probe/` — 4 open tasks, all explicitly recorded as out-of-scope follow-ups |

## Why the consolidation

`04`, `06` and `08` were three files describing one body of work. They shared a
single root cause — `RawTrack` discards `album` and `artists` at the
deserialisation boundary — and a single blocking gate, one pull of the Spotify
activations sample that settles `04`'s thresholds and `08`'s extraction question
together. Kept apart, that evidence pull and that struct change get paid for
three times. The originals are unedited; the merged file cites them.

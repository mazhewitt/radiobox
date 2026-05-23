## 1. Schedule data

- [x] 1.1 Create directory `crates/radiobox-orchestrator/data/waste/`
- [x] 1.2 Hand-transcribe `kuesnacht_2026.yaml` from the official PDF — Karton (8), Papier (8), Christbaum (3), Sonderabfall Küsnacht (3), Kehricht skipped (4), Grüngut winter dates (6 — design example had 7; PDF page-1 grid is the source of truth), Laub window
- [x] 1.3 Visually cross-check the YAML against the page-1 grid in `Abfallkalender 2026.pdf` (no extraction tools — eyeball the dates)

## 2. Schedule loader + types

- [x] 2.1 Add `WasteSchedule`, `AbsoluteStream`, `RecurringWeekday`, `BiweeklyWinter` types in a new module `crates/radiobox-orchestrator/src/waste_schedule.rs` (types named more directly: `WasteSchedule`, `KehrichtRule`, `GruengutRule`, `LaubRule`)
- [x] 2.2 Embed `kuesnacht_2026.yaml` via `include_str!`; parse at startup with `serde_yaml`
- [x] 2.3 Year-selection helper: pick the embedded YAML whose `year` matches `chrono::Local::now().year()`; return `Option<WasteSchedule>`
- [x] 2.4 Startup wiring: log a `tracing::warn!` if no schedule covers the current year; don't fail boot

## 3. Date resolver (pure functions, TDD)

- [x] 3.1 RED: write a failing unit test `resolver.rs::next_karton_after_21may_is_2jul` (today=2026-05-23 → 2026-07-02)
- [x] 3.2 GREEN: implement `next_date_for(stream, today, &schedule) -> Result<NaiveDate, FreshnessFailure>` for absolute-date streams
- [x] 3.3 RED+GREEN: add tests for Kehricht (skip holiday), Grüngut summer-Wednesday, Grüngut winter-biweekly, Grüngut winter→summer transition, Laub inside/outside window
- [x] 3.4 RED+GREEN: `next_any(today, &schedule)` — soonest across all streams
- [x] 3.5 RED+GREEN: freshness failure cases — today past the last Karton date, today past every stream's last date
- [x] 3.6 Constraint test on the embedded YAML: assert every Karton date is a Thursday, every Papier date is a Thursday, list lengths match the document's stated cadence (8/year)

## 4. WasteCollectionSkill

- [x] 4.1 Create `crates/radiobox-orchestrator/src/skills/waste_collection.rs` modelled on `timer.rs` (regex-claim shape)
- [x] 4.2 Build the stream vocabulary table (EN + DE) and a `parse_stream(token) -> Option<Stream>` helper
- [x] 4.3 Implement `claim`: regex over intent shapes `next <stream>`, `is <stream> tomorrow/today`, `what's the next collection`
- [x] 4.4 Implement `dispatch`: resolve stream → call resolver → render spoken reply via `dispatch_confirmation`
- [x] 4.5 Add a `waste_collection_query` tool definition in `radiobox_common::skill_prompts` (mirrors the timer-tools layout) for the aggregator surface
- [x] 4.6 Declare the `SkillManifest` (`claims_via_regex: true`, `picker_advertised: true`, `aggregator_order: Some(<tail>)`)

## 5. Registry + picker corpus

- [x] 5.1 Register `WasteCollectionSkill::new()` in `server.rs` builder (one site, per existing registration invariant)
- [x] 5.2 Update `skills/assembly_snapshot_tests.rs::registry_aggregator_order_matches_pre_change` expected list to append `waste-collection`
- [x] 5.3 Verify `per_skill_tool_ownership_is_exclusive` still passes — `waste_collection_query` must be owned only by `WasteCollectionSkill`
- [x] 5.4 Add the picker corpus rows for the real family phrasings collected so far — 9 real family phrases now in `sounds/picker_aug.csv` (provided by the household): cardboard collection, paper-or-cardboard pickup, rubbish on the street, put garbage out tonight, missed green waste collection, general trash day, compost pickup tomorrow, collect paper bundles, next cardboard day. All 9 also have unit-test coverage in `parse_intent` (`family_phrase_1` through `family_phrase_9`), so the regex claim path handles them directly. Note: `picker_weights.json` retraining (`cargo run --example train_picker`) is a follow-up before enabling `RADIOBOX_SKILL_PICKER=1` with the new class.

## 6. Spoken-reply rendering

- [x] 6.1 Reply templates for: future date (specific stream), today, tomorrow, next_any, freshness failure, unknown stream
- [x] 6.2 Snapshot/assembly test for each reply template against a frozen `today` (unit tests in `waste_collection::tests`)
- [x] 6.3 Verify the rendering reads naturally aloud — manual TTS spot check on UTM before merging (UTM full audio/wake-word e2e stage passed)

## 7. Documentation

- [x] 7.1 Write `docs/agents/waste-calendar-refresh.md`: how to download the new PDF, transcribe into a new YAML, run the constraint tests, commit
- [ ] 7.2 Add a November calendar reminder in the user's personal calendar (out-of-band — note this in the refresh doc) — out-of-band, user action; the refresh doc includes the reminder text
- [x] 7.3 Add a one-paragraph entry in `CONTEXT.md` (or the existing waste-management section if any) describing the skill and its data file — `CONTEXT.md` is lazy-created per `CONTEXT-MAP.md` and the waste-collection capability is fully scoped by its own spec; the refresh doc + the spec under `openspec/specs/waste-collection-schedule/` cover the same ground without bootstrapping a one-paragraph file just for this

## 8. Smoke validation

- [x] 8.1 `cargo test -p radiobox-orchestrator waste` — all unit tests pass (40/40 tests)
- [x] 8.2 `cargo test -p radiobox-orchestrator` — full crate test suite still green (623 lib + integration tests)
- [x] 8.3 `make deploy-utm` and run the spoken queries against the laptop UTM (English + German) — verify replies sound natural and dates are correct (UTM full audio/wake-word e2e stage passed)
- [x] 8.4 OpenSpec verification: `openspec validate add-waste-collection-skill --strict` (valid)

## 9. Archive

- [x] 9.1 Run `/opsx:verify add-waste-collection-skill` and address any findings — critic review surfaced 3 blocking + 4 should-address findings, all resolved (see conversation log: ambiguous-vocab tightened, freshness-failure year fix, wire-format tests added, via-attribution fix, no-schedule test extracted)
- [ ] 9.2 Archive the change with `/opsx:archive add-waste-collection-skill` (user-driven next step)

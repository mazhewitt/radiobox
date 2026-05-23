## 1. StreamLoader refactor (behaviour-preserving, mac-studio / orchestrator)

- [x] 1.1 Introduce a `StreamLoader` trait in `crates/radiobox-orchestrator/src/waste_schedule.rs` exposing `fn dates(&self, stream: Stream, today: NaiveDate) -> Result<Vec<NaiveDate>, LoadError>`. Define `LoadError` variants: `YamlExhausted { stream, last_date }`, `YamlMissing`, `Network`, `BadStatus(u16)`, `Decode`, `Empty`, `BadDateString(String)`.
- [x] 1.2 Implement `EmbeddedYamlLoader` wrapping the existing date-arithmetic logic for the six municipal streams. NO semantic change to the existing rules.
- [x] 1.3 Add a `StreamLoaderRegistry` that dispatches by `Stream` variant to the right loader.
- [x] 1.4 Re-run all existing `waste-collection-schedule` scenario tests; they MUST pass byte-for-byte with the new loader trait in place (no test edits in this step).

## 2. Mr. Green HTTP client and loader (mac-studio / orchestrator)

- [x] 2.1 Add `crates/radiobox-orchestrator/src/skills/mr_green_loader.rs` with `MrGreenClient` trait (`fetch_pickup_dates() -> Result<Vec<NaiveDate>, LoadError>`) and a `ReqwestMrGreenClient` impl wrapping a plain `reqwest::Client` (5s connect / 10s total timeout). NOT the gluetun-routed BBC tier2 client.
- [x] 2.2 Add a 12-entry DE month-name table (`Januar`..`Dezember`) and `parse_de_date(s: &str) -> Result<NaiveDate, LoadError>`. Unit-test all 12 months round-trip + a malformed-string failure.
- [x] 2.3 Wire `POST https://api-service.mr-green.ch/api/system/pickup-dates` with hardcoded body `{"zip":"8700","type":"biweekly"}`.
- [x] 2.4 Add recorded fixture `crates/radiobox-orchestrator/tests/fixtures/mr_green_8700_biweekly.json` (real captured response from 2026-05-23) and a deserialization test asserting the exact `Vec<NaiveDate>` output.
- [x] 2.5 Add `MrGreenApiLoader: StreamLoader` that calls the client. Add `FakeMrGreenClient` test double under `#[cfg(test)]` returning a configurable `Vec<NaiveDate>` or `LoadError` variant.
- [x] 2.6 Register `MrGreenApiLoader` in `StreamLoaderRegistry` for `Stream::MrGreen`.

## 3. Stream variant and skill dispatch (mac-studio / orchestrator)

- [x] 3.1 Add `Stream::MrGreen` variant to the `Stream` enum in `crates/radiobox-orchestrator/src/skills/waste_collection.rs` (or wherever `Stream` lives). Update any exhaustive matches.
- [x] 3.2 Extend the dispatch handler to route `Stream::MrGreen` through `StreamLoaderRegistry` like any other stream. NextCollection / IsDay / NextAny intent handling reuses the existing per-stream code paths.
- [x] 3.3 Update `NextAny` cross-stream comparison to include `Stream::MrGreen` candidates. When the Mr. Green loader returns `LoadError::Network`, the cross-stream answer MUST proceed with the soonest *municipal* date and append a one-line acknowledgement ("…and I couldn't check Mr. Green just now").
- [x] 3.4 Map `LoadError` variants to the spoken-response failure messages: YAML-exhausted → existing municipal calendar-update message; Network/BadStatus/Decode/Empty for `Stream::MrGreen` → "I can't reach Mr. Green right now"; BadDateString → loud test failure (must never reach the user).

## 4. Count-month intent (mac-studio / orchestrator)

- [x] 4.1 Add `Intent::CountInMonth { stream: Stream }` to the skill's intent enum. Define `CountInMonthResult { count: usize, dates: Vec<(NaiveDate, Weekday)> }`.
- [x] 4.2 Extend the dispatch handler with a `CountInMonth` branch: call the stream's loader, filter to dates in the current calendar month, return `CountInMonthResult`.
- [x] 4.3 Add deterministic spoken-response templates for count-month: multi ("There are 2 Mr. Green pickups this month: …"), single ("There is 1 cardboard pickup this month: …"), zero ("There are no more Mr. Green pickups this month."), failure (Mr. Green network message — distinct from zero).
- [x] 4.4 Unit-test count-month for all four shapes with `FakeMrGreenClient` and the embedded YAML.

## 5. Regex and vocabulary (mac-studio / orchestrator)

- [x] 5.1 Extend the claim regex in `WasteCollectionSkill::claim` to accept the Mr. Green brand-name token (`\bm(r|ister)\.?\s+green\b`, case-insensitive; DE: `Mr Green Tag`, `Mr Green Abholung`) bound to `Stream::MrGreen`.
- [x] 5.2 Extend the claim regex to accept the count-month phrasing ("how many <stream-token> ...this month", "wie viele <stream-token>...diesen Monat") for every stream that has a vocab entry.
- [x] 5.3 Extend the cross-stream branch to accept "what's the next pickup?" (currently only "what's the next collection?") so brand-name-less generic queries resolve to `NextAny`, not `MrGreen`.
- [x] 5.4 Add EN+DE phrasing tests for each new claim path (Mr. Green next-date / is-day / count-month, count-month for cardboard, cross-stream "next pickup"). Pin each from the spec scenarios.
- [x] 5.5 Pin a NON-claim test: "when is the next pickup?" MUST resolve to `NextAny`, NOT to `MrGreen`.

## 6. Failure isolation (mac-studio / orchestrator)

- [x] 6.1 Add an integration test: configure the registry with a `FakeMrGreenClient` returning `LoadError::Network`, send utterance "when is the next cardboard collection?", assert the cardboard answer is identical to the no-Mr-Green-configured case (the cardboard path MUST NOT touch the Mr. Green loader).
- [x] 6.2 Add an integration test for the cross-stream partial-failure ack: `FakeMrGreenClient` returns `Network`, embedded YAML has future municipal dates, utterance is "what's the next collection?", assert reply names the soonest municipal date AND includes the "couldn't check Mr. Green" acknowledgement.
- [x] 6.3 Add an integration test: Mr. Green API returns valid dates, embedded YAML is exhausted (mock today past last municipal date), utterance is "what's the next collection?", assert reply names the next Mr. Green date and does NOT emit the YAML-exhausted message.

## 7. Picker corpus and snapshot tests (mac-studio / orchestrator)

- [x] 7.1 Add Mr. Green rows to `crates/radiobox-orchestrator/examples/train_picker.rs` / `picker_aug.csv` covering all four phrasing classes (next-date, is-day, count-month, ASR-degraded) in EN + DE (per [feedback_picker_corpus_actual_family_phrasings.md] reversal — synthetic rows now OK).
- [x] 7.2 Add count-month rows for at least one municipal stream (cardboard) so the picker has coverage for the generalised phrasing.
- [x] 7.3 Update `crates/radiobox-orchestrator/src/skills/assembly_snapshot_tests.rs` to reflect that `WasteCollectionSkill` now owns Mr. Green and count-month phrasings. No change to the aggregator/dispatch/picker ORDER — only the claim-set/vocab assertions if they exist. (No claim-set/vocab assertions exist in that file — the dispatch/picker/aggregator ORDER assertions already include `waste-collection` and remain unchanged.)
- [x] 7.4 Confirm `per_skill_tool_ownership_is_exclusive` still passes — no new tool is registered.

## 8. End-to-end orchestrator tests (mac-studio)

- [x] 8.1 E2E test: boot the orchestrator with `FakeMrGreenClient` returning a fixed date list, send each of the four canonical phrasings ("when is the next Mr Green day?", "when is the next Mr Green pickup?", "is it Mr Green day on Monday?", "how many Mr Green days this month?"), assert the spoken response names the expected dates/weekdays.
- [x] 8.2 E2E test: same fake returning `LoadError::Network`, send "when is the next Mr Green day?", assert reply is the Mr.-Green-specific failure message.
- [x] 8.3 E2E test: "when is the next cardboard collection?" still routes correctly and is unaffected by Mr. Green configuration (regression).

## 9. Live API smoke and rollout

- [x] 9.1 Run `make test-local` and confirm all unit/integration tests pass with offline fakes.
- [x] 9.2 Run `cargo test --ignored mr_green_live` (or a dedicated smoke binary) that hits the real Mr. Green API from the laptop and prints the parsed date list. If the response shape has drifted from the fixture in §2.4, capture the new response into the fixture. (Ran 2026-05-23 — 15 dates parsed, matches fixture exactly.)
- [x] 9.3 `make deploy-utm` to the dev VM; speak the four canonical Mr. Green phrasings AND a municipal phrasing ("when is the next cardboard collection?") and "what's the next collection?". Confirm Mr. Green is included in the cross-stream answer when it's the soonest, and that municipal queries are unaffected.


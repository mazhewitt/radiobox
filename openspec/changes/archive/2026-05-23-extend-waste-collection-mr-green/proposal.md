## Why

The household subscribes to **Mr. Green Home Plus** (private biweekly curbside recycling pickup, PLZ 8700) alongside the Küsnacht municipal calendar. The just-shipped `waste-collection-schedule` skill answers municipal questions but knows nothing about Mr. Green — and crucially, the existing "what's the next collection?" question cannot include Mr. Green dates today, so the answer is *wrong by omission* for a recycling-conscious household. Mr. Green exposes a clean public JSON API per (PLZ, cadence), so we can treat Mr. Green as another stream inside the existing skill, picking up cross-source phrasings ("what's the next pickup?") for free.

## What Changes

- Add a new stream variant `mr_green` to `WasteCollectionSkill`, alongside the existing `karton` / `papier` / `kehricht` / `gruengut` / `christbaum` / `laub`. Vocabulary tokens: `mr green`, `mr. green`, `mister green` (EN), `Mr Green Tag`, `Mr Green Abholung` (DE).
- Refactor the schedule loader behind a per-stream trait so embedded-YAML streams and the live-API Mr. Green stream share one resolution path. Existing streams remain YAML-backed; Mr. Green fetches `POST https://api-service.mr-green.ch/api/system/pickup-dates` with hardcoded body `{"zip":"8700","type":"biweekly"}` on every dispatch (no cache).
- Add a new phrasing class — **count-month** ("how many <stream> days this month?", "how many Mr Green days this month?") — to the skill's claim regex and dispatch. Falls out cleanly across all streams (suppressing it for non-Mr-Green streams would require *more* code than enabling it); ships for every stream that already has a vocabulary entry.
- "What's the next collection?" with no stream named now considers Mr. Green dates in its cross-stream comparison.
- Failure isolation: a Mr. Green API outage MUST degrade only Mr.-Green-specific answers — municipal queries MUST continue to work normally.

## Capabilities

### New Capabilities

(none — extending an existing capability)

### Modified Capabilities

- `waste-collection-schedule`: adds Mr. Green as a stream (live-API loader), adds the count-month phrasing across all streams, broadens the freshness-failure model to distinguish per-stream failure (network) from cross-skill failure (calendar exhausted), and adds Mr. Green vocab to the EN/DE token table.
- `skill-routing`: the `WasteCollectionSkill` claim-regex requirement broadens to accept Mr. Green brand-name tokens and the count-month phrasing shape. No new skill is added; the dispatch / picker / aggregator order constants are unchanged.

## Impact

- **Code**:
  - New: `crates/radiobox-orchestrator/src/skills/mr_green_loader.rs` (HTTP client + DE date parser). New `crates/radiobox-orchestrator/tests/fixtures/mr_green_8700_biweekly.json`.
  - Modified: `crates/radiobox-orchestrator/src/skills/waste_collection.rs` (add `Stream::MrGreen`, count-month intent, brand-name vocab, per-stream loader trait), `crates/radiobox-orchestrator/src/waste_schedule.rs` (loader abstraction), picker training data (`examples/train_picker.rs`), the existing waste-collection snapshot tests.
  - Unchanged: skill registry / aggregator / picker order constants, tool surface (`waste_collection_query` already published, no new tool).
- **Runtime dependencies**: outbound HTTPS to `api-service.mr-green.ch` from the orchestrator container. No auth, no VPN required (Swiss API serves Switzerland directly). Does **not** route via gluetun — that rule is BBC-specific.
- **Configuration**: PLZ (`8700`) and Mr. Green tier (`biweekly` = Home Plus) compiled-in constants. Multi-tier / multi-postcode is explicitly out of scope.
- **Failure mode**: Mr. Green API timeout or non-200 → Mr.-Green-specific queries reply "I can't reach Mr. Green right now"; municipal queries are unaffected. The cross-stream "what's next?" query reports the soonest *municipal* date with an acknowledgement that Mr. Green data is unavailable, rather than failing the whole answer.
- **Phase**: Phase 3 (on-VM container migration) — ships in the existing orchestrator container; image tag bump per the standard `radiobox_pi.yml` flow.
- **Out of scope**: caching, multi-tier support, multi-postcode lookup, booking/ordering Mr. Green pickups, proactive notifications.

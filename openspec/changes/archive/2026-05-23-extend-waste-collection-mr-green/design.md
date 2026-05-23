## Context

The household subscribes to Mr. Green Home Plus, a private biweekly recycling pickup distinct from the Küsnacht municipal calendar. The `waste-collection-schedule` capability shipped today (2026-05-23) with seven streams loaded from a hand-curated YAML (`crates/radiobox-orchestrator/data/waste/kuesnacht_2026.yaml`). Mr. Green is the obvious next stream — and treating it as another *stream* inside the existing skill (rather than a parallel skill) means cross-source phrasings like "what's the next collection?" return the genuinely-soonest answer for the first time, not just the soonest municipal one.

An earlier draft of this change ([deleted: `add-mr-green-pickup-skill`]) proposed a separate skill. That draft was withdrawn because it made the "next pickup overall" question unanswerable from any single skill, and because the vocabulary overlap (`pickup`, `next collection`, `is it tomorrow?`) would have forced the user to learn whether to say the brand name or not. Combining means one router, one dispatch loop, and one set of phrasings.

Affected crates: `crates/radiobox-orchestrator` only. No changes to `crates/radiobox-voice` or the registry wiring.

## Goals / Non-Goals

**Goals:**

- Mr. Green pickup dates answerable through the existing `WasteCollectionSkill`, using the same phrasing surface ("when is the next X?", "is X tomorrow?", "what's the next collection?").
- New phrasing class — **count-month** — works for every stream that has a vocabulary entry.
- The cross-stream `next_any` query considers Mr. Green dates in its comparison.
- Mr. Green API failure does not poison municipal-stream answers (failure isolation per stream).
- Lookup path stays LLM-free. DE date parsing is deterministic.

**Non-Goals:**

- Multi-tier support (Home Light / Smart / Basic / Pinkbag / Office). Only Home Plus.
- Multi-postcode support. Only 8700.
- Caching the Mr. Green API response. Per-ask fetch.
- Proactive notifications.
- Refactoring the *other* streams' loaders — they stay YAML-backed and embedded.
- Introducing a config file for stream definitions.

## Decisions

### Decision: Mr. Green is a stream, not a skill

The `Stream` enum gains a `MrGreen` variant. The skill's claim regex gains brand-name tokens. The dispatch path branches on stream variant when fetching dates — Mr. Green goes to the API, everything else stays in the YAML.

**Alternatives considered:**

- **Separate `MrGreenSkill`** — rejected (this was the earlier draft). Made the cross-source "next pickup overall" answer impossible from a single skill, duplicated registry/aggregator/tool wiring, and forced the user to disambiguate brand-vs-municipal in their phrasing.
- **Two cooperating skills with a coordinator** — over-engineering for two stream types with the same phrasing model.

### Decision: Per-stream loader trait

Today `waste_schedule.rs` loads everything from one embedded YAML. We refactor that into a small trait:

```rust
trait StreamLoader {
    fn dates(&self, stream: Stream, today: NaiveDate) -> Result<Vec<NaiveDate>, LoadError>;
}
```

Two impls:

- `EmbeddedYamlLoader` — wraps the existing YAML-driven logic, handles the six municipal streams. Unchanged semantics.
- `MrGreenApiLoader` — wraps a `MrGreenClient` (with a `Fake` test double), fetches the API on every call.

A composite `StreamLoaderRegistry` dispatches by stream variant. The existing date-arithmetic rules (`karton` absolute, `kehricht` weekday-with-skip, `gruengut` winter-dates-then-weekly, etc.) stay in the YAML loader. Mr. Green's date arithmetic is trivial — the API already returns a sorted list of absolute dates.

**Alternative considered:** inline an `if let Stream::MrGreen` branch in `waste_collection.rs::dispatch`. Rejected because the per-stream `next_any` cross-comparison would need a second branch in the same shape, and the trait reads more cleanly when the next stream type arrives.

### Decision: Live API per ask, no cache

Mr. Green API responds in ~200ms from a Swiss PoP. Mr. Green queries are voice-driven and infrequent — maybe weekly. A cache adds invalidation logic, staleness reasoning, and no perceptible latency win. Per-ask fetch.

**Alternative considered:** daily-TTL cache. Rejected on simplicity grounds ("keep it simple" memory).

### Decision: Hardcoded zip=8700, type=biweekly

Single-household project. If the family changes tier or moves, the constants get edited. No config file for a one-off.

### Decision: Count-month is per-stream and applies to every stream

Once the regex parses `"how many <stream-token> ... this month?"` and the loader returns a `Vec<NaiveDate>`, counting dates in the current month is a trivial filter. Suppressing it for non-Mr-Green streams would require an explicit guard for *no benefit*. So it ships for every stream that already has a vocabulary entry.

The user only asked for Mr. Green count-month, but enabling cardboard / paper / refuse / etc. is genuinely free. We document this in the spec but don't add picker-corpus rows for the other streams unless someone uses them.

### Decision: Failure isolation per stream

`LoadError::NetworkFailure(Stream::MrGreen)` returned by the Mr. Green loader is caught at the dispatch boundary. Behaviour:

- Stream-specific query ("when is the next Mr Green day?") → "I can't reach Mr. Green right now" reply.
- Cross-stream `next_any` query ("what's the next collection?") → answer with the soonest *available* date, plus a one-line acknowledgement ("…and I couldn't check Mr. Green").
- All other stream queries (cardboard etc.) → unaffected.

The YAML loader cannot fail at runtime (the file is embedded and validated at build time), so cross-stream failure cascades are bounded to Mr. Green.

### Decision: DE date parsing is a 12-entry month table

The API returns `"30. Mai 2026"`. We parse with a hand-rolled month-name lookup → `chrono::NaiveDate`. No locale crate dependency, no LLM. Unit-test round-trips all 12 month strings plus a malformed-input failure.

### Decision: Outbound HTTPS uses the default client, not gluetun

Mr. Green is a Swiss service. The [feedback_bbc_calls_via_gluetun.md] rule is BBC-specific because UK-egress geo-blocking is *that* failure mode. Routing Swiss traffic through a UK PoP would invite Akamai-style anti-scrape rejection ([project_nordvpn_bbc_block.md]) for zero benefit. Use a plain `reqwest::Client`, not the BBC tier2 client.

### Decision: Spoken-response phrasing reuses the existing waste-collection path

The current skill returns structured `WasteAnswer` values that the spoken-response surface phrases. Mr. Green answers slot into the same structure with one new shape for count-month (`{ count, dates: Vec<(weekday, date)> }`). No new phrasing surface; the existing LLM-phrasing + deterministic-fallback split applies.

## Risks / Trade-offs

- **Loader refactor blast radius.** Pulling embedded-YAML logic behind a trait touches `waste_schedule.rs` and `waste_collection.rs` — the just-shipped surface. → Mitigation: trait introduction is behaviour-preserving for the six existing streams; existing scenario tests in `waste-collection-schedule/spec.md` continue to pass without edit. Add the trait first, prove the six streams still pass, *then* add the `MrGreen` variant.
- **API schema drift.** Mr. Green's endpoint is undocumented public. → Mitigation: recorded-fixture deserialization test; `serde` fails loud rather than silently parsing garbage; failure path is a clean spoken message.
- **Count-month silent expansion.** Enabling count-month for all streams means the user could ask "how many cardboard pickups this month?" and get an answer they didn't expect. → This is genuinely a feature, not a risk; if the answer is wrong the date list shown in the reply makes it obvious.
- **Cross-stream `next_any` slowdown.** `next_any` now triggers an API call. → ~200ms added latency on `what's the next collection?`. Acceptable — that question is infrequent and voice-paced. If it becomes a problem we add a per-turn (not per-ask) memoisation.
- **Mr. Green outage during `next_any`.** Adds a one-line "couldn't check Mr. Green" to the reply. → Mitigation: tested explicitly; reply still names the soonest known date.
- **Family changes Mr. Green tier.** Hardcoded `biweekly` becomes wrong. → Documented; one-line constant edit.

## Migration Plan

Purely additive at the user-facing layer; internal refactor is behaviour-preserving for the existing six streams.

1. **Loader trait first.** Land `StreamLoader` + `EmbeddedYamlLoader` with no behaviour change. All existing `waste-collection-schedule` scenarios pass byte-for-byte.
2. **Add `Stream::MrGreen` + `MrGreenApiLoader`.** Live API tested via `cargo test --ignored mr_green_live`.
3. **Broaden the regex.** Add brand-name tokens and count-month phrasing. Pin new claim scenarios in the regex tests.
4. **Update `next_any`** to include Mr. Green in the cross-stream comparison; add the partial-failure ack path.
5. UTM smoke (`make deploy-utm`), then Pi rollout via image-tag bump in `radiobox_pi.yml` per [feedback_image_tag_pinned_in_group_vars.md].
6. Rollback = `git revert` + image bump. No state to migrate.

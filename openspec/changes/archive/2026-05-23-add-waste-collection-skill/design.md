## Context

Küsnacht publishes its yearly waste-collection schedule (Karton, Papier, Kehricht, Grüngut, Christbaum, Laub, Sonderabfallmobil) only as a German PDF. There is no iCal, no JSON, and the municipal mobile app was retired end of 2025. The household wants to ask Jarvis "when is the next cardboard collection?" and get a correct, weekday-qualified answer.

Two spikes were run against the locally-deployed `gemma4:e4b` before this design:

- **Query-time QA** with raw `pdftotext` output: ~6/8 wrong, repeatedly fabricated past dates for "next X" queries.
- **One-shot JSON extraction** with explicit "all dates are Thursdays" constraint: hallucinated ~50% of Karton/Papier dates, including Mondays and Saturdays.

Conclusion: this model class cannot be trusted for either calendar lookup or schedule extraction. The dataset is small (~50 dates per year) and yearly. A hand-curated YAML transcribed in ~5 minutes per year is the simplest path that meets the accuracy bar this skill needs.

The orchestrator already has comparable skills: `weather.rs` (LLM-routed, preferences-driven), `timer.rs` (regex-claim + scoped LLM call). This skill follows the regex-claim shape — phrasings are bounded and the LLM contributes nothing the regex can't.

## Goals / Non-Goals

**Goals:**
- Answer "when is the next <stream>?" in EN + DE for Karton, Papier, Kehricht, Grüngut, Christbaum, Laub.
- Answer "what's the next collection?" (no stream → soonest across all streams).
- Reply with weekday + date in a natural spoken form ("next Thursday, the 28th of May").
- Fail loudly when the YAML doesn't cover today (no silent guessing).
- One YAML file per calendar year, hand-curated, committed to the repo.

**Non-Goals:**
- Multi-municipality support. Küsnacht only. The data layout is shaped around one household, per `project_deployment_single_household`.
- Reminders / proactive announcements ("don't forget to put the cardboard out"). That's a separate skill if requested later.
- PDF download / parsing at runtime. The yearly transcription is a human-in-the-loop ritual, documented in `docs/agents/waste-calendar-refresh.md`.
- Automatic year rollover that fetches the new PDF — see "Open Questions" for why.

## Decisions

### D1. Storage: YAML files committed to the orchestrator crate

```yaml
# crates/radiobox-orchestrator/data/waste/kuesnacht_2026.yaml
municipality: kuesnacht
year: 2026
karton:     [2026-01-15, 2026-02-26, 2026-04-09, 2026-05-21, 2026-07-02, 2026-08-27, 2026-10-22, 2026-12-03]
papier:     [2026-01-22, 2026-03-05, 2026-04-16, 2026-05-28, 2026-07-09, 2026-09-03, 2026-10-29, 2026-12-10]
christbaum: [2026-01-07, 2026-01-21, 2026-02-04]
sonderabfall_kuesnacht: [2026-01-15, 2026-06-18, 2026-11-05]
kehricht:
  weekdays: [tue, fri]
  skipped:  [2026-01-02, 2026-04-03, 2026-05-01, 2026-12-25]
gruengut:
  # March through November: every Wednesday.
  # January / February / December: explicit list (biweekly).
  weekly_months: [3, 4, 5, 6, 7, 8, 9, 10, 11]
  weekly_weekday: wed
  winter_dates: [2026-01-07, 2026-01-21, 2026-02-04, 2026-02-18, 2026-12-02, 2026-12-16, 2026-12-30]
laub:
  # Every Grüngut day inside this inclusive window.
  window: [2026-10-07, 2026-12-23]
```

Loaded at orchestrator startup via `include_str!` (the path is known at compile time; the crate already uses this pattern for embedded resources). The current year's file is chosen by `chrono::Local::now().year()`. If a YAML for the current year is not embedded, the skill replies with the freshness failure and the orchestrator logs a startup warning.

**Alternatives considered:**
- Single multi-year YAML — rejected; year rollover is a yearly human ritual, not a continuous merge. Per-year files keep diffs clean and the transcribed-by-human provenance obvious.
- JSON instead of YAML — YAML wins on hand-edit ergonomics for date lists; `serde_yaml` is already in the workspace.
- Read from disk at runtime — embedded with `include_str!` so there's nothing to mount, fetch, or rsync onto the Pi/UTM.

### D2. Dispatch shape: regex-claim, no LLM in the runtime path

This skill follows `timer.rs` more than `weather.rs`:
- `claims_via_regex: true`. The utterance shape is bounded ("when/wann is the next <stream>", "is <stream> tomorrow", "what's the next collection").
- No scoped LLM call. A regex extracts `intent ∈ {next, is_today, is_tomorrow, next_any}` and `stream ∈ {karton, papier, kehricht, gruengut, christbaum, laub} | none`.
- Picker advertises the skill so audio-degraded turns still reach it (per `feedback_picker_as_overlay_not_replacement`).
- Aggregator registers a `waste_collection_query` tool so LLM-routed turns also reach it (per `feedback_add_play_spotify_to_aggregator` — analogous reasoning).

**Why no LLM:**
- The vocab is small and closed (six streams, three intents).
- The spike already showed gemma4:e4b is not reliable on this shape.
- Latency budget stays tiny — keyword route, lookup, render, done.

### D3. Vocabulary mapping (EN + DE)

A single static `phf` (or sorted-vec) table mapping lowercase tokens to streams:

| Tokens | Stream |
|---|---|
| `cardboard`, `karton`, `cardboard collection` | `karton` |
| `paper`, `papier`, `papier collection`, `paper collection` | `papier` |
| `rubbish`, `bins`, `bin day`, `garbage`, `trash`, `kehricht`, `müll`, `abfall` | `kehricht` |
| `green waste`, `garden waste`, `compost`, `grüngut`, `bio`, `bioabfall` | `gruengut` |
| `christmas tree`, `christbaum`, `tannenbaum` | `christbaum` |
| `leaves`, `leaf`, `laub`, `laubabfuhr` | `laub` |

Family-discovered phrasings get added to the picker corpus per `feedback_picker_corpus_actual_family_phrasings` — i.e. we don't pad with synthetic variants up front; we let actual usage drive additions.

### D4. Date-arithmetic: pure Rust, deterministic

Given `today: NaiveDate`, `stream`, and the loaded schedule, the resolver:

1. For absolute-date streams (`karton`, `papier`, `christbaum`, `sonderabfall_kuesnacht`): linear scan for the first date `>= today`. None → freshness failure (see D5).
2. For `kehricht`: generate the next date matching `weekdays` from `today`, skipping any date in `skipped`.
3. For `gruengut`:
   - If `today.month()` is in `weekly_months`: next `weekly_weekday` on or after today.
   - Else: linear scan of `winter_dates` for first `>= today`. If exhausted and we're heading into `weekly_months`, return the first weekly date of that month.
4. For `laub`: same as `gruengut`, but filter to dates inside `window`.

Pure functions, no I/O, fully unit-testable. Each branch gets a unit test with frozen `today`.

### D5. Freshness failure mode (visible)

The skill computes a `last_answerable_date` per stream:
- Karton/Papier/Christbaum/Sonderabfall: max of their list.
- Kehricht: `2026-12-31` minus any tail-skipped days (effectively year-end).
- Grüngut/Laub: same — year-end of the loaded YAML.

If `today > last_answerable_date_for(stream)` (or for `next_any`, all streams are exhausted), the skill replies:

> "I don't have collection dates after <last covered date>. The waste calendar needs updating for <year+1>."

…and emits a `tracing::warn!` so the dev box notices on every cold restart in January if the new YAML hasn't been committed.

### D6. Spoken response shape

Reply template (English, since the household's voice UX is English-primary):

- Specific stream, future: *"Cardboard collection is next Thursday, the 2nd of July."*
- Specific stream, today: *"Cardboard collection is today, Thursday."*
- Specific stream, tomorrow: *"Cardboard collection is tomorrow, Friday the 24th."*
- `next_any`: *"The next collection is refuse, on Tuesday the 26th of May."*
- `is_today`/`is_tomorrow` negative: *"No, cardboard is next on Thursday the 2nd of July."*
- Freshness failure: as in D5.

Composed deterministically — no LLM in the path. Uses existing `dispatch_confirmation` (per `weather.rs` precedent) for variable-length text TTS.

### D7. Test surface

- Unit tests for the date resolver: 12+ frozen-`today` cases across all streams and boundary days (week-of, Sunday, Christmas Day skip, biweekly-winter boundary).
- Loader tests: malformed YAML → startup error with the file path; missing current-year file → skill loads but every query returns freshness failure.
- Skill tests: regex claim, picker-routed claim, aggregator-tool dispatch.
- Snapshot/assembly test for the spoken response.

### D8. Yearly refresh ritual (out-of-band)

Captured in `docs/agents/waste-calendar-refresh.md`:

1. November: download `Abfallkalender YYYY.pdf` from the Küsnacht page (URL discovered by crawling the index page — the asset ID is not stable across years).
2. Hand-transcribe ~50 dates into `data/waste/kuesnacht_YYYY.yaml`. Visual diff against the previous year's YAML — most of the structure carries over.
3. `cargo test -p radiobox-orchestrator waste` — the resolver unit tests cover constraint violations (e.g. a non-Thursday in `karton`).
4. Commit. Deploy at the next routine release.

We deliberately do not automate step 1–2. The spikes showed automation here either fabricates dates (LLM) or is brittle (regex-on-PDF). A 5-minute yearly chore with high accuracy beats a 300-LoC scraper with low accuracy.

## Risks / Trade-offs

**Annual chore drift** → Mitigation: the freshness-failure reply names the year explicitly and the orchestrator logs a startup warning if the embedded YAML's year is older than `today`. A missed update produces a loud, dated message ("calendar needs updating for 2027"), not silent staleness.

**Hand-transcription typo** → Mitigation: the constraint tests in the resolver assert all Karton/Papier dates are Thursdays, counts match the document's stated cadence (8/year), and dates fall within `year`. A typo that shifts a date by a day-of-week is caught at `cargo test` time.

**New stream gets added to the municipal calendar** → Mitigation: the YAML schema is open to new top-level keys; the refresh doc reminds the transcriber to compare stream-types against the previous year's YAML.

**Vocabulary gap (family uses a phrasing we didn't anticipate)** → Mitigation: per `feedback_picker_corpus_actual_family_phrasings`, we only add the rows the family actually says. Adding a new phrasing is a 1-line edit; the skill is wired to the picker the same way other skills are.

**Multi-municipality pressure** → Mitigation: the YAML schema is single-municipality on purpose. If a second household is ever added (memory says no, single-household), it'd be a `kuesnacht_YYYY.yaml` + `othertown_YYYY.yaml` and a `preferences.municipality` selector — but that's deferred until it's a real need, not a hypothetical.

**Spec / picker corpus drift** → Mitigation: this change ships its picker corpus additions and aggregator-tool registration in the same delta to `skill-routing`.

## Migration Plan

No migration. New skill, new YAML, no replacement of existing behavior. Roll-out:

1. Merge the change.
2. Pi + UTM rebuild orchestrator container on next deploy (no new images, no Quadlet changes).
3. Smoke-test on UTM: "Hey Jarvis, when is the next paper collection?" → expected reply.
4. Same on Pi after the next routine deploy.

Rollback: revert the commit; orchestrator rebuild drops the skill. No state to clean up.

## Open Questions

- **Auto-fetch new PDF**: do we want a yearly cron (or just a script in `deploy/`) that downloads the new PDF and opens it for a human transcription, vs. relying on a calendar reminder alone? Either way the human is in the loop — the question is whether we want a one-button-prompt. Defer to apply phase.
- **Sonderabfallmobil**: include the 3 Küsnacht-location dates only, or also the regional Erlenbach/Zollikon/Zumikon stops? Default in this design: Küsnacht-only. Trivial to add the others if asked.
- **Bilingual response**: spoken reply defaults to English. If the family asks "wann ist die nächste Kartonsammlung?" should the reply be German? Current decision: keep English replies (consistent with rest of system); revisit if family asks in German more than once.

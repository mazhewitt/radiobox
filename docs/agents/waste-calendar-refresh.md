# Waste calendar — yearly refresh ritual

The waste-collection skill (`crates/radiobox-orchestrator/src/skills/waste_collection/`) answers
voice questions about the Küsnacht municipal waste schedule. It reads from a hand-curated YAML
embedded in the orchestrator binary — one file per calendar year.

This doc captures how to roll the calendar forward each year. The skill makes its data dependency
visible: when today is past the last date the embedded YAML can answer for, the spoken reply names
the year that needs updating and the orchestrator logs a startup warning. That's the prompt to do
this refresh.

## When

**Every November.** The municipality publishes the next year's PDF in October/November. Run this
ritual before the year flips so the household isn't talking to a stale calendar in January.

There is no automation. Two spikes before this skill was designed established that the local LLM
(gemma4:e4b) cannot extract calendar dates reliably from the PDF — it fabricates ~50% of entries
even with an explicit "all Thursdays" constraint. A 5-minute yearly chore by a human beats a
brittle scraper.

## Steps

### 1. Download the new PDF

Visit the Küsnacht waste-management page:
https://www.kuesnacht.ch/gemeinde/verwaltung/abteilungen/tiefbau-und-sicherheit/abfall-und-entsorgung.page/1038

Find the link labelled `Abfallkalender YYYY.pdf` and download it. The hosted asset ID is not stable
across years, so a hard-coded URL would rot — visit the page each time.

Save the PDF somewhere durable for diff-checking (e.g. `~/Downloads/` or attached to the OpenSpec
change that records the refresh).

### 2. Transcribe into a new YAML

Copy the previous year's file as a starting point — most of the structure carries over:

```
cp crates/radiobox-orchestrator/data/waste/kuesnacht_<prev>.yaml \
   crates/radiobox-orchestrator/data/waste/kuesnacht_<new>.yaml
```

Open the new YAML and the PDF side-by-side. Update every section (or parse the PDF's text layer by
script, checking each grid cell's day and weekday — that is how 2027 was done. Either way,
cross-check every list against the legends on page 1 and the table on page 2):

- **`year`** — the new calendar year.
- **`karton`** (8 dates, all Thursdays) — from the "Karton" legend block at the bottom of page 1.
- **`papier`** (8 dates, all Thursdays) — from the "Papier" legend block.
- **`christbaum`** (3 dates) — from the "Christbäume" legend.
- **`sonderabfall_kuesnacht`** — Küsnacht-location stops only (Sammelstelle Gartenstrasse), from
  the table on page 2. Skip the regional Erlenbach / Zollikon / Zumikon / Zollikerberg rows.
- **`kehricht.skipped`** — every `Ausfalltag` listed under the Kehricht legend (2026 had four, 2027
  two — copy what the PDF lists).
- **`gruengut.winter_dates`** — every Wednesday in January, February, and December that has a `D`
  mark in the page-1 grid. The municipality runs biweekly in winter; the specific dates can shift
  year-to-year so don't copy the previous year's dates blind.
- **`laub.window`** — the two dates from the Laub legend ("X. Oktober bis Y. Dezember").

If a new stream appears in the calendar (rare), add it both here and in
`crates/radiobox-orchestrator/src/waste_schedule.rs` (the `Stream` enum and `WasteSchedule` struct).
This is a code change — coordinate with the skill author.

### 3. Wire the new year into the loader

Open `crates/radiobox-orchestrator/src/waste_schedule.rs` and add a row to `EMBEDDED`:

```rust
const EMBEDDED: &[(i32, &str)] = &[
    (2026, include_str!("../data/waste/kuesnacht_2026.yaml")),
    (2027, include_str!("../data/waste/kuesnacht_2027.yaml")),
];
```

Keep old years embedded. Every question picks its year from the date it is asked, and a stream with
no date left this year continues into next year's file — so once next year is embedded, December
questions ("next cardboard?") already answer with January dates, and nothing needs a restart on
1 January.

### 4. Run the constraint tests

```
cargo test -p radiobox-orchestrator waste_schedule:: -- --nocapture
```

These tests assert:

- All Karton dates are Thursdays. (Eight of them.)
- All Papier dates are Thursdays. (Eight of them.)
- All Grüngut `winter_dates` are Wednesdays.
- Every date in the file falls inside the declared year.
- Three Christbaum dates.

They run against every embedded year, so the new file is checked as soon as it is in `EMBEDDED`.

A typo that shifts a date by a day will fail these tests at `cargo test` time, before it ever
reaches the household.

### 5. Resolver tests

No change needed. The resolver and roll-over tests pin their own dates and build the year sets they
need (2026 + 2027 explicitly), so adding a year does not move them; only the constraint tests above
read the new file. Keep old years embedded.

### 6. Commit and deploy

One commit per year is fine:

```
git add crates/radiobox-orchestrator/data/waste/kuesnacht_<YYYY>.yaml \
        crates/radiobox-orchestrator/src/waste_schedule.rs
git commit -m "waste: ship the <YYYY> Küsnacht schedule"
```

Deploy via the normal Pi + Fusion VM Quadlet path. No new images, no Quadlet changes — the YAML is
embedded in the orchestrator binary via `include_str!`, so it ships with the rebuilt container.

### 7. (Out of band) Personal-calendar reminder

This is a yearly chore. Drop a recurring reminder in your personal calendar — early November is a
good target — that links back to this doc. The orchestrator's startup warning is a safety net, not
a primary prompt; it fires on a November/December boot when next year's file is missing, and on
any boot in a year that has no file.

## What if the new PDF is delayed?

Questions keep working until a stream runs out of dates in the current year's file. After that (and
on every question once the year has turned without a file) the skill replies with the freshness
failure:

> "I don't have collection dates after `<last covered date>`. The waste calendar needs updating for
> `<year+1>`."

…and the orchestrator logs `no waste-collection schedule embedded for <year>` on cold start — for
next year from 1 November, for the current year once it has begun. Loud, dated, actionable — by
design.

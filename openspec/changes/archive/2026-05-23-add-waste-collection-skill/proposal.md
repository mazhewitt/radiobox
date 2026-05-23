## Why

The household wants to ask Jarvis "when is the next cardboard collection?" and similar questions about the Küsnacht municipal waste calendar (Karton, Papier, Kehricht, Grüngut, Christbaum, Laub). The data is published only as a yearly German-language PDF — no ICS, no API. Two spikes against the local LLM established that gemma4:e4b cannot do calendar date arithmetic reliably: query-time QA returned ~6/8 wrong (confidently fabricating past dates), and one-shot JSON extraction hallucinated ~50% of the date entries despite an explicit "all Thursdays" constraint. The simplest path that works is a hand-curated YAML refreshed once a year.

## What Changes

- New voice skill `waste_collection` answering "when is the next <stream>?" for the configured household calendar.
- New YAML schedule file shipped with the orchestrator (`data/waste/kuesnacht_YYYY.yaml`), containing the absolute Karton/Papier/Christbaum/Sonderabfall dates plus the recurring rules (and exceptions) for Kehricht/Grüngut/Laub.
- Stream-vocabulary mapping that accepts both English ("cardboard", "paper", "rubbish", "green waste", "garden waste") and German ("Karton", "Papier", "Kehricht", "Grüngut") family phrasings.
- Visible-failure freshness check: when today is past the last date the YAML can answer for, the skill replies "I don't have collection dates after <last covered date> — the calendar file needs updating" rather than guessing.
- Picker corpus rows for the actual family phrasings (real, not synthetic).
- Aggregator-tool registration so audio-degraded turns also reach this skill.
- Yearly ritual documented in `docs/agents/waste-calendar-refresh.md` (download new PDF, transcribe ~50 dates into the next year's YAML, commit, deploy).

## Capabilities

### New Capabilities
- `waste-collection-schedule`: voice-queryable lookup of the next household waste-collection date by stream, backed by a hand-curated municipal calendar.

### Modified Capabilities
- `skill-routing`: register `waste_collection` with picker and aggregator surfaces; add the regex/keyword route so audio-degraded turns still reach it.

## Impact

- **Code**: new `crates/radiobox-orchestrator/src/skills/waste_collection.rs` (~150 LoC including tests); registration in `skills/registry.rs` and `skills/picker.rs` corpus.
- **Data**: new directory `crates/radiobox-orchestrator/data/waste/` with `kuesnacht_2026.yaml`. The crate already embeds resources via build scripts/`include_str!` patterns — confirm in design.md.
- **Specs**: new `openspec/specs/waste-collection-schedule/spec.md`; delta to `openspec/specs/skill-routing/spec.md`.
- **Docs**: new `docs/agents/waste-calendar-refresh.md` describing the yearly transcription ritual and verification checks.
- **Dependencies**: none new at runtime — `chrono` is already present. YAML parsing via `serde_yaml` (already in workspace).
- **Deployment**: Pi + UTM via the existing Quadlet path; no new services, no VM dependencies, no VPN requirement (all data is local).
- **Scope guardrail**: single-household Küsnacht only. The YAML schema is shaped around one calendar; deliberately not generalizing to multi-municipality. See `project_deployment_single_household` memory.

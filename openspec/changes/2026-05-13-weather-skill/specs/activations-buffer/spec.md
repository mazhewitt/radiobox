## MODIFIED Requirements

### Requirement: JSON schema for activation records

Each `<stem>.json` SHALL conform to the `radiobox.activation/v1` schema. Field names, casing, and nesting MUST match exactly so future replay tooling and the skills router can read records produced before and after the skills-router (roadmap S2) refactor without migration.

```json
{
  "schema": "radiobox.activation/v1",
  "turn_id": "<uuid v4>",
  "recorded_at": "<RFC 3339 UTC, millisecond precision>",
  "asr": {
    "engine": "<model id, e.g. whisper.cpp/ggml-base.en>",
    "transcript": "<lowercased, whitespace-stripped transcript>",
    "dur_ms_server": 121
  },
  "intent": {
    "skill": "<skill id, kebab-case>",
    "via": "regex" | "llm" | "none",
    "command": "<tool name, e.g. play_live_radio>",
    "args": { "<arg>": "<value>", "...": "..." }
  },
  "outcome": "success" | "error" | "refused",
  "total_ms": 1843,
  "error": "<short error message, present only when outcome != success>"
}
```

The `asr` object SHALL be `null` when ASR did not run for the turn. The `intent` object's `command` and `args` SHALL be `null` when no tool call was produced.

`intent.skill` SHALL be the kebab-case `id()` of the skill that produced the command. The recognised values are `playback-control`, `timer`, `stop-everything`, `now-playing`, `shopping-list`, `weather`, and `bbc`. New skills added by later slices SHALL extend this set; consumers MUST treat unknown skill ids as forward-compatible additions rather than errors.

`intent.via` SHALL be `"regex"` when the dispatching skill matched the utterance through its regex routes, `"llm"` when the dispatching skill produced the command through a *tool-selection* LLM call (either as a primary path or as a per-skill fallback), and `"none"` when no skill matched and no tool call was produced. LLM calls used for **prose composition** (e.g. the weather skill's Gemma summarisation of an already-fetched forecast) SHALL NOT promote `intent.via` to `"llm"` — the via field describes the path that produced the *command*, not whether an LLM was involved anywhere in the turn.

Activation records produced before the skills-router slice landed carry `intent.skill: "monolithic"` and `intent.via` populated from the request shape. Replay tooling MUST accept both the pre-S2 (`"monolithic"`) and post-S2 (per-skill id) values when reading the v1 schema.

The schema field MUST be the literal string `"radiobox.activation/v1"` so a future v2 reader can branch on it.

#### Scenario: ASR-regex fast-path record carries ASR + per-skill intent

- **WHEN** a `/listen` for "play radio four" is dispatched via the ASR-regex fast path
- **THEN** the record's `asr.transcript` contains `"play radio four"`
- **AND** `asr.engine` is non-empty
- **AND** `asr.dur_ms_server` is a positive integer
- **AND** `intent.skill` equals `"bbc"`
- **AND** `intent.via` equals `"regex"`
- **AND** `intent.command` equals `"play_live_radio"`
- **AND** `intent.args.station` is the canonical station identifier
- **AND** `outcome` equals `"success"`
- **AND** `error` is absent

#### Scenario: Timer regex record carries per-skill intent

- **WHEN** a `/listen` for "set a five minute timer" matches the `TimerSkill` regex
- **THEN** `intent.skill` equals `"timer"`
- **AND** `intent.via` equals `"regex"`
- **AND** `intent.command` equals `"start_timer"`
- **AND** `intent.args.duration_secs` equals `300`

#### Scenario: Playback control regex record carries per-skill intent

- **WHEN** a `/listen` for "pause" matches the `PlaybackControlSkill` regex
- **THEN** `intent.skill` equals `"playback-control"`
- **AND** `intent.via` equals `"regex"`
- **AND** `intent.command` equals `"playback_control"`
- **AND** `intent.args.action` equals `"pause"`

#### Scenario: BBC fallthrough LLM record carries per-skill intent

- **WHEN** a `/listen` for an open-vocab title falls through to `BbcSkill`'s LLM path
- **THEN** `intent.skill` equals `"bbc"`
- **AND** `intent.via` equals `"llm"`
- **AND** `intent.command` and `intent.args` reflect the Gemma tool call

#### Scenario: Weather LLM record carries per-skill intent

- **WHEN** a `/listen` for "what's the weather today" routes through Gemma's `weather_query` tool call
- **THEN** `intent.skill` equals `"weather"` (the `attributed_skill` set by `weather::dispatch_weather`, not the dispatching `"llm_fallthrough"` slot)
- **AND** `intent.via` equals `"llm"` (Gemma selected the tool)
- **AND** `intent.command` equals `"weather_query"`
- **AND** `intent.args.horizon` is one of `"today"`, `"tomorrow"`, `"this_week"`
- **AND** `intent.args.location` is the resolved location name
- **AND** the subsequent Gemma prose-composition call SHALL NOT change `intent.via` — that is not a tool-selection call

#### Scenario: Validation-failure record carries outcome=error and no intent

- **WHEN** a `/listen` request has a malformed multipart body
- **THEN** the record's `intent.command` and `intent.args` are `null`
- **AND** `intent.skill` is `null`
- **AND** `intent.via` equals `"none"`
- **AND** `outcome` equals `"error"`
- **AND** `error` carries a short non-empty string

#### Scenario: Pre-S2 record is still readable

- **WHEN** replay tooling reads an activation record whose `intent.skill` equals `"monolithic"`
- **THEN** the record is treated as a valid `radiobox.activation/v1` record produced before the skills-router slice
- **AND** the tooling SHALL NOT reject the record on the basis of the legacy skill id

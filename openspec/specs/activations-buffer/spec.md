# activations-buffer Specification

## Purpose
TBD - created by archiving change activations-buffer. Update Purpose after archive.
## Requirements
### Requirement: Capture every wake-triggered utterance to disk when enabled

When the activations buffer is enabled, the orchestrator SHALL persist a record of every `/listen` request (success and failure) to a configured local directory before the request handler returns. Each record SHALL consist of two files sharing a common stem: `<stem>.wav` carrying the original request audio, and `<stem>.json` carrying the structured metadata defined by the schema requirement below. The stem SHALL embed a sortable UTC timestamp and the first 8 characters of the turn UUID so two records produced in the same millisecond do not collide.

The writer SHALL be fire-and-forget: queueing a record MUST NOT block the user-facing response or extend any latency span. If the underlying write or rename fails, the failure SHALL be logged at `warn` level and the request SHALL still complete normally.

When the activations buffer is disabled (via explicit per-host opt-out), no records SHALL be written and no I/O SHALL be performed.

#### Scenario: Enabled by default

- **WHEN** the orchestrator starts with no `RADIOBOX_ACTIVATIONS_*` env vars set
- **THEN** `RADIOBOX_ACTIVATIONS_ENABLED` defaults to `true`
- **AND** records are written for every `/listen` request under the default directory

#### Scenario: Per-host opt-out disables writes

- **WHEN** the orchestrator starts with `RADIOBOX_ACTIVATIONS_ENABLED=false`
- **THEN** no files are written under any activations directory regardless of `/listen` traffic
- **AND** no startup log line claims activations are being captured

#### Scenario: Enabled host writes a record per /listen

- **WHEN** activations are enabled and a `/listen` request completes (success or error)
- **THEN** exactly one stem appears under the configured directory
- **AND** the stem has both a `.wav` file (the request audio bytes) and a `.json` file (the metadata)
- **AND** the stem matches the pattern `YYYY-MM-DDTHH-MM-SS-mmmZ_<8-hex>` where the hex is the first 8 chars of the turn UUID

#### Scenario: Writer failure does not break /listen

- **WHEN** the configured activations directory is read-only or full
- **AND** a `/listen` request completes
- **THEN** the response is unchanged from the disabled case (correct status code, correct body)
- **AND** a `warn`-level log line names the file that failed to write

### Requirement: JSON schema for activation records

Each `<stem>.json` SHALL conform to the `radiobox.activation/v1` schema below. Field names, casing, and nesting MUST match exactly so future replay tooling and the skills router can read records produced before and after the skills-router (roadmap S2) refactor without migration.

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

The `asr` object SHALL be `null` when ASR did not run for the turn (e.g. `RADIOBOX_ASR_ENABLED=false`, or ASR failed and the request fell back to audio→gemma without producing a transcript). The `intent` object's `command` and `args` SHALL be `null` when no tool call was produced (e.g. validation failure before voice intent ran).

`intent.skill` SHALL be the kebab-case `id()` of the skill that produced the command. The recognised values are `playback-control`, `timer`, `stop-everything`, `now-playing`, `shopping-list`, `weather`, `maths`, and `bbc`. New skills added by later slices SHALL extend this set; consumers MUST treat unknown skill ids as forward-compatible additions rather than errors.

`intent.via` SHALL be `"regex"` when the dispatching skill matched the utterance through its regex routes OR via a deterministic in-skill parser (the `MathsSkill` parser-hit path is `"regex"`), `"llm"` when the dispatching skill produced the command through a *tool-selection* LLM call (either as a primary path or as a per-skill fallback — `MathsSkill`'s Gemma fallback path is `"llm"`), and `"none"` when no skill matched and no tool call was produced. LLM calls used for **prose composition** (e.g. the weather skill's Gemma summarisation of an already-fetched forecast) SHALL NOT promote `intent.via` to `"llm"` — the via field describes the path that produced the *command*, not whether an LLM was involved anywhere in the turn.

`intent.command` for the maths skill SHALL be one of `"calculate"` or `"convert"`. Consumers reading the v1 schema MUST treat unknown command names as forward-compatible additions.

Activation records produced before the skills-router slice landed carry `intent.skill: "monolithic"` and `intent.via` populated from the request shape. Replay tooling MUST accept both the pre-S2 (`"monolithic"`) and post-S2 (per-skill id) values when reading the v1 schema.

The schema field MUST be the literal string `"radiobox.activation/v1"` so a future v2 reader can branch on it.

#### Scenario: ASR-regex fast-path record carries ASR + per-skill intent

- **WHEN** a `/listen` for "play radio four" is dispatched via the ASR-regex fast path
- **THEN** the record's `asr.transcript` contains `"play radio four"` (lowercased, no surrounding whitespace)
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

#### Scenario: Maths parser-hit record carries intent.via="regex"

- **WHEN** a `/listen` for `"twenty percent of eighty"` is picker-routed to `maths` and the in-skill deterministic parser matches
- **THEN** `intent.skill` equals `"maths"`
- **AND** `intent.via` equals `"regex"` (the deterministic parser path is the regex tag)
- **AND** `intent.command` equals `"calculate"`
- **AND** `intent.args.expression` equals `"(20/100)*80"`
- **AND** `outcome` equals `"success"`

#### Scenario: Maths Gemma-fallback record carries intent.via="llm"

- **WHEN** a `/listen` for `"what is two thousand four hundred and seventeen divided by three"` is picker-routed to `maths`, the parser misses, and the Gemma fallback emits a `calculate` tool call
- **THEN** `intent.skill` equals `"maths"`
- **AND** `intent.via` equals `"llm"`
- **AND** `intent.command` equals `"calculate"`
- **AND** `intent.args.expression` reflects Gemma's normalised expression

#### Scenario: Maths fallback-template record carries outcome=refused

- **WHEN** a maths-routed turn falls through to the polite-fallback template (parser missed and Gemma returned empty / invalid)
- **THEN** `intent.skill` equals `"maths"`
- **AND** `intent.via` equals `"llm"`
- **AND** `outcome` equals `"refused"`
- **AND** `error` SHALL be absent (refusal is not an error)

#### Scenario: Maths convert record carries from/to units

- **WHEN** a `/listen` for `"how many cups in 500 ml"` is picker-routed to `maths` and the parser matches
- **THEN** `intent.command` equals `"convert"`
- **AND** `intent.args.value` equals `500`
- **AND** `intent.args.from_unit` equals `"ml"`
- **AND** `intent.args.to_unit` equals `"cup"` (the canonical unit id; the spoken plural `"cups"` is an alias)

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

### Requirement: Rolling FIFO eviction with configurable cap

The buffer SHALL maintain at most `RADIOBOX_ACTIVATIONS_CAP` stems on disk (default 100). After every successful write, the writer SHALL list the directory, group files by stem, sort stems descending by name (which is descending by timestamp because the timestamp is the first part of the stem), keep the newest `cap` stems, and delete every file belonging to any older stem. Eviction SHALL hold a per-writer mutex so two concurrent records cannot race the count.

#### Scenario: Eviction enforces the cap

- **WHEN** `cap = 100` and the writer has just persisted record number 105
- **THEN** the directory contains exactly 100 stems
- **AND** the 5 oldest-by-timestamp stems have been removed
- **AND** every remaining stem has both its `.wav` and `.json` files intact

#### Scenario: Cap is configurable at startup

- **WHEN** the orchestrator starts with `RADIOBOX_ACTIVATIONS_CAP=20`
- **THEN** the eviction policy keeps 20 stems instead of 100
- **AND** the 21st write triggers deletion of the oldest stem

### Requirement: Oversized WAVs are dropped, not truncated

To prevent a stuck microphone or pathological client from filling local disk, the writer SHALL refuse to persist any record whose `wav` bytes exceed `RADIOBOX_ACTIVATIONS_MAX_WAV_BYTES` (default 400 000 bytes ≈ 12.5 s at 16 kHz mono 16-bit PCM). Refusal SHALL be a no-op for that record (no `.wav`, no `.json`) plus an `info`-level log line naming the byte count. The user-facing `/listen` response SHALL be unaffected.

The writer SHALL NOT attempt to truncate or re-encode the audio — preserving original bytes is the whole point of the capture; a truncated record would lie about what the mic heard.

#### Scenario: Oversized WAV is silently skipped

- **WHEN** a `/listen` request carries 500 000 bytes of WAV data and `max_wav_bytes` is 400 000
- **THEN** no `.wav` and no `.json` file is written for that turn
- **AND** an `info` log line names the dropped byte count and the turn id
- **AND** the `/listen` response itself is unchanged from a normal turn

### Requirement: Records are local-only and never synced

The buffer SHALL write to a host-local path. The default path on container deployments SHALL be `/var/lib/radiobox/activations`, mounted from a named Podman volume `radiobox-activations`. The default path on bare laptop dev runs SHALL be `~/radiobox/activations`. The directory SHALL NOT be on any cloud-synced location. The dev-default path SHALL appear in `.gitignore`.

The orchestrator SHALL NOT expose any HTTP endpoint that reads, lists, or transmits activation data in this slice. Any future replay or eval tooling MUST be a separate proposal that explicitly extends this capability.

#### Scenario: Container deploy mounts the named volume

- **WHEN** the orchestrator container is started by its Quadlet unit
- **THEN** `/var/lib/radiobox/activations` exists inside the container and is writable by the orchestrator process
- **AND** `podman volume ls` on the host lists `radiobox-activations`
- **AND** restarting the container preserves any files previously written under that path

#### Scenario: No HTTP read surface

- **WHEN** the orchestrator is running with activations enabled
- **THEN** there is no route on the orchestrator that returns activation file contents, lists activation filenames, or streams the activations directory
- **AND** retrieving captured data requires direct host filesystem access (e.g. `podman exec` or volume inspection)


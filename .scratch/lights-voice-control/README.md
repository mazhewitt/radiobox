# Voice control of kitchen + balcony lights (Shelly + Hue)

Status: shipped — see `openspec/changes/control-lights-skill/` for the full record.
Promoted: 2026-05-24 → openspec change `control-lights-skill`
Implemented: 2026-05-25 (cargo green, awaiting Pi smoke test §11)
Reported: 2026-05-24
Reporter: mazda

## What

Two utterances, two backends:

- "Turn the kitchen lights on" / "kitchen lights off" → **Shelly** (kitchen fixtures already on Shelly relays)
- "Turn the balcony lights on" / "balcony lights off" → **Hue** (balcony fixtures already on Hue)

MVP is binary on/off for those two named zones. Dimming, scenes, colour, and state queries are explicitly v2.

## Why this matters

Hands-busy kitchen + fixed-install household ([`project_deployment_single_household`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_deployment_single_household.md)) is the textbook voice-lights use case. The user owns the hardware (Hue bridge, Shelly relays) and wants it wired into the existing wake → ASR → orchestrator path rather than reaching for a phone.

This is *depth-in-scope* (one more skill in the same kitchen), not breadth toward generic home control. The skill is named for what it does (`control_lights`), not a generic device abstraction.

## Suggested approach

### 1. New skill: `control_lights`

Add a single skill module under the orchestrator with a thin trait abstraction:

```rust
trait LightZone {
    async fn set(&self, on: bool) -> Result<()>;
}
```

Two implementations:

- `ShellyZone { ip, channel }` — Gen2 HTTP RPC (`POST /rpc/Switch.Set`). Local LAN, no auth in default config, single round-trip.
- `HueZone { bridge_ip, group_id, app_key }` — local Bridge REST API (`PUT /clip/v2/resource/grouped_light/<id>`). One-time button-press pairing to mint `app_key`; persist in the orchestrator config.

**Do not route through Home Assistant.** Single household, two devices — direct local API is one fewer daemon and one fewer hop.

### 2. Zone alias config

A small YAML next to other orchestrator config:

```yaml
zones:
  kitchen:
    backend: shelly
    ip: 192.168.2.xx
    channel: 0
  balcony:
    backend: hue
    group_id: <uuid>
spoken_aliases:
  kitchen: [kitchen, kitchen lights, the kitchen]
  balcony: [balcony, balcony lights, the balcony, outside]
```

Voice-first naming — what the user actually says, not what Hue/Shelly apps named them.

### 3. Deterministic regex pre-route (not LLM)

Per [`project_spotify_disambiguation`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_spotify_disambiguation.md), the utterance space for lights is tiny — maybe 10–15 templates cover 99% of MVP traffic. Cheaper, more debuggable, and faster than sending to Gemma.

Claim regex (rough): `\b(lights?|lamp)\b.*\b(on|off)\b` or `\b(turn|switch)\b.*\b(lights?|lamp)\b`. Zone extraction is a second pass against `spoken_aliases`.

Fall through to the aggregator (with `control_lights` as a real tool, per [`feedback_add_play_spotify_to_aggregator`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_add_play_spotify_to_aggregator.md) reasoning) for utterances the regex doesn't claim — protects against degraded ASR.

### 4. Latency + feedback

- **Silent ack** — the light *is* the confirmation. No canned WAV, no Piper TTS on success. Skipping the speak path is what makes this turn feel instant.
- **Speak on failure only** — `"the kitchen lights aren't responding"` if the Shelly or Hue call errors/times out.
- **Budget**: wake-end → bulb-changes under 500 ms. Shelly Gen2 HTTP local: ~50–150 ms. Hue Bridge local: ~100–250 ms. Well within budget without any optimisation.

### 5. Picker corpus

Synthetic rows are OK now per [`feedback_picker_corpus_actual_family_phrasings`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_corpus_actual_family_phrasings.md):

- "turn the kitchen lights on" / off
- "kitchen lights"
- "lights on in the kitchen"
- "turn the balcony lights on" / off
- "balcony on" / "balcony off"
- "turn off the balcony"

So that ASR-degraded turns still route to `control_lights` even when the regex pre-route misses.

## Acceptance (when promoted)

- "Turn the kitchen lights on/off" toggles the Shelly relay, no spoken reply, < 500 ms perceived latency.
- "Turn the balcony lights on/off" toggles the Hue group, no spoken reply, < 500 ms perceived latency.
- Hue/Shelly device unreachable → spoken error template names the zone.
- Regex pre-route handles the eight canonical phrasings without touching Gemma.
- Picker corpus contains rows that route to `control_lights` under degraded ASR.

## Out of scope (MVP)

- Dimming, brightness percent, colour, colour temperature.
- Scenes ("movie mode", "dinner", "cosy").
- State queries ("are the kitchen lights on").
- Additional rooms beyond kitchen + balcony.
- Home Assistant as a middle layer.
- Multi-room disambiguation logic — single household, two named zones, no overlap.
- Persistent state subscription (event push from Hue/Shelly). Query on demand only, and only if v2 needs it.

## Open questions

- Hue pairing: where does the `app_key` live? Probably orchestrator config alongside Spotify/BBC creds. One-time setup script (`make pair-hue` or similar) that prompts the user to press the Bridge button.
- Shelly auth: defaults to none on LAN; confirm the actual deployed relays' Gen (Gen1 uses `/relay/0`, Gen2 uses `/rpc/Switch.Set`).
- Should the regex pre-route live in the same place as the Spotify claim, or in the new skill module? Probably the latter, with the skill registering its claim pattern at startup — cleaner for adding more skills later.

## Related

- Spotify regex routing precedent: [`project_spotify_disambiguation`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_spotify_disambiguation.md)
- Picker-as-overlay: [`feedback_picker_as_overlay_not_replacement`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_as_overlay_not_replacement.md)
- Single-household scope: [`project_deployment_single_household`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_deployment_single_household.md)
- Hue local API: `https://developers.meethue.com/develop/hue-api-v2/`
- Shelly Gen2 RPC: `https://shelly-api-docs.shelly.cloud/gen2/`

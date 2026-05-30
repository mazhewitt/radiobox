## ADDED Requirements

### Requirement: Capability scope is BBC-only; the `podcast` marker noun routes Spotify

This capability SHALL cover only BBC podcast and on-demand programme resolution via BBC tier1 RSS feeds and tier3 browser fallback. It SHALL NOT cover Spotify shows, Apple podcasts, or any non-BBC podcast surface.

When the user utters the marker noun `podcast` adjacent to a target name (`the podcast <X>`, `<X> podcast`, `the <X> podcast`) or appends "on spotify" to a show name, routing SHALL be handled by the `spotify-playback` capability, not by this capability. The orchestrator SHALL NOT dispatch `play_audio` for such utterances, and the resolver's `podcasts.yaml` tier1 catalog SHALL NOT be consulted. This holds even when the named show happens to also exist in `resolver/podcasts.yaml` — the marker noun is treated as a behavioural signal (Spotify resume semantics) rather than a provider tag.

Utterances without the `podcast` marker and without "on spotify" continue to route to this capability via the existing `play_audio` tool and the resolver's merged tier1 + tier3 path, unchanged.

#### Scenario: "play in our time" routes to this capability

- **WHEN** the user utters "play in our time" with no `podcast` marker and no "on spotify"
- **THEN** the orchestrator routes via `play_audio`
- **AND** the resolver's tier1 leg SHALL short-circuit on `b006qykl` per the existing curated-catalog requirement
- **AND** this capability owns the response

#### Scenario: "play the in our time podcast" does NOT route to this capability

- **WHEN** the user utters "play the in our time podcast" or "play in our time on spotify"
- **THEN** the orchestrator routes to the `spotify-playback` capability
- **AND** no `play_audio` dispatch SHALL be made
- **AND** the resolver's `podcasts.yaml` tier1 catalog SHALL NOT be consulted
- **AND** this capability SHALL NOT be involved in the response

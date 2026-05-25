# Extend control_lights to all Hue rooms/zones

Status: needs-triage
Reported: 2026-05-25
Reporter: mazda
Related: openspec/changes/control-lights-skill/ (MVP shipped balcony only)

## What

The `control_lights` skill ships with two configured zones today — `kitchen` (Shelly) and `balcony` (Hue room). The Hue bridge currently exposes 9 rooms + 1 zone (10 grouped_lights total) — discovered during the pairing-tool smoke on 2026-05-25:

```
balcony           c769e484-…  room
Dining Area       89b206b7-…  zone
Dining Sofa       95c85d85-…  room
Lily Bedroom      98001129-…  room
Living Room       d8ec48bb-…  room
Master bedroom    08455da9-…  room
Over dining table 1a34c297-…  room
Play area         b0165020-…  room
Study             204d5fa6-…  room
torensroom        8fa55b63-…  room
```

The user wants every room voice-controllable: "study lights off", "master bedroom lights on", "dining area lights off", etc.

The MVP skill scaffolding handles this cleanly — adding a zone is just a YAML entry — but there are real design questions before enumerating all ten.

## Why this matters

The kitchen-and-balcony MVP closed the question "does the skill stack work?" The next question — "should every Hue room be voice-addressable?" — is a real UX call, not a code call. The bridge already knows the names; the question is whether the orchestrator should auto-expose all of them or stay opt-in per zone.

## Open questions (need user input before coding)

### Q1. Auto-expose all bridge groups, or stay explicit-per-zone?

Two options:

**(a) Explicit YAML list (current)** — operator adds each zone to `radiobox_lights_zones` in `pi.yml`. Adding "Study" means one YAML entry + re-deploy. Renaming a room in the Hue app doesn't break anything until the operator updates the YAML.

**(b) Auto-discover all groups, opt-out per zone** — orchestrator builds a zone for every `grouped_light` it discovers from the bridge, unless the YAML says `skip: true`. Renaming a room in the Hue app automatically updates the voice surface.

The design.md explicitly rejected (b) for MVP because of three concerns that still apply:

1. **Spoken aliases**: a name like `Over dining table` isn't a great voice handle — the user will want to say "dining table lights on", which needs an alias. Aliases ARE per-zone YAML by construction.
2. **Action-at-a-distance**: a "Test" or "Setup" group accidentally left on the bridge becomes a voice surface.
3. **Routing claim regex is built from the alias set** — auto-expand-on-bridge-rename triggers a regex rebuild every time the orchestrator restarts, with invisible blast radius.

Reasonable middle ground: explicit-per-zone stays the default; provide a one-shot `make list-hue-zones` (or extend `make pair-hue`'s name-table output) that prints a YAML skeleton the operator can paste into `pi.yml`. (The pair tool already prints the table to stderr — just needs YAML formatting.)

### Q2. Naming collisions with non-lighting voice surfaces

The current claim regex is `\b(lights?|lamp)\b` + `\b(on|off)\b` + alias. A room named "Living Room" makes "living room lights off" claim cleanly. But:

- A room named "Music" or "Speaker" would collide with Spotify/BBC patterns (the `before:` ordering protects against this — but only because lights claims first; the precedence relies on the operator not naming rooms in ways that fight the music regex).
- A room named "Timer" would shadow nothing today (timer regex requires the literal word `timer`), but the principle is "operator-set room names enter the voice routing surface".

This is more of a warning than a blocker — but worth a brief check of all 10 names before opt-in.

### Q3. Multi-floor / household-overlapping zones

Most of the visible bridge groups are rooms in the wider house, not the kitchen Pi's earshot:
- `Master bedroom`, `Lily Bedroom`, `torensroom`, `Study`, `Play area` — far from the kitchen.

Two postures:
- **Voice-controllable from anywhere on the Pi's mic** (current trajectory). Useful for "study lights off when I come down to the kitchen" — the exact scenario in the MVP's design discussion.
- **Restrict to "voice-zones I want to control from the kitchen"** — a subset.

These are not exclusive; you can pick a curated set in YAML.

### Q4. Naming canonicalisation

Bridge names have mixed case + spaces: `Master bedroom` (lowercase 'bedroom'), `Dining Area` (title case), `torensroom` (no space, lowercase). The orchestrator already lowercases for matching, but the canonical name the orchestrator SPEAKS back ("master bedroom lights on") will sound odd vs the YAML's `name:`. Should YAML enforce all-lowercase canonical names regardless of bridge spelling?

## Suggested approach

Once Q1–Q4 are answered:

1. Extend `make pair-hue` (or add `make list-hue-zones`) to emit a YAML skeleton: `- name: <lowercase> \n hue_name: <bridge name> \n backend: hue \n aliases: []`. Operator pastes into `pi.yml`, fills aliases.
2. Per-zone, decide naming + aliases. For obvious ones:
   - `study` (alias: "the study", "upstairs study")
   - `master bedroom` (aliases: "our bedroom", "the master")
   - `lily bedroom` (aliases: "Lily's room", "Lily's bedroom")
   - `torensroom` → rename in Hue app to `Toren's bedroom` first (canonical bridge name), aliases: "Toren's room"
   - `living room` (aliases: "the lounge")
   - `dining area` (aliases: "the dining table", "the dining lights")
   - `over dining table` → fold into `dining area`? Or expose as a sub-zone? — needs UX call.
   - `dining sofa` → fold into `dining area`?
   - `play area` (aliases: "playroom")
3. Decide whether to retire any of the bridge groups before adding (e.g. consolidate `Dining Area` / `Dining Sofa` / `Over dining table` into one).
4. Add to `pi.yml`'s `radiobox_lights_zones`, redeploy, smoke each.

No code changes needed — the skill already handles N zones — purely config + naming decisions.

## Risks

- **Bridge name + alias surface grows**: more names → more chance an unrelated utterance accidentally trips a lights claim. The three-condition AND (lights-token + state-token + alias) helps but isn't bulletproof.
- **Bridge connectivity becomes more load-bearing**: 1 Hue zone today means 1 PUT per voice command. 9 Hue zones means … still 1 PUT per command (the per-zone group_id is resolved at startup). No actual extra runtime cost.
- **Operator forgets to redeploy after Hue-app rename**: cache becomes stale, the YAML reference still resolves (cache present, name matches), but the underlying group might no longer exist on the bridge. Detection: a Hue 404 → speak "aren't responding". Worth a follow-up "warn-on-cache-vs-bridge-diff" enhancement.

## What's already in place

- Skill module accepts N zones in YAML — no code change needed to add more.
- Hue group-name discovery + on-disk cache.
- Pair tool prints the discovery table to stderr.
- Alias-longest-first regex matching handles "outside lights" beating "outside".
- `find_by_canonical` correctly resolves canonical name from the LLM (aggregator path).

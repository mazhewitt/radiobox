## Context

`light-control` shipped as a binary on/off skill over two zones (kitchen Shelly, balcony Hue). Today the `LightZone` trait is `async fn set(&self, on: bool)` ([zone.rs:51](../../../crates/radiobox-orchestrator/src/skills/control_lights/zone.rs#L51)) and `HueZone::set` PUTs a fixed `{"on":{"on":on}}` body ([hue.rs:364](../../../crates/radiobox-orchestrator/src/skills/control_lights/hue.rs#L364)). This change bundles four `.scratch/` items that all converge on the same code/provisioning surfaces:

- `control-lights-set-colour` — colour/white/scene control
- `control-lights-all-hue-zones` — expose all Hue rooms
- `control-lights-hue-bridge-unreachable-at-boot-crash` — degrade not abort
- `hue-app-key-lifecycle-automation` — app_key into SOPS/Ansible

Constraints carried from the codebase: orchestrator-only (Phase 2), all light calls stay on the LAN (never via gluetun, never cloud), Pi mirrors UTM (one Quadlet shape), and the project preference is the simplest thing that works — the LLM must not invent colour values.

## Goals / Non-Goals

**Goals:**
- One trait/command shape that carries on/off + optional colour (xy), colour-temperature (mirek), and brightness, dispatched in a single Hue PUT.
- Deterministic colour resolution: LLM classifies + extracts slots; tables/functions compute xy/mirek/preset.
- Hue zone backends accept rich state; Shelly politely refuses colour with no side effect.
- All Hue rooms configurable by explicit per-zone YAML, with a discovery helper.
- Boot survives an unreachable bridge with no cache (degrade + periodic self-heal).
- app_key provisioned from SOPS so a Pi reinstall needs no manual file copy.

**Non-Goals:**
- Auto-discovering and auto-exposing every bridge group (rejected — alias/canonical naming and routing blast radius stay operator-controlled).
- A unified secrets refactor across Spotify token + WhatsApp creds + Hue (noted as a sibling problem; out of scope here — only the Hue key moves to SOPS).
- Per-bulb colour control or multi-bridge support.
- Mid-run `hue.auth_revoked` observability / `/health` surfacing (separate follow-up).

## Decisions

### D1: Widen `LightZone::set(on: bool)` to `set(&self, cmd: LightCommand)`
`LightCommand` is an enum/struct carrying the target: `On`, `Off`, or `Set { color: Option<ColorTarget>, brightness: Option<u8> }` where `ColorTarget` is `Xy(f64,f64)` or `Mirek(u16)` or a `Scene`. Backends implement what they can. Rationale: a single command type keeps the fan-out/outcome reporting (`ZoneOutcome`, partial-failure logging) unchanged and lets each backend decide support. Alternative considered — separate `set_color` trait method — rejected because it duplicates the dispatch/outcome plumbing and forces every call site to branch.

### D2: Resolution is deterministic; the LLM only classifies + extracts
A new `colour` module owns: the W3C named-colour table (name → sRGB hex), sRGB→xy conversion (sRGB → linear → XYZ → xy via Hue's documented gamut), the white-tone table (word → mirek + default brightness), the scene preset table (word → mirek/xy + brightness, optional dynamic effect), and the per-colour perceived-intensity brightness adjustment. The LLM/parser maps a raw `<description>` to one of {named-colour word, white-tone word, scene word, brightness modifier}. Rationale: predictable, testable, no hallucinated xy ([[feedback_no_overengineering]], [[feedback_piggyback_warm_gemma]] — reuse the warm chat surface, no second model). Alternative — LLM emits xy directly — rejected for unpredictability.

### D3: Parser handles verbosity and conflict before resolution
Trim filler to the resolvable slots; on conflict, the colour/white **noun** beats a contradicting **adjective** ("cold amber" → amber). The spoken confirmation reports canonical resolved slots, not the raw utterance. Fixed syntax: `"Setting the {zone} lights to {canonical-description}."` Rationale: matches the spec scenarios exactly and keeps confirmations stable regardless of phrasing.

### D4: Colour command implies on via a single PUT
The Hue v2 grouped_light PUT carries `on:true` + colour/mirek + dimming atomically, so a colour command on an off zone turns it on without a separate call. No read-modify-write of current state needed.

### D5: Shelly refusal is a backend capability check, not a routing exclusion
The skill still claims colour utterances for any configured zone; the chosen backend reports "colour unsupported", and the orchestrator speaks the refusal with **no** state change. Rationale: keeps routing simple (one claim path) and gives the user feedback rather than silently dropping or, worse, toggling the relay on. Alternative — exclude Shelly zones from the colour regex — rejected because the user still deserves a spoken "can't do that".

### D6: Degrade-on-boot extends the existing degrade policy
The 2026-06-05 missing-key degrade already boots Hue-disabled. This adds the sibling case: app_key present + bridge unreachable + no cache → skip Hue zones, warn, bind the listener. Genuinely-fatal stays fatal (malformed YAML, ambiguous name, **4xx auth**). Pair the degraded boot with a periodic re-discovery so the box self-heals when the bridge returns (no operator restart) — aligns with [[self-healing-unattended-operation]].

### D7: app_key in SOPS, rendered by Ansible; rotation tooling + runbook
Add the `{app_key, bridge_ip}` blob to the Pi SOPS inventory; the lights provisioning task renders it to the mount path (mode `0640`, root) when present, and is a no-op (non-destructive) when absent. `make rotate-hue` runs the pair flow and updates the SOPS entry behind a confirmation; `docs/runbooks/hue-rekey.md` documents the recipe. Rationale: eliminates the worst case (Pi reinstall = silent Hue death) for one inventory entry. The broader Spotify/WhatsApp secret unification is deliberately deferred.

## Risks / Trade-offs

- **Routing surface grows** (more rooms + colour/scene phrasings) → keep explicit per-zone YAML and the three-condition claim (light-token + target + alias); validate all room names against music/timer regexes before enabling.
- **Colour fidelity** (sRGB→xy is gamut- and bulb-dependent) → accept "close enough" for a voice toy; pin the conversion to Hue's documented method and unit-test a handful of anchor colours.
- **Scene "party mode" dynamic loop is heavier than a static PUT** → ship static scenes first; treat the dynamic loop as the one preset that may slip to a follow-up if the effect API proves fiddly.
- **Periodic re-discovery adds a background task** → cheap (one bridge GET on an interval); guard so it only runs while Hue is in the degraded-disabled state.
- **app_key now decryptable on the dev machine via SOPS** → matches existing household secret handling; acceptable.

## Migration Plan

1. Land the trait widening + colour module behind existing on/off behaviour (on/off tests stay green).
2. Add Hue rich-PUT + Shelly refusal; add colour/scene routing + confirmation.
3. Add degrade-on-boot + periodic re-discovery.
4. Add SOPS entry + Ansible rendering + `make rotate-hue` + runbook.
5. Deploy to UTM, smoke colour/scene + a newly-added room; then Pi. The app_key/Ansible task touches provisioning — run `make test-from-scratch-deployment` only if a new Quadlet/role file is added (rendering into an existing unit/env is re-applied every deploy and does not need it).
6. Rollback: the change is additive per-step; reverting the trait commit restores on/off-only. SOPS entry is inert if the rendering task is reverted.

## Open Questions

- **Category C preset catalogue**: which scenes ship v1 beyond "dim evening" / "party mode", and each one's mirek/brightness? (party-mode loop is the long pole.)
- **Per-colour brightness adjustment**: curated table for the few perceptually-dim colours (violet, navy…) with 50% default for the rest, or a luminance-derived formula?
- **No-match fallback phrasing**: when `<description>` resolves to none of A/B/C, does the skill stay silent (fall through) or speak "I don't know that colour"? (Spec currently falls through to the aggregator.)

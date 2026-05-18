## Why

`tighten-voice-turn-latency-budget` (archived 2026-05-18) cut scoped-LLM latency from ~4.2 s to ~1.0 s on `gemma4:e4b-nvfp4`, but on the Pi that win is realised only for utterances that regex-claim or contain an explicit scoped-skill keyword. Free-form prose that doesn't carry a keyword (e.g. *"find me a podcast about climate"*, *"put on something jazzy"*) still falls through to the aggregator at ~4.2 s. The picker (`crates/radiobox-orchestrator/src/skills/picker.rs`) is shipped, its weights file is baked into the orchestrator image (`Containerfile:70`), and UTM already runs it enabled in hybrid mode (`deploy/ansible/inventory/group_vars/laptop_vms.yml:70`). The Pi is the last host still on the default-OFF path. Flipping it is a host-config change, no code touch.

This is Phase 3 (Migration to on-VM containers) operational tuning on the Pi deployment target.

## What Changes

- Add three keys to `deploy/ansible/inventory/host_vars/radiobox-pi.yml`: `radiobox_skill_picker: "1"`, `radiobox_skill_picker_kind: "hybrid"`, `radiobox_skill_picker_confidence_threshold: "0.6"`.
- ADD one requirement to `pi-deployment` capability codifying "Pi orchestrator runs the skill picker in hybrid mode" — the durable contract for future re-deploys.
- No code changes. No other spec touches. No Rust/Node/Python edits.

## Capabilities

### New Capabilities
- (none)

### Modified Capabilities
- `pi-deployment`: ADD a requirement that the Pi orchestrator boots with `RADIOBOX_SKILL_PICKER=1`, `RADIOBOX_SKILL_PICKER_KIND=hybrid`, and `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD=0.6`. Captures the operational contract — without this, a future Pi reprovision could silently revert to the orchestrator.env.j2 default-OFF.

## Impact

- Affected file: `deploy/ansible/inventory/host_vars/radiobox-pi.yml` (three lines added).
- Affected spec: `openspec/specs/pi-deployment/spec.md` (one new ADDED requirement).
- Affected runtime: Pi orchestrator picks up the env vars on next `make deploy-pi` and routes unclaimed utterances through the hybrid picker (classifier first; LLM fallback below 0.6 confidence) into one of the four advertised scoped skills (weather, bbc, timer, shopping_list).
- Content tiers: unchanged.
- Risks: picker mis-routes. Mitigated by the `feedback_picker_as_overlay_not_replacement` invariant — the aggregator still carries every advertised tool as the safety net, so a misclassification cannot strand the user.
- Evidence and predicted latency impact: `.scratch/enable-skill-picker-on-pi-to-realise-aggregator-latency-win/README.md`.

## ADDED Requirements

### Requirement: Pi orchestrator runs the skill picker in hybrid mode

The Pi orchestrator container SHALL boot with the following environment variables set:

| Variable | Value |
|----------|-------|
| `RADIOBOX_SKILL_PICKER` | `1` |
| `RADIOBOX_SKILL_PICKER_KIND` | `hybrid` |
| `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD` | `0.6` |

These values SHALL be sourced from `deploy/ansible/inventory/host_vars/radiobox-pi.yml` (per-host override) so the Pi does not inherit the `orchestrator.env.j2` default-OFF (`radiobox_skill_picker | default('0')`). The picker weights file (`/var/lib/radiobox/picker_weights.json`) is already baked into the orchestrator container image; no separate weights deploy step is required.

This codifies the operational contract: free-form prose that doesn't regex-claim or scoped-keyword-claim SHALL be routed to one of the four picker-advertised scoped skills (weather, bbc, timer, shopping_list) via the cheap `think:false` scoped path rather than the slow aggregator path. The aggregator continues to carry every advertised tool as the safety net per the `feedback_picker_as_overlay_not_replacement` invariant, so a picker mis-route never strands the user.

#### Scenario: Pi boots with picker enabled in hybrid mode

- **WHEN** the orchestrator container starts on the Pi after `make deploy-pi`
- **THEN** `podman exec radiobox-orchestrator env | grep '^RADIOBOX_SKILL_PICKER'` returns `RADIOBOX_SKILL_PICKER=1`, `RADIOBOX_SKILL_PICKER_KIND=hybrid`, and `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD=0.6`
- **AND** the orchestrator log emits `RADIOBOX_SKILL_PICKER=1 — unclaimed utterances routed via skill-picker` at startup

#### Scenario: Unclaimed free-form utterance is routed via the picker on the Pi

- **WHEN** the Pi orchestrator receives an utterance via `/listen` that no regex-claim or scoped-keyword-claim matches (e.g. *"find me a podcast about climate"*)
- **THEN** the activations record's `route_path` is `picker`, not `aggregator`
- **AND** the activations record's `picker_kind` is one of `"classifier"` (classifier alone, confidence ≥ 0.6), `"classifier_fallback_llm"` (classifier below threshold, LLM picker fell back successfully), or `"llm"` (LLM-picker direct path, only when classifier weights are missing or `RADIOBOX_SKILL_PICKER_KIND=llm`)
- **AND** the `voice.intent` span emitted on that turn carries `attrs.scope = "scoped"` and `attrs.skill` equal to the picker-selected skill identifier (one of `weather`, `bbc`, `timer`, `shopping_list`)

#### Scenario: Free-form utterance via /say emits a scoped voice.intent span

- **WHEN** the Pi orchestrator receives a free-form utterance via `POST /say` with body `{"text": "find me a podcast about climate"}` (`/say` deliberately does not write activations rows — see `crates/radiobox-orchestrator/src/http.rs:444-452`)
- **THEN** the `voice.intent` span emitted on that turn carries `attrs.scope = "scoped"` and `attrs.skill` equal to the picker-selected skill identifier
- **AND** `dur_ms` on that span is consistent with the scoped (`think:false`) path (~1000 ms on `gemma4:e4b-nvfp4`), not the aggregator path (~4000 ms)

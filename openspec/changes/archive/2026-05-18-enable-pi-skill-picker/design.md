## Context

The picker code, the picker weights file, and the env-var plumbing are all in place. `crates/radiobox-orchestrator/src/config.rs:333` reads `RADIOBOX_SKILL_PICKER`; `crates/radiobox-orchestrator/Containerfile:70` bakes `picker_weights.json` into `/var/lib/radiobox/picker_weights.json`; `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2:37-44` renders the four picker env vars from Ansible variables with sensible defaults. UTM (`deploy/ansible/inventory/group_vars/laptop_vms.yml:70`) already overrides `radiobox_skill_picker: "1"`. The Pi (`deploy/ansible/inventory/host_vars/radiobox-pi.yml`) has no override and so inherits the `default('0')` in the template — picker stays off.

The `tighten-voice-turn-latency-budget` change just landed the scoped-LLM mechanics (native `/api/chat`, `think:false` on scoped skills) but deliberately scoped out flipping the picker because that's a host-config decision, not a code one. This change is that flip.

## Goals / Non-Goals

**Goals:**
- Pi production turns where ASR transcribes prose without a routing keyword stop paying the ~4.2 s aggregator-LLM cost and instead pay the ~1.0–1.6 s scoped path (classifier ≤50 ms + scoped LLM ~1000 ms, or LLM-picker fallback ~600 ms + scoped LLM ~1000 ms).
- The decision is captured as a `pi-deployment` requirement so a future Pi reprovision can't silently regress to default-OFF.

**Non-Goals:**
- Tuning the confidence threshold beyond 0.6 (the scratch-issue value; revisit only after live data).
- Picker weight retraining or corpus expansion (separate concern; would have its own change).
- Touching UTM (already enabled).
- Re-validating the latency win with a fresh corpus replay (the `tighten-voice-turn-latency-budget` baseline already covers the scoped path; this change just routes more traffic onto it).

## Decisions

**Land it at the host_vars layer, not group_vars/pi.yml.** Reason: UTM already overrides at group_vars (`laptop_vms.yml`) but the Pi has only one host (kitchen Pi — see memory `project_deployment_single_household`). Per-host override keeps the change minimal and avoids the temptation to widen scope to "all Pis" when there's only one. If a second Pi ever joins, lifting to `group_vars/pi.yml` is a one-line move.

**Hybrid kind, not Llm-only.** Reason: the scratch issue calls out `Llm` as the safer first step *if the weights file isn't in place*, but the file is already baked into the container image — hybrid degrades gracefully to LLM on classifier-low-confidence and is the configuration UTM has been running for some time. Picking the same kind the dev VM uses keeps the dev-prod surface symmetric.

**Confidence threshold 0.6, not the template default 0.7.** Reason: the scratch issue committed to 0.6 as the post-deploy target for free-form prose coverage. Higher thresholds bleed more utterances into the LLM-fallback path (slower, ~600 ms) rather than the classifier (~50 ms). 0.6 is a starting point — if mis-routes show up in activations, raise it.

**Codify in the `pi-deployment` spec, not `skill-routing`.** Reason: `skill-routing` already describes the *capability* (what the picker does when enabled). The thing being decided here is operational — *that the Pi enables it* — which is the deployment capability's territory. This keeps the spec deltas in their right home.

## Risks / Trade-offs

- **Picker mis-routes free-form utterance to wrong scoped skill** → Mitigation: invariant `feedback_picker_as_overlay_not_replacement` — the aggregator's tool union still carries every advertised tool, so even an audio-only / ASR-degraded turn always has a safety net. Mis-routes degrade response quality, never reachability.
- **Pi reprovision could revert silently** → Mitigation: the new `pi-deployment` ADDED requirement makes this a spec-level contract; a future drift would be visible in the next OpenSpec audit.
- **Classifier weights baked at image-build time go stale relative to family phrasing drift** → Mitigation: out of scope here; tracked separately and would surface as activations-buffer mis-route patterns.

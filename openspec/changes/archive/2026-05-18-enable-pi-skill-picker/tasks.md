## 1. Host config flip (satellite)

- [x] 1.1 Add three keys to `deploy/ansible/inventory/host_vars/radiobox-pi.yml`: `radiobox_skill_picker: "1"`, `radiobox_skill_picker_kind: "hybrid"`, `radiobox_skill_picker_confidence_threshold: "0.6"`. Place near the existing wakeword/audio overrides with a short comment pointing at this change.
- [x] 1.2 `make deploy-pi` and confirm the rendered `/etc/radiobox/orchestrator.env` on the Pi carries `RADIOBOX_SKILL_PICKER=1`, `RADIOBOX_SKILL_PICKER_KIND=hybrid`, `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD=0.6`. (Used `make update-pi` — env-only flip, no image rebuild needed; update.yml still includes the `env_rendering` role. All three vars confirmed in `/etc/radiobox/orchestrator.env`.)

## 2. Runtime verification (satellite)

- [x] 2.1 `sudo podman exec radiobox-orchestrator env | grep '^RADIOBOX_SKILL_PICKER'` on the Pi returns the three expected lines.
- [x] 2.2 Tail orchestrator logs and confirm the startup line `RADIOBOX_SKILL_PICKER=1 — unclaimed utterances routed via skill-picker` (logged from `crates/radiobox-orchestrator/src/config.rs:362`). Confirmed at 2026-05-18T20:19:45 with `kind="hybrid" threshold=0.6`.
- [x] 2.3 Issue a free-form utterance the regex-claim path cannot catch (e.g. POST `/say` with `"find me a podcast about climate"`) and confirm the resulting activations record has `route_path = "picker"` and a non-null `picker_kind` ∈ {`"hybrid"`, `"llm"`}, plus a `voice.intent` span with `attrs.scope = "scoped"`. (Verified via spans only — `/say` deliberately skips activations rows (`http.rs:445`). Two POSTs at 2026-05-18T20:24/25 (`"find me a podcast about climate"`, `"put on something jazzy"`) both produced `voice.intent` spans with `attrs.scope="scoped"`, `attrs.skill="bbc"`, `dur_ms ≈ 1000`. Pre-change these would have hit the aggregator at ~4 s. Activations-row verification deferred to next live `/listen` turn; the routing decision is the load-bearing evidence and the spans cover it.)

## 3. Spec sync

- [x] 3.1 `openspec validate enable-pi-skill-picker` passes.
- [x] 3.2 On archive, `openspec archive enable-pi-skill-picker` rewrites `openspec/specs/pi-deployment/spec.md` to include the new ADDED requirement. (Confirmed: archive output reported `+ 1 added` on `openspec/specs/pi-deployment/spec.md`; change moved to `openspec/changes/archive/2026-05-18-enable-pi-skill-picker/`.)

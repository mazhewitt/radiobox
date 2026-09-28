## Why

When the WhatsApp bridge is logged out (0 linked devices) it is fully down, and a shopping-list add currently says the same "I couldn't reach WhatsApp, please try again" as a transient outage. Retrying never helps a logged-out bridge; the user needs to know it must be re-paired. Source: `.scratch/whatsapp-bridge-stability/03-unpaired-vs-down-observability.md` (decided 2026-09-23: notice spoken only on a failed WhatsApp action, signal = sentinel written by the existing paired-check).

## What Changes

- `radiobox-whatsapp-paired-check.sh` maintains `/var/lib/radiobox/whatsapp-state/unpaired`: touched on a confirmed 0-device store, removed on a confirmed positive count and on a fresh pairing override (a deliberate re-pair; otherwise nothing re-runs the check after a successful scan and the sentinel would go stale), untouched on the fail-safe paths (probe error, no image ref).
- The directory is created by Ansible and bind-mounted read-only into the orchestrator Quadlet.
- On a bridge-Unreachable failure the orchestrator checks the sentinel (`RADIOBOX_WHATSAPP_UNPAIRED_SENTINEL`): present → speaks "WhatsApp is logged out and needs re-pairing"; absent → unchanged reply. Logs `whatsapp.failure=unpaired|down`. Envelope kind and HTTP status are unchanged.

## Impact

- Affected specs: `shopping-list-write` (ADDED requirement).
- Affected code: `crates/radiobox-orchestrator/src/{config.rs,http/shopping.rs,http/errors.rs}`, `crates/radiobox-voice/src/skill.rs`, `deploy/ansible/roles/env_rendering/{files/radiobox-whatsapp-paired-check.sh,tasks/main.yml}`, `deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2`.
- No resolver contract change.

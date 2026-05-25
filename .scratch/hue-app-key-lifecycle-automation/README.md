# Hue app_key lifecycle: rotation, re-pair, Pi reinstall

Status: needs-triage
Reported: 2026-05-25
Reporter: mazda
Related: openspec/changes/control-lights-skill/ (shipped MVP — manual provisioning)

## What

The orchestrator reads its Hue Bridge `app_key` from a JSON file at `/var/lib/radiobox/hue/hue-app-key.json` (path overridable via `RADIOBOX_HUE_APP_KEY_PATH`). The file is provisioned **manually today**:

1. Operator runs `make pair-hue ARGS="--import-existing ./hue-bridge-info.json"` (or the link-button flow) on the laptop.
2. Operator `scp`s the resulting `./hue-app-key.json` to the Pi.
3. Operator `sudo install -m 0640 -o root -g root` into the mount path.
4. Orchestrator picks it up at next boot.

This works for "first time we wire it up" (which we just did for the MVP) but it's a hand-tooled flow that goes stale fast. Three lifecycle events make it bite:

### Event A: Bridge re-pair (rare but happens)
- Hue Bridge firmware updates have historically not revoked app_keys, but **factory reset** definitely does, and the user reported the prior `rusty_hue_controller` integration eventually needed re-pairing.
- Symptom: orchestrator logs `hue group-name discovery` failing with 401, OR `LightZone::set` returns 401 → speaks "balcony lights aren't responding" every time.
- Current recovery: operator notices spoken failures, ssh-laptop, push button on bridge, run `make pair-hue`, scp the new file, restart orchestrator. ~5 mins if you know the recipe. Hours if you don't.

### Event B: Pi reinstall / re-image
- Ansible-driven, takes ~30 minutes for the full stack today.
- The `hue-app-key.json` file is NOT part of the Ansible inventory — it's per-host secret material that lives on the operator's laptop (or the previous Pi image, lost). After a reinstall the orchestrator boots with the Hue zone configured but the app_key file missing → **hard boot failure** ("hue app_key file at /var/lib/radiobox/hue/hue-app-key.json is missing"), no orchestrator until the operator remembers to re-ship it.
- Equivalent of the Spotify token file lifecycle (which is currently exactly as fragile — and would benefit from the same fix).

### Event C: Hue app_key revocation
- Hue can revoke app_keys (deleting them via the bridge's CLIP API, factory reset, or — speculatively — bridge replacement).
- Symptom identical to Event A.

## Why this matters

Today the orchestrator's `hue-app-key.json` is the most operationally-fragile bit of state in the stack:

- Not in version control (correctly — it's secret-ish).
- Not in SOPS (unlike the WhatsApp creds, Spotify client_id, NordVPN account).
- Not on a backup volume (lives only on the host's `/var/lib/radiobox/hue/`).
- Has no recovery procedure documented anywhere except this conversation thread.

When the bridge or Pi event fires (months from now, after we've forgotten the recipe), the spec is "I can hear my voice commands fail and nothing else". That's a real ops cliff.

## Suggested approach — three layers

### Layer 1: persist the file in SOPS, ship via Ansible

Mirror the Spotify token's eventual destiny (also a follow-up — but the same pattern applies):

- Add `radiobox_hue_app_key_json: !vault | ...` (encoded JSON blob) to `deploy/ansible/inventory/group_vars/pi.sops.yml`.
- Extend `env_rendering`'s lights tasks to write the file from the inventory variable when set (mode `0640`, owner root), instead of expecting it to already exist.
- On a fresh Pi reinstall, `make deploy-pi` brings up the orchestrator with the right key — no extra manual step.

Trade-off: the key is now in SOPS, which the user can decrypt with their dev-machine key. That matches the rest of the household's secret handling.

### Layer 2: tooling for re-pair

A `make rotate-hue ARGS=...` target that:

1. Runs the existing `make pair-hue` (link-button flow OR `--import-existing`).
2. Updates the SOPS-encrypted inventory entry in-place (with operator confirmation).
3. Optionally `make deploy-pi` after.

Or, more conservatively: just document the procedure in `docs/runbooks/hue-rekey.md` and lean on the existing pair tool + manual SOPS edit. (Pure docs is cheaper; tooling is nicer to use once a year but easy to over-engineer.)

### Layer 3: degraded-mode on missing app_key

Today: missing app_key + any Hue zone in YAML → orchestrator refuses to start. That's the right strict-mode default (you asked for Hue control; we can't provide it).

But for a Pi reinstall scenario the "all-or-nothing" stance is harsh — the BBC + timer + waste + Shelly skills all work fine without Hue. A `RADIOBOX_HUE_SKIP_IF_MISSING=true` env (off by default) would let the orchestrator boot in a Hue-disabled state, logging a loud warn, and the operator can fix Hue at leisure.

Probably overkill for one household but cheap to add. Defer until the second time it bites.

## Open questions

1. **Which layer ships first?** Layer 1 (SOPS + Ansible) eliminates the worst case (Pi reinstall) for the cost of one new SOPS entry — high value, modest cost. Layer 2 is nice-to-have but cosmetic. Layer 3 is a debate, defer.
2. **Does the household Hue bridge get factory-reset often enough to matter?** If the answer is "once in five years" the rotate flow can stay manual. If it's "once a year" because of firmware quirks, build Layer 2.
3. **Spotify token + WhatsApp creds + Hue app_key are all the same shape problem.** Worth a unified `secrets-in-sops-and-ansible` change that handles all three, rather than three separate changes? — depends on whether the user wants to bundle.
4. **Will the user ever buy a second Hue bridge** (e.g. a second household, or replacing the current bridge with a Hue Pro)? If yes, the app_key path becomes "per-bridge" not "per-host" — small schema implication for Layer 1.

## What's already in place

- `make pair-hue` handles fresh pair + `--import-existing` (covers `rusty_hue_controller` shape + node-persist shape + bare-string files).
- Pair tool writes `0640` + creates `0750` parent dir; safe for scp + sudo install.
- `./hue-bridge-info.json` (the source-of-truth import file) is in `.gitignore`.
- The orchestrator fails LOUDLY (clear error pointing at `make pair-hue`) when the file is missing — no silent degrade today.
- 401 from the bridge during discovery now BLOCKS startup (won't silently use a stale cache when the key has been revoked — fixed during the critic round-2 review).

## Detection / alerting (low-priority follow-up)

When the in-prod orchestrator starts seeing repeated 401 from Hue during normal `set` calls (i.e. mid-run, not at startup), it should:
- Log a structured event `hue.auth_revoked` once per orchestrator-lifetime.
- Surface on `/health` so the operator's dashboard turns red.

Today: 401 just becomes `"aren't responding"` to the user — indistinguishable from a network blip from the spoken feedback. Worth a separate `hue-degraded-state-observability` issue when this bites.

# Pairing Hue Bridges for voice light control

Voice light control uses the Philips Hue REST API v2 (local Bridge, no cloud). The orchestrator needs a minted `app_key` to authenticate with the Bridge.

## One-time setup: pair the bridge

Run the pairing tool:

```bash
make pair-hue
```

The tool will:

1. Discover or prompt for the Hue Bridge IP address on your LAN.
2. Display a countdown timer and instruct you to **press the physical link button on the Bridge**.
3. Poll the Bridge for confirmation.
4. On success, write the minted `app_key` and Bridge IP to disk.

The tool must complete within 30 seconds of pressing the link button. If the timeout expires, run the command again.

## Output: the app_key file

On success, the pairing tool writes a JSON file at the path configured by `RADIOBOX_HUE_APP_KEY_PATH` (default: `/var/lib/radiobox/hue/hue-app-key.json`):

```json
{
  "app_key": "xxxxxxxxxxxxxxxxxxxxxxxxx",
  "bridge_ip": "192.168.2.123"
}
```

The orchestrator reads this file at startup. The file permissions are set to `0640` with root ownership (readable by the orchestrator process, not world-visible).

## Troubleshooting

### Tool can't find the Bridge

If the discovery step fails, you can pass the Bridge IP explicitly:

```bash
make pair-hue ARGS="--bridge-ip 192.168.2.123"
```

Check your LAN configuration and ensure the Bridge is reachable from the host where you're running the tool.

### Link button timeout

If 30 seconds is too short, physically press the link button **before** running the tool, then run the command immediately. The tool will succeed within the timeout window.

### Orchestrator fails to start with "Hue Bridge unreachable"

If the orchestrator starts but the Bridge becomes unavailable later (e.g., power loss, network outage), the orchestrator will:

- On next successful startup with the Bridge reachable: refresh the cached group-name → UUID mappings.
- If the Bridge is still unreachable at startup: fall back to the cached mappings from the last successful startup, logging a warning.

If there's no cache (fresh install), the orchestrator fails startup with an error pointing you back to this runbook.

## Configuring zones

After pairing, add Hue zones to your orchestrator configuration (e.g., in the Ansible group vars):

```yaml
light_zones:
  - kind: hue
    name: "Balcony"           # Must match the room or zone name in the Hue app
    spoken_aliases:
      - "outside"
      - "patio"
```

The zone name is case-insensitive. Run `make deploy-pi` or `make deploy-utm` to pick up the configuration on your target.

## See also

- `light-control` capability spec: `openspec/specs/light-control/spec.md`
- Orchestrator configuration: `crates/radiobox-orchestrator/src/config.rs`

# Radiobox WhatsApp bridge — operator notes

The `radiobox-whatsapp` Quadlet runs the
[verygoodplugins/whatsapp-mcp](https://github.com/verygoodplugins/whatsapp-mcp)
Go bridge (a thin REST wrapper around the
[whatsmeow](https://github.com/tulir/whatsmeow) WhatsApp Web library). The
orchestrator's `add_to_shopping_list` tool calls the bridge's
`POST /api/send` to deliver shopping-list items into a configured family
WhatsApp group.

This document covers the operational concerns the implementation cannot
automate.

## Pairing the bridge (opt-in)

Pairing is **operator-initiated**, not automatic. Routine `make deploy-{pi,utm}`
runs install the Quadlet and update the image but do **not** start the bridge
when it isn't already running. Reason: when unpaired the bridge cycles QR
codes every ~20 seconds, and each rotation probes WhatsApp's anti-abuse
throttle — left running unattended it eventually trips the iPhone's "Can't
link new devices right now" error.

The bridge IS auto-started on host boot (`WantedBy=multi-user.target`) so a
paired session resumes after a Pi reboot without operator action. Only the
*first pair* and *re-auth after session expiry* are manual.

To pair (or re-pair):

```bash
# From your laptop. Renders the latest QR from the host journal as a PNG
# and opens it in your default viewer. Run again for a fresh QR.
make pair-whatsapp-pi      # production family group
# or
make pair-whatsapp-utm     # dev test group (needs UTM_VM_HOST + UTM_VM_USER)
```

Then on the dedicated Jarvis iPhone: WhatsApp → Settings → Linked Devices →
Link a Device → scan the PNG.

Codes rotate every ~20 seconds and expire after ~6 rotations
(~2.5 minutes). If a code expires before you scan it, run `make pair-…`
again — the script restarts the bridge and grabs the next code.

If WhatsApp throttles you ("Can't link new devices right now"):

```bash
make stop-whatsapp-pi       # halt QR cycling on Pi
# or
make stop-whatsapp-utm
```

Wait a few minutes, then resume with `make pair-…` again.

Verify pairing succeeded:

```bash
ssh <host> 'curl -sS http://127.0.0.1:8092/api/health'
```

A 200 with `"connected": true` means the bridge is paired and ready to
send.

Each host (Pi prod, UTM dev) consumes its own linked-device slot on the
Jarvis phone — WhatsApp allows ~4 slots total, so two leaves room for one
or two emergency slots.

## ~20-day re-pair window

whatsmeow sessions expire on a rolling window — typically every ~20 days,
sometimes sooner if WhatsApp rotates session keys or the bridge stayed
offline for an extended period. When that happens the bridge logs auth
failure on the next start and reverts to QR mode. Re-pair with the same
`make pair-…` flow above.

Budget roughly 17 events/year per host.

If the iPhone has been wiped or the SIM is swapped, see "Recovering from a
nuked phone" below.

## Per-host vars introduced by this change

The shopping-list path adds **one** per-host Ansible variable:

- `radiobox_shopping_list_group_jid` — the WhatsApp group JID this host
  delivers shopping-list items to. Format: `<id>@g.us`. The Pi's host_vars
  point at the real family group; the UTM's host_vars point at a separate
  `Jarvis dev` group so dev tests do not pollute the family chat.

  Set in `deploy/ansible/inventory/host_vars/<hostname>.yml`. Get the value
  by running `make list-whatsapp-groups-pi` or `make list-whatsapp-groups-utm`
  after the bridge has been paired and has observed at least one message in
  the target group.

  Empty / unset → the orchestrator returns `validation` errors on every
  `add_to_shopping_list` call (and speaks "I didn't catch what to add"); the
  configured value is logged at startup so operator can spot a typo in the
  journal.

The shared default `whatsapp_bridge_port: "8092"` lives in
`deploy/ansible/inventory/group_vars/all.yml` (orchestrator owns 8080, piper
owns 8091). Change there if it ever conflicts with a future container.

## `make pair-whatsapp-{pi,utm}` and `make stop-whatsapp-{pi,utm}`

Convenience wrappers around the pairing dance:

- `make pair-whatsapp-pi` / `pair-whatsapp-utm` — start the bridge if
  stopped, fetch the latest QR data string from the host journal, render
  it locally as a PNG via `qrencode`, and open it. Each invocation refreshes
  the QR.
- `make stop-whatsapp-pi` / `stop-whatsapp-utm` — `systemctl stop` the
  bridge, halting QR cycling. Use between pairing attempts to avoid
  pre-emptively burning WhatsApp's link-rate-limit budget on the Jarvis
  phone.

Both targets honour the same env vars as the deploy targets
(`RADIOBOX_PI_HOST`/`RADIOBOX_PI_SSH_USER` for Pi, `UTM_VM_HOST`/`UTM_VM_USER`
for UTM).

`qrencode` must be installed on the laptop (`brew install qrencode`).

## `make list-whatsapp-groups-{pi,utm}`

Two Makefile targets help discover group JIDs:

```bash
make list-whatsapp-groups-pi    # uses RADIOBOX_PI_HOST + RADIOBOX_PI_SSH_USER
make list-whatsapp-groups-utm   # uses UTM_VM_HOST + UTM_VM_USER
```

Both SSH to the host and pipe the bash script
`deploy/scripts/whatsapp-list-groups.sh` into `sudo bash -s`. The script
runs `podman exec radiobox-whatsapp sqlite3 /app/store/messages.db` and
prints rows from the `chats` table whose JID matches `%@g.us`.

The Go bridge does **not** expose a `list_chats` HTTP endpoint, so the
SQLite read is the only way to enumerate groups without running the
upstream Python FastMCP layer. A group only appears once the bridge has
observed at least one message in it; if a freshly created group is missing
from the output, send a "ping" message in that group from any member's
phone and re-run the command.

## Recovering from a nuked phone / fresh SIM

If the Jarvis iPhone is replaced or wiped:

1. Set up WhatsApp on the new device against the same Jarvis PAYG number.
2. On each Radiobox host, wipe the bridge volume (this **forces** a fresh
   QR ceremony):
   ```bash
   sudo systemctl stop radiobox-whatsapp.service
   sudo podman volume rm radiobox-whatsapp-data
   sudo systemctl start radiobox-whatsapp.service
   ```
3. Re-scan the QR per the re-auth procedure above.

Do not skip step 2 — whatsmeow will refuse to authenticate against a
different phone if the prior session DB is still on disk.

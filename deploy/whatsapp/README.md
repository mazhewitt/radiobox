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

Pairing is **operator-initiated**, not automatic. Routine `make deploy-{pi,vm}`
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
make pair-whatsapp-vm      # dev test group (needs VM_HOST + VM_USER)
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
make stop-whatsapp-vm
```

Wait a few minutes, then resume with `make pair-…` again.

Verify pairing succeeded:

```bash
ssh <host> 'curl -sS http://127.0.0.1:8092/api/health'
```

A 200 with `"connected": true` means the bridge is paired and ready to
send.

Each host (Pi prod, Fusion dev) consumes its own linked-device slot on the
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
  point at the real family group; the Fusion VM's host_vars point at a separate
  `Jarvis dev` group so dev tests do not pollute the family chat.

  Set in `deploy/ansible/inventory/host_vars/<hostname>.yml`. Get the value
  by running `make list-whatsapp-groups-pi` or `make list-whatsapp-groups-vm`
  after the bridge has been paired and has observed at least one message in
  the target group.

  Empty / unset → the orchestrator returns `validation` errors on every
  `add_to_shopping_list` call (and speaks "I didn't catch what to add"); the
  configured value is logged at startup so operator can spot a typo in the
  journal.

## Bumping the upstream bridge pin

The whatsmeow bridge commit we build against lives in
`deploy/whatsapp/upstream.yml` as `whatsapp_bridge_commit_sha`. To take a new
upstream version:

> **Note:** the whatsmeow *library* is pinned separately, via
> `WHATSMEOW_VERSION` in `deploy/whatsapp/Containerfile`. WhatsApp
> hard-rejects stale client versions ("Client outdated (405)" in the
> journal, no QR ever appears) — when that happens, bump only
> `WHATSMEOW_VERSION` to the latest whatsmeow pseudo-version and redeploy;
> the bridge pin can stay put. The bridge pin is deliberately held before
> upstream 0.3.x, whose REST layer requires bearer-token auth the
> orchestrator does not send.

> **The build no longer fetches upstream.** Since 2026-09-22 the pinned tree is
> **vendored** at `deploy/whatsapp/upstream/whatsapp-bridge/` and the
> Containerfile just `COPY`s it. `whatsapp_bridge_commit_sha` is now
> *provenance* for that vendored tree (plus an image-tag input) — editing it
> alone changes nothing about what gets compiled, it only mislabels the
> unchanged source. A bump is a **re-vendor**. Background:
> `deploy/whatsapp/upstream/PROVENANCE.md` and
> `.scratch/whatsapp-bridge-stability/05-upstream-pin-orphaned-by-history-rewrite.md`.

1. **Fetch the new commit into a scratch directory** outside the repo. Use
   fetch-by-SHA, not clone-then-checkout: upstream rewrites `main`, so a pin
   may not be reachable from any branch or tag.
   ```bash
   mkdir -p /tmp/wa-upstream && cd /tmp/wa-upstream
   git init -q .
   git fetch -q --depth 1 https://github.com/verygoodplugins/whatsapp-mcp.git <NEW_SHA>
   git checkout -q FETCH_HEAD
   ```
2. **Replace the vendored tree** — only the bridge subdirectory and the
   licence; never `.git`, the `whatsapp-mcp-server/` Python half, or docs.
   ```bash
   cd <repo>
   rm -rf deploy/whatsapp/upstream/whatsapp-bridge
   cp -R /tmp/wa-upstream/whatsapp-bridge deploy/whatsapp/upstream/whatsapp-bridge
   cp    /tmp/wa-upstream/LICENSE         deploy/whatsapp/upstream/LICENSE
   ```
3. **Re-check the Radiobox patch still applies.** The patch paths are relative
   to `/src`, i.e. `whatsapp-bridge/...`, and `git apply` runs *outside* a git
   repo in the build — so check it the same way, in a non-repo scratch tree:
   ```bash
   rm -rf /tmp/wa-check && mkdir -p /tmp/wa-check/patches
   cp -R deploy/whatsapp/upstream/whatsapp-bridge /tmp/wa-check/whatsapp-bridge
   cp deploy/whatsapp/patches/0001-radiobox-hooks.patch /tmp/wa-check/patches/
   (cd /tmp/wa-check && git apply --check patches/0001-radiobox-hooks.patch) && echo "patch OK"
   ```
   If it no longer applies, regenerate the patch against the new `main.go` /
   `webhook.go` — do **not** hand-edit the vendored files. Also re-read
   `deploy/whatsapp/patches/radiobox_*.go` for upstream API drift.
4. **Update the provenance**: the SHA in `deploy/whatsapp/upstream.yml`
   (full 40-char) and the commit / date / size table in
   `deploy/whatsapp/upstream/PROVENANCE.md`.
5. **Prove it builds locally** before deploying — the build runs `go vet` and
   the Radiobox Go tests, so patch breakage surfaces here rather than mid-deploy:
   ```bash
   podman build --platform=linux/arm64 \
     --build-arg WHATSAPP_BRIDGE_COMMIT=<NEW_SHA> \
     -t localhost/radiobox-whatsapp:bump-proof \
     -f deploy/whatsapp/Containerfile deploy/whatsapp/
   podman rmi localhost/radiobox-whatsapp:bump-proof
   ```
   Expect 10–25 minutes (arm64 Go build under emulation on an Apple-silicon
   laptop). Then re-verify the pairing/logout behaviour in
   `.scratch/whatsapp-bridge-stability/01`–`03`.
6. **Commit.** **The commit itself becomes part of the image tag** — the
   `image_delivery` role resolves `whatsapp_image_tag` as
   `v0.2.0-<bridge-short>-<local-short>[-dirty-<epoch>]`, where
   `<local-short>` is `git log -1 --format=%h -- deploy/whatsapp/`. The commit
   that re-vendors and bumps `upstream.yml` is what advances `<local-short>`,
   so a fresh image builds on the next `make deploy-{pi,vm}`.
7. **Deploy.** The end-of-deploy summary shows
   `whatsapp tag=v0.2.0-<new-bridge>-<new-local> action=built`.

Why the pin is in `deploy/whatsapp/upstream.yml` and not `group_vars/all.yml`:
the image_delivery role tracks the last commit touching `deploy/whatsapp/**`
to compute `<local-short>`. Storing the pin inside `deploy/whatsapp/` means
every upstream bump trivially advances that signal. If the pin lived in
`group_vars/all.yml`, a pure-upstream bump would not touch `deploy/whatsapp/`
and the local-rev segment would lag, leaving the new tag on top of the
previous cached tarball.

## WhatsApp control surface (`add-whatsapp-control`)

The bridge also accepts COMMANDS *from* a dedicated Jarvis WhatsApp group
and stamps ▶️/❌ reactions on each message it dispatches. This is on top
of the shopping-list path — the two surfaces share the same paired bridge.

### Per-host setup

1. **Create a dedicated Jarvis group** in WhatsApp:
   - `Jarvis prod` for the Pi (add the family + the Jarvis phone).
   - `Jarvis dev` for the Fusion VM (add just yourself + the Jarvis phone — keep
     it separate from the family chat so dev experiments don't fire the
     kitchen speaker while the prod stack is also running).

   The Jarvis phone is the same iPhone the shopping-list path already pairs
   against (~4 linked-device slots total; Pi prod + Fusion VM dev = 2 slots).

2. **Send one ping message** in each new group from any phone (other than
   Jarvis) so the bridge's SQLite store records the chat.

3. **Discover the JIDs** with the existing operator script:

   ```bash
   make list-whatsapp-groups-pi     # for the Pi prod group
   make list-whatsapp-groups-vm     # for the Fusion VM dev group
   ```

4. **Set per host** in
   `deploy/ansible/inventory/host_vars/<hostname>.yml`:

   ```yaml
   # Pi
   radiobox_control_group_jid: "<prod-jarvis-group-id>@g.us"
   # Fusion VM
   radiobox_control_group_jid: "<dev-jarvis-group-id>@g.us"
   ```

5. **Redeploy**:

   ```bash
   make deploy-vm            # then test
   make deploy-pi            # once VM is clean
   ```

### How commands flow

```
   (family member types in Jarvis group)
              │
              ▼
   whatsapp bridge (host:8092)        ──── POST /whatsapp/inbound ────►
   POST { chat_jid, sender_jid,                         orchestrator
        message_id, text, timestamp }                  on the same host
   retry 1s/2s/5s/10s on 5xx                                 │
                                                             ▼
                                              skill router (same path as ASR)
                                                             │
                                                             ▼
                                              kitchen speaker plays ack/TTS
                                                             +
                                              POST /api/react ▶️ or ❌
                                                             +
                                              POST /api/send <prose>
                                                  (prose-output tools only)
```

- **Authorisation** is membership in the configured group. There is no
  sender-phone allowlist; anyone in the group can drive the device.
- **Audio side-effects mirror voice** — Piper TTS still plays on the
  kitchen speaker for every WA-originated command. The household hears
  what's happening; the remote user sees the reaction.
- **Prose-output tools** (`now_playing`, weather, etc.) also send the
  spoken text back as a WhatsApp reply via the bridge's `/api/send`.
- **Empty `radiobox_control_group_jid`** → the orchestrator drops every
  inbound webhook with `control_jid_unset` at debug level. Safe default;
  nothing happens until the JID is set.

### Disabling inbound dispatch (rollback)

Two independent toggles, either is sufficient:

- Unset `radiobox_control_group_jid` on a host → orchestrator drops all
  inbound webhooks (200 OK, reason `control_jid_unset`).
- Override `whatsapp_inbound_webhook_url` to the empty string → bridge
  stops pushing entirely (preserves the outbound-only behaviour the
  shopping-list path needs).

### Verifying

```bash
ssh <host> 'curl -sS http://127.0.0.1:8080/health | jq .whatsapp'
```

Look for:

```json
{
  "reachable": true,
  "group_jid": "...shopping list JID...",
  "control_group_jid": "...jarvis group JID...",
  "inbound_listener": true,
  "inbound_last_seen_at": "2026-05-17T14:23:11Z"
}
```

`inbound_last_seen_at: null` after sending a test WA message → the bridge
isn't reaching the orchestrator. Check `WHATSAPP_INBOUND_WEBHOOK_URL` in
the bridge container's env, and that the patched bridge image was actually
deployed (the unpatched image has no inbound surface).

The shared default `whatsapp_bridge_port: "8092"` lives in
`deploy/ansible/inventory/group_vars/all.yml` (orchestrator owns 8080, piper
owns 8091). Change there if it ever conflicts with a future container.

## `make pair-whatsapp-{pi,vm}` and `make stop-whatsapp-{pi,vm}`

Convenience wrappers around the pairing dance:

- `make pair-whatsapp-pi` / `pair-whatsapp-vm` — start the bridge if
  stopped, fetch the latest QR data string from the host journal, render
  it locally as a PNG via `qrencode`, and open it. Each invocation refreshes
  the QR.
- `make stop-whatsapp-pi` / `stop-whatsapp-vm` — `systemctl stop` the
  bridge, halting QR cycling. Use between pairing attempts to avoid
  pre-emptively burning WhatsApp's link-rate-limit budget on the Jarvis
  phone.

Both targets honour the same env vars as the deploy targets
(`RADIOBOX_PI_HOST`/`RADIOBOX_PI_SSH_USER` for Pi, `VM_HOST`/`VM_USER`
for Fusion VM).

`qrencode` must be installed on the laptop (`brew install qrencode`).

## `make list-whatsapp-groups-{pi,vm}`

Two Makefile targets help discover group JIDs:

```bash
make list-whatsapp-groups-pi    # uses RADIOBOX_PI_HOST + RADIOBOX_PI_SSH_USER
make list-whatsapp-groups-vm    # uses VM_HOST + VM_USER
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

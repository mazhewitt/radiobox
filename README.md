# Radiobox

Voice-controlled BBC audio player running across a Mac Studio brain, Linux VM browser service, and Raspberry Pi satellite.

See [DESIGN.md](DESIGN.md) for full architecture and [CLAUDE.md](CLAUDE.md) for project conventions.

## VM Service Runbook

This is the tested operational sequence for the Node browser-control service in [vm-service](vm-service).

### 1. VPN setup (required for UK-only BBC access)

Run on the VM:

```bash
nordvpn set lan-discovery enable
nordvpn connect uk
nordvpn status
```

Why: `lan-discovery enable` preserves LAN/SSH reachability after VPN connect.

### 2. Deploy service from laptop

From [vm-service](vm-service):

```bash
npm run deploy
```

The deploy script in [deploy/vm/deploy.sh](deploy/vm/deploy.sh):
- Builds TypeScript locally
- Syncs artifacts to VM (rsync, with scp fallback)
- Installs production deps only when needed
- Ensures VPN safety/connect step before restart

### 3. Verify service health

From laptop:

```bash
curl -sS http://<vm-ip>:3000/status
```

Expected: JSON containing `status: ok` and browser state.

### 4. Trigger BBC ID login once

From laptop:

```bash
curl -sS -X POST http://<vm-ip>:3000/login
```

This persists storage state on the VM so subsequent runs can reuse session state.

### 5. Run integration tests

From [vm-service](vm-service) on laptop:

```bash
VM_SERVICE_URL=http://<vm-ip>:3000 npm run test:integration
```

Current expected result: integration suite passes, with the session-persistence case intentionally marked todo.

### 6. CDP access from macOS (for browser exploration)

In a dedicated terminal, create SSH tunnel:

```bash
ssh -L 9222:127.0.0.1:9222 <vm-user>@<vm-ip>
```

Then connect Playwright locally to:

```text
http://127.0.0.1:9222
```

Note: CDP may bind to localhost inside the VM, so direct `http://<vm-ip>:9222` can fail.

## Useful Paths

- VM service code: [vm-service/src](vm-service/src)
- VM deploy scripts: [deploy/vm](deploy/vm)
- OpenSpec change artifacts: [openspec/changes/node-browser-control-service](openspec/changes/node-browser-control-service)

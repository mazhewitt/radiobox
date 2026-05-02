# Radiobox

Voice-controlled BBC audio player running across a Mac Studio brain, Linux VM browser service, and Raspberry Pi satellite.

See [DESIGN.md](DESIGN.md) for full architecture and [CLAUDE.md](CLAUDE.md) for project conventions.

## Testing

Run the layered laptop suite with:

```bash
make test-all
```

The command runs local tests first, then disposable Lima live checks, then developer-managed UTM full audio and wake-word e2e. For prerequisites, skip flags, and target ownership rules, see [deploy/TESTING.md](deploy/TESTING.md).

## VM Service Runbook

This is the tested operational sequence for the Node browser-control service in [resolver](resolver).

### 1. VPN setup (required for UK-only BBC access)

Run on the VM:

```bash
nordvpn set lan-discovery enable
nordvpn connect uk
nordvpn status
```

Why: `lan-discovery enable` preserves LAN/SSH reachability after VPN connect.

### 2. Deploy service from laptop

From [resolver](resolver):

```bash
npm run deploy
```

The deploy script in [deploy/vm/deploy_vm.py](deploy/vm/deploy_vm.py):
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

From [resolver](resolver) on laptop:

```bash
RESOLVER_URL=http://<vm-ip>:3000 npm run test:integration
```

Current expected result: integration suite passes.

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

## Orchestrator environment variables

| Var | Purpose | Default |
| --- | --- | --- |
| `RESOLVER_URL` | Browser-control service base URL | `http://192.168.64.4:3000` |
| `SOCKS_PROXY` | SOCKS5 tunnel for Tier 2 BBC API + UK-gated `LocalMpv` playback | unset |
| `VM_SSH` | SSH target used by the `VmMpv` playback target | unset |
| `RADIOBOX_PLAYBACK_TARGET` | Where to play resolved Tier 1/2 streams: `local` (laptop mpv), `vm` (legacy `ssh $VM_SSH mpv`), `dry_run` (HEAD-check only) | `vm` |

## Dev: hearing audio on the laptop

Install mpv (`brew install mpv` on macOS, `apt-get install mpv` on Debian) and set
`RADIOBOX_PLAYBACK_TARGET=local` so the orchestrator drives mpv on the dev host
instead of the Mac Studio VM, e.g.:

```bash
RADIOBOX_PLAYBACK_TARGET=local cargo run -p radiobox-orchestrator -- play radio4
```

Most BBC live streams are open at the CDN edge, so the laptop's mpv connects
direct. If you hit a 403 (UK geo-gating), start the SSH SOCKS tunnel
(`ssh -D 1080 -N <vm-user>@<vm-ip>`), export
`SOCKS_PROXY=socks5://localhost:1080`, and re-run — `LocalMpv` will pass
`--http-proxy=$SOCKS_PROXY` to mpv automatically.

## Useful Paths

- VM service code: [resolver/src](resolver/src)
- VM deploy scripts: [deploy/vm](deploy/vm)
- OpenSpec change artifacts: [openspec/changes/node-browser-control-service](openspec/changes/node-browser-control-service)

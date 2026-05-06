# Radiobox

Voice-controlled BBC audio player running across a Mac Studio brain, Linux VM browser service, and Raspberry Pi satellite.

See [DESIGN.md](DESIGN.md) for full architecture and [CLAUDE.md](CLAUDE.md) for project conventions.

## Testing

Run the layered laptop suite with:

```bash
make test-all
```

The command runs local tests first, then developer-managed UTM full audio, wake-word, and live integration e2e. For prerequisites, skip flags, and target ownership rules, see [deploy/TESTING.md](deploy/TESTING.md).

To validate the full bootstrap path against a fresh Lima instance (run when Ansible roles or Quadlet units change):

```bash
make test-from-scratch-deployment
```

## Deployment Runbook

The canonical operator workflow is the Ansible surface under [deploy/ansible](deploy/ansible).

For initial bootstrap of the UTM dev VM:

```bash
PYTHONPATH=. python3 deploy/vm/bootstrap_lima_vm.py
ansible-playbook deploy/ansible/bootstrap.yml --limit radiobox-vm
ansible-playbook deploy/ansible/verify.yml --limit radiobox-vm
```

For subsequent updates:

```bash
ansible-playbook deploy/ansible/update.yml --limit radiobox-vm
bash deploy/satellite/health-check.sh
```

The bootstrap helper stops at VM creation plus SSH reachability. Runtime provisioning, image archive delivery, env rendering, Quadlet installation, and service verification are all owned by the Ansible playbooks.

Before bootstrapping, replace the placeholder `ollama_base_url` in [deploy/ansible/inventory/host_vars/radiobox-vm.yml](deploy/ansible/inventory/host_vars/radiobox-vm.yml) and provide deployment secrets through SOPS-encrypted inventory or Ansible extra vars.

For fast operator checks after deployment:

```bash
bash deploy/satellite/health-check.sh
```

Run the slower verification contract when you need regression confidence rather than routine deploy feedback:

```bash
bash deploy/satellite/verify.sh
```

For developer-managed UTM targets, use the convenience wrapper:

```bash
deploy/utm/deploy.sh <guest>          # auto bootstrap/update, then health
deploy/utm/deploy.sh health <guest>   # health only
deploy/utm/deploy.sh verify <guest>   # slow regression verify only
```

For resolver live integration from the laptop:

```bash
RESOLVER_URL=http://127.0.0.1:13000 RADIOBOX_LIVE_INTEGRATION=1 npm --prefix resolver run test:integration:live
```

If you need direct CDP access for browser exploration, tunnel guest loopback from the deployed target:

```bash
ssh -L 9222:127.0.0.1:9222 <vm-user>@<vm-ip>
```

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

## Latency observability

Every user-facing turn emits `radiobox.span/v1` JSON lines from all three components (satellite, orchestrator, resolver). Spans share a `turn_id` (UUID v4) propagated via the `X-Radiobox-Turn` HTTP header so the full pipeline is traceable end-to-end. Run the offline collector to render a per-turn ASCII waterfall and a summary table:

```bash
python3 scripts/latency-waterfall.py /path/to/spans.log
```

See [scripts/README.md](scripts/README.md) for log-capture commands, CLI options, and output format. The span schema and stage names are defined in `design/design.md` (Decision 2) and `design/sequence-diagrams.md`.

## Useful Paths

- VM service code: [resolver/src](resolver/src)
- VM deploy scripts: [deploy/vm](deploy/vm)
- OpenSpec change artifacts: [openspec/changes/node-browser-control-service](openspec/changes/node-browser-control-service)

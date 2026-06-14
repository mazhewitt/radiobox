# Radiobox

Voice-controlled BBC audio player running across a Mac Studio brain, Linux VM browser service, and Raspberry Pi satellite.

See [DESIGN.md](DESIGN.md) for full architecture and [CLAUDE.md](CLAUDE.md) for project conventions.

## Testing

Run the layered laptop suite with:

```bash
make test-all
```

The command runs local tests first, then developer-managed Fusion VM full audio, wake-word, and live integration e2e. For prerequisites, skip flags, and target ownership rules, see [deploy/TESTING.md](deploy/TESTING.md).

To validate the full bootstrap path against a fresh Lima instance (run when Ansible roles or Quadlet units change):

```bash
make test-from-scratch-deployment
```

## Deployment Runbook

The canonical operator workflow is the Ansible surface under [deploy/ansible](deploy/ansible).

For initial bootstrap of the Fusion dev VM:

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

For developer-managed VM targets, use the convenience wrapper:

```bash
deploy/fusion/deploy.sh <guest>          # auto bootstrap/update, then health
deploy/fusion/deploy.sh health <guest>   # health only
deploy/fusion/deploy.sh verify <guest>   # slow regression verify only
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
| `RESOLVER_URL` | Browser-control service base URL | `http://radiobox-vm:3000` |
| `SOCKS_PROXY` | SOCKS5 tunnel for Tier 2 BBC API + UK-gated `LocalMpv` playback | unset |
| `VM_SSH` | SSH target used by the `VmMpv` playback target | unset |
| `RADIOBOX_PLAYBACK_TARGET` | Where to play resolved Tier 1/2 streams: `local` (laptop mpv), `vm` (legacy `ssh $VM_SSH mpv`), `dry_run` (HEAD-check only) | `vm` |
| `RADIOBOX_TIMERS_ENABLED` | Master kill-switch for the voice-timers feature. `0`/`false`/`no`/`off` short-circuits all timer tool calls to a `feature_disabled` response without touching state. | `true` |
| `RADIOBOX_TIMER_STATE_PATH` | JSON file used to persist single-timer state across orchestrator restarts. | `/var/lib/radiobox/timer.json` |
| `RADIOBOX_SATELLITE_URL` | Loopback URL for the satellite's `/chime/start`, `/chime/stop`, `/play-canned/*` endpoints. | `http://127.0.0.1:8081` |
| `RADIOBOX_CHIME_FILE` | Filename (within `RADIOBOX_CHIME_DIR` on the satellite) played when a timer fires. | `timer-fire.wav` |
| `RADIOBOX_HUE_APP_KEY_PATH` | JSON file storing the Hue Bridge application key and bridge IP (minted by `make pair-hue`). | `/var/lib/radiobox/hue/hue-app-key.json` |
| `RADIOBOX_HUE_GROUPS_CACHE_PATH` | JSON file caching Hue room/zone name → group UUID mappings (auto-populated at orchestrator startup). | `/var/lib/radiobox/hue/hue-groups.json` |

## Voice timers — supported phrasings

The orchestrator exposes seven atomic timer tools to Gemma; the LLM picks the
right one per utterance. The phrasings below are what the system prompt is
calibrated for. Variants outside this list still usually work — Gemma is good
at near-misses — but these are the canonical anchors. **Bare `stop` / `pause`
/ `resume` always control the radio**, never the timer. The word `timer` (or
the panic verbs) MUST be present for any timer-side action.

| Intent | Tool | Example phrasings |
| --- | --- | --- |
| Set a timer | `start_timer` | "set a 10 minute timer", "set a timer for 10 minutes", "set a timer for ten minutes", "set a 30 second timer", "set a timer for an hour and a half" |
| Cancel / stop the timer | `cancel_timer` | "cancel the timer", "stop the timer", "stop timer" — also silences a firing chime |
| Pause the timer | `pause_timer` | "pause the timer" |
| Resume the timer | `resume_timer` | "resume the timer" |
| Add time | `extend_timer` | "add 5 minutes", "add 5 minutes to the timer", "give it another 10 minutes" |
| How long is left | `query_timer` | "how long left", "how much time left", "how long left on the timer" |
| Panic stop everything | `stop_everything` | "stop everything", "shut up", "cancel everything" — silences chime, cancels timer, stops radio in one go |
| Silence a firing chime | (orchestrator override) | bare "stop" while the chime is sounding silences it without stopping the radio |

When a timer fires:
- Resolver receives `POST /volume/duck` (-20 dB attenuation; mpv keeps playing)
- Satellite plays `RADIOBOX_CHIME_FILE` via `RADIOBOX_CHIME_DEVICE` (defaults
  to a separate ALSA sink on the Pi, `plug_C50_chime`, sharing the same dmix
  slave as the other playback sinks)
- Chime auto-silences after 60 seconds, or sooner via `cancel_timer` /
  `stop_everything` / bare "stop"
- Resolver receives `POST /volume/restore` (radio returns to original volume)

### Fixture revalidation per target

`sounds/manifest.toml` carries one `[[entry]]` per recorded utterance, mapped
to its expected tool + canonical entity. After deploying to a target, run the
voice-eval against the live orchestrator to confirm Gemma + the dispatch path
still pick the right tool for every fixture (timers, BBC stations, podcasts,
playback control, panic verb, etc.):

```bash
# Local (laptop hits localhost orchestrator)
cargo run -p radiobox-orchestrator --bin radiobox -- voice-eval --local

# Against a remote orchestrator (point RADIOBOX_ORCHESTRATOR_URL at the host)
RADIOBOX_ORCHESTRATOR_URL=http://192.168.2.159:8080 \
  cargo run -p radiobox-orchestrator --bin radiobox -- voice-eval --remote
```

The harness runs each WAV through `/listen`, asserts tool + entity (or
`expect_unresolved` for negative cases), and prints a per-entry pass/fail
summary. Re-run after any prompt-tuning, ASR change, or deploy to catch
regressions before they surface in real use.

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
- OpenSpec change artifacts: [openspec/changes/I asked it to stop, it stopped tellnode-browser-control-service](openspec/changes/node-browser-control-service)

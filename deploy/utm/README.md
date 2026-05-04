# UTM Satellite Runbook

This is the short operator flow for running the satellite stack on a UTM guest.
Use [VM-REQUIREMENTS.md](./VM-REQUIREMENTS.md) for full prerequisites and VM setup.

## Deploy

From the laptop:

```bash
deploy/utm/deploy.sh <guest>
```

The wrapper reuses the canonical Ansible inventory and points it at the UTM SSH target. It is idempotent: it runs `bootstrap.yml` for a fresh guest and `update.yml` when the Radiobox Quadlets/env already exist. After a deploy/update/bootstrap it runs the fast runtime health check.

For the normal dev loop after code or env changes:

```bash
deploy/utm/deploy.sh 192.168.64.5
```

That command should be fast when image archives, Quadlets, and env files are already current. It checks service readiness through `deploy/satellite/health-check.sh`, not the slower deep verification suite.

Run the full regression verification only when you need the deeper contract:

```bash
deploy/utm/deploy.sh verify 192.168.64.5
```

## Modes

```bash
deploy/utm/deploy.sh deploy <guest>     # auto bootstrap or update, then health check
deploy/utm/deploy.sh bootstrap <guest>  # force first-time bootstrap, then health check
deploy/utm/deploy.sh update <guest>     # force update path, then health check
deploy/utm/deploy.sh health <guest>     # health check only
deploy/utm/deploy.sh verify <guest>     # slow Ansible verify/deep regression only
```

Optional environment:

```bash
UTM_VM_USER=<user> UTM_VM_PORT=22 deploy/utm/deploy.sh <guest>
UTM_OLLAMA_BASE_URL=http://192.168.64.1:11434 deploy/utm/deploy.sh <guest>
DEPLOY_UTM_SKIP_HEALTH=1 deploy/utm/deploy.sh <guest>
DEPLOY_UTM_RUN_VERIFY=1 deploy/utm/deploy.sh <guest>
```

Options:

- `UTM_VM_HOST`: guest SSH host if the host argument is omitted.
- `UTM_VM_USER`: guest SSH user; defaults to `VM_USER` or your local `$USER`.
- `UTM_VM_PORT`: guest SSH port; defaults to `VM_PORT` or `22`.
- `UTM_ANSIBLE_LIMIT`: inventory host to reuse; defaults to `radiobox-lima`.
- `UTM_OLLAMA_BASE_URL`: Ollama URL reachable from the UTM guest; defaults to `http://192.168.64.1:11434`.
- `DEPLOY_UTM_SKIP_HEALTH=1`: skip the post-deploy fast health check.
- `DEPLOY_UTM_RUN_VERIFY=1`: run the slow `verify.yml` pass after the fast health check.

Expected services: Gluetun, Chromium, resolver, orchestrator, Piper, wakeword.

## Fixture vs live wakeword

On the guest, edit `/etc/radiobox/wakeword.env`.

Fixture mode:

```dotenv
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_INPUT=fixture
RADIOBOX_WAKE_FIXTURE_PATH=/opt/radiobox/fixtures/wake-play-radio4.wav
RADIOBOX_WAKE_STOP_FIXTURE_PATH=/opt/radiobox/fixtures/wake-stop.wav
RADIOBOX_WAKE_CONFIDENCE=0.5
```

Live mic mode:

```dotenv
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_INPUT=alsa
RADIOBOX_WAKE_CAPTURE_DEVICE=hw:0,0
RADIOBOX_WAKE_CONFIDENCE=0.5
```

Apply changes:

```bash
sudo systemctl restart radiobox-wakeword.service
journalctl -u radiobox-wakeword -f
```

## Validation

From the laptop:

```bash
curl http://<guest>:8080/health
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/health-check.sh
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/tests/play-stop-fixture-e2e.sh
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/tests/wakeword-fixture-e2e.sh
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/tests/wakeword-stop-fixture-e2e.sh
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/verify.sh
```

Use `health-check.sh` for normal deploy feedback. Use `verify.sh` or `deploy/utm/deploy.sh verify <guest>` when you intentionally want the slower regression surface.

Expected fixture behavior:

- `play-stop-fixture-e2e.sh`: should pass on a configured UTM guest.
- `wakeword-stop-fixture-e2e.sh`: passes when `RADIOBOX_WAKE_STOP_FIXTURE_PATH` exists on guest, otherwise exits 0 with `skip: wake-stop fixture missing...`.

## Manual "Hey Jarvis stop" checklist

1. Start playback first:

```bash
bash deploy/satellite/tests/play-stop-fixture-e2e.sh
```

2. Switch back to live ALSA input in `/etc/radiobox/wakeword.env`:

```dotenv
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_INPUT=alsa
RADIOBOX_WAKE_CAPTURE_DEVICE=hw:0,0
RADIOBOX_WAKE_CONFIDENCE=0.5
```

3. Restart wakeword and stream logs:

```bash
sudo systemctl restart radiobox-wakeword.service
journalctl -u radiobox-wakeword.service -f
```

4. While audio is actively playing, say: `Hey Jarvis stop`.

5. Check the following probes immediately after the utterance:

```bash
journalctl -u radiobox-wakeword.service -n 120 --no-pager
journalctl -u radiobox-orchestrator.service -n 120 --no-pager
journalctl -u radiobox-resolver.service -n 120 --no-pager
curl -fsS http://127.0.0.1:3000/state
sudo podman top radiobox-resolver -eo pid,comm,args | grep -E '[m]pv' || true
```

Failure classification:

- No wake detection in wakeword logs: capture device/noise floor/wake confidence issue.
- Wake detected but no `dispatch to .../listen ok`: wakeword dispatch/network/orchestrator reachability issue.
- `/listen` logged but no `playback_control stop`: speech-understanding/intent issue.
- `playback_control stop` present but `/state` stays `playing`: resolver `/stop` or mpv state transition issue.
- `/state` is non-playing but mpv still running: resolver process cleanup issue.

# UTM Satellite Runbook

This is the short operator flow for running the satellite stack on a UTM guest.
Use [VM-REQUIREMENTS.md](./VM-REQUIREMENTS.md) for full prerequisites and VM setup.

## Deploy

From the laptop:

```bash
ansible-playbook deploy/ansible/bootstrap.yml --limit <utm-host-or-group>
```

Add the UTM SSH target to the Ansible inventory and provide the same required secrets and `ollama_base_url` inputs as the Lima path.

For subsequent updates:

```bash
ansible-playbook deploy/ansible/update.yml --limit <utm-host-or-group>
ansible-playbook deploy/ansible/verify.yml --limit <utm-host-or-group>
```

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
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/tests/play-stop-fixture-e2e.sh
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/tests/wakeword-fixture-e2e.sh
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/tests/wakeword-stop-fixture-e2e.sh
VM_PROVIDER=ssh VM_HOST=<guest> VM_USER=<user> bash deploy/satellite/verify.sh
```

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

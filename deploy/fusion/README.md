# VMware Fusion Satellite Runbook

This is the short operator flow for running the satellite stack on a Fusion guest.
Use [VM-REQUIREMENTS.md](./VM-REQUIREMENTS.md) for full prerequisites and VM setup.

## New dev host

With VMware Fusion installed on an Apple Silicon Mac, `make setup-dev-host` (= `deploy/fusion/setup-host.sh`) does the rest idempotently: Homebrew tooling + Podman machine, vmnet8 NAT on 192.168.158.0/24 with a static lease for `radiobox-vm`, SSH key/config, the Debian 13 guest (cloud image + cloud-init), the dev ASR port, and local test deps. It finishes by printing the manual steps left (SOPS key, start dev ASR, deploy).

## Deploy

From the laptop:

```bash
deploy/fusion/deploy.sh <guest>
```

The wrapper reuses the canonical Ansible inventory and points it at the Fusion SSH target. It is idempotent: it runs `bootstrap.yml` for a fresh guest and `update.yml` when the Radiobox Quadlets/env already exist. After a deploy/update/bootstrap it runs the fast runtime health check.

For the normal dev loop after code or env changes:

```bash
deploy/fusion/deploy.sh radiobox-vm
```

That command should be fast when image archives, Quadlets, and env files are already current. It checks service readiness through `deploy/satellite/health-check.sh`, not the slower deep verification suite.

Run the full regression verification only when you need the deeper contract:

```bash
deploy/fusion/deploy.sh verify radiobox-vm
```

## Modes

```bash
deploy/fusion/deploy.sh deploy <guest>     # auto bootstrap or update, then health check
deploy/fusion/deploy.sh bootstrap <guest>  # force first-time bootstrap, then health check
deploy/fusion/deploy.sh update <guest>     # force update path, then health check
deploy/fusion/deploy.sh health <guest>     # health check only
deploy/fusion/deploy.sh verify <guest>     # slow Ansible verify/deep regression only
```

Optional environment:

```bash
VM_USER=<user> VM_PORT=22 deploy/fusion/deploy.sh <guest>
VM_OLLAMA_BASE_URL=http://192.168.158.1:11434 deploy/fusion/deploy.sh <guest>
DEPLOY_VM_SKIP_HEALTH=1 deploy/fusion/deploy.sh <guest>
DEPLOY_VM_RUN_VERIFY=1 deploy/fusion/deploy.sh <guest>
```

Options:

- `VM_HOST`: guest SSH host if the host argument is omitted.
- `VM_USER`: guest SSH user; defaults to your local `$USER`, or use `mazhewitt` for the dev VM.
- `VM_PORT`: guest SSH port; defaults to `22`.
- `VM_ANSIBLE_LIMIT`: inventory host to use; defaults to `radiobox-vm`.
- `VM_OLLAMA_BASE_URL`: Ollama URL reachable from the Fusion guest; defaults to `http://192.168.158.1:11434`.
- `RADIOBOX_VM_ASR_URL`: ASR URL reachable from the Fusion guest; defaults to `http://192.168.158.1:8645`. On the Mac Studio, prod ASR already holds 8645, so run `RADIOBOX_ASR_BIND_ADDR=0.0.0.0:8646 make asr-server-dev` and set `RADIOBOX_VM_ASR_URL=http://192.168.158.1:8646` (in `~/.zshenv`).
- `DEPLOY_VM_SKIP_HEALTH=1`: skip the post-deploy fast health check.
- `DEPLOY_VM_RUN_VERIFY=1`: run the slow `verify.yml` pass after the fast health check.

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

Use `health-check.sh` for normal deploy feedback. Use `verify.sh` or `deploy/fusion/deploy.sh verify <guest>` when you intentionally want the slower regression surface.

Expected fixture behavior:

- `play-stop-fixture-e2e.sh`: should pass on a configured Fusion guest.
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

## Spotify on Fusion — the Web API mock (no real account, no audio)

Fusion does **not** run the real `radiobox-librespot` Connect receiver and is **not** paired to the kitchen Spotify account. A Spotify account is single-stream: if Fusion logged into it, transferring playback on the dev VM would bump the production Pi out of the kitchen ("Cannot reach Spotify right now"). So on Fusion:

- `librespot_enabled: false` — the real receiver is not deployed.
- `spotify_mock_enabled: true` — a dev-only `radiobox-spotify-mock` container runs the Spotify **Web API** mock on `127.0.0.1:8899`.
- The orchestrator's `RADIOBOX_SPOTIFY_ACCOUNTS_BASE` / `RADIOBOX_SPOTIFY_API_BASE` point at the mock, and `env_rendering` writes a dummy non-degraded token so the client attempts the flow instead of short-circuiting to "not authorised".

This lets you exercise the full Spotify path on Fusion — skill routing, structured search, device lookup, transfer/play, now-playing — without ever touching the kitchen account. **There is no audio:** the mock replaces the Web API, not the audio receiver. Audible Spotify is verified on the Pi only. See `openspec/changes/spotify-dev-web-api-mock/`.

> `make spotify-auth` is a **Pi-only** step. There is no OAuth pairing, no `--oauth-port` forward, and no kitchen-account sign-in on Fusion.

**Smoke-test the mock path from the Fusion guest:**

```bash
# mock is up and serving the Radiobox device
curl -fsS http://127.0.0.1:8899/v1/me/player/devices | jq '.devices[].name'   # → "Radiobox"

curl -fsS http://127.0.0.1:8080/mcp/tools | jq '[.[] | .function.name]' | grep play_spotify
curl -fsS -X POST http://127.0.0.1:8080/mcp/tools/play_spotify \
  -H 'content-type: application/json' \
  -d '{"query":"a-ha","heard_text":"play a-ha on spotify"}' | jq .
```

The `play_spotify` call should return `{"ok": true, ...}`, and `journalctl -u radiobox-orchestrator` shows the search → transfer → play flow against the mock — but **nothing is audible** (no real receiver). The orchestrator journal should show no `SpotifyClient degraded at boot` warning (the dummy token is well-formed).

**To test against real Spotify on Fusion (rare):** flip `librespot_enabled: true` + `spotify_mock_enabled: false` for the guest and redeploy. This re-introduces the stream-stealing problem above, so do it only when the Pi isn't actively using Spotify, and flip it back when done.

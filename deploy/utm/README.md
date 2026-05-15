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
- `UTM_ANSIBLE_LIMIT`: inventory host to use; defaults to `radiobox-vm`.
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

## First boot — Spotify pairing (one-time)

After a fresh deploy, `radiobox-librespot` is running but the Spotify Connect device has never been associated with a Spotify account. Pair it once per host:

1. **Bootstrap the OAuth refresh token (laptop, one-time):**

   ```bash
   CLIENT_ID=<spotify-app-client-id> PI_HOST=<user@host> make spotify-auth
   ```

   This runs the PKCE flow in your browser (sign in with the **kitchen** Spotify account), captures the refresh_token, and scp's it to `/var/lib/radiobox/spotify/spotify-token.json` on the target. The bind mount on the orchestrator is a directory (not the file) so the orchestrator can atomic-rename-write rotated refresh_tokens back to disk without `EBUSY`. See `openspec/changes/add-spotify-playback/design.md` D3 for the rotation contract.

   If the target user isn't root, the `make spotify-auth` scp lands in the user's home directory and you'll need a manual `sudo install -m 0600 -o root -g root <token> /var/lib/radiobox/spotify/spotify-token.json` step on the host. The `make` target prints the exact command.

2. **Restart the orchestrator** so it loads the new token:

   ```bash
   ssh <user@host> 'sudo systemctl restart radiobox-orchestrator.service'
   ```

   Tail the journal — you should NOT see `SpotifyClient degraded at boot` warnings.

3. **Pair the librespot device with the kitchen Spotify account.**

   librespot is started with `--enable-oauth --oauth-port 8898` because mDNS hostname resolution is unreliable behind WireGuard (the Spotify Connect SRV record points at `<host>.local` which clients on the laptop LAN cannot resolve while the laptop's WG tunnel is up). Two paths work:

   - **mDNS path (preferred when the host LAN is flat — no WireGuard, no router-level mDNS filtering).** On a phone signed into the **kitchen** Spotify account: Spotify → tap any audio → Connect → tap `Radiobox` → audio shifts to the kitchen. Pairing persists across librespot restarts and host reboots.
   - **OAuth path (mDNS-blocked LANs).** SSH-forward librespot's OAuth port and complete the flow in a browser:
     ```bash
     ssh -L 8898:127.0.0.1:8898 <user@host>
     ```
     Then open `http://127.0.0.1:8898/` on the laptop — sign in with the **kitchen** Spotify account. librespot persists the credential blob to its cache volume; subsequent restarts are silent.

4. **Smoke-test from the orchestrator host:**

   ```bash
   curl -fsS http://127.0.0.1:8080/mcp/tools | jq '[.[] | .function.name]' | grep play_spotify
   curl -fsS -X POST http://127.0.0.1:8080/mcp/tools/play_spotify \
     -H 'content-type: application/json' \
     -d '{"query":"a-ha","heard_text":"play a-ha on spotify"}' | jq .
   ```

   The first call should list `play_spotify`. The second should return `{"ok": true, ...}` and audio should start playing on the kitchen sink.

If the kitchen phone isn't signed into the kitchen account when you tap Radiobox, librespot pairs to the wrong account and subsequent `play_spotify` calls appear to do nothing (the orchestrator's Web API token and the librespot device are on different accounts). Re-pair from a correctly-signed phone — librespot follows the last pairing.

# deploy/satellite

Canonical deploy directory for the `bbc` network-isolation foundation. Run the provider-specific laptop-side entrypoint from the repo root.

For the canonical Lima fixture-validation VM:

```bash
bash deploy/satellite/setup-lima.sh
```

For a UTM guest:

```bash
VM_HOST=<utm-guest-ip-or-hostname> \
VM_USER=<guest-login> \
bash deploy/satellite/setup-utm.sh
```

Both wrappers delegate to the shared implementation:

```bash
bash deploy/satellite/setup.sh
```

This slice provisions the guest so `/var/run/netns/bbc` is backed by a Gluetun container that owns the UK-routed VPN session.

For a fast runtime health check:

```bash
bash deploy/satellite/health-check.sh
```

For machine-readable output:

```bash
bash deploy/satellite/health-check.sh --json
```

Exit codes: `0=healthy`, `1=degraded`, `2=failed`.

The target architecture is described in [DESIGN.md](../../DESIGN.md) under `Network isolation`.

The canonical laptop guest for this flow is now a Lima-managed Debian arm64 VM using `VM_TYPE=vz` (null-audio, fixture-mode validation). Live mic/speaker validation is owned by the UTM (slice 9.5) and Pi (slice 10) paths.

## Operator flow

1. Keep `resolver/.env` as the UTM target and `resolver/.env.lima` as the Lima fixture-validation target.
2. Supply a real `NORDVPN_ACCESS_TOKEN`.
3. Keep `NORDVPN_CONNECT_GROUP=uk` unless you need a different CLI target.
4. Keep `GLUETUN_VPN_COUNTRIES=United Kingdom`.
5. Keep `GLUETUN_FIREWALL=on`.
6. Use `setup-lima.sh` for Lima; it defaults `ENV_FILE=resolver/.env.lima` and injects `OLLAMA_BASE_URL=http://host.lima.internal:11434`.
7. Use `setup-utm.sh` for UTM; it defaults `ENV_FILE=resolver/.env`, so set `OLLAMA_BASE_URL=http://<laptop-lan-ip>:11434` there.
8. To override the Ollama endpoint for either provider, run with `RADIOBOX_OLLAMA_BASE_URL=http://<host>:11434`.
9. Bridge mode remains available only through the shared `setup.sh`: set `OLLAMA_LAN_BRIDGE_ENABLED=1` and run `bash deploy/satellite/setup.sh`.
10. Re-run `bash deploy/satellite/verify.sh` after any guest restart, VPN change, or provisioning retry.

`deploy/vm/` remains in place until slice 10. It continues to own resolver provisioning and deployment; `deploy/satellite/` now owns the network-isolation foundation that resolver depends on.

## Slice 3 — Chromium in `bbc`

Slice 3 adds a dedicated Chromium runtime inside the Gluetun-backed `bbc` namespace.

- `radiobox-bbc-chromium.service` runs the image built from `resolver/chromium/Containerfile` with `--network=container:gluetun`, so Chromium shares Gluetun's namespace instead of root netns.
- Inside the container, Chromium listens on `127.0.0.1:9223` and `resolver/chromium/entrypoint.sh` starts a co-located `socat` relay on `0.0.0.0:9222`.
- Gluetun publishes `-p 127.0.0.1:9222:9222`, which makes `http://127.0.0.1:9222/json/version` the canonical root-netns debug probe while keeping the CDP port closed on the guest LAN address.
- The Fastify side of resolver still runs from `deploy/vm/`; it now uses `chromium.connectOverCDP('http://127.0.0.1:9222')` and exits on disconnect so systemd can restart it.
- Tier 3 is restored on top of this bridge: BBC Sounds search/play-page resolution happens in the Chromium session inside `bbc`, and MediaSelector calls that need BBC auth cookies are fetched from that browser context instead of the laptop SOCKS client.

## Image build/push

Build and ship the Chromium image from the laptop with:

```bash
bash deploy/satellite/build-and-push-chromium.sh
```

What the helper does:

- Builds `resolver/chromium/Containerfile` locally with Podman if `localhost/radiobox-bbc-chromium:$CHROMIUM_IMAGE_TAG` is not already present.
- Defaults the tag to `debian-trixie-YYYYMMDD` when `CHROMIUM_IMAGE_TAG` is not already set.
- Persists the chosen `CHROMIUM_IMAGE_TAG` back into the selected `ENV_FILE`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load` (or `limactl copy` during Lima bootstrap before steady-state SSH takes over).
- Verifies the guest can see the same image tag before exiting.

Re-run it when:

- `resolver/chromium/Containerfile` changes.
- `resolver/chromium/entrypoint.sh` changes.
- You want to roll a new dated tag after updating the Chromium runtime packages.

## Image build/push — orchestrator

Build and ship the Radiobox orchestrator binary image from the laptop with:

```bash
bash deploy/satellite/build-and-push-orchestrator.sh
```

What the helper does:

- Builds `crates/radiobox-orchestrator/Containerfile` locally with Podman using the full repo root as the build context.
- Defaults the tag to `debian-bookworm-YYYYMMDD` when `ORCHESTRATOR_IMAGE_TAG` is not already set.
- Persists the chosen `ORCHESTRATOR_IMAGE_TAG` back into the selected `ENV_FILE`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load`.
- Verifies the guest can see the same image tag before exiting.

Re-run it when:

- Any Rust source in `crates/` changes.
- `crates/radiobox-orchestrator/Containerfile` changes.
- You want to roll a new dated tag.

## Image build/push — Piper TTS

Build and ship the local Piper TTS image from the laptop with:

```bash
bash deploy/satellite/build-and-push-piper.sh
```

What the helper does:

- Builds `tts/Containerfile` locally with Podman for `linux/arm64`.
- Defaults the tag to `v1.0.0-YYYYMMDD` when `PIPER_IMAGE_TAG` is not already set.
- Persists the chosen `PIPER_IMAGE_TAG` back into the selected `ENV_FILE`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load` or the Lima copy/load path.
- Verifies the guest can see the same image tag before exiting.

Re-run it when:

- `tts/Containerfile` changes.
- `tts/src/` changes.
- You want to roll a new dated Piper wrapper or voice-model image.

## Image build/push — wakeword

Build and ship the wakeword image from the laptop with:

```bash
bash deploy/satellite/build-and-push-wakeword.sh
```

What the helper does:

- Builds `satellite/Containerfile` locally with Podman for `linux/arm64`.
- Defaults the tag to `v1.0.0-YYYYMMDD` when `WAKEWORD_IMAGE_TAG` is not already set.
- Persists the chosen `WAKEWORD_IMAGE_TAG` back into the selected `ENV_FILE`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load` or the Lima copy/load path.
- Restarts `radiobox-wakeword.service` on the guest.
- Verifies the guest can see the same image tag before exiting.

Re-run it when:

- `satellite/Containerfile` changes.
- `satellite/src/` changes.
- You want to roll a new dated wakeword image.

`radiobox-wakeword.service` is a root-netns Quadlet service. It binds to host networking (`Network=host`), reads `/etc/radiobox/wakeword.env`, and uses `/dev/snd` passthrough for ALSA capture.

`radiobox-piper.service` is a root-netns Quadlet service. It binds only to guest loopback at `127.0.0.1:8091`, reads `/etc/radiobox/piper.env`, and uses `RADIOBOX_TTS_AUDIO_OUT=alsa` when `/dev/snd/controlC0` exists. Guests without ALSA use `RADIOBOX_TTS_AUDIO_OUT=null`; synthesis is still smoke-tested, but audible playback is intentionally skipped.

The orchestrator reaches Piper through `/etc/radiobox/orchestrator.env`:

```text
RADIOBOX_TTS_URL=http://127.0.0.1:8091
RADIOBOX_TTS_ENABLED=true
RADIOBOX_TTS_TIMEOUT_SECS=10
```

Set `RADIOBOX_TTS_ENABLED=false` in `resolver/.env` before `setup.sh`, or directly in `/etc/radiobox/orchestrator.env` followed by `sudo systemctl restart radiobox-orchestrator.service`, to keep `/listen` and `/say` JSON-only while leaving Piper installed.

For a combined build-push-restart-verify loop use:

```bash
bash deploy/push-orchestrator.sh
```

This also SSHes into the guest, restarts `radiobox-orchestrator.service`, and polls `/health` on port 8080 before returning.

`deploy/satellite/setup.sh` consumes the persisted image tags; it does not rebuild Chromium, resolver, orchestrator, or Piper images itself.

### resolver

Build and ship the resolver image from the laptop with:

```bash
bash deploy/satellite/build-and-push-resolver.sh
```

What the helper does:

- Builds `resolver/Containerfile` locally with Podman if `localhost/radiobox-resolver:$RESOLVER_IMAGE_TAG` is not already present.
- Defaults the tag to `debian-trixie-YYYYMMDD` when `RESOLVER_IMAGE_TAG` is not already set.
- Persists the chosen `RESOLVER_IMAGE_TAG` back into the selected `ENV_FILE`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load` (or `limactl copy` during Lima bootstrap before steady-state SSH takes over).
- Verifies the guest can see the same image tag before exiting.

For a combined build-push-restart-verify loop use:

```bash
bash deploy/push-resolver.sh
```

This also SSHes into the guest, syncs the environment, restarts `radiobox-resolver.service`, and polls `/health` on port 3000 before returning.

## Quadlets

Slice 4 uses in-repo Quadlet sources as the unit source of truth:

- `deploy/satellite/quadlets/radiobox-gluetun.container`
- `deploy/satellite/quadlets/radiobox-bbc-chromium.container`
- `deploy/satellite/quadlets/radiobox-resolver.container`
- `deploy/satellite/quadlets/radiobox-orchestrator.container`
- `deploy/satellite/quadlets/radiobox-piper.container`
- `deploy/satellite/quadlets/radiobox-wakeword.container`

`deploy/satellite/setup.sh` copies these to `/etc/containers/systemd/` on the guest and runs `systemctl daemon-reload`, which generates the canonical service units:

- `radiobox-gluetun.service`
- `radiobox-bbc-chromium.service`
- `radiobox-resolver.service`
- `radiobox-orchestrator.service`
- `radiobox-piper.service`
- `radiobox-wakeword.service`

Image tags are injected at install time via placeholder tokens in the source files:

- `__GLUETUN_IMAGE_TAG__`
- `__CHROMIUM_IMAGE_TAG__`
- `__RESOLVER_IMAGE_TAG__`
- `__ORCHESTRATOR_IMAGE_TAG__`
- `__PIPER_IMAGE_TAG__`
- `__WAKEWORD_IMAGE_TAG__`

After editing any `.container` source, re-run the provider wrapper, for example:

```bash
bash deploy/satellite/setup-lima.sh
```

Do not hand-edit generated unit files under `/run/systemd/generator/`.

## Env keys

The laptop-side source of truth is provider-specific:

- `resolver/.env`: UTM target.
- `resolver/.env.lima`: Lima fixture-validation target.
- Any deploy or test helper can be pointed at a different file with `ENV_FILE=/path/to/env`.

Required for Gluetun-based provisioning:

- `NORDVPN_ACCESS_TOKEN`: used on the guest to log in to NordVPN and derive a live NordLynx WireGuard config for Gluetun.
- `NORDVPN_CONNECT_GROUP=uk`: CLI target used to establish the temporary NordLynx session before Gluetun takes over.
- `GLUETUN_VPN_COUNTRIES=United Kingdom`: pins the Gluetun container to UK egress.
- `GLUETUN_FIREWALL=on`: leaves Gluetun's in-container kill-switch enabled.

`GLUETUN_WIREGUARD_PRIVATE_KEY` is no longer required for this flow.

Existing VM targeting keys are reused unchanged:

- `VM_PROVIDER`
- `VM_INSTANCE_NAME`
- `VM_HOST`
- `VM_USER`
- `VM_DEPLOY_PATH`

For the canonical Lima laptop path, use `VM_PROVIDER=lima` with `VM_INSTANCE_NAME=<instance>` during bootstrap. On vz guests, verify probes correctly skip ALSA-only checks because `/dev/snd` is absent by design.

Optional runtime credentials that stay in the same env file:

- `BBC_ID_EMAIL`
- `BBC_ID_PASSWORD`
- `BROWSER_BINARY_PATH`
- `CDP_URL`
- `RESOLVER_URL`

TTS-related keys also live in `resolver/.env` and are copied into the guest env files by `setup.sh`:

- `PIPER_IMAGE_TAG`: guest image tag for `radiobox-piper.service`; usually written by `build-and-push-piper.sh`.
- `WAKEWORD_IMAGE_TAG`: guest image tag for `radiobox-wakeword.service`; usually written by `build-and-push-wakeword.sh`.
- `RADIOBOX_TTS_URL`: orchestrator-to-Piper URL, default `http://127.0.0.1:8091`.
- `RADIOBOX_TTS_ENABLED`: enables spoken `/listen` and `/say` confirmations/errors when `true`; default for satellite provisioning is `true`.
- `RADIOBOX_TTS_TIMEOUT_SECS`: orchestrator client timeout for blocking TTS calls, default `10`.
- `RADIOBOX_TTS_AUDIO_OUT`: optional override for Piper playback mode. Leave unset for setup to choose `alsa` when `/dev/snd/controlC0` exists and `null` otherwise.
- `RADIOBOX_WAKE_MODEL`: default wake model, currently `hey_jarvis`.
- `RADIOBOX_WAKE_CAPTURE_MS`: utterance capture window in milliseconds after wake detection.
- `RADIOBOX_WAKE_CAPTURE_DEVICE`: ALSA capture device name (default `default`).
- `RADIOBOX_WAKE_INPUT`: `alsa` or `fixture`.
- `RADIOBOX_WAKE_FIXTURE_PATH`: guest path to fixture WAV used when `RADIOBOX_WAKE_INPUT=fixture`.
- `RADIOBOX_WAKE_STOP_FIXTURE_PATH`: guest path to wake+stop fixture used by `wakeword-stop-fixture-e2e.sh`; default `/opt/radiobox/fixtures/wake-stop.wav`.
- `RADIOBOX_WAKE_ENABLED`: set `true` to run detection loop, `false` for idle mode.
- `RADIOBOX_WAKE_CONFIDENCE`: wake detection threshold in `[0,1]`.
- `RADIOBOX_WAKE_VERIFY_FIXTURE_PATH`: optional guest path used by `verify.sh` round-trip probe.

## Laptop-side configuration

The guest bridge keeps the existing LocalMpv SOCKS endpoint unchanged from the laptop's perspective.

1. Start the guest-side bridge with `bash deploy/satellite/setup.sh`.
2. Open the SSH local forward from the laptop:

```bash
ssh -L 1080:localhost:1080 -N "$VM_USER@$VM_HOST"
```

3. Leave `SOCKS_PROXY=socks5://localhost:1080` unchanged for LocalMpv and Tier 2 probes.

The orchestrator now upgrades `socks5://...` to remote-DNS `socks5h://...` internally before making BBC requests, so the legacy env value remains valid. Setting `socks5h://localhost:1080` explicitly is also fine.

This replaces the older `ssh -D 1080 -N ...` operator step. The forwarded port now lands on the guest root loopback relay, which forwards the connection into the `bbc` namespace's `microsocks` service on `127.0.0.1:1080`.

## Health check conditions

The health check classifies each service into one of four states:

### Healthy
All required capabilities are available:
- Gluetun: service active, VPN tunnel established, kill-switch enabled
- Orchestrator: `/health` responds with valid JSON
- Resolver: `/health` responds with valid JSON
- Piper: `/health` responds with `ready: true`
- Wakeword: `/health` responds with valid JSON

### Degraded
Services are reachable but some capabilities are unavailable:

**Resolver degradation:**
- VPN not connected (`vpn.connected=false`) - Tier 2 content unavailable
- Browser not running (`browser.running=false`) - Tier 3 content unavailable

**Wakeword degradation:**
- Service disabled (`enabled=false`)
- No capture device visible in ALSA mode
- Orchestrator unreachable

**Orchestrator degradation:**
- Resolver dependency unreachable

### Failed
A required service or endpoint is unavailable:
- Gluetun: service unit is not active
- Service endpoint returns no response or times out
- Service endpoint returns malformed JSON
- Service is not running (systemctl not active)

### Skipped
Checks that are intentionally skipped:
- ALSA-only checks on null-audio hosts (no `/dev/snd/controlC0`)

## Operator flow

1. Keep `resolver/.env` as the UTM target and `resolver/.env.lima` as the Lima fixture-validation target.

## Stop-command E2E diagnostics

Use the two deploy-side E2E scripts for stop-path diagnostics:

```bash
bash deploy/satellite/tests/play-stop-fixture-e2e.sh
bash deploy/satellite/tests/wakeword-stop-fixture-e2e.sh
```

Expected behavior by target:

- Lima (`VM_PROVIDER=lima`): `play-stop-fixture-e2e.sh` currently depends on the Lima guest user having a writable staging home (`~/.cache/radiobox-agent` via `copy_guest_env_file`). If staging is not writable, the script fails with `Permission denied` while copying fixtures; fix VM user/deploy-path settings before retrying. `wakeword-stop-fixture-e2e.sh` passes only when `/opt/radiobox/fixtures/wake-stop.wav` exists; otherwise it exits `0` with `skip: wake-stop fixture missing...`.
- UTM (`VM_PROVIDER=ssh`): run the same two scripts before live mic testing. If the direct play-stop script passes and wakeword-stop fails, the failure is in wake capture/dispatch, not resolver stop control.

## Manual idempotency check

CI does not currently provide a netns-capable, container-capable VM target for this slice, so re-run safety stays manual.

From the repo root on the laptop:

```bash
bash deploy/satellite/tests/idempotency.sh
```

The helper runs `deploy/satellite/setup.sh` twice and expects the second guest-side pass to contain only `✓ skipped` markers, with no mutating guest log lines such as `→ installing`, `→ starting`, or `→ binding`.

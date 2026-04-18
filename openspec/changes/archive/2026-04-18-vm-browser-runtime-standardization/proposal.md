## Why

The `vm-browser-codec-spike` proved that BBC live HLS playback only works with Debian's system Chromium at `/usr/bin/chromium` — Playwright's bundled builds (both full chromium and `headless_shell`) lack the proprietary AAC/H.264 codecs needed to decode BBC streams. The spike also surfaced a silent failure mode: orphan `vm-service` and Playwright `headless_shell` processes from a prior lifecycle held ports 3000 and 9222, so a `systemctl restart` that appeared to succeed actually routed traffic to a zombie codec-less runtime. Phase 2's Tier 3 fallback cannot be reliable until the vm-service deterministically launches the system Chromium and never silently falls back to the bundled binary.

## What Changes

- Configure the vm-service Playwright launch to always use `/usr/bin/chromium` via `executablePath`, and **BREAKING** remove any code path that falls back to Playwright's bundled Chromium builds.
- Fail fast at vm-service startup if `/usr/bin/chromium` is missing or unexecutable, instead of silently using a bundled binary.
- Make the systemd unit kill all stale child processes (node vm-service, chromium, leftover headless_shell) before starting a new instance, so restarts are deterministic.
- Add a `/status` field that surfaces the actual browser binary path and version, so operators can detect runtime drift without shell access to the VM.
- Document the runtime contract (binary path, codec expectations, process-cleanup behavior) in `deploy/vm/VM-REQUIREMENTS.md` and in the `browser-control` spec.

## Capabilities

### New Capabilities
<!-- none -->

### Modified Capabilities
- `browser-control`: the service MUST launch `/usr/bin/chromium` (no bundled-Chromium fallback), fail fast on missing runtime, clean stale processes on restart, and expose the active binary path/version via `/status`.

## Impact

- **Code**: `vm-service/` Playwright launch options, startup checks, `/status` endpoint response shape, systemd unit file under `deploy/vm/`.
- **Deployment**: `deploy/vm/VM-REQUIREMENTS.md` and the vm-service install/update scripts gain a preflight check that fails if `/usr/bin/chromium` is absent.
- **Dependencies**: Playwright's bundled Chromium is no longer used at runtime — install scripts can skip `playwright install chromium` if we want smaller deploy artifacts (decided in design).
- **Operational**: orphan processes on the VM are no longer a latent risk; existing VMs need a one-time cleanup the first time the new unit takes over.
- **Phase**: Phase 2 (Tier 3 browser fallback reliability). Unblocks `vm-service-playback-action-contract` and `tier3-playback-verification`.

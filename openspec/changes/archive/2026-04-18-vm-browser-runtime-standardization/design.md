## Context

The `vm-browser-codec-spike` (archived 2026-04-18) proved that only Debian 13 trixie's system Chromium at `/usr/bin/chromium` can decode BBC live HLS streams — Playwright's bundled chromium and `headless_shell` binaries both report empty strings from `canPlayType('audio/mp4; codecs="mp4a.40.2"')`.

The current vm-service code at [vm-service/src/browser.ts:26](vm-service/src/browser.ts#L26) already sets `executablePath: /usr/bin/chromium` via an env-var fallback, but three gaps remain:

1. **Silent bundled-binary fallback**: if `CHROMIUM_PATH` is set to an invalid path or the default binary is missing, Playwright today throws a late runtime error. There is no startup assertion that the configured binary exists and is executable.
2. **Orphan processes on restart**: during the spike, `systemctl restart vm-service` succeeded while a stale `node index.js` and Playwright `headless_shell` from a previous lifecycle continued to hold ports 3000 and 9222. Subsequent HTTP requests went to the zombie service — running the wrong (codec-less) browser — with no visible signal to the operator. The systemd unit in [deploy/vm/setup.sh:38-55](deploy/vm/setup.sh#L38-L55) does not use `ExecStopPost` or a cgroup-scoped kill, and `deploy.sh` uses a manual `pkill` fallback that only matches `node.*index.js`.
3. **No runtime introspection**: `/status` reports a `browser.state` but not the actual binary path or version. Operators cannot confirm from outside the VM whether the running browser is the codec-capable system Chromium or a stale bundled build.

The cost of getting this wrong is that Tier 3 playback can silently fail long after deployment — exactly the failure mode the spike diagnosed. The fix is to make the runtime contract deterministic and observable.

## Goals / Non-Goals

**Goals:**
- vm-service refuses to start if `/usr/bin/chromium` is missing or not executable (fail fast, exit 1).
- No code path in vm-service launches Playwright's bundled Chromium or `headless_shell` at runtime.
- `systemctl restart vm-service` (and the `deploy.sh` fallback) leaves no orphan `node` or chromium processes behind.
- `/status` exposes the active browser binary path and version so drift is visible without SSH.
- Existing VMs receive a one-time orphan cleanup the first time the new unit takes over.

**Non-Goals:**
- Changing the browser fingerprint (webdriver flag, UA string, etc.) — settled by the codec spike.
- Changing which codecs/features Chromium is launched with — settled by the codec spike.
- Eliminating Playwright as the automation library — still needed for ARIA-based actions.
- Adding a generalized runtime-selection mechanism for future browser swaps — YAGNI.
- Automatic VPN health integration — that belongs to a different change.

## Decisions

### Decision 1: Remove the env-var fallback path; hardcode `/usr/bin/chromium`

**Choice**: Delete the `process.env.CHROMIUM_PATH ??` fallback in `browser.ts` and always launch `/usr/bin/chromium`.

**Why**: The env var was a carry-over from the pre-spike "keep options open" era. Now that the runtime decision is fixed, the env var is a footgun — a typo silently picks up Playwright's bundled binary via `executablePath: undefined`. Removing it means the code reads like the spec.

**Alternatives considered**:
- *Keep the env var but validate it exists*: adds configuration surface with no use case.
- *Load from a config file*: extra complexity for a value that's fixed for Phase 2.

### Decision 2: Preflight check at startup (fail fast)

**Choice**: Before calling `chromium.launch()`, `fs.accessSync('/usr/bin/chromium', fs.constants.X_OK)` and `execSync('/usr/bin/chromium --version')`. If either throws, `process.exit(1)` with a clear message naming the missing binary.

**Why**: A late Playwright error is ambiguous (could be permissions, sandbox, display server, etc.). An explicit preflight gives operators a one-line diagnostic: "chromium not found at /usr/bin/chromium — run the VM setup script". Startup is the right place to fail because systemd will surface it in `journalctl` and `Restart=on-failure` won't loop forever.

**Alternatives considered**:
- *Defer to Playwright's error*: cheap, but obscures the root cause and delays detection past the HTTP listen.
- *Only check existence, not executability*: skips the perms case we actually saw on the VM (`chmod` regression after apt upgrade).

### Decision 3: Expose binary path + version in `/status`

**Choice**: During `launchBrowser()`, capture `browserBinary: { path: '/usr/bin/chromium', version: <parsed from --version> }` into the `BrowserHandle`. Surface it in `getBrowserStatus()` and the `/status` response.

**Why**: Makes drift visible from the orchestrator (Mac Studio) without SSH. Also surfaces post-upgrade state, so if `apt upgrade` replaces chromium with a non-codec-capable build, the orchestrator can log the version.

**Alternatives considered**:
- *A dedicated `/runtime` endpoint*: an extra endpoint for one field — fold it into `/status`.
- *Log on startup only*: hidden from the orchestrator; not good enough for a reliability gap.

### Decision 4: Kill orphans before ExecStart via `ExecStartPre`

**Choice**: Add `ExecStartPre=/bin/bash -c 'pkill -9 -f "node.*index\.js" || true; pkill -9 -f "/usr/bin/chromium" || true; pkill -9 -f "headless_shell" || true; sleep 1'` to the systemd unit, and also use `KillMode=control-group` (the default for `Type=simple`, but state it explicitly) so `systemctl stop` reaps all descendants including the `xvfb-run`-spawned Xvfb and chromium. The `||true` guards against the no-orphans case.

**Why**: The spike saw an orphan that survived `systemctl restart` because it had been started outside the unit (from `deploy.sh`'s `nohup` fallback). `ExecStartPre` guarantees a clean slate regardless of how the previous instance was started. The `sleep 1` gives the kernel time to release ports 3000/9222 before the new instance binds.

**Alternatives considered**:
- *Rely only on `KillMode=control-group`*: correct for normal stop/start, but doesn't clean up processes started outside the unit (which was the actual incident).
- *Use `fuser -k 3000/tcp 9222/tcp`*: port-based, but `fuser` isn't always present; also kills anything on those ports, which is less targeted than name-matching.
- *Wrap everything in a script that does full cleanup*: more surface area than adding one line to the unit.

### Decision 5: Update `deploy.sh` to stop relying on the `nohup` fallback

**Choice**: Change the ssh command in `deploy/vm/deploy.sh:70` from the `systemctl restart || nohup` chain to just `sudo systemctl restart vm-service`. If systemctl fails, the deploy fails loudly.

**Why**: The `nohup` fallback is exactly what created orphans — it starts `node` outside the unit's control group. If systemctl restart is broken, we want to know immediately, not paper over it.

**Alternatives considered**:
- *Keep the fallback but make it kill existing processes first*: keeps a worse code path alive for a case that shouldn't happen on a properly set-up VM.

### Decision 6: Skip installing Playwright's bundled Chromium on the VM

**Choice**: The vm-service install/deploy scripts SHALL NOT run `npx playwright install chromium` on the VM. Playwright can launch via `executablePath` without the bundled binary present; we only need the `playwright` npm package's node code.

**Why**: Eliminates the possibility of the bundled binary being accidentally launched (e.g., someone clears `executablePath`). Also trims deploy size by ~300MB.

**Alternatives considered**:
- *Install it "just in case"*: contradicts Decision 1 and adds an attractive nuisance.

### Decision 7: One-time orphan cleanup in `setup.sh`

**Choice**: Extend `deploy/vm/setup.sh` so that — before writing the new unit file — it runs the same `pkill` sequence as `ExecStartPre`. Idempotent: on fresh VMs it's a no-op; on upgraded VMs it clears any leftover zombies from the old unit.

**Why**: Without this, the first deploy of the new unit onto an existing VM could still hit an orphan if one is currently running. Cheap insurance.

**Alternatives considered**:
- *Document the manual cleanup*: error-prone; users skip it.

## Risks / Trade-offs

- **[Risk]** `apt upgrade` on the VM could replace `/usr/bin/chromium` with a newer build whose codec support regresses (Debian has previously waffled on `chromium-codecs-ffmpeg-extra`). **→** `/status` now surfaces the version; we add a unit test that asserts `canPlayType('audio/mp4; codecs="mp4a.40.2"')` returns `"probably"` at startup, and vm-service logs a warning (but does not exit) if it ever returns `""`. Full fail-fast here would risk bricking the service on a benign Chrome minor update; a warning is the right severity.
- **[Risk]** The `ExecStartPre` `pkill` could theoretically race with a legitimate second vm-service instance — but vm-service is designed to be a singleton on the VM. **→** Document this as an explicit single-instance constraint.
- **[Risk]** Removing the `nohup` fallback in `deploy.sh` means any VM without the passwordless sudoers entry for `systemctl restart vm-service` will fail to deploy. **→** `setup.sh` already writes that sudoers file ([deploy/vm/setup.sh:62-64](deploy/vm/setup.sh#L62-L64)); the preflight check confirms it.
- **[Trade-off]** Hardcoding the binary path makes the vm-service Linux-only. Acceptable — the vm-service only ever runs on the VM.
- **[Trade-off]** Removing `CHROMIUM_PATH` is a breaking change for anyone running vm-service outside the deployed VM (e.g., local dev). **→** Local dev against vm-service is not a supported workflow; browser-control features are tested on the VM.

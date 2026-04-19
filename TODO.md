# TODO — next session

Phase 2 follow-ups surfaced while running the Phase 3 voice smokes on 2026-04-18. Voice pipeline is sound; these are all VM/browser/playback concerns.

## Status (2026-04-19)

- **Proposal 2 (`vm-browser-runtime-standardization`)** — complete (commit df214c7).
- **Proposal 3 (`vm-service-playback-action-contract`)** — complete. `/playback/play|pause|stop|state` verbs and canonical state shape shipped; deployed to VM; 9/11 integration tests green. Two remaining integration failures are pre-existing and unrelated (see items 6 and 7).
- **Next up: Proposal 4** (`orchestrator-tier3-contract-alignment`) — rewire the Rust Tier 3 client to the new `/playback/*` contract and delete the hardcoded Play click in [crates/radiobox-orchestrator/src/tier3_browser.rs](crates/radiobox-orchestrator/src/tier3_browser.rs).

## 1. BBC Sounds HLS won't decode in the VM browser

Observed on `https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm` with UK VPN connected:

- Shadow-DOM `<video>` element loads a UK HLS src (`.../uk/.../bbc_rad...`) — so geo-check passes.
- But `readyState: 0` (HAVE_NOTHING), `networkState: 3` (NO_SOURCE).
- BBC shows the banner "This content doesn't seem to be working." with a "Try Again" button that doesn't help.

Most likely cause: the VM's Chromium build lacks the proprietary AAC/H.264 codecs that BBC HLS needs (Chromium ships codec-stripped by default; real Chrome ships them). Check:

- What browser launches under the VM service — stock Playwright Chromium? A system-installed Chrome? Look at [vm-service/src/](vm-service/src/) for the Playwright launch path.
- If Chromium: switch to `channel: 'chrome'` (requires Chrome installed in the VM) or install `ffmpeg` + enable proprietary codecs at build time (hard).
- Verify by loading an HTML5 test page with an AAC/HLS sample, or directly checking `navigator.mediaCapabilities.decodingInfo(...)` from `/evaluate`.

## 2. `tier3_browser::play_live_radio` hardcodes clicking "Play"

**vm-service side resolved by Proposal 3.** The service now exposes `/playback/play|pause|stop` with state-aware logic (handles already-playing, pause→"Play" relabelling, post-click hydration transient). Orchestrator-side is still pending — [crates/radiobox-orchestrator/src/tier3_browser.rs:25-27](crates/radiobox-orchestrator/src/tier3_browser.rs#L25-L27) still posts `{"role":"button","name":"Play"}` to `/action`. Replacing that with a POST to `/playback/play` is the entirety of Proposal 4.

## 3. VPN isn't auto-connected to UK in the VM

`[deploy/vm/deploy.sh:67](deploy/vm/deploy.sh#L67)` runs `nordvpn connect uk` during deploy, but nothing keeps it connected between sessions / reboots / VPN drops. vm-service `/status` reports `vpn: {state: "unknown"}` — it's not actively probing.

Todo:

- Add a systemd unit (or launchd in VM context) that ensures `nordvpn connect uk` on boot and on VPN drop. Something like a `vpn-uk-keepalive.service` that runs `nordvpn status | grep -q Connected || nordvpn connect uk` every minute.
- Make vm-service `/status` actually probe VPN state (e.g. `curl ifconfig.co/country` or `nordvpn status`) so the orchestrator can fast-fail with a useful message instead of going all the way to the Play click.
- Optional: orchestrator pre-flight check — before dispatching to Tier 3, hit `/status` and bail if `vpn.state != "connected"` or country ≠ GB.

## 4. vm-service `/health` endpoint

Minor: there's no `/health` — probing `/health` returns 404 (Fastify route not found). `/status` works. Either add a trivial `/health` for liveness checks, or standardise on `/status` everywhere.

## 5. Tier 3 live-radio playback confirmation

**vm-service side resolved by Proposal 3**: `/playback/play` now waits for state to become `playing` or `loading` (up to 5s) and returns the canonical state, and `/playback/state` / `/status` expose `paused`, `currentTime`, `readyState` derived state. What's left is the orchestrator consuming that signal — belongs with Proposal 4 or Proposal 7.

## 6. vm-service browser relaunch loses DISPLAY/Xvfb context

Surfaced by the `CDP connection` integration test (`POST /evaluate` returns 502). [vm-service/src/browser.ts:94](vm-service/src/browser.ts#L94) `relaunch()` calls `launchBrowser()` which does `chromium.launch({ headless: false })`. The initial process is wrapped by systemd under xvfb-run so DISPLAY is set; in the relaunch path that wrapping is gone, so Playwright errors with `Missing X server or $DISPLAY`. This is only hit when the browser has crashed/closed mid-session.

Options:

- Make the service exit on browser death and let systemd restart the whole unit (xvfb-run wraps it again on restart). Simplest; matches the existing deploy model.
- Spawn Xvfb explicitly from inside the Node process before relaunch.
- Switch to `headless: true` (a separate decision — may affect BBC Widevine/DRM if ever needed).

Not caused by Proposal 3; the test failure predates it (see `git blame vm-service/tests/integration/bbc-sounds.integration.test.ts` — commit 4f996c46 on 2026-04-14).

## 7. Session persistence integration test ssh times out from vitest

The `Session persistence` integration test (`vm-service/tests/integration/bbc-sounds.integration.test.ts`) uses `execSync('ssh ${remote} "sudo systemctl restart vm-service"')` with a 15s timeout and hits `ETIMEDOUT`, while running the same ssh command directly from the shell succeeds in ~0.2s. Suggests vitest's child-process env differs from the interactive shell (SSH agent socket, ControlMaster, PATH, DNS resolver, or NordVPN split-tunnel routing).

Options:

- Diagnose env diff: log `process.env` differences, try explicit `-o ControlPath=none -o BatchMode=yes`.
- Replace `execSync` with a Node SSH library that doesn't rely on shell ssh config.
- Add a privileged `/admin/restart` endpoint on vm-service (behind auth or only from localhost) so the test doesn't need to shell out.

Pre-existing test; predates Proposal 3.

---

## Suggested OpenSpec plan

Do not take this on as one broad change. Split it into a short series of OpenSpec proposals, each small enough to complete in a single `/apply`.

### Proposal 1: `vm-browser-codec-spike`

Purpose: determine whether live BBC HLS failure is fundamentally a browser capability issue.

Scope:

- Inspect what binary vm-service actually launches in practice.
- Probe codec support from `/evaluate` (`navigator.mediaCapabilities`, `canPlayType`, sample HLS/AAC checks).
- Decide whether the standard VM target is system Chromium, system Chrome, or some other browser package.
- Capture the conclusion in OpenSpec artifacts and VM docs.

Why this is a spike:

- It resolves the architectural fork before we spend effort hardening button-click logic around a browser that may never decode the stream.

Done when:

- We have a written decision on the supported browser/runtime for Tier 3.
- The next proposal can assume a concrete browser target.

### Proposal 2: `vm-browser-runtime-standardization`

Purpose: make the vm-service launch the chosen browser/runtime explicitly and document its deployment assumptions.

Scope:

- Update vm-service browser launch configuration to target the chosen executable/channel.
- Update deploy/setup docs so the VM installs and runs the expected browser.
- Tighten startup/status reporting so the launched browser identity is visible.

Why this fits one `/apply`:

- It is one coherent runtime/configuration slice with a single acceptance question: are we launching the intended browser, every time?

Done when:

- Browser launch path is explicit rather than implicit.
- VM setup/deploy docs match reality.

### Proposal 3: `vm-service-playback-action-contract`

Purpose: move playback semantics into vm-service instead of hardcoding page-state assumptions in the orchestrator.

Scope:

- Decide and implement the contract for resilient playback actions.
- Likely options: richer `/action`, a dedicated playback route, or an action mode that accepts Play/Pause state intelligently.
- Add button hydration polling/retry at the vm-service boundary.
- Return structured information about what state was observed and what action was taken.

Why this should stand alone:

- It changes the control contract between orchestrator and vm-service and deserves an isolated review.

Done when:

- The service can handle already-playing and not-yet-hydrated cases without the orchestrator guessing button labels.

### Proposal 4: `orchestrator-tier3-contract-alignment`

Purpose: simplify the Rust Tier 3 client to use the new vm-service playback contract.

Scope:

- Replace the hardcoded `{"role":"button","name":"Play"}` call with the new contract.
- Improve error messages so failures report control-state context instead of only locator misses.
- Keep this proposal focused on the client-side integration only.

Why this fits one `/apply`:

- Once the vm-service contract exists, this should be a narrow Rust client update plus tests.

Done when:

- Tier 3 client no longer encodes BBC button-label trivia.

### Proposal 5: `vm-vpn-readiness-contract`

Purpose: make VPN state an explicit readiness signal rather than a best-effort deployment side effect.

Scope:

- Decide how vm-service should detect and report VPN state (`nordvpn status`, external country probe, or both).
- Improve `/status` so it reports actionable VPN state.
- Add orchestrator-facing expectations for when Tier 3 should refuse to proceed.
- If needed, add a small deploy/runtime keepalive unit as part of the same narrowly scoped contract.

Why this may start as a spike and then apply:

- If `nordvpn status` is reliable enough, this can be a direct implementation proposal.
- If not, split it: spike first, implementation second.

Done when:

- The system can fail fast on "VPN not connected to UK" instead of discovering the problem deep inside playback.

### Proposal 6: `vm-health-status-split`

Purpose: separate liveness from readiness so ops checks and orchestrator checks do not ask the same question.

Scope:

- Add `/health` or formally standardize on `/status`, but make the distinction explicit in specs and code.
- Ensure the chosen route semantics are consistent across docs, tests, and deployment checks.

Why this is its own small change:

- It is operational-contract cleanup, not playback behavior.

Done when:

- There is no ambiguity about which endpoint means "process is up" vs "service is ready for live playback".

### Proposal 7: `tier3-playback-verification`

Purpose: verify actual media playback instead of reporting success after a click.

Scope:

- Evaluate the player/media element after the playback action.
- Check concrete playback signals such as `paused`, `currentTime`, and `readyState`.
- Expose the result where it belongs: vm-service response, orchestrator confirmation, or both.

Why this comes late:

- It depends on the browser/runtime and action semantics being stable first.

Done when:

- Tier 3 only reports playback started when media state confirms it.

## Recommended order

1. `vm-browser-codec-spike`
2. `vm-browser-runtime-standardization`
3. `vm-service-playback-action-contract`
4. `orchestrator-tier3-contract-alignment`
5. `vm-vpn-readiness-contract`
6. `vm-health-status-split`
7. `tier3-playback-verification`

## Why this split

- Proposal 1 answers the biggest uncertainty first.
- Proposals 2–4 fix the control plane without mixing in VPN/ops concerns.
- Proposals 5–6 clean up readiness and observability.
- Proposal 7 closes the loop with real playback confirmation once the foundations are stable.

If you want to move immediately, start with `vm-browser-codec-spike`, not a single umbrella change.

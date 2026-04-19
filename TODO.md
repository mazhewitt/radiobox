# TODO — next session

Phase 2 follow-ups surfaced while running the Phase 3 voice smokes on 2026-04-18. Voice pipeline is sound; these are all VM/browser/playback concerns.

## Status (2026-04-19)

- **Proposal 2 (`vm-browser-runtime-standardization`)** — complete (commit df214c7).
- **Proposal 3 (`vm-service-playback-action-contract`)** — complete. `/playback/play|pause|stop|state` verbs and canonical state shape shipped; deployed to VM; 11/11 integration tests green.
- **Proposal 4 (`orchestrator-tier3-contract-alignment`)** — complete. Rust Tier 3 client now calls `POST /playback/play` (3-attempt retry, 800ms backoff), parses canonical state response, handles already-playing idempotency (404 + state=playing → success), and reports `playback_state=` in error messages. BBC Sounds live URL corrected to slash form (`play/live/{id}`). All integration and CLI tests pass; manual smoke `radiobox play radio4` confirmed working end-to-end.
- **Proposal 5 (`vm-vpn-readiness-contract`)** — complete. vm-service now exposes `/health` (VPN + browser readiness, timeout-safe), orchestrator gates Tier 2 and Tier 3 on readiness with browser.running check, falls back to Tier 1 live stream URL when either unavailable.
- **Proposal 6 (`vm-health-status-split`)** — complete. Clean-break implementation: `/health` (infrastructure only: VPN + browser running), `/status` (application state: session + page + playback); removed `/vm/vpn-readiness` endpoint and all legacy VPN types; `/status` now returns 503 on browser unavailability and surfaced probe errors; all 81 Rust + 40 vm-service unit tests passing; archived.
- **Next up: close Phase 2 and move into Phase 3 voice hardening** — infrastructure and playback contracts finalized; VPN/readiness ops checks complete and auditable.

## 1. BBC Sounds HLS won't decode in the VM browser

Observed on `https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm` with UK VPN connected:

- Shadow-DOM `<video>` element loads a UK HLS src (`.../uk/.../bbc_rad...`) — so geo-check passes.
- But `readyState: 0` (HAVE_NOTHING), `networkState: 3` (NO_SOURCE).
- BBC shows the banner "This content doesn't seem to be working." with a "Try Again" button that doesn't help.

Most likely cause: the VM's Chromium build lacks the proprietary AAC/H.264 codecs that BBC HLS needs (Chromium ships codec-stripped by default; real Chrome ships them). Check:

- What browser launches under the VM service — stock Playwright Chromium? A system-installed Chrome? Look at [vm-service/src/](vm-service/src/) for the Playwright launch path.
- If Chromium: switch to `channel: 'chrome'` (requires Chrome installed in the VM) or install `ffmpeg` + enable proprietary codecs at build time (hard).
- Verify by loading an HTML5 test page with an AAC/HLS sample, or directly checking `navigator.mediaCapabilities.decodingInfo(...)` from `/evaluate`.

## 2. ~~`tier3_browser::play_live_radio` hardcodes clicking "Play"~~ — RESOLVED

Resolved by Proposal 4 (`orchestrator-tier3-contract-alignment`). The Rust Tier 3 client now calls `POST /playback/play` with retry and state confirmation. The hardcoded `{"role":"button","name":"Play"}` call has been removed.

## 3. VPN readiness + UK routing operations

Proposal 5 added an explicit readiness endpoint (`/vm/vpn-readiness`) and orchestrator gating. That closes the control-plane gap.

Remaining operational concern: keep VPN connected to the UK across reboots/drops and make that operational state visible in routine checks.

Todo:

- Add a systemd unit (or launchd in VM context) that ensures `nordvpn connect uk` on boot and on VPN drop. Something like a `vpn-uk-keepalive.service` that runs `nordvpn status | grep -q Connected || nordvpn connect uk` every minute.
- Decide whether `/status` should mirror a lightweight VPN summary from `/vm/vpn-readiness` for human operators, while orchestrator keeps using the dedicated readiness endpoint.
- Optional: add a small deploy-time smoke that checks `connected=true` when `EXPECT_VPN_CONNECTED=true` is set.

## 4. ~~vm-service `/health` endpoint~~ — RESOLVED

Resolved by Proposal 6 (`vm-health-status-split`). `/health` now reports infrastructure readiness (VPN + browser running); `/status` reports application state (session + page + playback). Both endpoints now have distinct semantics and are used consistently across orchestrator and ops checks.

## 5. ~~Tier 3 live-radio playback confirmation~~ — RESOLVED

Resolved by Proposal 4. The orchestrator now reads the `state` field from `/playback/play` response and from `/playback/state` diagnostics. Success is only reported when state confirms `playing` or `loading`.

## 6. ~~vm-service browser relaunch loses DISPLAY/Xvfb context~~ — RESOLVED

Resolved during Proposal 4 work. `browser.ts` now exits the process on browser disconnect (`process.exit(1)` via `setTimeout`), letting systemd restart the unit under the correct xvfb-run wrapper. In-process `relaunch()` has been removed. All 11 integration tests pass.

## 7. ~~Session persistence integration test ssh times out from vitest~~ — RESOLVED

Resolved during Proposal 4 work. SSH invocation hardened with `BatchMode=yes -o ConnectTimeout=5 -o ControlMaster=no -o ControlPath=none` and `stdio: 'pipe'`. Session persistence test now passes reliably.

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

### Proposal 6: ~~`vm-health-status-split`~~ — COMPLETE

✓ Separated liveness from readiness: `/health` (infrastructure: VPN + browser running), `/status` (application: session + page + playback).
✓ Removed `/vm/vpn-readiness` endpoint and all legacy VPN types (clean-break, no shims).
✓ `/status` now returns 503 on browser unavailability, surfaces playback-probe errors.
✓ Tier 3 gating in `resolve.rs` checks both `vpn.connected` and `browser.running`.
✓ All specs updated; all tests passing (81 Rust + 40 unit tests); change archived.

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
